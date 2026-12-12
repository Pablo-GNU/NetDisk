use crate::app::*;
use crate::form::*;
use netdisk::profile::{Auth, Profile, Store};
use netdisk::remote::{Mount, MountError, Teardown};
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
) -> Result<Box<dyn Mount>, MountError> {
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

/// A mount that ends the way the test says.
struct Ends(Teardown);
impl Mount for Ends {
    fn release(self: Box<Self>) -> Teardown {
        self.0
    }
}

fn mounted(index: usize) -> Message {
    Message::Finished(
        index,
        Outcome::Mounted(Guard::new(Box::new(Ends(Teardown::Released)))),
    )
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
        Op::Unmount | Op::Reconnect => panic!("not a mount"),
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
        Slot::Idle | Slot::Unconfirmed { .. } | Slot::Lost { .. } => panic!("must stay mounted"),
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
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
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
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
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
) -> Result<Box<dyn Mount>, MountError> {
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
impl Mount for Probe {
    fn release(self: Box<Self>) -> Teardown {
        Teardown::Released
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        DROPPED_OFF_THREAD.store(thread::current().id() != self.0, Ordering::SeqCst);
    }
}

#[test]
fn guard_drop_happens_off_the_caller_thread() {
    assert_eq!(
        block_on(release(Box::new(Probe(thread::current().id())))),
        Teardown::Released
    );
    assert!(DROPPED_OFF_THREAD.load(Ordering::SeqCst));
}

fn mounted_app(profiles: &[String]) -> (App, Dir) {
    let (mut a, d) = app(profiles);
    for i in 0..profiles.len() {
        let _ = a.update(Message::Toggle(i));
        let _ = a.update(mounted(i));
    }
    (a, d)
}

#[test]
fn unmount_warns_in_spanish_when_writes_are_uncertain_even_though_the_drive_is_gone() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Unmounted(
        0,
        Teardown::Warning("1 escrituras fallidas".into()),
    ));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error);
    assert!(
        n.text.contains("Desmontado, pero no se puede garantizar"),
        "{}",
        n.text
    );
    assert!(n.text.contains("1 escrituras fallidas"));
}

#[test]
fn unconfirmed_release_is_an_error_that_is_not_called_success() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Unmounted(0, Teardown::Unconfirmed("hilo".into())));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("No se pudo confirmar") && !n.text.contains("Desmontado"));
    assert!(matches!(a.slots[0], Slot::Unconfirmed { .. }));
}

#[test]
fn clean_unmount_is_plain_success() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    let n = a.notice.as_ref().unwrap();
    assert!(!n.error && n.text.ends_with("Desmontado"));
}

#[test]
fn closing_the_window_releases_every_guard_off_the_ui_thread_and_waits_for_results() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::CloseRequest);
    assert!(
        a.slots
            .iter()
            .all(|s| matches!(s, Slot::Mounted { guard: None, .. })),
        "guards left the UI state"
    );
    // One result in: the other is still pending, so nothing is decided yet.
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("x".into())));
    let _ = a.update(Message::Unmounted(1, Teardown::Unconfirmed("y".into())));
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.error && n.text.contains("(x)") && n.text.contains("(y)"),
        "{}",
        n.text
    );
    assert!(matches!(a.slots[0], Slot::Idle) && matches!(a.slots[1], Slot::Unconfirmed { .. }));
}

#[test]
fn closing_while_a_mount_is_in_flight_releases_it_when_it_arrives() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::CloseRequest);
    assert!(a.pending.is_some());
    let _ = a.update(mounted(0));
    assert!(
        matches!(&a.slots[0], Slot::Mounted { guard: None, .. }),
        "released, not kept"
    );
}

#[test]
fn unconfirmed_release_keeps_the_letter_reserved_and_never_remounts_blindly() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Unmounted(0, Teardown::Unconfirmed("hilo".into())));
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Letter('Q'));
    let _ = a.update(Message::Submit);
    assert!(
        !a.free_letters(None).contains(&'P'),
        "mapping may still exist"
    );
    let _ = a.update(Message::Toggle(0));
    assert!(
        a.pending.is_none() && a.prompt.is_none(),
        "no blind mount or unmount"
    );
}

