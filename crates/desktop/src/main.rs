//! NetDisk for Windows: wires the panel (`netdisk_desktop`), SFTP (`netdisk_ssh`) and the
//! WinFsp drive (`netdisk_drive`) into one executable.
//!
//! Settings live in `%LOCALAPPDATA%\NetDisk`: `profiles.json` and `hosts.json` (pinned
//! host keys). Passwords are never stored here: a saved one is read from Windows
//! Credential Manager and an asked one arrives from the UI; both are dropped (zeroized)
//! as soon as authentication ends.
#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use netdisk::locale::{Language, current, tr};
use netdisk::profile::{Auth, Profile, Store};
use std::sync::Arc;

use netdisk::remote::{LostFlag, Mount, MountError, Remote, Teardown, Unmount};
use zeroize::Zeroizing;

const WINFSP_DLL: &str = if cfg!(target_arch = "aarch64") {
    "winfsp-a64.dll"
} else if cfg!(target_arch = "x86") {
    "winfsp-x86.dll"
} else {
    "winfsp-x64.dll"
};

/// Keeps a value that cannot leave its thread alive until this guard drops.
///
/// The value is created on a dedicated owner thread, which parks until the guard is
/// released; releasing the guard stops that thread, unmounts the value there, joins and
/// returns how it ended. Dropping the guard does the same but discards the result.
/// The guard holds only channels and a join handle, so it is `Send` without `unsafe`.
struct Owned {
    /// Only the flag of the value's connection, never the connection itself.
    lost: Option<LostFlag>,
    stop: Option<mpsc::Sender<()>>,
    ended: mpsc::Receiver<Teardown>,
    thread: Option<JoinHandle<()>>,
}

