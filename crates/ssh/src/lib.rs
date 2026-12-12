//! SFTP client, host-key trust and root translation for `netdisk::remote::Remote`.
//!
//! [`connect`] is synchronous and meant for a dedicated OS thread: it owns a Tokio runtime
//! that the returned [`Remote`] and every open handle keep alive. The host key is checked
//! against the pin file (by `host:port`) during key exchange, before any credential is sent.

mod auth;
mod map;
mod trust;
mod xfer;

use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use netdisk::locale::tr;
use netdisk::profile::Profile;
use netdisk::remote::{
    self, DirEntry, LostFlag, Metadata, MountError, OpenMode, Remote, Space, check_path,
};
use russh::client;
use russh::keys::PrivateKeyWithHashAlg;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::rawsession::Limits;
use russh_sftp::client::{Config as SftpConfig, RawSftpSession};
use russh_sftp::protocol::{FileAttributes, SftpHandle, StatusCode};
use tokio::runtime::Runtime;

use auth::{Credentials, credentials};
use map::{
    connection_lost, join_root, map_err, metadata, open_flags, parent_and_name, valid_name, within,
};
use trust::{Verdict, Verifier, load_pins, pin_key};
use xfer::{WINDOW, check_range, chunk_size, read_pipelined, write_pipelined};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT_SECS: u64 = 60;

/// How connection loss is watched. The SSH transport is checked every `tick` (an atomic
/// read; the existing 30 s keepalive ends it when the peer goes silent); every
/// `probe_every` ticks one bounded `stat` of the root checks the SFTP channel, which
/// also covers idle drives. Two probes in a row without an answer count as lost.
#[derive(Clone, Copy)]
struct Timing {
    tick: Duration,
    probe_every: u32,
    probe_timeout: Duration,
}

const WATCH: Timing = Timing {
    tick: Duration::from_secs(2),
    probe_every: 5,
    // A probe queues behind transfers on the same SFTP channel.
    probe_timeout: Duration::from_secs(REQUEST_TIMEOUT_SECS),
};

fn failed(text: impl Into<String>) -> MountError {
    MountError::Failed(text.into())
}

fn error(kind: io::ErrorKind, text: &str) -> io::Error {
    io::Error::new(kind, text.to_owned())
}

