use crate::app::*;
use crate::form::*;
use netdisk::profile::{Auth, Profile, Store};
use netdisk::remote::MountError;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::{fs, thread};
use zeroize::Zeroizing;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn never(
    _: Profile,
    _: Option<Zeroizing<String>>,
    _: Option<String>,
) -> Result<Box<dyn Send>, MountError> {
    Err(MountError::Failed("no debe ejecutarse".into()))
}

fn profile(name: &str, letter: char, auth: &str) -> String {
    format!(
        r#"{{"name":"{name}","letter":"{letter}","host":"10.0.0.1","port":22,"user":"dev","root":"/datos","auth":{auth}}}"#
    )
}

fn app(profiles: &[String]) -> (App, Dir) {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "netdisk-desktop-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("discos.json");
    if !profiles.is_empty() {
        fs::write(&file, format!("[{}]", profiles.join(","))).unwrap();
    }
    (App::new(Store::load(file).unwrap(), never), Dir(dir))
}

fn ask(name: &str, letter: char) -> String {
    profile(name, letter, r#""Ask""#)
}
fn keyed(name: &str, letter: char) -> String {
    profile(name, letter, r#"{"Key":"C:\\k\\id"}"#)
}
fn saved(name: &str, letter: char) -> String {
    profile(name, letter, &format!(r#"{{"Saved":"{}"}}"#, letter as u32))
}

fn stored(json: &str) -> Profile {
    let (a, _d) = app(&[json.to_owned()]);
    a.store.profiles()[0].clone()
}

fn fill(app: &mut App, name: &str, letter: char) {
    let _ = app.update(Message::Create);
    for (f, v) in [
        (Field::Name, name),
        (Field::Host, "h.local"),
        (Field::User, "dev"),
    ] {
        let _ = app.update(Message::Text(f, v.into()));
    }
    let _ = app.update(Message::Letter(letter));
}

fn mounted(index: usize) -> Message {
    Message::Finished(index, Outcome::Mounted(Guard::new(Box::new(()))))
}

fn pending_mount(app: &App) -> (&Profile, Option<&str>, Option<&str>) {
    match &app.pending.as_ref().expect("pending").op {
        Op::Mount {
            profile,
            password,
            fingerprint,
        } => (
            profile,
            password.as_ref().map(|p| p.as_str()),
            fingerprint.as_deref(),
        ),
        Op::Unmount => panic!("unmount"),
    }
}

// ---- form ----

#[test]
fn form_defaults() {
    let f = Form::new(&['Z', 'Y']);
    assert_eq!(
        (f.port.as_str(), f.root.as_str(), f.letter),
        ("22", "/", Some('Z'))
    );
    assert!(matches!(f.method, Method::Password) && !f.save);
    assert_eq!(Form::new(&[]).letter, None);
}

#[test]
fn form_ask_has_no_password() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user) = (" Mi disco ".into(), "h".into(), "u".into());
    f.password = Zeroizing::new("ignorada".into());
    let (p, pw) = f.submit().unwrap();
    assert_eq!((p.name.as_str(), &p.auth), ("Mi disco", &Auth::Ask));
    assert!(pw.is_none());
}

#[test]
fn form_private_key_needs_path_and_never_sends_password() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user, f.method) = ("a".into(), "h".into(), "u".into(), Method::Key);
    f.save = true;
    f.password = Zeroizing::new("x".into());
    assert_eq!(f.submit().unwrap_err(), "Selecciona una clave privada.");
    f.keyfile = Some(PathBuf::from(r"C:\k\id"));
    let (p, pw) = f.submit().unwrap();
    assert_eq!(p.auth, Auth::Key(PathBuf::from(r"C:\k\id")));
    assert!(pw.is_none());
}

#[test]
fn form_saved_new_uses_empty_revision() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user, f.save) = ("a".into(), "h".into(), "u".into(), true);
    let (p, pw) = f.submit().unwrap();
    assert_eq!((p.auth, pw.is_none()), (Auth::Saved(String::new()), true));
    f.password = Zeroizing::new("s3".into());
    let (_, pw) = f.submit().unwrap();
    assert_eq!(pw.as_ref().map(|p| p.as_str()), Some("s3"));
}

#[test]
fn form_saved_edit_keeps_revision_unless_password_typed() {
    let mut f = Form::from_profile(&stored(&saved("a", 'Z')));
    assert!(f.has_saved_password() && f.save);
    let (kept, pw) = f.submit().unwrap();
    assert_eq!((kept.auth, pw.is_none()), (Auth::Saved("90".into()), true));
    f.password = Zeroizing::new("nueva".into());
    let (fresh, pw) = f.submit().unwrap();
    assert_eq!(
        (fresh.auth, pw.is_some()),
        (Auth::Saved(String::new()), true)
    );
}