impl Owned {
    /// Runs `make` on a new thread. `Err` is returned when `make` fails, or via `lost`
    /// when the thread cannot start or panics; then no value exists.
    fn start<G: Unmount, E>(
        make: impl FnOnce() -> Result<G, E> + Send + 'static,
        lost: fn(String) -> E,
    ) -> Result<Self, E>
    where
        E: Send + 'static,
    {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Option<LostFlag>, E>>();
        let (stop, stop_rx) = mpsc::channel::<()>();
        let (ended_tx, ended) = mpsc::channel::<Teardown>();
        let thread = thread::Builder::new()
            .name("netdisk-mount".into())
            .spawn(move || match make() {
                Ok(value) => {
                    if ready_tx.send(Ok(value.lost_flag())).is_ok() {
                        // Returns when the guard drops its sender.
                        let _ = stop_rx.recv();
                    }
                    let _ = ended_tx.send(value.unmount());
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| {
                lost(format!(
                    "{}: {e}",
                    tr("Could not start the mount", "No se pudo iniciar el montaje")
                ))
            })?;
        let mut guard = Self {
            lost: None,
            stop: Some(stop),
            ended,
            thread: Some(thread),
        };
        match ready_rx.recv() {
            Ok(Ok(lost)) => {
                guard.lost = lost;
                Ok(guard)
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err(lost(
                tr(
                    "The mount ended unexpectedly.",
                    "El montaje terminó de forma inesperada.",
                )
                .to_owned(),
            )),
        }
    }
}

impl Mount for Owned {
    fn lost(&self) -> bool {
        (self.lost.as_ref()).is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
    }

    fn release(mut self: Box<Self>) -> Teardown {
        self.stop.take();
        // Disconnected without a result: the owner thread died before finishing.
        let ended = self.ended.recv();
        let joined = self.thread.take().is_some_and(|t| t.join().is_ok());
        match ended {
            Ok(result) if joined => result,
            _ => Teardown::Unconfirmed(
                tr(
                    "the mount thread ended unexpectedly; the drive may still be present",
                    "el hilo del montaje terminó de forma inesperada; la unidad puede seguir presente",
                )
                .into(),
            ),
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A mounted drive that also exposes the connection-loss flag of its remote.
struct Linked<D>(D, LostFlag);

impl<D: Unmount> Unmount for Linked<D> {
    fn unmount(self) -> Teardown {
        self.0.unmount()
    }
    fn lost_flag(&self) -> Option<LostFlag> {
        Some(self.1.clone())
    }
}

/// Mounts `remote` as the drive of `profile`, keeping only its loss flag next to the drive.
fn mount_remote(
    profile: &Profile,
    remote: Arc<dyn Remote>,
) -> Result<Linked<impl Unmount + use<>>, MountError> {
    let flag = remote.lost_flag();
    let drive = netdisk_drive::mount(profile, remote).map_err(MountError::Failed)?;
    Ok(Linked(drive, flag))
}

/// `%LOCALAPPDATA%\NetDisk`, created when missing. Inherits the user-only ACL of the
/// local profile.
fn app_dir(local_app_data: Option<OsString>) -> Result<PathBuf, String> {
    let base = PathBuf::from(local_app_data.ok_or(tr(
        "The LOCALAPPDATA folder was not found.",
        "No se encontró la carpeta LOCALAPPDATA.",
    ))?);
    if !base.is_absolute() {
        return Err(tr(
            "LOCALAPPDATA is not an absolute path.",
            "LOCALAPPDATA no es una ruta absoluta.",
        )
        .into());
    }
    let dir = base.join("NetDisk");
    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "{} {}: {e}",
            tr("Could not create", "No se pudo crear"),
            dir.display()
        )
    })?;
    Ok(dir)
}

/// Why WinFsp cannot be used. Language-neutral, so a failure remembered for the whole
/// process is still described in whatever language is chosen when it is reported.
#[derive(Clone, Debug, PartialEq, Eq)]
enum WinfspError {
    Missing,
    NotAbsolute,
    Load(PathBuf),
}

impl WinfspError {
    fn describe(&self, lang: Language) -> String {
        match self {
            Self::Missing => lang
                .pick(
                    "WinFsp is not installed. Install it from https://winfsp.dev and restart NetDisk.",
                    "WinFsp no está instalado. Instálalo desde https://winfsp.dev y reinicia NetDisk.",
                )
                .into(),
            Self::NotAbsolute => lang
                .pick(
                    "The WinFsp install path is not absolute.",
                    "La ruta de instalación de WinFsp no es absoluta.",
                )
                .into(),
            Self::Load(dll) => match lang {
                Language::English => format!(
                    "Could not load WinFsp from {}. Reinstall WinFsp.",
                    dll.display()
                ),
                Language::Spanish => format!(
                    "No se pudo cargar WinFsp desde {}. Reinstala WinFsp.",
                    dll.display()
                ),
            },
        }
    }
}

/// Full path of the WinFsp DLL inside an installation directory.
fn dll_in(install_dir: &Path) -> Result<PathBuf, WinfspError> {
    if !install_dir.is_absolute() {
        return Err(WinfspError::NotAbsolute);
    }
    Ok(install_dir.join("bin").join(WINFSP_DLL))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `InstallDir` written by the WinFsp installer under HKLM (writable by admins only).
fn registry_install_dir() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let value = wide("InstallDir");
    // The installer is 32-bit, so its key lands in WOW6432Node.
    for key in ["SOFTWARE\\WOW6432Node\\WinFsp", "SOFTWARE\\WinFsp"] {
        let key = wide(key);
        let mut buf = [0u16; 1024];
        let mut size = std::mem::size_of_val(&buf) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == 0 {
            let len = (size as usize / 2).min(buf.len());
            let text = &buf[..len];
            let text = text.split(|&c| c == 0).next().unwrap_or(&[]);
            if !text.is_empty() {
                return Some(PathBuf::from(OsString::from_wide(text)));
            }
        }
    }
    None
}

/// The system's Program Files (x86), from the Windows known-folder API, not from
/// environment variables.
fn program_files_x86() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFilesX86, SHGetKnownFolderPath};
    let mut raw = std::ptr::null_mut();
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_ProgramFilesX86, 0, std::ptr::null_mut(), &mut raw);
        let path = (hr >= 0 && !raw.is_null()).then(|| {
            let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len)))
        });
        CoTaskMemFree(raw.cast());
        path
    }
}

/// Loads WinFsp once per process from its installed location only. The absolute path
/// plus `LOAD_LIBRARY_SEARCH_*` flags keep the current directory and `PATH` out of it;
/// the delay-load stub then finds the module already loaded.
fn load_winfsp() -> Result<(), String> {
    load_winfsp_once().map_err(|e| e.describe(current()))
}