/// Opens an SSH session and its SFTP subsystem for `profile`.
///
/// `secret` is the password for `Auth::Saved`/`Auth::Ask` (the caller reads the saved one)
/// or the optional passphrase of an `Auth::Key` file. An unpinned host key yields
/// `MountError::Trust(fingerprint)` before authentication unless `accepted` equals that
/// fingerprint exactly, in which case it is pinned in `hosts_file`. A changed key or an
/// invalid pin file always fails.
pub fn connect(
    profile: &Profile,
    secret: Option<&str>,
    accepted: Option<&str>,
    hosts_file: &Path,
) -> Result<Arc<dyn Remote>, MountError> {
    profile.validate().map_err(failed)?;
    let creds = credentials(profile, secret).map_err(failed)?;
    let key = pin_key(&profile.host, profile.port);
    let pin = load_pins(hosts_file).map_err(failed)?.remove(&key);
    let verdict = Arc::new(Mutex::new(None));
    let verifier = Verifier {
        key,
        pin,
        accepted: accepted.map(str::to_owned),
        file: hosts_file.to_owned(),
        verdict: verdict.clone(),
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("netdisk-ssh")
        .enable_all()
        .build()
        .map_err(|e| {
            failed(format!(
                "{}: {e}",
                tr(
                    "Could not start the connection",
                    "No se pudo iniciar la conexión"
                )
            ))
        })?;
    match rt.block_on(open(profile, creds, verifier)) {
        Ok(mut session) => {
            session.rt = Some(rt);
            let session = Arc::new(session);
            if let Some(rt) = &session.rt {
                rt.spawn(watch(Arc::downgrade(&session), WATCH));
            }
            Ok(Arc::new(SshRemote(session)))
        }
        Err(e) => {
            rt.shutdown_background();
            let verdict = verdict.lock().unwrap_or_else(|e| e.into_inner()).take();
            Err(match verdict {
                Some(Verdict::Unknown(fingerprint)) => MountError::Trust(fingerprint),
                Some(Verdict::Changed) => failed(tr(
                    "The server key has changed. For safety no connection is made; \
                     if the change is legitimate, remove the saved key for that server.",
                    "La clave del servidor ha cambiado. Por seguridad no se conecta; \
                     si el cambio es legítimo, elimina la clave guardada de ese servidor.",
                )),
                Some(Verdict::Failed(text)) => failed(text),
                None => e,
            })
        }
    }
}

async fn within_time<T>(
    limit: Duration,
    what: &str,
    work: impl Future<Output = Result<T, russh::Error>>,
) -> Result<T, MountError> {
    match tokio::time::timeout(limit, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(failed(format!("{what}: {e}"))),
        Err(_) => Err(failed(format!(
            "{what}: {}",
            tr("timed out.", "tiempo de espera agotado.")
        ))),
    }
}

async fn open(
    profile: &Profile,
    creds: Credentials,
    verifier: Verifier,
) -> Result<Session, MountError> {
    let config = client::Config {
        window_size: 16 << 20,
        keepalive_interval: Some(Duration::from_secs(30)),
        nodelay: true,
        ..Default::default()
    };
    let address = (profile.host.as_str(), profile.port);
    let mut ssh = within_time(
        CONNECT_TIMEOUT,
        tr(
            "Could not connect to the server",
            "No se pudo conectar con el servidor",
        ),
        client::connect(Arc::new(config), address, verifier),
    )
    .await?;
    let user = profile.user.clone();
    let authenticated = within_time(
        AUTH_TIMEOUT,
        tr("Could not authenticate", "No se pudo autenticar"),
        async {
            match creds {
                Credentials::Password(password) => {
                    ssh.authenticate_password(user, password.as_str()).await
                }
                Credentials::Key(key) => {
                    let hash = ssh.best_supported_rsa_hash().await?.flatten();
                    ssh.authenticate_publickey(
                        user,
                        PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                    )
                    .await
                }
            }
        },
    )
    .await?;
    if !authenticated.success() {
        return Err(failed(tr(
            "The server rejected the user or credentials.",
            "El servidor rechazó el usuario o las credenciales.",
        )));
    }
    let subsystem = within_time(
        AUTH_TIMEOUT,
        tr("Could not open SFTP", "No se pudo abrir SFTP"),
        async {
            let channel = ssh.channel_open_session().await?;
            channel.request_subsystem(true, "sftp").await?;
            Ok(channel.into_stream())
        },
    )
    .await?;
    let sftp_config = SftpConfig {
        request_timeout_secs: REQUEST_TIMEOUT_SECS,
        ..Default::default()
    };
    let mut sftp = RawSftpSession::new_with_config(subsystem, sftp_config);
    let sftp_failed = |e: SftpError| {
        failed(format!(
            "{}: {}",
            tr("SFTP did not respond", "SFTP no respondió"),
            map_err(e)
        ))
    };
    let version = sftp.init().await.map_err(sftp_failed)?;
    let has = |name: &str, value: &str| version.extensions.get(name).is_some_and(|v| v == value);
    let mut limits = Limits::default();
    if has(russh_sftp::extensions::LIMITS, "1") {
        limits = sftp.limits().await.map(Limits::from).map_err(sftp_failed)?;
        sftp.set_limits(limits);
    }
    let real = sftp
        .realpath(profile.root.as_str())
        .await
        .map_err(sftp_failed)?;
    let root = real.files.into_iter().next().map(|f| f.filename);
    let root = root
        .filter(|r| r.starts_with('/'))
        .ok_or_else(|| failed(tr("Invalid remote path.", "Ruta remota no válida.")))?;
    let root = if root.len() > 1 {
        root.trim_end_matches('/').to_owned()
    } else {
        root
    };
    let folder = sftp
        .stat(root.as_str())
        .await
        .ok()
        .and_then(|a| metadata(&a.attrs));
    if !folder.is_some_and(|m| m.is_dir) {
        return Err(failed(tr(
            "The remote folder does not exist or is not a folder.",
            "La carpeta remota no existe o no es una carpeta.",
        )));
    }
    Ok(Session {
        rt: None,
        chunk: chunk_size(limits.read_len, limits.write_len, limits.packet_len),
        posix_rename: has(russh_sftp::extensions::POSIX_RENAME, "1"),
        fsync: has(russh_sftp::extensions::FSYNC, "1"),
        statvfs: has(russh_sftp::extensions::STATVFS, "2"),
        sftp: Arc::new(sftp),
        root,
        lost: LostFlag::default(),
        ssh: Mutex::new(Some(ssh)),
    })
}

enum Probe {
    Alive,
    Slow,
    Lost,
}

/// One bounded round trip: only transport failures or silence say anything.
async fn probe(sftp: &RawSftpSession, root: &str, limit: Duration) -> Probe {
    match tokio::time::timeout(limit, sftp.stat(root)).await {
        Err(_) | Ok(Err(SftpError::Timeout)) => Probe::Slow,
        Ok(Err(e)) if connection_lost(&e) => Probe::Lost,
        Ok(_) => Probe::Alive,
    }
}

/// Sets the session's loss flag once and ends. It holds the session only while checking
/// (never across a wait) and ends when the session is gone.
async fn watch(session: Weak<Session>, timing: Timing) {
    let (mut ticks, mut slow) = (0u32, 0u32);
    loop {
        tokio::time::sleep(timing.tick).await;
        let Some(s) = session.upgrade() else { return };
        let closed = (s.ssh.lock().unwrap_or_else(|e| e.into_inner()).as_ref())
            .is_some_and(|ssh| ssh.is_closed());
        let (sftp, root, lost) = (s.sftp.clone(), s.root.clone(), s.lost.clone());
        drop(s);
        ticks += 1;
        let state = if closed {
            Probe::Lost
        } else if ticks % timing.probe_every == 0 {
            probe(&sftp, &root, timing.probe_timeout).await
        } else {
            continue;
        };
        slow = if matches!(state, Probe::Slow) {
            slow + 1
        } else {
            0
        };
        if matches!(state, Probe::Lost) || slow >= 2 {
            lost.store(true, Ordering::SeqCst);
            return;
        }
    }
}

struct Session {
    /// Always `Some` once connected; taken only on drop.
    rt: Option<Runtime>,
    sftp: Arc<RawSftpSession>,
    /// Canonical remote root; every real path is checked to stay below it.
    root: String,
    chunk: u32,
    posix_rename: bool,
    fsync: bool,
    statvfs: bool,
    /// Set by [`watch`]; never reset.
    lost: LostFlag,
    /// Keeps the SSH connection open.
    ssh: Mutex<Option<client::Handle<Verifier>>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let Some(rt) = self.rt.take() else { return };
        let _ = self.sftp.close_session();
        let ssh = self.ssh.get_mut().unwrap_or_else(|e| e.into_inner()).take();
        // Blocking is only allowed outside the runtime's own threads.
        if tokio::runtime::Handle::try_current().is_err() {
            // The timer must be created inside the runtime, hence the async block.
            let _ = rt.block_on(async {
                let _ = tokio::time::timeout(Duration::from_secs(2), async {
                    if let Some(ssh) = ssh {
                        let _ = ssh
                            .disconnect(russh::Disconnect::ByApplication, "", "es")
                            .await;
                    }
                })
                .await;
            });
        }
        rt.shutdown_background();
    }
}