#[test]
fn form_rejects_bad_port_and_missing_letter() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user) = ("a".into(), "h".into(), "u".into());
    f.port = "70000".into();
    assert_eq!(
        f.submit().unwrap_err(),
        "Comprueba el servidor y el puerto SSH."
    );
    f.port = "22".into();
    f.letter = None;
    assert_eq!(f.submit().unwrap_err(), "Selecciona una letra de unidad.");
}

// ---- app: editor ----

#[test]
fn empty_store_starts_empty_and_creates() {
    let (mut a, _d) = app(&[]);
    assert!(matches!(a.panel, Panel::Empty) && a.slots.is_empty());
    fill(&mut a, "Proyectos", 'P');
    let _ = a.update(Message::Submit);
    assert_eq!(a.store.profiles().len(), 1);
    assert_eq!((a.slots.len(), a.selected), (1, Some(0)));
    assert!(matches!(a.slots[0], Slot::Idle));
    assert!(matches!(a.panel, Panel::Edit { index: Some(0), .. }));
    assert!(a.notice.as_ref().is_some_and(|n| !n.error));
}

#[test]
fn duplicate_letter_is_rejected_and_nothing_changes() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    fill(&mut a, "B", 'Z');
    assert!(!a.free_letters(None).contains(&'P'));
    if let Panel::Edit { form, .. } = &mut a.panel {
        form.letter = Some('P');
    }
    let _ = a.update(Message::Submit);
    assert_eq!((a.store.profiles().len(), a.slots.len()), (1, 1));
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. } if e.contains("letra")));
}

#[test]
fn saved_without_password_is_rejected_without_adding() {
    let (mut a, _d) = app(&[]);
    fill(&mut a, "S", 'S');
    let _ = a.update(Message::SaveToggled(true));
    let _ = a.update(Message::Submit);
    assert!(a.store.profiles().is_empty() && a.slots.is_empty());
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. }
        if e == "Introduce la contraseña para esta conexión."));
}

#[test]
fn editing_mounted_disk_keeps_active_mapping_and_flags_pending_changes() {
    let (mut a, _d) = app(&[keyed("K", 'K')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(mounted(0));
    assert!(!a.has_pending_changes(0));
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Text(Field::Host, "otro.local".into()));
    let _ = a.update(Message::Submit);
    assert_eq!(a.store.profiles()[0].host, "otro.local");
    match &a.slots[0] {
        Slot::Mounted { profile, .. } => assert_eq!(profile.host, "10.0.0.1"),
        Slot::Idle => panic!("must stay mounted"),
    }
    assert!(a.has_pending_changes(0));
    assert!(a.notice.as_ref().unwrap().text.contains("sigue montado"));
}

#[test]
fn mounted_letters_stay_reserved_for_other_disks() {
    let (mut a, _d) = app(&[ask("A", 'P'), ask("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptInput(Secret::new("clave")));
    let _ = a.update(Message::PromptSubmit);
    assert!(a.pending.is_some(), "mount must really start");
    assert!(!a.free_letters(Some(1)).contains(&'P'));
    let _ = a.update(mounted(0));
    assert!(!a.free_letters(Some(1)).contains(&'P'));
    assert!(a.free_letters(Some(0)).contains(&'P'));
}

#[test]
fn letter_stays_reserved_while_mounting_after_edit_and_until_unmount_completes() {
    let (mut a, _d) = app(&[keyed("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptSubmit);
    assert!(a.pending.is_some());
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Letter('Q'));
    let _ = a.update(Message::Submit);
    assert_eq!(a.store.profiles()[0].letter, 'Q');
    assert!(
        !a.free_letters(None).contains(&'P'),
        "reserved while mounting"
    );
    let _ = a.update(mounted(0));
    assert!(
        !a.free_letters(None).contains(&'P'),
        "reserved while mounted"
    );
    let _ = a.update(Message::Toggle(0));
    assert!(
        !a.free_letters(None).contains(&'P'),
        "reserved while unmounting"
    );
    let _ = a.update(Message::Unmounted(0, true));
    assert!(a.free_letters(None).contains(&'P'), "free after unmount");
}

#[test]
fn letter_is_free_again_after_failed_mount() {
    let (mut a, _d) = app(&[keyed("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Letter('Q'));
    let _ = a.update(Message::Submit);
    assert!(!a.free_letters(None).contains(&'P'));
    let _ = a.update(Message::Finished(0, Outcome::Failed("no".into())));
    assert!(a.free_letters(None).contains(&'P'));
}

// ---- app: mount lifecycle ----

#[test]
fn ask_prompts_then_mounts_with_exact_password() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    assert!(a.pending.is_none() && matches!(a.prompt, Some(Prompt::Secret { index: 0, .. })));
    let _ = a.update(Message::PromptInput(Secret::new("clave")));
    let _ = a.update(Message::PromptSubmit);
    assert!(a.prompt.is_none());
    let (p, pw, fp) = pending_mount(&a);
    assert_eq!((p.letter, pw, fp), ('P', Some("clave"), None));
}

#[test]
fn key_passphrase_is_optional() {
    let (mut a, _d) = app(&[keyed("K", 'K')]);
    let _ = a.update(Message::Toggle(0));
    assert!(matches!(a.prompt, Some(Prompt::Secret { .. })));
    let _ = a.update(Message::PromptSubmit);
    assert_eq!(pending_mount(&a).1, None);
}

#[test]
fn saved_mounts_directly_without_password() {
    let (mut a, _d) = app(&[saved("S", 'S')]);
    let _ = a.update(Message::Toggle(0));
    assert!(a.prompt.is_none());
    assert_eq!(pending_mount(&a).1, None);
}

#[test]
fn prompt_cancel_does_not_mount() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptCancel);
    assert!(a.prompt.is_none() && a.pending.is_none());
}

#[test]
fn one_pending_operation_at_a_time_and_many_disks() {
    let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Toggle(1));
    assert_eq!(a.pending.as_ref().unwrap().index, 0);
    let _ = a.update(mounted(0));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Mounted { .. }));
    let _ = a.update(Message::Toggle(1));
    let _ = a.update(mounted(1));
    assert!(a.slots.iter().all(|s| matches!(s, Slot::Mounted { .. })));
}

#[test]
fn unmount_takes_guard_then_returns_idle() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(mounted(0));
    let _ = a.update(Message::Toggle(0));
    assert!(matches!(a.pending.as_ref().unwrap().op, Op::Unmount));
    assert!(matches!(&a.slots[0], Slot::Mounted { guard: None, .. }));
    let _ = a.update(Message::Unmounted(0, true));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn failed_mount_shows_error_and_stays_idle() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Finished(
        0,
        Outcome::Failed("Acceso denegado".into()),
    ));
    assert!(matches!(a.slots[0], Slot::Idle) && a.pending.is_none());
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("Acceso denegado"));
}