#[test]
fn unconfirmed_release_marks_the_slot_visibly() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Unmounted(0, Teardown::Unconfirmed("hilo".into())));
    assert!(matches!(a.slots[0], Slot::Unconfirmed { .. }));
}

#[test]
fn other_operations_cannot_erase_shutdown_warnings_while_closing() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::CloseRequest);
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
    for m in [
        Message::Dismiss,
        Message::Create,
        Message::Edit(0),
        Message::Submit,
        Message::Toggle(1),
    ] {
        let _ = a.update(m);
        assert!(
            a.notice
                .as_ref()
                .is_some_and(|n| n.error && n.text.contains("(w)"))
        );
    }
}

#[test]
fn a_pending_mount_that_fails_or_asks_trust_while_closing_keeps_its_warning() {
    for outcome in [
        Outcome::Failed("boom".into()),
        Outcome::Trust("SHA256:z".into()),
    ] {
        let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
        let _ = a.update(Message::Toggle(0));
        let _ = a.update(mounted(0));
        let _ = a.update(Message::Toggle(1));
        let _ = a.update(Message::CloseRequest);
        let _ = a.update(Message::Finished(1, outcome));
        assert!(a.prompt.is_none());
        let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
        let text = &a.notice.as_ref().unwrap().text;
        assert!(
            text.contains("(w)") && (text.contains("boom") || text.contains("huella")),
            "{text}"
        );
    }
}

#[test]
fn a_stale_mount_cleanup_never_touches_an_active_slot() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Orphan(Teardown::Warning("w".into())));
    assert!(matches!(&a.slots[0], Slot::Mounted { guard: Some(_), .. }));
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| n.error && n.text.contains("(w)"))
    );
    let _ = a.update(Message::Orphan(Teardown::Released));
    assert!(matches!(&a.slots[0], Slot::Mounted { guard: Some(_), .. }));
}

#[test]
fn a_successful_mount_while_closing_does_not_erase_an_earlier_unmount_warning() {
    let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(mounted(0));
    let _ = a.update(Message::Toggle(1));
    let _ = a.update(Message::CloseRequest);
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
    let _ = a.update(mounted(1));
    let _ = a.update(Message::Unmounted(1, Teardown::Released));
    assert!(a.slots.iter().all(|s| matches!(s, Slot::Idle)));
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.error && n.text.contains("A (P:)") && n.text.contains("(w)"),
        "{}",
        n.text
    );
}

// ---- connection loss and reconnect (S2) ----

/// A mount whose link the test can cut and whose release ends as it says.
struct Link {
    lost: Arc<AtomicBool>,
    end: Teardown,
}
impl Mount for Link {
    fn release(self: Box<Self>) -> Teardown {
        self.end
    }
    fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }
}

/// Mounts disk 0 with a link that can be cut and ends as `end`.
fn linked(profiles: &[String], end: Teardown) -> (App, Dir, Arc<AtomicBool>) {
    let (mut a, d) = app(profiles);
    let lost = Arc::new(AtomicBool::new(false));
    let _ = a.update(Message::Toggle(0));
    if a.prompt.is_some() {
        let _ = a.update(Message::PromptInput(Secret::new("vieja")));
        let _ = a.update(Message::PromptSubmit);
    }
    let guard = Guard::new(Box::new(Link {
        lost: lost.clone(),
        end,
    }));
    let _ = a.update(Message::Finished(0, Outcome::Mounted(guard)));
    assert!(matches!(a.slots[0], Slot::Mounted { .. }), "setup");
    (a, d, lost)
}

fn cut(a: &mut App, lost: &AtomicBool) {
    lost.store(true, Ordering::SeqCst);
    let _ = a.update(Message::Tick);
}

fn is_pending_mount(a: &App) -> bool {
    matches!(
        a.pending,
        Some(Pending {
            op: Op::Mount { .. },
            ..
        })
    )
}