impl Session {
    /// Every request goes through here. Once the session is flagged lost it is fenced:
    /// a peer that answers again must not receive fresh I/O (and nothing is replayed).
    /// Close and disconnect on drop do not use this path.
    fn run<T>(&self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        if self.lost.load(Ordering::SeqCst) {
            return Err(error(
                io::ErrorKind::NotConnected,
                tr(
                    "The connection to the server was lost.",
                    "Se perdió la conexión con el servidor.",
                ),
            ));
        }
        self.rt
            .as_ref()
            .expect("runtime lives until drop")
            .block_on(work)
    }

    async fn realpath(&self, path: &str) -> io::Result<String> {
        let name = self.sftp.realpath(path).await.map_err(map_err)?;
        let empty = || {
            error(
                io::ErrorKind::InvalidData,
                tr(
                    "The server sent an empty response.",
                    "El servidor envió una respuesta vacía.",
                ),
            )
        };
        name.files
            .into_iter()
            .next()
            .map(|f| f.filename)
            .ok_or_else(empty)
    }

    fn scoped(&self, real: String) -> io::Result<String> {
        if within(&self.root, &real) {
            Ok(real)
        } else {
            Err(error(
                io::ErrorKind::PermissionDenied,
                tr(
                    "A symbolic link points outside the disk folder.",
                    "Un enlace simbólico apunta fuera de la carpeta del disco.",
                ),
            ))
        }
    }