fn load_winfsp_once() -> Result<(), WinfspError> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    static LOADED: OnceLock<Result<(), WinfspError>> = OnceLock::new();
    LOADED
        .get_or_init(|| {
            let dir = registry_install_dir()
                .or_else(|| program_files_x86().map(|p| p.join("WinFsp")))
                .ok_or(WinfspError::Missing)?;
            let dll = dll_in(&dir)?;
            let path = wide(&dll.to_string_lossy());
            let module = unsafe {
                LoadLibraryExW(
                    path.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                return Err(WinfspError::Load(dll));
            }
            Ok(())
        })
        .clone()
}

fn state_dir() -> Result<PathBuf, String> {
    app_dir(std::env::var_os("LOCALAPPDATA"))
}

/// `MountFn`: connects over SSH, then mounts on a dedicated owner thread (the WinFsp
/// guard is not `Send`). Dropping the returned guard unmounts and joins that thread.
fn mount(
    profile: Profile,
    asked: Option<Zeroizing<String>>,
    accepted: Option<String>,
) -> Result<Box<dyn Mount>, MountError> {
    load_winfsp().map_err(MountError::Failed)?;
    let hosts = state_dir().map_err(MountError::Failed)?.join("hosts.json");
    // A saved password comes only from the profile; the UI never carries it.
    let secret = match &profile.auth {
        Auth::Saved(_) => Some(profile.saved_password().map_err(MountError::Failed)?),
        _ => asked,
    };
    let guard = Owned::start(
        move || {
            let remote = netdisk_ssh::connect(
                &profile,
                secret.as_ref().map(|s| s.as_str()),
                accepted.as_deref(),
                &hosts,
            );
            // Authentication is over: do not keep the secret while the drive is mounted.
            drop(secret);
            mount_remote(&profile, remote?)
        },
        MountError::Failed,
    )?;
    Ok(Box::new(guard))
}

fn fail(text: &str) -> ! {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let (text, title) = (wide(text), wide("NetDisk"));
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
    std::process::exit(1)
}

fn background_requested(args: impl Iterator<Item = OsString>) -> bool {
    args.skip(1).any(|arg| arg == "--background")
}