#[test]
fn a_lost_link_shows_the_drive_disconnected_and_keeps_its_letter() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P'), saved("B", 'Q')], Teardown::Released);
    let _ = a.update(Message::Tick);
    assert!(
        matches!(a.slots[0], Slot::Mounted { .. }) && a.notice.as_ref().is_some_and(|n| !n.error)
    );
    cut(&mut a, &lost);
    assert!(matches!(
        &a.slots[0],
        Slot::Lost {
            guard: Some(_),
            warning: None,
            ..
        }
    ));
    assert!(a.pending.is_none() && matches!(a.slots[1], Slot::Idle));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("Conexión perdida") && n.text.contains("(P:)"));
    // Disconnected is not released: the letter stays reserved and nothing is mounted.
    assert!(!a.free_letters(Some(1)).contains(&'P'));
    let _ = a.update(Message::Tick);
    assert!(matches!(a.slots[0], Slot::Lost { guard: Some(_), .. }));
}

#[test]
fn reconnect_releases_the_old_guard_before_a_fresh_mount_with_the_saved_profile() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    // The old guard was handed to a release; nothing is mounted yet.
    assert!(matches!(a.slots[0], Slot::Lost { guard: None, .. }));
    assert!(matches!(
        a.pending,
        Some(Pending {
            op: Op::Reconnect,
            ..
        })
    ));
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Reconnect(0));
    assert!(matches!(
        a.pending,
        Some(Pending {
            op: Op::Reconnect,
            ..
        })
    ));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(matches!(a.slots[0], Slot::Idle) && is_pending_mount(&a));
    let (profile, password, fingerprint) = pending_mount(&a);
    assert_eq!(
        (profile.host.as_str(), password, fingerprint),
        ("10.0.0.1", None, None)
    );
    let _ = a.update(mounted(0));
    assert!(matches!(a.slots[0], Slot::Mounted { guard: Some(_), .. }));
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| !n.error && n.text.ends_with("Montado"))
    );
}

#[test]
fn reconnect_asks_again_for_the_password_and_the_host_key_never_reusing_old_ones() {
    let (mut a, _d, lost) = linked(&[ask("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none(), "must ask first");
    assert!(matches!(&a.prompt, Some(Prompt::Secret { input, .. }) if input.is_empty()));
    let _ = a.update(Message::PromptSubmit);
    assert!(
        a.pending.is_none() && a.prompt.is_some(),
        "empty Ask password"
    );
    let _ = a.update(Message::PromptInput(Secret::new("nueva")));
    let _ = a.update(Message::PromptSubmit);
    assert_eq!(pending_mount(&a).1, Some("nueva"));
    assert_eq!(pending_mount(&a).2, None);
    // An unpinned host key is asked again; refusing it mounts nothing.
    let _ = a.update(Message::Finished(0, Outcome::Trust("SHA256:z".into())));
    assert!(a.pending.is_none() && matches!(a.prompt, Some(Prompt::Trust { .. })));
    let _ = a.update(Message::PromptCancel);
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
    assert!(a.notice.as_ref().unwrap().error);
}

#[test]
fn reconnect_of_a_key_disk_offers_the_optional_passphrase_prompt() {
    let (mut a, _d, lost) = linked(&[keyed("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(matches!(a.prompt, Some(Prompt::Secret { .. })) && a.pending.is_none());
    let _ = a.update(Message::PromptSubmit);
    assert_eq!(pending_mount(&a).1, None);
}

#[test]
fn a_failed_reconnect_is_reported_and_can_be_retried() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    let _ = a.update(Message::Finished(0, Outcome::Failed("sin ruta".into())));
    assert!(matches!(a.slots[0], Slot::Idle) && a.pending.is_none() && a.prompt.is_none());
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("sin ruta"));
    let _ = a.update(Message::Toggle(0));
    assert!(
        is_pending_mount(&a),
        "retry mounts again from the saved profile"
    );
    let _ = a.update(mounted(0));
    assert!(matches!(a.slots[0], Slot::Mounted { .. }));
}

#[test]
fn a_release_warning_during_reconnect_stays_visible_until_the_user_proceeds() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(
        0,
        Teardown::Warning("2 escrituras".into()),
    ));
    assert!(
        a.pending.is_none() && a.prompt.is_none(),
        "no blind remount"
    );
    assert!(matches!(
        &a.slots[0],
        Slot::Lost { guard: None, warning: Some(w), .. } if w.contains("2 escrituras")
    ));
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.error && n.text.contains("no se puede garantizar") && n.text.contains("2 escrituras")
    );
    let _ = a.update(Message::Tick);
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Lost { .. }));
    assert!(!a.free_letters(None).contains(&'P'));
    // Explicit acknowledgement proceeds through the standard mount flow.
    let _ = a.update(Message::Reconnect(0));
    assert!(is_pending_mount(&a) && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn a_warned_drive_can_be_acknowledged_with_desmontar_without_mounting() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Warning("x".into())));
    let _ = a.update(Message::Toggle(0));
    assert!(a.pending.is_none() && a.prompt.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn an_unconfirmed_reconnect_release_keeps_the_letter_reserved_and_blocks_everything() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(
        0,
        Teardown::Unconfirmed("hilo".into()),
    ));
    assert!(matches!(a.slots[0], Slot::Unconfirmed { .. }) && a.pending.is_none());
    assert!(
        a.notice
            .as_ref()
            .unwrap()
            .text
            .contains("No se pudo confirmar")
    );
    assert!(!a.free_letters(None).contains(&'P'));
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Toggle(0));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Unconfirmed { .. }));
}