    /// Attributes of the entry itself (links not followed); `None` when absent.
    async fn lstat(&self, real: &str) -> io::Result<Option<FileAttributes>> {
        match self.sftp.lstat(real).await {
            Ok(a) => Ok(Some(a.attrs)),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }

    /// Real path of an existing directory path, symlinks resolved and kept below the root.
    async fn resolve_dir(&self, path: &str) -> io::Result<String> {
        if path == "/" {
            return Ok(self.root.clone());
        }
        let real = self.realpath(&join_root(&self.root, path)).await?;
        self.scoped(real)
    }

    /// Real path for `path` (not `/`): the parent is fully resolved and checked; the final
    /// component is resolved too when `follow`, so a link cannot lead out of the root.
    async fn resolve(&self, path: &str, follow: bool) -> io::Result<String> {
        if path == "/" {
            return Ok(self.root.clone());
        }
        let (parent, name) = parent_and_name(path);
        let entry = join_root(&self.resolve_dir(parent).await?, &format!("/{name}"));
        if follow && self.lstat(&entry).await?.is_some_and(|a| a.is_symlink()) {
            return self.scoped(self.realpath(&entry).await?);
        }
        Ok(entry)
    }

    async fn is_empty_dir(&self, real: &str) -> bool {
        let Ok(dir) = self.sftp.opendir(real).await else {
            return false;
        };
        let mut empty = true;
        while let Ok(batch) = self.sftp.readdir(dir.handle.clone()).await {
            empty &= batch
                .files
                .iter()
                .all(|f| valid_name(f.filename.as_bytes()).is_none());
        }
        let _ = self.sftp.close(dir.handle).await;
        empty
    }

    async fn list(&self, dir: &str, handle: &SftpHandle) -> io::Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        loop {
            let batch = match self.sftp.readdir(handle.clone()).await {
                Ok(batch) => batch,
                Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => {
                    return Ok(entries);
                }
                Err(e) => return Err(map_err(e)),
            };
            for file in batch.files {
                let Some(name) = valid_name(file.filename.as_bytes()) else {
                    continue;
                };
                let attrs = if file.attrs.is_symlink() {
                    // Links are shown as their target, and only when it stays inside the root.
                    let entry = join_root(dir, &format!("/{name}"));
                    let Ok(target) = self.realpath(&entry).await else {
                        continue;
                    };
                    let Ok(target) = self.scoped(target) else {
                        continue;
                    };
                    let Ok(stat) = self.sftp.stat(target).await else {
                        continue;
                    };
                    stat.attrs
                } else {
                    file.attrs
                };
                if let Some(metadata) = metadata(&attrs) {
                    entries.push(DirEntry { name, metadata });
                }
            }
        }
    }
}

struct SshRemote(Arc<Session>);

fn not_root(path: &str) -> io::Result<()> {
    check_path(path)?;
    if path == "/" {
        return Err(error(
            io::ErrorKind::PermissionDenied,
            tr(
                "The disk root cannot be modified.",
                "No se puede modificar la raíz del disco.",
            ),
        ));
    }
    Ok(())
}