#[test]
fn trust_needs_explicit_accept_and_resubmits_same_profile_and_fingerprint() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptInput(Secret::new("pw")));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(Message::Finished(0, Outcome::Trust("SHA256:abc".into())));
    assert!(a.pending.is_none(), "no automatic approval");
    assert!(
        matches!(&a.prompt, Some(Prompt::Trust { fingerprint, .. }) if fingerprint == "SHA256:abc")
    );
    // Editing in between must not change what gets resubmitted.
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Text(Field::Host, "otro".into()));
    let _ = a.update(Message::Submit);
    let _ = a.update(Message::TrustAccept);
    let (p, pw, fp) = pending_mount(&a);
    assert_eq!(
        (p.host.as_str(), pw, fp),
        ("10.0.0.1", Some("pw"), Some("SHA256:abc"))
    );
}

#[test]
fn trust_rejection_never_mounts() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Finished(0, Outcome::Trust("SHA256:abc".into())));
    let _ = a.update(Message::PromptCancel);
    assert!(a.prompt.is_none() && a.pending.is_none());
    assert!(matches!(a.slots[0], Slot::Idle));
}

// ---- secrets and threads ----

#[test]
fn debug_never_discloses_secrets() {
    let m = format!("{:?}", Message::Password(Secret::new("tesoro")));
    let o = format!("{:?}", Message::PromptInput(Secret::new("tesoro")));
    assert!(!m.contains("tesoro") && !o.contains("tesoro"));
}

struct Wake0(thread::Thread);
impl Wake for Wake0 {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn block_on<T>(f: impl std::future::Future<Output = T>) -> T {
    let mut f = Box::pin(f);
    let waker = Waker::from(Arc::new(Wake0(thread::current())));
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(&waker)) {
            return v;
        }
        thread::park();
    }
}

static MOUNT_THREAD: Mutex<Option<thread::ThreadId>> = Mutex::new(None);
fn recording(
    _: Profile,
    _: Option<Zeroizing<String>>,
    fp: Option<String>,
) -> Result<Box<dyn Send>, MountError> {
    *MOUNT_THREAD.lock().unwrap() = Some(thread::current().id());
    Err(MountError::Trust(fp.unwrap_or_else(|| "SHA256:z".into())))
}

#[test]
fn mount_runs_on_a_dedicated_thread() {
    let out = block_on(mount_off_ui(recording, stored(&ask("A", 'P')), None, None));
    assert!(matches!(out, Outcome::Trust(f) if f == "SHA256:z"));
    let ran = *MOUNT_THREAD.lock().unwrap();
    assert!(ran.is_some() && ran != Some(thread::current().id()));
}

struct Probe(thread::ThreadId);
static DROPPED_OFF_THREAD: AtomicBool = AtomicBool::new(false);
impl Drop for Probe {
    fn drop(&mut self) {
        DROPPED_OFF_THREAD.store(thread::current().id() != self.0, Ordering::SeqCst);
    }
}

#[test]
fn guard_drop_happens_off_the_caller_thread() {
    assert!(block_on(release(Box::new(Probe(thread::current().id())))));
    assert!(DROPPED_OFF_THREAD.load(Ordering::SeqCst));
}