#[test]
fn desmontar_releases_a_lost_drive_and_reports_the_real_outcome() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Toggle(0));
    assert!(matches!(
        a.pending,
        Some(Pending {
            op: Op::Unmount,
            ..
        })
    ));
    assert!(matches!(a.slots[0], Slot::Lost { guard: None, .. }));
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("1".into())));
    assert!(matches!(a.slots[0], Slot::Idle) && a.pending.is_none());
    assert!(
        a.notice
            .as_ref()
            .unwrap()
            .text
            .contains("no se puede garantizar")
    );
}

#[test]
fn closing_wins_over_a_reconnect_in_flight_and_nothing_is_remounted() {
    let (mut a, _d, lost) = linked(&[ask("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::CloseRequest);
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none() && a.prompt.is_none() && matches!(a.slots[0], Slot::Idle));
    // The same with a mount that needs no prompt.
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::CloseRequest);
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn closing_releases_a_lost_drive_and_ignores_reconnect_requests() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::CloseRequest);
    assert!(matches!(a.slots[0], Slot::Lost { guard: None, .. }));
    let _ = a.update(Message::Reconnect(0));
    assert!(a.pending.is_none());
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    assert!(matches!(a.slots[0], Slot::Idle));
}

#[test]
fn closing_while_the_reconnect_prompt_is_open_never_mounts() {
    let (mut a, _d, lost) = linked(&[ask("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.prompt.is_some());
    let _ = a.update(Message::CloseRequest);
    let _ = a.update(Message::PromptSubmit);
    assert!(a.prompt.is_none() && a.pending.is_none());
}

#[test]
fn stale_and_conflicting_reconnect_events_change_nothing() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P'), saved("B", 'Q')], Teardown::Released);
    // Not lost: reconnect and its results are ignored.
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    let _ = a.update(Message::Reconnected(1, Teardown::Released));
    let _ = a.update(Message::Reconnect(9));
    assert!(matches!(a.slots[0], Slot::Mounted { guard: Some(_), .. }) && a.pending.is_none());
    assert!(matches!(a.slots[1], Slot::Idle));
    // A drive that is being unmounted is not marked lost by a late tick.
    let _ = a.update(Message::Toggle(0));
    cut(&mut a, &lost);
    assert!(matches!(a.slots[0], Slot::Mounted { guard: None, .. }));
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    // A late reconnect result for an idle slot never mounts.
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn another_drive_cannot_start_while_a_reconnect_is_pending() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P'), saved("B", 'Q')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Toggle(1));
    assert!(matches!(
        a.pending,
        Some(Pending {
            index: 0,
            op: Op::Reconnect
        })
    ));
    assert!(matches!(a.slots[1], Slot::Idle));
}

/// Mounts every disk with a cuttable link; returns the flags.
fn linked_all(profiles: &[String]) -> (App, Dir, Vec<Arc<AtomicBool>>) {
    let (mut a, d) = app(profiles);
    let mut flags = Vec::new();
    for i in 0..profiles.len() {
        let lost = Arc::new(AtomicBool::new(false));
        let _ = a.update(Message::Toggle(i));
        let guard = Guard::new(Box::new(Link {
            lost: lost.clone(),
            end: Teardown::Released,
        }));
        let _ = a.update(Message::Finished(i, Outcome::Mounted(guard)));
        flags.push(lost);
    }
    (a, d, flags)
}

#[test]
fn closing_waits_for_every_lost_drive_still_releasing_and_keeps_their_warnings() {
    let (mut a, _d, flags) = linked_all(&[saved("A", 'P'), saved("B", 'Q'), saved("C", 'R')]);
    for f in &flags[..2] {
        f.store(true, Ordering::SeqCst);
    }
    let _ = a.update(Message::Tick);
    let _ = a.update(Message::CloseRequest);
    assert!(a.closing, "two lost drives are still releasing");
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("uno".into())));
    assert!(a.closing, "one lost drive is still releasing");
    let _ = a.update(Message::Unmounted(2, Teardown::Released));
    assert!(a.closing, "the other lost drive is still releasing");
    let _ = a.update(Message::Unmounted(1, Teardown::Warning("dos".into())));
    assert!(!a.closing, "every release ended");
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.error && n.text.contains("(uno)") && n.text.contains("(dos)"),
        "{}",
        n.text
    );
}