impl Remote for SshRemote {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        check_path(path)?;
        let s = &self.0;
        s.run(async {
            let real = s.resolve(path, true).await?;
            let stat = s.sftp.stat(real).await.map_err(map_err)?;
            metadata(&stat.attrs)
                .ok_or_else(|| error(io::ErrorKind::Unsupported, "Tipo de archivo no admitido."))
        })
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        check_path(path)?;
        let s = &self.0;
        s.run(async {
            let dir = s.resolve(path, true).await?;
            let handle = s.sftp.opendir(dir.as_str()).await.map_err(map_err)?.handle;
            let entries = s.list(&dir, &handle).await;
            let _ = s.sftp.close(handle).await;
            entries
        })
    }

    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Box<dyn remote::Handle>> {
        check_path(path)?;
        if path == "/" {
            return Err(error(io::ErrorKind::IsADirectory, "Es una carpeta."));
        }
        let flags = open_flags(mode)?;
        let s = &self.0;
        s.run(async {
            let exclusive = matches!(mode.disposition, remote::Disposition::CreateNew);
            // Exclusive creation must not follow a link at the destination; the server's
            // exclusive flag still guards against a file appearing after the check.
            let real = s.resolve(path, !exclusive).await?;
            match s.lstat(&real).await? {
                Some(_) if exclusive => {
                    return Err(error(
                        io::ErrorKind::AlreadyExists,
                        "Ya existe en el servidor.",
                    ));
                }
                Some(a) if a.is_dir() => {
                    return Err(error(io::ErrorKind::IsADirectory, "Es una carpeta."));
                }
                _ => {}
            }
            let handle = s
                .sftp
                .open(real, flags, FileAttributes::empty())
                .await
                .map_err(map_err)?;
            Ok(Box::new(SshFile {
                s: s.clone(),
                handle: handle.handle,
                writable: mode.write,
            }) as Box<dyn remote::Handle>)
        })
    }

    fn create_dir(&self, path: &str) -> io::Result<()> {
        check_path(path)?;
        let exists = || error(io::ErrorKind::AlreadyExists, "Ya existe en el servidor.");
        if path == "/" {
            return Err(exists());
        }
        let s = &self.0;
        s.run(async {
            let real = s.resolve(path, false).await?;
            if s.lstat(&real).await?.is_some() {
                return Err(exists());
            }
            match s.sftp.mkdir(real.as_str(), FileAttributes::empty()).await {
                Ok(_) => Ok(()),
                // Servers report an existing target as a generic failure.
                Err(_) if s.lstat(&real).await.ok().flatten().is_some() => Err(exists()),
                Err(e) => Err(map_err(e)),
            }
        })
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        not_root(path)?;
        let s = &self.0;
        s.run(async {
            let real = s.resolve(path, false).await?;
            match s.lstat(&real).await? {
                None => Err(error(
                    io::ErrorKind::NotFound,
                    tr(
                        "It does not exist on the server.",
                        "No existe en el servidor.",
                    ),
                )),
                Some(a) if a.is_dir() => Err(error(io::ErrorKind::IsADirectory, "Es una carpeta.")),
                Some(_) => s.sftp.remove(real).await.map(|_| ()).map_err(map_err),
            }
        })
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        not_root(path)?;
        let s = &self.0;
        s.run(async {
            let real = s.resolve(path, false).await?;
            match s.lstat(&real).await? {
                None => Err(error(
                    io::ErrorKind::NotFound,
                    tr(
                        "It does not exist on the server.",
                        "No existe en el servidor.",
                    ),
                )),
                // A link shown as a folder: remove the link, never its target.
                Some(a) if a.is_symlink() => s.sftp.remove(real).await.map(|_| ()).map_err(map_err),
                Some(a) if !a.is_dir() => Err(error(
                    io::ErrorKind::NotADirectory,
                    tr("It is not a folder.", "No es una carpeta."),
                )),
                Some(_) => match s.sftp.rmdir(real.as_str()).await {
                    Ok(_) => Ok(()),
                    Err(_) if !s.is_empty_dir(&real).await => Err(error(
                        io::ErrorKind::DirectoryNotEmpty,
                        tr("The folder is not empty.", "La carpeta no está vacía."),
                    )),
                    Err(e) => Err(map_err(e)),
                },
            }
        })
    }

    fn rename(&self, from: &str, to: &str, replace: bool) -> io::Result<()> {
        not_root(from)?;
        not_root(to)?;
        let s = &self.0;
        s.run(async {
            let (source, target) = (s.resolve(from, false).await?, s.resolve(to, false).await?);
            if s.lstat(&source).await?.is_none() {
                return Err(error(
                    io::ErrorKind::NotFound,
                    tr(
                        "It does not exist on the server.",
                        "No existe en el servidor.",
                    ),
                ));
            }
            if s.lstat(&target).await?.is_none() {
                return s
                    .sftp
                    .rename(source, target)
                    .await
                    .map(|_| ())
                    .map_err(map_err);
            }
            if !replace {
                return Err(error(
                    io::ErrorKind::AlreadyExists,
                    "Ya existe en el servidor.",
                ));
            }
            // Replacing must be atomic: never delete the target first.
            if !s.posix_rename {
                return Err(error(
                    io::ErrorKind::Unsupported,
                    tr(
                        "The server does not allow replacing files safely.",
                        "El servidor no permite reemplazar archivos de forma segura.",
                    ),
                ));
            }
            s.sftp
                .posix_rename(source, target)
                .await
                .map(|_| ())
                .map_err(map_err)
        })
    }

    fn lost_flag(&self) -> LostFlag {
        self.0.lost.clone()
    }

    fn space(&self) -> io::Result<Space> {
        let s = &self.0;
        let unsupported = || {
            error(
                io::ErrorKind::Unsupported,
                tr(
                    "The server does not report free space.",
                    "El servidor no informa del espacio libre.",
                ),
            )
        };
        if !s.statvfs {
            return Err(unsupported());
        }
        s.run(async {
            let stat = s
                .sftp
                .statvfs(s.root.as_str())
                .await
                .map_err(|_| unsupported())?;
            let bytes = |blocks: u64| {
                blocks.checked_mul(stat.fragment_size).ok_or_else(|| {
                    error(
                        io::ErrorKind::InvalidData,
                        tr("Invalid volume size.", "Tamaño de volumen no válido."),
                    )
                })
            };
            Ok(Space {
                total: bytes(stat.blocks)?,
                free: bytes(stat.blocks_avail)?,
            })
        })
    }
}