fn main() {
    // Before anything that can fail, so even startup errors speak the remembered language.
    netdisk_desktop::init_language();
    let store = state_dir()
        .and_then(|dir| Store::load(dir.join("profiles.json")))
        .unwrap_or_else(|e| {
            fail(&format!(
                "{}\n\n{e}",
                tr(
                    "Could not open the NetDisk configuration.",
                    "No se pudo abrir la configuración de NetDisk."
                )
            ))
        });
    let background = background_requested(std::env::args_os());
    if let Err(e) = netdisk_desktop::run(store, mount, background) {
        fail(&format!(
            "{}\n\n{e}",
            tr(
                "NetDisk closed with an error.",
                "NetDisk se cerró con un error."
            )
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    /// Not `Send` (holds an `Rc`); records the thread it dies on.
    struct Probe {
        _not_send: Rc<Cell<u8>>,
        dropped_on: Arc<std::sync::Mutex<Option<thread::ThreadId>>>,
        done: Arc<AtomicBool>,
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            *self.dropped_on.lock().unwrap() = Some(thread::current().id());
            self.done.store(true, SeqCst);
        }
    }

    impl Unmount for Probe {
        fn unmount(self) -> Teardown {
            Teardown::Warning("1 archivos sin confirmar".into())
        }
    }

    #[test]
    fn only_an_explicit_background_argument_hides_the_panel() {
        let parse = |args: &[&str]| background_requested(args.iter().map(OsString::from));
        assert!(!parse(&["netdisk.exe"]));
        assert!(!parse(&["--background", "--other", "--background=false"]));
        assert!(parse(&["netdisk.exe", "--background"]));
        assert!(parse(&["netdisk.exe", "--other", "--background"]));
    }

    fn is_send<T: Send>() {}

    #[test]
    fn guard_is_send() {
        is_send::<Owned>();
        is_send::<Box<dyn Mount>>();
    }

    #[test]
    fn value_lives_until_guard_drops_then_is_released_on_its_owner_thread() {
        let dropped_on = Arc::new(std::sync::Mutex::new(None));
        let done = Arc::new(AtomicBool::new(false));
        let (d, f) = (dropped_on.clone(), done.clone());
        let guard = Owned::start(
            move || {
                Ok::<_, MountError>(Probe {
                    _not_send: Rc::new(Cell::new(0)),
                    dropped_on: d,
                    done: f,
                })
            },
            MountError::Failed,
        )
        .unwrap();
        assert!(!done.load(SeqCst), "still mounted while the guard lives");
        drop(guard);
        // Join already happened: the release is complete when drop returns.
        assert!(done.load(SeqCst));
        let owner = dropped_on.lock().unwrap().unwrap();
        assert_ne!(owner, thread::current().id());
    }

    #[test]
    fn release_returns_the_real_teardown_result_and_unconfirmed_when_the_owner_dies() {
        let (dropped_on, done) = (
            Arc::new(std::sync::Mutex::new(None)),
            Arc::new(AtomicBool::new(false)),
        );
        let probe = |d, f| Probe {
            _not_send: Rc::new(Cell::new(0)),
            dropped_on: d,
            done: f,
        };
        let (d, f) = (dropped_on.clone(), done.clone());
        let guard =
            Owned::start(move || Ok::<_, MountError>(probe(d, f)), MountError::Failed).unwrap();
        assert_eq!(
            Box::new(guard).release(),
            Teardown::Warning("1 archivos sin confirmar".into())
        );
        assert!(done.load(SeqCst));

        struct Panics;
        impl Unmount for Panics {
            fn unmount(self) -> Teardown {
                panic!("boom")
            }
        }
        let guard = Owned::start(|| Ok::<_, MountError>(Panics), MountError::Failed).unwrap();
        assert!(
            matches!(Box::new(guard).release(), Teardown::Unconfirmed(t) if t.contains("unexpectedly"))
        );
    }

    #[test]
    fn startup_failure_is_reported_and_nothing_is_kept() {
        let result = Owned::start::<Probe, _>(
            || Err(MountError::Trust("SHA256:abc".into())),
            MountError::Failed,
        );
        assert!(matches!(result, Err(MountError::Trust(f)) if f == "SHA256:abc"));
    }

    #[test]
    fn startup_panic_becomes_an_error() {
        let result = Owned::start::<Probe, _>(|| panic!("boom"), MountError::Failed);
        assert!(matches!(result, Err(MountError::Failed(t)) if t.contains("unexpectedly")));
    }

    struct Flagged(netdisk::remote::LostFlag);
    impl Unmount for Flagged {
        fn unmount(self) -> Teardown {
            Teardown::Released
        }
        fn lost_flag(&self) -> Option<netdisk::remote::LostFlag> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn guard_reports_its_values_loss_flag_and_keeps_it_only_while_it_lives() {
        let flag = netdisk::remote::LostFlag::default();
        let f = flag.clone();
        let guard =
            Owned::start(move || Ok::<_, MountError>(Flagged(f)), MountError::Failed).unwrap();
        assert!(!Mount::lost(&guard));
        flag.store(true, SeqCst);
        assert!(Mount::lost(&guard));
        assert_eq!(Box::new(guard).release(), Teardown::Released);
        assert_eq!(
            Arc::strong_count(&flag),
            1,
            "nothing keeps the flag after release"
        );
        let plain = Owned::start(|| Ok::<_, MountError>(Plain), MountError::Failed).unwrap();
        assert!(!Mount::lost(&plain), "a value without a flag is never lost");
    }

    struct Plain;
    impl Unmount for Plain {
        fn unmount(self) -> Teardown {
            Teardown::Released
        }
    }

    #[test]
    fn app_dir_requires_an_absolute_local_app_data() {
        assert!(app_dir(None).unwrap_err().contains("LOCALAPPDATA"));
        assert!(app_dir(Some("relativa".into())).is_err());
        let base = std::env::temp_dir().join(format!("netdisk-main-{}", std::process::id()));
        let dir = app_dir(Some(base.clone().into())).unwrap();
        assert_eq!(dir, base.join("NetDisk"));
        assert!(dir.is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_cached_winfsp_failure_is_described_in_the_language_asked_for_each_time() {
        use netdisk::locale::Language::{English, Spanish};
        let dll = Path::new(r"C:\synthetic\WinFsp\bin").join(WINFSP_DLL);
        let failures = [
            WinfspError::Missing,
            WinfspError::NotAbsolute,
            WinfspError::Load(dll.clone()),
        ];
        for failure in &failures {
            // The same stored failure, described again after the language changed.
            let (en, es) = (failure.describe(English), failure.describe(Spanish));
            assert_ne!(en, es);
            assert_eq!(failure.describe(English), en);
        }
        assert_eq!(
            failures[0].describe(English),
            "WinFsp is not installed. Install it from https://winfsp.dev and restart NetDisk."
        );
        assert!(
            failures[0]
                .describe(Spanish)
                .starts_with("WinFsp no está instalado.")
        );
        assert_eq!(
            failures[2].describe(English),
            format!(
                "Could not load WinFsp from {}. Reinstall WinFsp.",
                dll.display()
            )
        );
        assert_eq!(
            failures[2].describe(Spanish),
            format!(
                "No se pudo cargar WinFsp desde {}. Reinstala WinFsp.",
                dll.display()
            )
        );
        assert!(matches!(
            dll_in(Path::new("WinFsp")),
            Err(WinfspError::NotAbsolute)
        ));
    }

    #[test]
    fn winfsp_dll_is_only_taken_from_an_absolute_install_dir() {
        assert!(dll_in(Path::new("WinFsp")).is_err());
        let dll = dll_in(Path::new(r"C:\Program Files (x86)\WinFsp")).unwrap();
        assert_eq!(
            dll,
            Path::new(r"C:\Program Files (x86)\WinFsp\bin").join(WINFSP_DLL)
        );
    }
}

/// Opt-in end-to-end check against an in-process loopback SFTP server with one
/// in-memory file: `cargo test --locked -p netdisk-desktop --bin netdisk -- --ignored
/// --nocapture`. It really mounts a free drive letter (needs WinFsp) but touches no
/// real server, key, setting or stored credential.
#[cfg(test)]
mod live {
    use super::*;
    use netdisk::profile::Auth as ProfileAuth;
    use russh::keys::{Algorithm, HashAlg, PrivateKey};
    use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Server, Session};
    use russh::{Channel, ChannelId};
    use russh_sftp::protocol::{
        Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
        StatusCode,
    };
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

    const USER: &str = "sintetico";
    const PASSWORD: &str = "contrasena-sintetica-solo-de-prueba";
    const FILE: &str = "/payload.bin";

    type Memory = Arc<Mutex<Vec<u8>>>;

    fn bytes(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    /// Server-side handles of every live connection, so the test can cut them.
    type Cuts = Arc<Mutex<Vec<russh::server::Handle>>>;

    struct Listener(Memory, Cuts);

    impl Server for Listener {
        type Handler = Login;
        fn new_client(&mut self, _: Option<SocketAddr>) -> Login {
            Login {
                file: self.0.clone(),
                cuts: self.1.clone(),
                channels: HashMap::new(),
            }
        }
    }

    struct Login {
        file: Memory,
        cuts: Cuts,
        channels: HashMap<ChannelId, Channel<Msg>>,
    }

    impl Handler for Login {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            if user == USER && password == PASSWORD {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _: &mut Session,
        ) -> Result<(), Self::Error> {
            self.channels.insert(channel.id(), channel);
            reply.accept().await;
            Ok(())
        }

        async fn subsystem_request(
            &mut self,
            id: ChannelId,
            name: &str,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            match (name, self.channels.remove(&id)) {
                ("sftp", Some(channel)) => {
                    session.channel_success(id)?;
                    self.cuts.lock().unwrap().push(session.handle());
                    let sftp = Sftp {
                        file: self.file.clone(),
                        listed: false,
                    };
                    russh_sftp::server::run(channel.into_stream(), sftp).await;
                }
                _ => session.channel_failure(id)?,
            }
            Ok(())
        }
    }

    /// Just enough SFTP for one root folder holding `FILE`.
    struct Sftp {
        file: Memory,
        listed: bool,
    }

    fn ok(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        }
    }

    impl Sftp {
        fn len(&self) -> u64 {
            self.file.lock().unwrap().len() as u64
        }

        fn attrs(&self, path: &str) -> Result<FileAttributes, StatusCode> {
            let mut a = FileAttributes::empty();
            a.atime = Some(1_700_000_000);
            a.mtime = Some(1_700_000_000);
            match path {
                "/" => a.set_dir(true),
                FILE => {
                    a.set_regular(true);
                    a.size = Some(self.len());
                }
                _ => return Err(StatusCode::NoSuchFile),
            }
            a.permissions = Some(a.permissions.unwrap_or(0) | 0o644);
            Ok(a)
        }

        fn resize(&self, attrs: &FileAttributes) {
            if let Some(size) = attrs.size {
                self.file.lock().unwrap().resize(size as usize, 0);
            }
        }
    }

    impl russh_sftp::server::Handler for Sftp {
        type Error = StatusCode;

        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }

        async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
            Ok(Name {
                id,
                files: vec![File::dummy(path)],
            })
        }

        async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
            Ok(Attrs {
                id,
                attrs: self.attrs(path.as_str())?,
            })
        }

        async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
            self.stat(id, path).await
        }

        async fn fstat(&mut self, id: u32, _: SftpHandle) -> Result<Attrs, StatusCode> {
            Ok(Attrs {
                id,
                attrs: self.attrs(FILE)?,
            })
        }

        async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
            if path.as_str() != "/" {
                return Err(StatusCode::NoSuchFile);
            }
            self.listed = false;
            Ok(Handle {
                id,
                handle: SftpHandle::from("dir"),
            })
        }

        async fn readdir(&mut self, id: u32, _: SftpHandle) -> Result<Name, StatusCode> {
            if std::mem::replace(&mut self.listed, true) {
                return Err(StatusCode::Eof);
            }
            let file = File::new("payload.bin", self.attrs(FILE)?);
            Ok(Name {
                id,
                files: vec![file],
            })
        }

        async fn open(
            &mut self,
            id: u32,
            name: SftpString,
            flags: OpenFlags,
            _: FileAttributes,
        ) -> Result<Handle, StatusCode> {
            if name.as_str() != FILE {
                return Err(StatusCode::NoSuchFile);
            }
            if flags.contains(OpenFlags::TRUNCATE) {
                self.file.lock().unwrap().clear();
            }
            Ok(Handle {
                id,
                handle: SftpHandle::from("file"),
            })
        }

        async fn read(
            &mut self,
            id: u32,
            _: SftpHandle,
            offset: u64,
            len: u32,
        ) -> Result<Data, StatusCode> {
            let file = self.file.lock().unwrap();
            let start = usize::try_from(offset).map_err(|_| StatusCode::Eof)?;
            if start >= file.len() {
                return Err(StatusCode::Eof);
            }
            let end = file.len().min(start + len as usize);
            Ok(Data {
                id,
                data: file[start..end].to_vec(),
            })
        }

        async fn write(
            &mut self,
            id: u32,
            _: SftpHandle,
            offset: u64,
            data: Vec<u8>,
        ) -> Result<Status, StatusCode> {
            let mut file = self.file.lock().unwrap();
            let start = offset as usize;
            if file.len() < start + data.len() {
                file.resize(start + data.len(), 0);
            }
            file[start..start + data.len()].copy_from_slice(&data);
            Ok(ok(id))
        }

        async fn setstat(
            &mut self,
            id: u32,
            _: SftpString,
            attrs: FileAttributes,
        ) -> Result<Status, StatusCode> {
            self.resize(&attrs);
            Ok(ok(id))
        }

        async fn fsetstat(
            &mut self,
            id: u32,
            _: SftpHandle,
            attrs: FileAttributes,
        ) -> Result<Status, StatusCode> {
            self.resize(&attrs);
            Ok(ok(id))
        }

        async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
            Ok(ok(id))
        }
    }

    /// Removes the pin directory this test created, even when an assertion fails.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn free_letter() -> Option<char> {
        let used = unsafe { GetLogicalDrives() };
        ('H'..='Z')
            .rev()
            .find(|l| used & (1 << (*l as u8 - b'A')) == 0)
    }

    fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < end, "tiempo agotado esperando: {what}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "monta una unidad real con WinFsp; ejecutar solo a propósito"]
    fn loopback_sftp_mounts_reads_writes_and_unmounts() {
        let letter = free_letter().expect("no hay ninguna letra de unidad libre: no se monta nada");
        load_winfsp().unwrap();

        // Server: in-memory host key, loopback only, one in-memory file.
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let fingerprint = host_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let original = bytes(1_000_003, 7);
        let memory: Memory = Arc::new(Mutex::new(original.clone()));
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Arc::new(russh::server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let served = memory.clone();
        let cuts = Cuts::default();
        let cut_list = cuts.clone();
        rt.spawn(async move {
            let _ = Listener(served, cut_list)
                .run_on_socket(config, &listener)
                .await;
        });

        // Isolated pin file: nothing under %LOCALAPPDATA% or Credential Manager.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = Scratch(
            std::env::temp_dir().join(format!("netdisk-live-{}-{nanos}", std::process::id())),
        );
        std::fs::create_dir(&scratch.0).unwrap();
        let hosts = scratch.0.join("hosts.json");

        let profile = Profile {
            name: "Prueba sintetica".into(),
            letter,
            host: "127.0.0.1".into(),
            port,
            user: USER.into(),
            root: "/".into(),
            auth: ProfileAuth::Ask,
        };
        let secret = || Zeroizing::new(PASSWORD.to_owned());

        // An unknown host key is refused until its exact fingerprint is passed back.
        match netdisk_ssh::connect(&profile, Some(&secret()), None, &hosts) {
            Err(MountError::Trust(seen)) => assert_eq!(seen, fingerprint),
            other => panic!("se esperaba pedir confianza, no {:?}", other.err()),
        }

        // Mounts like the app does; `accepted` is the fingerprint the user confirmed.
        let mount_it = |accepted: Option<String>| {
            let (profile, hosts) = (profile.clone(), hosts.clone());
            Owned::start(
                move || {
                    let secret = secret();
                    let remote =
                        netdisk_ssh::connect(&profile, Some(&secret), accepted.as_deref(), &hosts)?;
                    drop(secret);
                    mount_remote(&profile, remote)
                },
                MountError::Failed,
            )
            .unwrap_or_else(|e| panic!("montaje fallido: {e:?}"))
        };
        let guard = mount_it(Some(fingerprint.clone()));
        let path = PathBuf::from(format!("{letter}:\\payload.bin"));

        // Server -> Windows.
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            original.len() as u64
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);

        // Windows -> server (the file is closed when `write` returns).
        let replacement = bytes(300_007, 99);
        std::fs::write(&path, &replacement).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), replacement);
        eventually("la escritura llega al servidor", || {
            *memory.lock().unwrap() == replacement
        });

        // Cut the server side of the connection (loopback only): the loss is detected
        // while the drive is idle, and the letter is not released by that alone.
        assert!(!guard.lost());
        let handles: Vec<_> = cuts.lock().unwrap().drain(..).collect();
        for handle in handles {
            let _ = rt.block_on(handle.disconnect(
                russh::Disconnect::ByApplication,
                "".into(),
                "".into(),
            ));
        }
        eventually("se detecta la desconexion", || guard.lost());
        assert!(
            unsafe { GetLogicalDrives() } & (1 << (letter as u8 - b'A')) != 0,
            "la unidad sigue presente hasta liberarla"
        );

        // Reconnect: release the old guard first, then mount again on the same letter
        // (the host key is already pinned, so no confirmation is needed).
        assert_eq!(Box::new(guard).release(), Teardown::Released);
        eventually("la letra se libera", || unsafe {
            GetLogicalDrives() & (1 << (letter as u8 - b'A')) == 0
        });
        let guard = mount_it(None);
        assert!(!guard.lost());
        assert_eq!(std::fs::read(&path).unwrap(), replacement);

        // Unmount: the letter is released and every write is confirmed.
        assert_eq!(Box::new(guard).release(), Teardown::Released);
        eventually("la letra se libera", || unsafe {
            GetLogicalDrives() & (1 << (letter as u8 - b'A')) == 0
        });
        rt.shutdown_background();
        println!("integración real correcta en {letter}: (127.0.0.1:{port})");
    }
}