#[test]
fn an_acknowledged_lost_drive_does_not_hold_closing_back() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Warning("x".into())));
    let _ = a.update(Message::CloseRequest);
    assert!(!a.closing, "nothing is left to release");
}

#[test]
fn a_stale_reconnect_result_never_touches_another_operation_on_the_same_disk() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    // Desmontar is in flight; a reconnect result nobody waits for must be ignored.
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(matches!(
        a.pending,
        Some(Pending {
            op: Op::Unmount,
            ..
        })
    ));
    assert!(matches!(a.slots[0], Slot::Lost { guard: None, .. }));
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn a_stale_unmount_result_does_not_clear_a_pending_remount() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(is_pending_mount(&a));
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    assert!(is_pending_mount(&a) && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn the_release_warning_stays_on_the_slot_after_the_banner_is_replaced() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P'), saved("B", 'Q')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    let _ = a.update(Message::Reconnected(
        0,
        Teardown::Warning("3 escrituras".into()),
    ));
    let _ = a.update(Message::Edit(1));
    let _ = a.update(Message::Dismiss);
    assert!(a.notice.is_none());
    assert!(matches!(
        &a.slots[0],
        Slot::Lost { warning: Some(w), .. } if w.contains("3 escrituras") && w.contains("no se puede garantizar")
    ));
}

#[test]
fn a_later_disconnect_keeps_an_earlier_unmount_warning_on_screen() {
    let (mut a, _d, flags) = linked_all(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Unmounted(
        0,
        Teardown::Warning("datos de A".into()),
    ));
    flags[1].store(true, Ordering::SeqCst);
    let _ = a.update(Message::Tick);
    assert!(matches!(a.slots[1], Slot::Lost { .. }));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("datos de A"), "{}", n.text);
    assert!(n.text.contains("Conexión perdida") && n.text.contains("(Q:)"));
    // Later ticks neither repeat nor duplicate anything.
    let before = n.text.clone();
    let _ = a.update(Message::Tick);
    assert_eq!(a.notice.as_ref().unwrap().text, before);
}