struct SshFile {
    s: Arc<Session>,
    handle: SftpHandle,
    writable: bool,
}

impl SshFile {
    fn writable(&self) -> io::Result<()> {
        if self.writable {
            Ok(())
        } else {
            Err(error(
                io::ErrorKind::PermissionDenied,
                tr(
                    "The file is open read-only.",
                    "El archivo está abierto en solo lectura.",
                ),
            ))
        }
    }
}

impl remote::Handle for SshFile {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        check_range(offset, buf.len())?;
        let (sftp, handle) = (&*self.s.sftp, &self.handle);
        self.s.run(read_pipelined(
            offset,
            buf,
            self.s.chunk,
            WINDOW,
            |at, len| {
                let handle = handle.clone();
                async move {
                    match sftp.read(handle, at, len).await {
                        Ok(data) => Ok(data.data),
                        Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => {
                            Ok(Vec::new())
                        }
                        Err(e) => Err(map_err(e)),
                    }
                }
            },
        ))
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> io::Result<usize> {
        self.writable()?;
        check_range(offset, data.len())?;
        let (sftp, handle) = (&*self.s.sftp, &self.handle);
        let send = |at: u64, piece: &[u8]| {
            let ack = sftp.write_nowait(handle, at, piece).map_err(map_err)?;
            Ok(Box::pin(
                async move { ack.await.map(|_| ()).map_err(map_err) },
            ))
        };
        self.s
            .run(write_pipelined(offset, data, self.s.chunk, WINDOW, send))?;
        // Every chunk was acknowledged, so nothing was written short.
        Ok(data.len())
    }

    fn len(&self) -> io::Result<u64> {
        self.s.run(async {
            let stat = self
                .s
                .sftp
                .fstat(self.handle.clone())
                .await
                .map_err(map_err)?;
            stat.attrs.size.ok_or_else(|| {
                error(
                    io::ErrorKind::InvalidData,
                    tr(
                        "The server did not report the size.",
                        "El servidor no informó el tamaño.",
                    ),
                )
            })
        })
    }

    fn truncate(&self, len: u64) -> io::Result<()> {
        self.writable()?;
        check_range(len, 0)?;
        let attrs = FileAttributes {
            size: Some(len),
            ..Default::default()
        };
        self.s.run(async {
            self.s
                .sftp
                .fsetstat(self.handle.clone(), attrs)
                .await
                .map(|_| ())
                .map_err(map_err)
        })
    }

    fn flush(&self) -> io::Result<()> {
        // Writes are acknowledged by the server; fsync asks it to reach stable storage.
        if !self.writable || !self.s.fsync {
            return Ok(());
        }
        self.s.run(async {
            self.s
                .sftp
                .fsync(self.handle.clone())
                .await
                .map(|_| ())
                .map_err(map_err)
        })
    }
}

impl Drop for SshFile {
    fn drop(&mut self) {
        if let Some(rt) = &self.s.rt {
            let (sftp, handle) = (self.s.sftp.clone(), self.handle.clone());
            rt.spawn(async move {
                let _ = sftp.close(handle).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netdisk::profile::Auth;

    fn profile(auth: Auth) -> Profile {
        Profile {
            name: "Prueba".into(),
            letter: 'P',
            host: "192.0.2.1".into(),
            port: 22,
            user: "dev".into(),
            root: "/srv".into(),
            auth,
        }
    }

    fn failure(profile: &Profile, secret: Option<&str>, hosts: &Path) -> String {
        match connect(profile, secret, None, hosts) {
            Err(MountError::Failed(text)) => text,
            Err(other) => panic!("unexpected error: {other:?}"),
            Ok(_) => panic!("must not connect"),
        }
    }

    // These fail before any socket is opened, so no network is involved.
    #[test]
    fn local_checks_fail_before_connecting() {
        let dir = std::env::temp_dir().join(format!("netdisk-ssh-{}-connect", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hosts = dir.join("hosts.json");

        let mut invalid = profile(Auth::Ask);
        invalid.user = " ".into();
        assert_eq!(failure(&invalid, Some("x"), &hosts), "Enter the SSH user.");
        assert_eq!(
            failure(&profile(Auth::Ask), None, &hosts),
            "The password is missing."
        );

        std::fs::write(&hosts, "garbage").unwrap();
        let text = failure(&profile(Auth::Ask), Some("x"), &hosts);
        assert!(text.contains("trusted keys"), "{text}");
        assert_eq!(std::fs::read_to_string(&hosts).unwrap(), "garbage");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_rejects_invalid_paths_distinctly_from_the_root() {
        let kind = |path: &str| {
            check_path(path)
                .and_then(|()| not_root(path))
                .unwrap_err()
                .kind()
        };
        assert_eq!(kind("a"), io::ErrorKind::InvalidInput);
        assert_eq!(kind("/"), io::ErrorKind::PermissionDenied);
    }

    fn synthetic_session(rt: Runtime, stream: tokio::io::DuplexStream) -> Session {
        let sftp = rt.block_on(async { Arc::new(RawSftpSession::new(stream)) });
        Session {
            rt: Some(rt),
            sftp,
            root: "/srv".into(),
            chunk: 1024,
            posix_rename: false,
            fsync: false,
            statvfs: false,
            lost: Default::default(),
            ssh: Mutex::new(None),
        }
    }

    #[test]
    fn dropping_a_session_on_a_plain_thread_does_not_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (client, _server) = tokio::io::duplex(1024);
        let session = synthetic_session(rt, client);
        std::thread::spawn(move || drop(session)).join().unwrap();
    }

    /// Fake SFTP server: answers init, and every `SSH_FXP_LSTAT` finds a regular file; request types are recorded.
    fn serve_existing_file(
        rt: &Runtime,
        mut server: tokio::io::DuplexStream,
    ) -> Arc<Mutex<Vec<u8>>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        rt.spawn(async move {
            loop {
                let mut len = [0u8; 4];
                if server.read_exact(&mut len).await.is_err() {
                    return;
                }
                let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
                if server.read_exact(&mut body).await.is_err() {
                    return;
                }
                log.lock().unwrap().push(body[0]);
                let reply = match body[0] {
                    1 => vec![2, 0, 0, 0, 3], // SSH_FXP_VERSION 3
                    _ => {
                        let mut reply = vec![105u8]; // SSH_FXP_ATTRS
                        reply.extend_from_slice(&body[1..5]);
                        reply.extend_from_slice(&5u32.to_be_bytes()); // size + permissions
                        reply.extend_from_slice(&7u64.to_be_bytes());
                        reply.extend_from_slice(&0o100644u32.to_be_bytes());
                        reply
                    }
                };
                let mut packet = (reply.len() as u32).to_be_bytes().to_vec();
                packet.extend(reply);
                if !matches!(body[0], 1 | 7) || server.write_all(&packet).await.is_err() {
                    return;
                }
            }
        });
        seen
    }

    #[test]
    fn create_new_on_an_existing_file_is_already_exists_without_opening() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (client, server) = tokio::io::duplex(4096);
        let seen = serve_existing_file(&rt, server);
        let session = synthetic_session(rt, client);
        session
            .run(async { session.sftp.init().await.map(|_| ()).map_err(map_err) })
            .unwrap();
        let remote = SshRemote(Arc::new(session));
        let mode = OpenMode {
            write: true,
            disposition: remote::Disposition::CreateNew,
        };
        let e = remote.open("/existing.txt", mode).err().expect("must fail");
        assert_eq!(
            e.kind(),
            io::ErrorKind::AlreadyExists,
            "{e}; requests {:?}",
            seen.lock().unwrap()
        );
        assert_eq!(e.to_string(), "Ya existe en el servidor.");
        assert!(
            !seen.lock().unwrap().contains(&3),
            "SSH_FXP_OPEN must not be sent"
        );
        assert!(seen.lock().unwrap().contains(&7));
    }

    #[test]
    fn probes_allow_the_full_sftp_request_budget() {
        assert!(WATCH.probe_timeout >= Duration::from_secs(REQUEST_TIMEOUT_SECS));
    }

    const FAST: Timing = Timing {
        tick: Duration::from_millis(5),
        probe_every: 1,
        probe_timeout: Duration::from_millis(40),
    };

    fn runtime() -> Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    /// Server that answers every request after `init` with an SFTP status `code`.
    fn serve_status(rt: &Runtime, mut server: tokio::io::DuplexStream, code: u8) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        rt.spawn(async move {
            loop {
                let mut len = [0u8; 4];
                if server.read_exact(&mut len).await.is_err() {
                    return;
                }
                let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
                if server.read_exact(&mut body).await.is_err() {
                    return;
                }
                let mut reply = if body[0] == 1 {
                    vec![2, 0, 0, 0, 3]
                } else {
                    let mut r = vec![101u8]; // SSH_FXP_STATUS
                    r.extend_from_slice(&body[1..5]);
                    r.extend_from_slice(&[0, 0, 0, code]);
                    r.extend_from_slice(&[0; 8]); // empty message and language tag
                    r
                };
                let mut packet = (reply.len() as u32).to_be_bytes().to_vec();
                packet.append(&mut reply);
                if server.write_all(&packet).await.is_err() {
                    return;
                }
            }
        });
    }

    fn watched(
        client: tokio::io::DuplexStream,
        start: impl FnOnce(&Runtime, &Arc<Session>),
    ) -> (Arc<Session>, crate::remote::LostFlag) {
        let rt = runtime();
        let session = Arc::new(synthetic_session(rt, client));
        start(session.rt.as_ref().unwrap(), &session);
        let flag = session.lost.clone();
        session
            .rt
            .as_ref()
            .unwrap()
            .spawn(watch(Arc::downgrade(&session), FAST));
        (session, flag)
    }

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_idle_dead_sftp_channel_is_flagged_and_the_watcher_retains_nothing() {
        let (client, server) = tokio::io::duplex(1024);
        drop(server); // the channel dies; nobody sends a request
        let (session, flag) = watched(client, |_, _| {});
        wait_for("loss flag", || flag.load(Ordering::SeqCst));
        let weak = Arc::downgrade(&session);
        drop(session);
        wait_for("session released", || weak.upgrade().is_none());
    }

    #[test]
    fn ordinary_filesystem_errors_are_never_a_disconnect() {
        // 1 EOF, 2 no such file, 3 permission denied, 4 failure.
        for code in [1, 2, 3, 4] {
            let (client, server) = tokio::io::duplex(1024);
            let (session, flag) = watched(client, |rt, session| {
                serve_status(rt, server, code);
                session
                    .run(async { session.sftp.init().await.map(|_| ()).map_err(map_err) })
                    .unwrap();
            });
            std::thread::sleep(Duration::from_millis(150));
            assert!(!flag.load(Ordering::SeqCst), "status {code} is not a loss");
            drop(session);
        }
    }

    #[test]
    fn a_silent_server_is_lost_after_repeated_probe_timeouts() {
        let (client, _server) = tokio::io::duplex(1024);
        let (_session, flag) = watched(client, |_, _| {});
        wait_for("loss flag", || flag.load(Ordering::SeqCst));
    }

    #[test]
    fn a_session_reports_its_flag_through_remote() {
        let (client, _server) = tokio::io::duplex(1024);
        let session = Arc::new(synthetic_session(runtime(), client));
        let remote = SshRemote(session.clone());
        assert!(Arc::ptr_eq(&remote.lost_flag(), &session.lost));
    }

    #[test]
    fn a_session_marked_lost_refuses_new_io_even_if_the_peer_answers_again() {
        use crate::remote::Handle as _;
        let rt = runtime();
        let (client, server) = tokio::io::duplex(4096);
        serve_status(&rt, server, 0);
        let s = Arc::new(synthetic_session(rt, client));
        s.run(async { s.sftp.init().await.map(|_| ()).map_err(map_err) })
            .unwrap();
        let file = SshFile {
            s: s.clone(),
            handle: SftpHandle::from(vec![1u8]),
            writable: true,
        };
        assert_eq!(file.write_at(0, b"a").unwrap(), 1);
        s.lost.store(true, Ordering::SeqCst);
        let refused = |e: io::Error| {
            assert_eq!(e.kind(), io::ErrorKind::NotConnected);
            assert_eq!(e.to_string(), "The connection to the server was lost.");
        };
        refused(file.write_at(1, b"b").unwrap_err());
        refused(file.len().unwrap_err());
        refused(file.read_at(0, &mut [0u8; 1]).unwrap_err());
        let remote = SshRemote(s);
        refused(remote.metadata("/x").unwrap_err());
        refused(remote.create_dir("/d").unwrap_err());
    }
}
