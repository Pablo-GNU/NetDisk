use crate::app::*;
use crate::form::*;
use crate::language;
use crate::theme::{self, Mode, Pal, Preference};
use crate::tray::Action;
use netdisk::locale::Language;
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
    let mut app = App::new(Store::load(file).unwrap(), never);
    // Never the machine's real drives.
    app.drives = no_drives;
    // Tests never touch the backend's global language.
    app.publish_language = |_| {};
    (app, Dir(dir))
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

/// "Sí" to the unmount confirmation that is open.
fn yes(a: &mut App) {
    let _ = a.update(Message::ConsentYes);
}

/// Explicit exit with a "Sí" for every disk that is asked about.
fn quit(a: &mut App) {
    let _ = a.update(Message::Tray(Action::Quit));
    while matches!(a.prompt, Some(Prompt::Release { .. })) {
        yes(a);
    }
}

fn pending_mount(app: &App) -> (&Profile, Option<&str>, Option<&str>) {
    match &app.pending.as_ref().expect("pending").op {
        Op::Mount {
            profile,
            password,
            fingerprint,
            ..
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
    let (p, pw) = f.submit(Language::English).unwrap();
    assert_eq!((p.name.as_str(), &p.auth), ("Mi disco", &Auth::Ask));
    assert!(pw.is_none());
}

#[test]
fn form_private_key_needs_path_and_never_sends_password() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user, f.method) = ("a".into(), "h".into(), "u".into(), Method::Key);
    f.save = true;
    f.password = Zeroizing::new("x".into());
    assert_eq!(
        f.submit(Language::English).unwrap_err(),
        "Select a private key."
    );
    f.keyfile = Some(PathBuf::from(r"C:\k\id"));
    let (p, pw) = f.submit(Language::English).unwrap();
    assert_eq!(p.auth, Auth::Key(PathBuf::from(r"C:\k\id")));
    assert!(pw.is_none());
}

#[test]
fn form_saved_new_uses_empty_revision() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user, f.save) = ("a".into(), "h".into(), "u".into(), true);
    let (p, pw) = f.submit(Language::English).unwrap();
    assert_eq!((p.auth, pw.is_none()), (Auth::Saved(String::new()), true));
    f.password = Zeroizing::new("s3".into());
    let (_, pw) = f.submit(Language::English).unwrap();
    assert_eq!(pw.as_ref().map(|p| p.as_str()), Some("s3"));
}

#[test]
fn form_saved_edit_keeps_revision_unless_password_typed() {
    let mut f = Form::from_profile(&stored(&saved("a", 'Z')));
    assert!(f.has_saved_password() && f.save);
    let (kept, pw) = f.submit(Language::English).unwrap();
    assert_eq!((kept.auth, pw.is_none()), (Auth::Saved("90".into()), true));
    f.password = Zeroizing::new("nueva".into());
    let (fresh, pw) = f.submit(Language::English).unwrap();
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
        f.submit(Language::English).unwrap_err(),
        "Check the SSH server and port."
    );
    f.port = "22".into();
    f.letter = None;
    assert_eq!(
        f.submit(Language::English).unwrap_err(),
        "Select a drive letter."
    );
}

// ---- app: editor ----

#[test]
fn empty_store_starts_empty_and_creates() {
    let (mut a, _d) = app(&[]);
    assert!(matches!(a.panel, Panel::Empty) && a.slots.is_empty());
    fill(&mut a, "Proyectos", 'P');
    let _ = a.update(Message::Submit);
    assert_eq!(a.store.profiles().len(), 1);
    assert_eq!((a.slots.len(), a.selected), (1, None));
    assert!(matches!(a.slots[0], Slot::Idle));
    assert!(matches!(a.panel, Panel::Empty));
    assert_eq!(layers(&a), 1);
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
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. } if e.contains("letter")));
}

#[test]
fn saved_without_password_is_rejected_without_adding() {
    let (mut a, _d) = app(&[]);
    fill(&mut a, "S", 'S');
    let _ = a.update(Message::SaveToggled(true));
    let _ = a.update(Message::Submit);
    assert!(a.store.profiles().is_empty() && a.slots.is_empty());
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. }
        if e == "Enter the password for this connection."));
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
    assert!(a.notice.as_ref().unwrap().text.contains("is still mounted"));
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
    yes(&mut a);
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
    yes(&mut a);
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
    let out = block_on(mount_off_ui(
        Session::default(),
        recording,
        stored(&ask("A", 'P')),
        None,
        None,
        Language::English,
    ));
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
        block_on(release(
            Box::new(Probe(thread::current().id())),
            Language::English
        )),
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
fn unmount_warns_in_english_by_default_when_writes_are_uncertain_even_though_the_drive_is_gone() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let _ = a.update(Message::Unmounted(
        0,
        Teardown::Warning("1 escrituras fallidas".into()),
    ));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error);
    assert!(
        n.text.contains("Unmounted, but it cannot be guaranteed"),
        "{}",
        n.text
    );
    assert!(n.text.contains("1 escrituras fallidas"));
}

#[test]
fn unconfirmed_release_is_an_error_that_is_not_called_success() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let _ = a.update(Message::Unmounted(0, Teardown::Unconfirmed("hilo".into())));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("Could not confirm") && !n.text.contains("Unmounted"));
    assert!(matches!(a.slots[0], Slot::Unconfirmed { .. }));
}

#[test]
fn clean_unmount_is_plain_success() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    let n = a.notice.as_ref().unwrap();
    assert!(!n.error && n.text.ends_with("Unmounted"));
}

#[test]
fn closing_the_window_releases_every_guard_off_the_ui_thread_and_waits_for_results() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    quit(&mut a);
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
    // Consent was already given; this reaches the defensive path the UI no longer starts.
    let _ = a.close_request();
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
    yes(&mut a);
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
    yes(&mut a);
    let _ = a.update(Message::Unmounted(0, Teardown::Unconfirmed("hilo".into())));
    assert!(matches!(a.slots[0], Slot::Unconfirmed { .. }));
}

#[test]
fn other_operations_cannot_erase_shutdown_warnings_while_closing() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    quit(&mut a);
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
        // Consent was already given; this reaches the defensive path the UI no longer starts.
        let _ = a.close_request();
        let _ = a.update(Message::Finished(1, outcome));
        assert!(a.prompt.is_none());
        let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
        let text = &a.notice.as_ref().unwrap().text;
        assert!(
            text.contains("(w)") && (text.contains("boom") || text.contains("fingerprint")),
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
    // Consent was already given; this reaches the defensive path the UI no longer starts.
    let _ = a.close_request();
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
    assert!(n.error && n.text.contains("Connection to the server lost") && n.text.contains("(P:)"));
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
    yes(&mut a);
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
            .is_some_and(|n| !n.error && n.text.ends_with("Mounted"))
    );
}

#[test]
fn reconnect_asks_again_for_the_password_and_the_host_key_never_reusing_old_ones() {
    let (mut a, _d, lost) = linked(&[ask("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    yes(&mut a);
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
    yes(&mut a);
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
    yes(&mut a);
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
    yes(&mut a);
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
    assert!(n.error && n.text.contains("cannot be guaranteed") && n.text.contains("2 escrituras"));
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
    yes(&mut a);
    let _ = a.update(Message::Reconnected(0, Teardown::Warning("x".into())));
    let _ = a.update(Message::Toggle(0));
    assert!(a.pending.is_none() && a.prompt.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn an_unconfirmed_reconnect_release_keeps_the_letter_reserved_and_blocks_everything() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    yes(&mut a);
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
            .contains("Could not confirm")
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
    yes(&mut a);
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
            .contains("cannot be guaranteed")
    );
}

#[test]
fn closing_wins_over_a_reconnect_in_flight_and_nothing_is_remounted() {
    let (mut a, _d, lost) = linked(&[ask("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    yes(&mut a);
    // Consent was already given; this reaches the defensive path the UI no longer starts.
    let _ = a.close_request();
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none() && a.prompt.is_none() && matches!(a.slots[0], Slot::Idle));
    // The same with a mount that needs no prompt.
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    yes(&mut a);
    // Consent was already given; this reaches the defensive path the UI no longer starts.
    let _ = a.close_request();
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
}

#[test]
fn closing_releases_a_lost_drive_and_ignores_reconnect_requests() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    quit(&mut a);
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
    yes(&mut a);
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.prompt.is_some());
    // Consent was already given; this reaches the defensive path the UI no longer starts.
    let _ = a.close_request();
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
    yes(&mut a);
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
    yes(&mut a);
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
    quit(&mut a);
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
    yes(&mut a);
    let _ = a.update(Message::Reconnected(0, Teardown::Warning("x".into())));
    quit(&mut a);
    assert!(!a.closing, "nothing is left to release");
}

#[test]
fn a_stale_reconnect_result_never_touches_another_operation_on_the_same_disk() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    // Desmontar is in flight; a reconnect result nobody waits for must be ignored.
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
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
    yes(&mut a);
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
    yes(&mut a);
    let _ = a.update(Message::Reconnected(
        0,
        Teardown::Warning("3 escrituras".into()),
    ));
    let _ = a.update(Message::Edit(1));
    let _ = a.update(Message::Dismiss);
    assert!(a.notice.is_none());
    assert!(matches!(
        &a.slots[0],
        Slot::Lost { warning: Some(w), .. } if w.contains("3 escrituras") && w.contains("cannot be guaranteed")
    ));
}

#[test]
fn a_later_disconnect_keeps_an_earlier_unmount_warning_on_screen() {
    let (mut a, _d, flags) = linked_all(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let _ = a.update(Message::Unmounted(
        0,
        Teardown::Warning("datos de A".into()),
    ));
    flags[1].store(true, Ordering::SeqCst);
    let _ = a.update(Message::Tick);
    assert!(matches!(a.slots[1], Slot::Lost { .. }));
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("datos de A"), "{}", n.text);
    assert!(n.text.contains("Connection to the server lost") && n.text.contains("(Q:)"));
    // Later ticks neither repeat nor duplicate anything.
    let before = n.text.clone();
    let _ = a.update(Message::Tick);
    assert_eq!(a.notice.as_ref().unwrap().text, before);
}

// ---- notification area and unmount consent (S3, S4) ----

fn asking(a: &App) -> Option<(Purpose, usize)> {
    match &a.prompt {
        Some(Prompt::Release {
            purpose,
            disks,
            asked,
        }) => Some((*purpose, disks[*asked])),
        _ => None,
    }
}

fn guards_kept(a: &App) -> bool {
    a.slots.iter().all(|s| {
        matches!(
            s,
            Slot::Mounted { guard: Some(_), .. } | Slot::Lost { guard: Some(_), .. }
        )
    })
}

fn tray(a: &mut App, action: Action) {
    let _ = a.update(Message::Tray(action));
}

#[test]
fn background_start_keeps_the_panel_hidden_until_tray_open() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    a.tray_ready = true;
    let window = crate::initial_window(&mut a, true);
    assert!(!window.visible && a.hidden);
    let _ = a.update(Message::Tick);
    assert!(a.hidden);
    tray(&mut a, Action::Open);
    assert!(!a.hidden && a.tray_ready);
    assert_eq!(a.store.profiles()[0].name, "A");
}

#[test]
fn background_start_without_a_tray_shows_the_error_in_the_panel() {
    let (a, _d) = app(&[]);
    let (mut a, _task) = a.with_tray(Err("no tray".into()));
    let window = crate::initial_window(&mut a, true);
    assert!(window.visible && !a.hidden && !a.tray_ready);
    assert!(
        a.notice
            .is_some_and(|n| n.error && n.text.contains("no tray"))
    );
}

#[test]
fn losing_the_tray_after_background_start_shows_the_panel() {
    let (mut a, _d) = app(&[]);
    a.tray_ready = true;
    let _ = crate::initial_window(&mut a, true);
    assert!(a.hidden);
    tray(&mut a, Action::Failed("lost".into()));
    assert!(!a.hidden && !a.tray_ready);
    assert!(a.notice.is_some_and(|n| n.error && n.text.contains("lost")));
}

#[test]
fn a_mount_error_after_background_start_shows_the_panel() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let _ = crate::initial_window(&mut a, true);
    tray(&mut a, Action::Mount(0));
    assert!(a.hidden && is_pending_mount(&a));
    let _ = a.update(Message::Finished(0, Outcome::Failed("offline".into())));
    assert!(!a.hidden && a.tray_ready);
    assert!(
        a.notice
            .is_some_and(|n| n.error && n.text.contains("offline"))
    );
}

#[test]
fn normal_start_shows_the_panel_even_with_a_working_tray() {
    let (mut a, _d) = app(&[]);
    a.tray_ready = true;
    let window = crate::initial_window(&mut a, false);
    assert!(window.visible && !a.hidden);
    assert!(!window.exit_on_close_request);
}

fn task_actions(task: iced::Task<Message>) -> Vec<iced_runtime::Action<Message>> {
    use iced::futures::StreamExt;
    block_on(iced_runtime::task::into_stream(task).unwrap().collect())
}

#[test]
fn session_end_releases_all_before_returning_and_exits_even_with_a_warning() {
    static RELEASES: AtomicUsize = AtomicUsize::new(0);

    struct Disk(char);
    impl Mount for Disk {
        fn lost(&self) -> bool {
            self.0 == 'Q'
        }
        fn release(self: Box<Self>) -> Teardown {
            RELEASES.fetch_add(1, Ordering::SeqCst);
            if self.lost() {
                Teardown::Unconfirmed("offline".into())
            } else {
                Teardown::Warning("write failed".into())
            }
        }
    }

    for (background, hide) in [(false, false), (false, true), (true, false)] {
        let (base, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
        let mut a = App::new(base.store, |p, _, _| Ok(Box::new(Disk(p.letter))));
        a.drives = no_drives;
        a.tray_ready = true;
        let _ = crate::initial_window(&mut a, background);
        for i in 0..2 {
            let mut effects = task_actions(a.update(Message::Toggle(i)));
            let Some(iced_runtime::Action::Output(message)) = effects.pop() else {
                panic!("expected a mount result");
            };
            let _ = a.update(message);
        }
        if !background {
            let _ = a.update(Message::Tick);
            assert!(matches!(a.slots[1], Slot::Lost { .. }));
        }
        if hide {
            let _ = a.update(Message::CloseRequest);
        }
        // An existing Quit confirmation (including a native one) cannot veto shutdown.
        if !background {
            tray(&mut a, Action::Quit);
            assert_eq!(asking(&a), Some((Purpose::Quit, 0)));
            assert_eq!(a.native.is_some(), hide);
        }
        assert!(guards_kept(&a));
        assert_eq!(RELEASES.load(Ordering::SeqCst), 0);
        let end = a.session.listen();
        a.session.end();
        assert_eq!(RELEASES.swap(0, Ordering::SeqCst), 2);
        let mut events = task_actions(end);
        let Some(iced_runtime::Action::Output(message)) = events.pop() else {
            panic!("expected a shutdown message");
        };
        let effects = task_actions(a.update(message));
        assert!(matches!(&effects[..], [iced_runtime::Action::Exit]));
        assert!(a.prompt.is_none() && a.native.is_none());
        assert_eq!(a.hidden, background || hide);
        assert!(!guards_kept(&a));
        a.session.end();
        assert_eq!(RELEASES.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn session_end_waits_for_an_in_flight_mount_without_blocking_updates_or_mounting_again() {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::{Duration, Instant};

    const LIMIT: Duration = Duration::from_secs(5);
    static GATE: Mutex<Option<(Sender<()>, Receiver<()>)>> = Mutex::new(None);
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static RELEASES: AtomicUsize = AtomicUsize::new(0);
    struct Disk;
    impl Mount for Disk {
        fn release(self: Box<Self>) -> Teardown {
            RELEASES.fetch_add(1, Ordering::SeqCst);
            Teardown::Released
        }
    }
    fn slow_mount(
        _: Profile,
        _: Option<Zeroizing<String>>,
        _: Option<String>,
    ) -> Result<Box<dyn Mount>, MountError> {
        CALLS.fetch_add(1, Ordering::SeqCst);
        let (entered, resume) = GATE.lock().unwrap().take().unwrap();
        entered.send(()).unwrap();
        resume
            .recv_timeout(LIMIT)
            .expect("the UI must not wait on the mount it is about to resume");
        Ok(Box::new(Disk))
    }

    let (mut a, _d) = app(&[saved("A", 'P')]);
    let (entered, started) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    *GATE.lock().unwrap() = Some((entered, gate));
    let attempt = || {
        mount_off_ui(
            a.session.clone(),
            slow_mount,
            a.store.profiles()[0].clone(),
            None,
            None,
            Language::English,
        )
    };
    let first = attempt();
    let late = attempt();
    let mounting = thread::spawn(move || block_on(first));
    started.recv_timeout(LIMIT).unwrap();
    let session = a.session.clone();
    let ending = thread::spawn(move || session.end());
    let deadline = Instant::now() + LIMIT;
    while !a.session.ending() {
        assert!(Instant::now() < deadline, "shutdown did not start");
        thread::yield_now();
    }
    a.tray_ready = true;
    let ignored = a.update(Message::CloseRequest);
    assert!(iced_runtime::task::into_stream(ignored).is_none());
    assert!(!a.hidden && !ending.is_finished());
    assert_eq!(RELEASES.load(Ordering::SeqCst), 0);
    resume.send(()).unwrap();
    let mounted = mounting.join().unwrap();
    assert!(matches!(mounted, Outcome::Mounted(_)));
    ending.join().unwrap();
    assert_eq!(RELEASES.load(Ordering::SeqCst), 1);
    a.session.end();
    assert!(matches!(block_on(late), Outcome::Failed(_)));
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(RELEASES.load(Ordering::SeqCst), 1);
}

#[test]
fn session_end_services_synchronous_window_messages_sent_during_release() {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, SMTO_BLOCK, SendMessageTimeoutW, WM_NULL,
    };

    static ANSWERED: AtomicBool = AtomicBool::new(false);
    struct Disk(isize);
    impl Mount for Disk {
        fn release(self: Box<Self>) -> Teardown {
            // A cross-thread SendMessage must complete before we can finish releasing.
            // Bound it so a regression fails the test instead of wedging the suite.
            let answer = unsafe {
                SendMessageTimeoutW(self.0 as _, WM_NULL, 0, 0, SMTO_BLOCK, 2000, null_mut())
            };
            ANSWERED.store(answer != 0, Ordering::SeqCst);
            Teardown::Released
        }
    }

    // SAFETY: private message-only window on this test thread, destroyed after release.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            windows_sys::w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!hwnd.is_null());
    let session = Session::default();
    let mut profile = stored(&saved("A", 'P'));
    profile.name = (hwnd as isize).to_string();
    let mounted = block_on(mount_off_ui(
        session.clone(),
        |p, _, _| Ok(Box::new(Disk(p.name.parse().unwrap()))),
        profile,
        None,
        None,
        Language::English,
    ));
    assert!(matches!(mounted, Outcome::Mounted(_)));
    session.end();
    unsafe { DestroyWindow(hwnd) };
    assert!(ANSWERED.load(Ordering::SeqCst), "SendMessage timed out");
}

#[test]
fn session_end_without_mounts_exits_even_without_a_tray() {
    let (mut a, _d) = app(&[]);
    let effects = task_actions(a.update(Message::EndSession));
    assert!(matches!(&effects[..], [iced_runtime::Action::Exit]));
    assert!(a.prompt.is_none() && a.native.is_none());
}

#[test]
fn x_hides_the_window_and_releases_nothing() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden && !a.closing && a.prompt.is_none() && a.pending.is_none());
    assert!(guards_kept(&a), "the session and its mounts stay");
}

#[test]
fn x_hides_even_with_a_password_prompt_open_and_discards_the_secret() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptInput(Secret::new("secreta")));
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden && a.prompt.is_none() && a.pending.is_none());
    assert!(matches!(a.slots[0], Slot::Idle));
    let _ = a.update(Message::PromptSubmit);
    assert!(a.pending.is_none(), "the discarded password is never used");
}

#[test]
fn x_over_a_trust_prompt_declines_it_without_reopening_the_window() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Finished(0, Outcome::Trust("SHA256:z".into())));
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden && a.prompt.is_none() && a.pending.is_none());
    assert!(matches!(a.slots[0], Slot::Idle));
    let _ = a.update(Message::TrustAccept);
    assert!(a.pending.is_none(), "a later Confiar never mounts");
    assert!(
        a.notice.as_ref().is_some_and(|n| n.error),
        "declined like No"
    );
}

#[test]
fn x_over_a_release_confirmation_cancels_it_and_a_stale_yes_releases_nothing() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden && a.prompt.is_none() && a.pending.is_none() && !a.closing);
    assert!(guards_kept(&a));
    yes(&mut a);
    assert!(a.pending.is_none() && guards_kept(&a));
    assert!(!a.free_letters(None).contains(&'P'));
}

#[test]
fn x_over_a_multi_disk_exit_confirmation_cancels_all_of_it() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    a.tray_ready = true;
    tray(&mut a, Action::Quit);
    yes(&mut a);
    assert_eq!(asking(&a), Some((Purpose::Quit, 1)));
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden && a.prompt.is_none() && !a.closing && a.pending.is_none());
    assert!(guards_kept(&a));
    yes(&mut a);
    assert!(a.pending.is_none() && !a.closing && guards_kept(&a));
}

#[test]
fn x_without_a_working_tray_is_an_explicit_quit_that_asks_first() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::CloseRequest);
    assert!(!a.hidden && !a.closing && guards_kept(&a));
    assert_eq!(asking(&a), Some((Purpose::Quit, 0)));
}

#[test]
fn a_tray_that_fails_to_start_leaves_the_x_as_a_safe_exit_with_a_visible_error() {
    let (a, _d) = mounted_app(&[saved("A", 'P')]);
    let (mut a, _task) = a.with_tray(Err("sin explorador".into()));
    assert!(!a.tray_ready);
    let n = a.notice.as_ref().unwrap();
    assert!(n.error && n.text.contains("sin explorador") && n.text.contains("Closing the window"));
    let _ = a.update(Message::CloseRequest);
    assert!(!a.hidden && asking(&a) == Some((Purpose::Quit, 0)));
}

#[test]
fn a_tray_that_dies_later_brings_the_window_back_and_stops_hiding() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    tray(&mut a, Action::Failed("cerrada".into()));
    assert!(!a.hidden && !a.tray_ready);
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| n.error && n.text.contains("cerrada"))
    );
    let _ = a.update(Message::CloseRequest);
    assert!(!a.hidden && asking(&a).is_some());
}

#[test]
fn tray_open_shows_the_window_again() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden);
    tray(&mut a, Action::Open);
    assert!(!a.hidden);
}

#[test]
fn every_restore_changes_the_background_invisibly_and_keeps_the_theme() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    a.tray_ready = true;
    let rgb8 = |c: iced::Color| c.into_rgba8();
    let theme = a.theme();
    let base = a.appearance(&theme);
    assert_eq!(base.background_color, theme.palette().background);
    let mut last = base;
    for _ in 0..3 {
        let _ = a.update(Message::CloseRequest);
        assert_eq!(a.appearance(&theme), last, "hiding changes nothing");
        tray(&mut a, Action::Open);
        let _ = a.update(Message::Repaint);
        let now = a.appearance(&theme);
        assert_ne!(now.background_color, last.background_color);
        assert_eq!(rgb8(now.background_color), rgb8(base.background_color));
        assert_eq!(now.text_color, base.text_color);
        last = now;
    }
    assert_eq!(a.theme().palette(), theme.palette());
    assert_eq!(a.mode, Mode::default());
}

#[test]
fn the_tray_only_offers_actions_that_can_run_with_the_mounted_letter() {
    let (mut a, _d, lost) = linked(
        &[saved("A", 'P'), saved("B", 'Q'), saved("C", 'R')],
        Teardown::Released,
    );
    let _ = a.update(Message::Toggle(1));
    let _ = a.update(mounted(1));
    cut(&mut a, &lost);
    assert!(matches!(a.slots[0], Slot::Lost { .. }));
    // Editing the letter of a mounted disk must not change what the menu shows.
    let _ = a.update(Message::Edit(1));
    let _ = a.update(Message::Letter('Z'));
    let _ = a.update(Message::Submit);
    let s = a.snapshot();
    assert_eq!(s.mount, vec![(2, "C (R:)".to_string())]);
    assert_eq!(
        s.unmount,
        vec![(0, "A (P:)".to_string()), (1, "B (Q:)".to_string())]
    );
    assert!(s.has_mounts && s.can_quit);
    assert_eq!(a.published.as_ref(), Some(&s));
}

#[test]
fn an_empty_session_offers_close_without_unmounting() {
    let (a, _d) = app(&[saved("A", 'P')]);
    let s = a.snapshot();
    assert_eq!(
        (s.mount.len(), s.unmount.len(), s.has_mounts, s.can_quit),
        (1, 0, false, true)
    );
}

#[test]
fn the_tray_offers_nothing_while_busy_or_asking() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let busy = a.snapshot();
    assert_eq!(asking(&a), Some((Purpose::Unmount, 0)));
    assert!(
        (busy.mount.is_empty() && busy.unmount.is_empty()) && !busy.can_quit && busy.has_mounts
    );
    let _ = a.update(Message::PromptCancel);
    assert_eq!(a.snapshot().unmount.len(), 2);
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let s = a.snapshot();
    assert!(a.pending.is_some() && s.unmount.is_empty() && !s.can_quit);
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    let s = a.snapshot();
    assert_eq!((s.mount.len(), s.unmount.len(), s.can_quit), (1, 1, true));
}

#[test]
fn the_panel_asks_before_unmounting_and_no_changes_nothing() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    assert_eq!(asking(&a), Some((Purpose::Unmount, 0)));
    assert!(guards_kept(&a) && a.pending.is_none());
    let _ = a.update(Message::PromptCancel);
    assert!(a.prompt.is_none() && guards_kept(&a) && a.pending.is_none());
    assert!(!a.free_letters(None).contains(&'P'));
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Escape);
    assert!(a.prompt.is_none() && guards_kept(&a) && a.pending.is_none());
    assert!(a.notice.as_ref().is_none_or(|n| !n.error));
}

#[test]
fn the_panel_unmounts_only_after_yes() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    assert!(a.prompt.is_none() && matches!(a.pending.as_ref().unwrap().op, Op::Unmount));
    assert!(matches!(a.slots[0], Slot::Mounted { guard: None, .. }));
}

#[test]
fn the_tray_asks_before_unmounting_with_the_same_flow() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    tray(&mut a, Action::Unmount(1));
    assert!(a.hidden, "the native confirmation never restores the panel");
    assert_eq!(asking(&a), Some((Purpose::Unmount, 1)));
    assert!(guards_kept(&a) && a.pending.is_none());
    let _ = a.update(Message::PromptCancel);
    assert!(guards_kept(&a) && a.pending.is_none());
    tray(&mut a, Action::Unmount(1));
    yes(&mut a);
    assert!(matches!(a.slots[1], Slot::Mounted { guard: None, .. }));
    assert!(matches!(a.slots[0], Slot::Mounted { guard: Some(_), .. }));
}

#[test]
fn stale_tray_choices_are_revalidated_and_never_become_the_opposite_action() {
    let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(mounted(0));
    // Mount of a disk that is already mounted: nothing, in particular no unmount.
    tray(&mut a, Action::Mount(0));
    assert!(
        a.prompt.is_none()
            && a.pending.is_none()
            && matches!(a.slots[0], Slot::Mounted { guard: Some(_), .. })
    );
    // Unmount of an idle disk: nothing, in particular no mount.
    tray(&mut a, Action::Unmount(1));
    tray(&mut a, Action::Unmount(9));
    tray(&mut a, Action::Mount(9));
    assert!(a.prompt.is_none() && a.pending.is_none() && matches!(a.slots[1], Slot::Idle));
    // While busy a menu choice cannot start anything either.
    tray(&mut a, Action::Mount(1));
    assert!(is_pending_mount(&a));
    tray(&mut a, Action::Unmount(0));
    assert!(a.prompt.is_none() && matches!(a.slots[0], Slot::Mounted { guard: Some(_), .. }));
}

#[test]
fn a_tray_mount_asks_for_secrets_in_the_panel() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    tray(&mut a, Action::Mount(0));
    assert!(matches!(a.prompt, Some(Prompt::Secret { .. })) && a.pending.is_none());
    assert!(!a.hidden);
}

#[test]
fn an_error_while_hidden_brings_the_window_back_but_a_success_does_not() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P'), saved("B", 'Q')], Teardown::Released);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    tray(&mut a, Action::Mount(1));
    let _ = a.update(mounted(1));
    assert!(a.hidden, "a plain Montado stays quiet");
    cut(&mut a, &lost);
    assert!(!a.hidden && a.notice.as_ref().unwrap().error);
}

#[test]
fn quitting_with_nothing_mounted_exits_without_asking() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    tray(&mut a, Action::Quit);
    assert!(a.prompt.is_none() && !a.closing, "settled straight to exit");
}

#[test]
fn quitting_asks_about_each_disk_and_releases_nothing_until_all_said_yes() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q'), saved("C", 'R')]);
    tray(&mut a, Action::Quit);
    assert_eq!(asking(&a), Some((Purpose::Quit, 0)));
    yes(&mut a);
    assert_eq!(asking(&a), Some((Purpose::Quit, 1)));
    yes(&mut a);
    assert_eq!(asking(&a), Some((Purpose::Quit, 2)));
    assert!(guards_kept(&a) && !a.closing && a.pending.is_none());
    yes(&mut a);
    assert!(a.prompt.is_none() && a.closing);
    assert!(
        a.slots
            .iter()
            .all(|s| matches!(s, Slot::Mounted { guard: None, .. }))
    );
}

#[test]
fn a_no_while_quitting_cancels_everything_and_leaves_every_disk() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    tray(&mut a, Action::Quit);
    yes(&mut a);
    let _ = a.update(Message::PromptCancel);
    assert!(a.prompt.is_none() && !a.closing && a.pending.is_none() && guards_kept(&a));
    assert!(!a.free_letters(None).contains(&'P') && !a.free_letters(None).contains(&'Q'));
    // Escape at the first question does the same.
    tray(&mut a, Action::Quit);
    let _ = a.update(Message::Escape);
    assert!(a.prompt.is_none() && !a.closing && guards_kept(&a));
}

#[test]
fn quit_is_ignored_while_mounting_or_asking_and_says_why() {
    let (mut a, _d) = app(&[saved("A", 'P'), ask("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    tray(&mut a, Action::Quit);
    assert!(is_pending_mount(&a) && !a.closing && a.prompt.is_none());
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| n.error && n.text.contains("Wait for the operation"))
    );
    let _ = a.update(mounted(0));
    let _ = a.update(Message::Toggle(1));
    assert!(matches!(a.prompt, Some(Prompt::Secret { .. })));
    tray(&mut a, Action::Quit);
    assert!(
        matches!(a.prompt, Some(Prompt::Secret { .. })) && !a.closing && guards_kept_for(&a, 0)
    );
}

fn guards_kept_for(a: &App, i: usize) -> bool {
    matches!(a.slots[i], Slot::Mounted { guard: Some(_), .. })
}

#[test]
fn quitting_keeps_the_release_warnings_and_the_window() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    quit(&mut a);
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
    assert!(
        !a.closing
            && a.notice
                .as_ref()
                .is_some_and(|n| n.error && n.text.contains("(w)"))
    );
}

#[test]
fn reconnect_is_an_unmount_and_asks_first() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    assert_eq!(asking(&a), Some((Purpose::Reconnect, 0)));
    assert!(guards_kept(&a) && a.pending.is_none());
    let _ = a.update(Message::PromptCancel);
    assert!(a.prompt.is_none() && guards_kept(&a) && a.pending.is_none());
    assert!(!a.free_letters(None).contains(&'P'));
    let _ = a.update(Message::Reconnect(0));
    yes(&mut a);
    assert!(matches!(a.pending.as_ref().unwrap().op, Op::Reconnect));
}

#[test]
fn yes_without_a_confirmation_changes_nothing_and_keeps_other_prompts() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), ask("B", 'Q')]);
    yes(&mut a);
    assert!(a.pending.is_none() && guards_kept_for(&a, 0));
    let _ = a.update(Message::Toggle(1));
    yes(&mut a);
    let _ = a.update(Message::PromptSubmit);
    assert!(
        matches!(a.prompt, Some(Prompt::Secret { .. })),
        "empty Ask password stays"
    );
    let _ = a.update(Message::PromptCancel);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(Message::TrustAccept);
    assert_eq!(
        asking(&a),
        Some((Purpose::Unmount, 0)),
        "other prompts' answers never decide it"
    );
}

// ---- mountable letters ----

fn bit(letter: char) -> u32 {
    1 << (letter as u32 - 'A' as u32)
}

#[test]
fn the_tray_does_not_offer_a_letter_windows_already_uses() {
    let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
    a.drives = || bit('P') | bit('C');
    assert_eq!(a.snapshot().mount, vec![(1, "B (Q:)".to_string())]);
    a.drives = no_drives;
    assert_eq!(a.snapshot().mount.len(), 2);
}

#[test]
fn the_tray_does_not_offer_a_letter_held_by_another_active_mapping() {
    let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(mounted(0));
    // Disk 0's active mapping sits on the letter disk 1 has saved (defensive: the editor
    // refuses this, but the menu must never trust that).
    if let Slot::Mounted { profile, .. } = &mut a.slots[0] {
        profile.letter = 'Q';
    }
    assert!(
        a.snapshot().mount.is_empty(),
        "Q: belongs to the mounted disk 0"
    );
    // A stale choice is checked again: it asks about the letter, it never mounts.
    tray(&mut a, Action::Mount(1));
    assert!(a.pending.is_none() && conflict(&a).is_some_and(|c| c.0 == 1));
}

#[test]
fn a_tray_failure_while_closing_keeps_the_earlier_shutdown_warning() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P'), saved("B", 'Q')]);
    a.tray_ready = true;
    quit(&mut a);
    let _ = a.update(Message::Unmounted(
        0,
        Teardown::Warning("datos de A".into()),
    ));
    assert!(a.closing);
    tray(&mut a, Action::Failed("icono perdido".into()));
    let _ = a.update(Message::Unmounted(1, Teardown::Released));
    assert!(!a.closing && !a.tray_ready && !a.hidden);
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.error && n.text.contains("datos de A") && n.text.contains("icono perdido"),
        "{}",
        n.text
    );
}

// ---- S6: letters in use, temporary alternatives ----

fn no_drives() -> u32 {
    0
}
fn d_used() -> u32 {
    bit('D')
}
fn d_z_used() -> u32 {
    bit('D') | bit('Z')
}
fn d_v_used() -> u32 {
    bit('D') | bit('V')
}
fn every_letter_used() -> u32 {
    u32::MAX
}

/// (disk, manual, chosen letter, shows an explanation) of the open conflict question.
fn conflict(a: &App) -> Option<(usize, bool, Option<char>, bool)> {
    match &a.prompt {
        Some(Prompt::Conflict {
            index,
            manual,
            choice,
            error,
        }) => Some((*index, *manual, *choice, error.is_some())),
        _ => None,
    }
}

fn file(d: &Dir) -> String {
    fs::read_to_string(d.0.join("discos.json")).unwrap()
}

fn mounting_letter(a: &App) -> char {
    pending_mount(a).0.letter
}

#[test]
fn a_configured_letter_in_use_asks_and_changes_nothing() {
    let (mut a, d) = app(&[saved("A", 'D')]);
    a.drives = d_used;
    let before = file(&d);
    let _ = a.update(Message::Toggle(0));
    assert_eq!(conflict(&a), Some((0, false, None, false)));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
    assert_eq!((a.store.profiles()[0].letter, file(&d)), ('D', before));
}

#[test]
fn cancel_escape_and_x_do_not_mount_or_change_the_saved_letter() {
    for how in 0..3 {
        let (mut a, d) = app(&[saved("A", 'D')]);
        (a.drives, a.tray_ready) = (d_used, true);
        let before = file(&d);
        let _ = a.update(Message::Toggle(0));
        let _ = a.update(match how {
            0 => Message::PromptCancel,
            1 => Message::Escape,
            _ => Message::CloseRequest,
        });
        assert!(a.prompt.is_none() && a.pending.is_none(), "{how}");
        assert!(matches!(a.slots[0], Slot::Idle), "{how}");
        assert_eq!((a.store.profiles()[0].letter, file(&d)), ('D', before));
    }
}

#[test]
fn autoassign_skips_windows_other_disks_even_unmounted_and_mounted_ones() {
    let (mut a, d) = app(&[saved("A", 'D'), saved("B", 'Y'), saved("C", 'X')]);
    let _ = a.update(Message::Toggle(2));
    let _ = a.update(mounted(2));
    a.drives = || bit('D') | bit('Z') | bit('X');
    let before = file(&d);
    let _ = a.update(Message::Toggle(0));
    assert_eq!(a.alternatives(0).first(), Some(&'W'));
    let _ = a.update(Message::ConflictAuto);
    assert_eq!(mounting_letter(&a), 'W');
    assert_eq!((a.store.profiles()[0].letter, file(&d)), ('D', before));
}

#[test]
fn manual_choice_offers_only_available_letters_and_asks_again_for_secrets() {
    let (mut a, _d) = app(&[ask("A", 'D'), keyed("B", 'Y')]);
    a.drives = d_z_used;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::ConflictManual);
    assert_eq!(conflict(&a), Some((0, true, Some('X'), false)));
    let _ = a.view(); // the manual question builds
    for taken in ['D', 'Z', 'Y'] {
        assert!(!a.alternatives(0).contains(&taken), "{taken}");
    }
    let _ = a.update(Message::ConflictPick('Z'));
    assert_eq!(conflict(&a), Some((0, true, Some('X'), true)));
    let _ = a.update(Message::ConflictPick('V'));
    let _ = a.update(Message::PromptSubmit);
    assert!(a.pending.is_none());
    assert!(matches!(&a.prompt, Some(Prompt::Secret { profile, .. }) if profile.letter == 'V'));
    let _ = a.update(Message::PromptInput(Secret::new("clave")));
    let _ = a.update(Message::PromptSubmit);
    let (p, pw, _) = pending_mount(&a);
    assert_eq!((p.letter, pw), ('V', Some("clave")));
}

#[test]
fn a_letter_lost_during_the_question_is_never_mounted() {
    let (mut a, d) = app(&[saved("A", 'D'), keyed("B", 'Y')]);
    a.drives = d_z_used;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::ConflictManual);
    let _ = a.update(Message::ConflictPick('V'));
    a.drives = d_v_used; // Windows took V.
    let _ = a.update(Message::PromptSubmit);
    assert!(
        a.pending.is_none() && matches!(conflict(&a), Some((0, true, c, true)) if c != Some('V'))
    );
    // Another configured disk now owns the next choice.
    let _ = a.update(Message::ConflictPick('U'));
    let mut other = a.store.profiles()[1].clone();
    other.letter = 'U';
    a.store.save(Some(1), other, None).unwrap();
    let before = file(&d);
    let _ = a.update(Message::PromptSubmit);
    assert!(a.pending.is_none() && conflict(&a).is_some_and(|c| c.3));
    assert_eq!(file(&d), before);
}

#[test]
fn without_free_letters_it_explains_and_mounts_nothing() {
    let (mut a, d) = app(&[saved("A", 'D')]);
    a.drives = every_letter_used;
    let before = file(&d);
    let _ = a.update(Message::Toggle(0));
    assert!(a.alternatives(0).is_empty());
    let _ = a.view(); // the explanation builds
    for step in [
        Message::ConflictAuto,
        Message::ConflictManual,
        Message::PromptSubmit,
    ] {
        let _ = a.update(step);
        assert_eq!(conflict(&a), Some((0, false, None, true)));
        assert!(a.pending.is_none());
    }
    assert_eq!(file(&d), before);
}

#[test]
fn the_temporary_letter_is_shown_reserved_and_never_a_pending_change() {
    let (mut a, _d) = app(&[keyed("A", 'D'), saved("B", 'Q')]);
    a.drives = d_used;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::ConflictAuto);
    let _ = a.update(Message::PromptSubmit);
    assert_eq!(mounting_letter(&a), 'Z');
    let _ = a.update(mounted(0));
    assert_eq!(a.mounted_profile(0).map(|p| p.letter), Some('Z'));
    let note = &a.notice.as_ref().unwrap().text;
    assert!(note.contains("(Z:)") && note.contains("temporary") && note.contains("D:"));
    assert!(
        !a.free_letters(Some(1)).contains(&'Z'),
        "reserved until released"
    );
    assert_eq!(a.snapshot().unmount, vec![(0, "A (Z:)".to_string())]);
    let _ = a.update(Message::Edit(0));
    assert!(matches!(&a.panel, Panel::Edit { form, .. } if form.letter == Some('D')));
    assert!(!a.has_pending_changes(0));
    let _ = a.update(Message::Text(Field::Host, "otro.local".into()));
    let _ = a.update(Message::Submit);
    assert!(a.has_pending_changes(0));
    assert_eq!(a.store.profiles()[0].letter, 'D');
}

#[test]
fn d_returns_for_the_next_mount_and_when_it_frees_up_during_the_question() {
    let (mut a, _d) = app(&[saved("A", 'D')]);
    a.drives = d_used;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::ConflictAuto);
    let _ = a.update(mounted(0));
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    assert!(a.free_letters(None).contains(&'Z'), "released");
    a.drives = no_drives;
    let _ = a.update(Message::Toggle(0));
    assert_eq!(mounting_letter(&a), 'D');
    // Busy again, then free before the answer: Autoasignar goes back to D.
    let _ = a.update(Message::Finished(0, Outcome::Failed("no".into())));
    a.drives = d_used;
    let _ = a.update(Message::Toggle(0));
    assert!(conflict(&a).is_some());
    a.drives = no_drives;
    let _ = a.update(Message::ConflictAuto);
    assert_eq!(mounting_letter(&a), 'D');
}

#[test]
fn losing_the_letter_after_the_secret_or_trust_prompt_asks_again_without_mounting() {
    let (mut a, _d) = app(&[ask("A", 'D')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptInput(Secret::new("clave")));
    a.drives = d_used;
    let _ = a.update(Message::PromptSubmit);
    assert!(a.pending.is_none() && conflict(&a).is_some());
    let _ = a.update(Message::PromptCancel);
    a.drives = no_drives;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptInput(Secret::new("clave")));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(Message::Finished(0, Outcome::Trust("SHA256:x".into())));
    assert!(matches!(a.prompt, Some(Prompt::Trust { .. })));
    a.drives = d_used;
    let _ = a.update(Message::TrustAccept);
    assert!(a.pending.is_none() && conflict(&a).is_some());
}

#[test]
fn a_busy_letter_after_a_failed_attempt_is_found_by_occupancy_not_by_text() {
    let (mut a, _d) = app(&[saved("A", 'D')]);
    let _ = a.update(Message::Toggle(0));
    a.drives = d_used;
    let _ = a.update(Message::Finished(
        0,
        Outcome::Failed("cualquier texto".into()),
    ));
    assert!(matches!(a.slots[0], Slot::Idle) && conflict(&a).is_some());
    let _ = a.update(Message::PromptCancel);
    a.drives = no_drives;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::Finished(0, Outcome::Failed("denegado".into())));
    assert!(conflict(&a).is_none() && a.notice.as_ref().is_some_and(|n| n.error));
}

#[test]
fn reconnecting_a_configured_letter_now_in_use_asks_instead_of_mounting() {
    let (mut a, _d, lost) = linked(&[saved("A", 'P')], Teardown::Released);
    cut(&mut a, &lost);
    let _ = a.update(Message::Reconnect(0));
    yes(&mut a);
    a.drives = || bit('P');
    let _ = a.update(Message::Reconnected(0, Teardown::Released));
    assert!(a.pending.is_none() && conflict(&a).is_some());
}

#[test]
fn a_stale_tray_mount_asks_about_the_letter_and_brings_the_window_forward() {
    let (mut a, _d) = app(&[saved("A", 'P')]);
    a.drives = || bit('P');
    a.hidden = true;
    tray(&mut a, Action::Mount(0));
    assert!(a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
    assert!(conflict(&a).is_some() && !a.hidden);
    let _ = a.update(Message::PromptCancel);
    a.drives = no_drives;
    tray(&mut a, Action::Mount(0));
    assert!(is_pending_mount(&a));
    // Never the opposite action: a mounted disk ignores a stale Montar.
    let _ = a.update(mounted(0));
    tray(&mut a, Action::Mount(0));
    assert!(a.prompt.is_none() && guards_kept(&a));
}

#[test]
fn creating_validates_the_choice_and_the_submit_again() {
    let (mut a, _d) = app(&[keyed("A", 'Q')]);
    a.drives = || bit('Z');
    let _ = a.update(Message::Create);
    assert!(matches!(&a.panel, Panel::Edit { form, .. } if form.letter == Some('Y')));
    let _ = a.update(Message::Letter('Z'));
    assert!(
        matches!(&a.panel, Panel::Edit { form, error: Some(_), .. } if form.letter == Some('Y'))
    );
    let _ = a.update(Message::Letter('X'));
    let _ = a.update(Message::Text(Field::Name, "B".into()));
    let _ = a.update(Message::Text(Field::Host, "h.local".into()));
    let _ = a.update(Message::Text(Field::User, "dev".into()));
    a.drives = || bit('X');
    let _ = a.update(Message::Submit);
    assert_eq!(a.store.profiles().len(), 1);
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. } if e.contains("letter")));
}

#[test]
fn an_externally_taken_preferred_letter_stays_until_the_user_changes_it() {
    let (mut a, _d) = app(&[keyed("A", 'D')]);
    a.drives = d_used;
    let _ = a.update(Message::Edit(0));
    assert!(a.letter_choices(Some(0)).contains(&'D'));
    assert_eq!(a.unavailable_preferred(), Some('D'));
    let _ = a.update(Message::Text(Field::Host, "otro.local".into()));
    let _ = a.update(Message::Submit);
    let saved = &a.store.profiles()[0];
    assert_eq!((saved.letter, saved.host.as_str()), ('D', "otro.local"));
    assert!(a.notice.as_ref().is_some_and(|n| !n.error));
    // Changing it is explicit, and the new letter is checked again when saving.
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Letter('Z'));
    assert_eq!(a.unavailable_preferred(), None);
    a.drives = d_z_used;
    let _ = a.update(Message::Submit);
    assert_eq!(a.store.profiles()[0].letter, 'D');
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. } if e.contains("letter")));
}

#[test]
fn a_disks_own_mount_is_not_an_external_collision() {
    let (mut a, _d) = app(&[keyed("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(mounted(0));
    a.drives = || bit('P'); // Windows shows the mount itself.
    let _ = a.update(Message::Edit(0));
    assert!(a.free_letters(Some(0)).contains(&'P') && !a.free_letters(None).contains(&'P'));
    assert_eq!(a.unavailable_preferred(), None);
    let _ = a.update(Message::Text(Field::Host, "otro.local".into()));
    let _ = a.update(Message::Submit);
    assert!(matches!(a.panel, Panel::Empty) && a.selected.is_none());
    assert_eq!(a.store.profiles()[0].letter, 'P');
    assert_eq!(a.store.profiles()[0].host, "otro.local");
}

#[test]
fn an_in_flight_mount_does_not_excuse_a_letter_windows_now_uses() {
    let (mut a, d) = app(&[keyed("A", 'D')]);
    a.drives = d_used;
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::ConflictAuto);
    let _ = a.update(Message::PromptSubmit);
    assert_eq!(mounting_letter(&a), 'Z');
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Letter('Z'));
    let before = file(&d);
    a.drives = d_z_used; // Windows shows Z: the attempt is not an established mapping.
    let _ = a.update(Message::Submit);
    assert_eq!(file(&d), before);
    assert_eq!(a.store.profiles()[0].letter, 'D');
    assert!(matches!(&a.panel, Panel::Edit { error: Some(e), .. }
        if e == "Drive letter Z: is no longer available. Choose another letter."));
    assert_eq!(mounting_letter(&a), 'Z');
}

// ---- Theme: preference, persistence, switching, contrast ----

fn scratch() -> Dir {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "netdisk-theme-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).unwrap();
    Dir(dir)
}

fn themed(pref: &Preference, profiles: &[String]) -> (App, Dir) {
    let (a, d) = app(profiles);
    (a.with_theme(pref.clone()), d)
}

#[test]
fn the_default_theme_is_dark_and_reading_never_writes() {
    let d = scratch();
    let file = d.0.join("NetDisk").join("theme");
    assert_eq!(Mode::default(), Mode::Dark);
    assert_eq!(Preference::at(file.clone()).load(), Mode::Dark);
    assert!(
        !d.0.join("NetDisk").exists(),
        "loading must not create anything"
    );
    let (a, _d) = themed(&Preference::at(file), &[]);
    assert_eq!(a.mode, Mode::Dark);
    assert!(!d.0.join("NetDisk").exists(), "launching must not write");
}

#[test]
fn only_light_or_dark_is_accepted_from_the_file() {
    let d = scratch();
    let file = d.0.join("theme");
    let pref = Preference::at(file.clone());
    for (text, want) in [
        ("light", Mode::Light),
        ("light\r\n", Mode::Light),
        ("dark", Mode::Dark),
        (" dark ", Mode::Dark),
        ("", Mode::Dark),
        ("Light", Mode::Dark),
        ("blue", Mode::Dark),
        ("light and a very long tail that is not a theme", Mode::Dark),
    ] {
        fs::write(&file, text).unwrap();
        assert_eq!(pref.load(), want, "{text:?}");
    }
    fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(pref.load(), Mode::Dark);
}

#[test]
fn the_choice_is_remembered_in_its_own_small_file() {
    let d = scratch();
    let base = d.0.join("Local");
    let pref = Preference::in_local_app_data(Some(base.clone().into_os_string()));
    pref.save(Mode::Light, Language::English).unwrap();
    let file = base.join("NetDisk").join("theme");
    assert_eq!(fs::read_to_string(&file).unwrap(), "light");
    assert_eq!(pref.load(), Mode::Light);
    pref.save(Mode::Dark, Language::English).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "dark");
    assert_eq!(pref.load(), Mode::Dark);
    let names: Vec<_> = fs::read_dir(base.join("NetDisk")).unwrap().collect();
    assert_eq!(names.len(), 1, "only the theme file is written");
}

#[test]
fn switching_theme_updates_the_view_remembers_it_and_leaves_disks_alone() {
    let d = scratch();
    let pref = Preference::at(d.0.join("theme"));
    let (mut a, store_dir) = themed(&pref, &[ask("Uno", 'P')]);
    let disks = fs::read(store_dir.0.join("discos.json")).unwrap();
    let _ = a.update(Message::SetTheme(Mode::Light));
    assert_eq!(a.mode, Mode::Light);
    assert!(a.notice.is_none());
    assert_eq!(pref.load(), Mode::Light);
    let _ = a.update(Message::SetTheme(Mode::Light));
    assert_eq!(pref.load(), Mode::Light);
    // A later launch starts with the remembered theme.
    let (b, _d2) = themed(&pref, &[]);
    assert_eq!(b.mode, Mode::Light);
    let _ = a.update(Message::SetTheme(Mode::Dark));
    assert_eq!((a.mode, pref.load()), (Mode::Dark, Mode::Dark));
    assert_eq!(fs::read(store_dir.0.join("discos.json")).unwrap(), disks);
    assert!(matches!(a.slots[0], Slot::Idle) && a.pending.is_none() && a.prompt.is_none());
}

#[test]
fn an_unavailable_settings_folder_keeps_the_switch_and_explains_it() {
    for pref in [
        Preference::unavailable(),
        Preference::in_local_app_data(None),
        Preference::in_local_app_data(Some("relativa".into())),
    ] {
        let (mut a, _d) = themed(&pref, &[]);
        let _ = a.update(Message::SetTheme(Mode::Light));
        assert_eq!(a.mode, Mode::Light);
        let n = a.notice.as_ref().expect("the user is told");
        assert!(!n.error && n.text.contains("theme"), "{}", n.text);
        assert_eq!(pref.load(), Mode::Dark);
    }
    // A file where the folder should be cannot be created.
    let d = scratch();
    fs::write(d.0.join("NetDisk"), "x").unwrap();
    let pref = Preference::in_local_app_data(Some(d.0.clone().into_os_string()));
    let (mut a, _d) = themed(&pref, &[]);
    let _ = a.update(Message::SetTheme(Mode::Light));
    assert_eq!(a.mode, Mode::Light);
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| n.text.contains("Could not remember the theme"))
    );
}

#[test]
fn a_failed_save_does_not_replace_shutdown_warnings() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    a = a.with_theme(Preference::unavailable());
    quit(&mut a);
    assert!(a.closing);
    let before = a.notice.as_ref().map(|n| n.text.clone());
    let _ = a.update(Message::SetTheme(Mode::Light));
    assert_eq!(a.mode, Mode::Light);
    assert_eq!(a.notice.as_ref().map(|n| n.text.clone()), before);
}

#[test]
fn every_screen_builds_in_both_themes() {
    for mode in [Mode::Light, Mode::Dark] {
        let (mut a, _d) = themed(&Preference::unavailable(), &[ask("Uno", 'P')]);
        let _ = a.update(Message::SetTheme(mode));
        let _ = a.view();
        let _ = a.update(Message::Toggle(0));
        assert!(a.prompt.is_some());
        let _ = a.view();
        let _ = a.theme();
        let (mut e, _d) = themed(&Preference::unavailable(), &[]);
        let _ = e.update(Message::SetTheme(mode));
        let _ = e.view();
        let _ = e.update(Message::Create);
        let _ = e.view();
    }
}

fn luminance(c: iced::Color) -> f32 {
    let f = |v: f32| {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
}

fn contrast(a: iced::Color, b: iced::Color) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn pairs(p: &Pal) -> Vec<(&'static str, iced::Color, iced::Color, f32)> {
    vec![
        ("ink/bg", p.ink, p.bg, 7.0),
        ("ink/panel", p.ink, p.panel, 7.0),
        ("ink/soft", p.ink, p.soft, 7.0),
        ("ink/danger_bg", p.ink, p.danger_bg, 7.0),
        ("sub/bg", p.sub, p.bg, 4.5),
        ("sub/panel", p.sub, p.panel, 4.5),
        ("sub/raised", p.sub, p.raised, 4.5),
        ("on_primary/primary", p.on_primary, p.primary, 7.0),
        ("on_primary/hover", p.on_primary, p.primary_hover, 4.5),
        ("accent_text/soft", p.accent_text, p.soft, 4.5),
        ("accent_text/panel", p.accent_text, p.panel, 4.5),
        ("ok/ok_bg", p.ok, p.ok_bg, 4.5),
        ("ok/panel", p.ok, p.panel, 4.5),
        ("warn/warn_bg", p.warn, p.warn_bg, 4.5),
        ("warn/panel", p.warn, p.panel, 4.5),
        ("danger/danger_bg", p.danger, p.danger_bg, 4.5),
        ("danger/panel", p.danger, p.panel, 4.5),
        ("border/panel", p.border, p.panel, 3.0),
        ("border/bg", p.border, p.bg, 3.0),
        ("accent/panel", p.accent, p.panel, 3.0),
        ("accent/bg", p.accent, p.bg, 3.0),
    ]
}

#[test]
fn both_palettes_keep_text_and_controls_readable() {
    for (name, mode) in [("light", Mode::Light), ("dark", Mode::Dark)] {
        for (pair, fg, bg, min) in pairs(&mode.palette()) {
            let got = contrast(fg, bg);
            assert!(got >= min, "{name} {pair}: {got:.2} < {min}");
        }
    }
}

#[test]
fn the_themes_have_the_designed_identity() {
    let (dark, light) = (theme::DARK, theme::LIGHT);
    assert_eq!(dark.bg, iced::color!(0x111021));
    assert_eq!(
        (dark.primary, dark.ok),
        (iced::color!(0xb4ff41), iced::color!(0xb4ff41))
    );
    assert!(luminance(dark.bg) < 0.02 && luminance(light.bg) > 0.8);
    assert!(luminance(dark.ink) > 0.5 && luminance(light.ink) < 0.05);
    let (a, _d) = app(&[]);
    assert_eq!(a.theme().palette().background, dark.bg);
    let (mut l, _d) = themed(&Preference::unavailable(), &[]);
    let _ = l.update(Message::SetTheme(Mode::Light));
    assert_eq!(l.theme().palette().background, light.bg);
}

// ---- Language: preference, persistence, switching, tray, both locales ----

fn spanish(profiles: &[String]) -> (App, Dir) {
    let (mut a, d) = app(profiles);
    a.lang = Language::Spanish;
    (a, d)
}

fn lingual(pref: &language::Preference, profiles: &[String]) -> (App, Dir) {
    let (a, d) = app(profiles);
    (a.with_language(pref.clone()), d)
}

#[test]
fn english_is_the_default_and_reading_the_language_never_writes() {
    let d = scratch();
    let file = d.0.join("NetDisk").join("language");
    assert_eq!(
        language::Preference::at(file.clone()).load(),
        Language::English
    );
    assert_eq!(
        language::Preference::unavailable().load(),
        Language::English
    );
    assert!(
        !d.0.join("NetDisk").exists(),
        "loading must not create anything"
    );
    let (a, _d) = lingual(&language::Preference::at(file), &[]);
    assert_eq!(a.lang, Language::English);
    assert!(!d.0.join("NetDisk").exists(), "launching must not write");
}

#[test]
fn only_en_or_es_is_accepted_from_the_language_file() {
    let d = scratch();
    let file = d.0.join("language");
    let pref = language::Preference::at(file.clone());
    for (text, want) in [
        ("es", Language::Spanish),
        ("es\r\n", Language::Spanish),
        (" en ", Language::English),
        ("", Language::English),
        ("ES", Language::English),
        ("spanish", Language::English),
        (
            "es and a very long tail that is not a language",
            Language::English,
        ),
    ] {
        fs::write(&file, text).unwrap();
        assert_eq!(pref.load(), want, "{text:?}");
    }
    fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(pref.load(), Language::English);
}

#[test]
fn the_language_is_remembered_in_its_own_file_apart_from_the_theme() {
    let d = scratch();
    let base = d.0.join("Local");
    let base = Some(base.into_os_string());
    let pref = language::Preference::in_local_app_data(base.clone());
    pref.save(Language::Spanish).unwrap();
    let dir = d.0.join("Local").join("NetDisk");
    assert_eq!(fs::read_to_string(dir.join("language")).unwrap(), "es");
    assert_eq!(pref.load(), Language::Spanish);
    Preference::in_local_app_data(base)
        .save(Mode::Light, Language::English)
        .unwrap();
    assert_eq!(fs::read_to_string(dir.join("theme")).unwrap(), "light");
    assert_eq!(fs::read_to_string(dir.join("language")).unwrap(), "es");
    pref.save(Language::English).unwrap();
    assert_eq!(fs::read_to_string(dir.join("language")).unwrap(), "en");
    assert_eq!(fs::read_to_string(dir.join("theme")).unwrap(), "light");
}

static PUBLISHED: AtomicUsize = AtomicUsize::new(0);
fn published(lang: Language) {
    PUBLISHED.store(1 + (lang == Language::Spanish) as usize, Ordering::SeqCst);
}

#[test]
fn switching_language_shows_it_tells_the_backend_remembers_it_and_leaves_disks_alone() {
    let d = scratch();
    let file = d.0.join("NetDisk").join("language");
    let pref = language::Preference::at(file.clone());
    let (mut a, store_dir) = lingual(&pref, &[ask("Uno", 'P')]);
    a.publish_language = published;
    let disks = fs::read(store_dir.0.join("discos.json")).unwrap();
    let _ = a.update(Message::SetLanguage(Language::English));
    assert_eq!(PUBLISHED.load(Ordering::SeqCst), 0, "no change, no effect");
    assert!(!file.exists());
    let _ = a.update(Message::SetLanguage(Language::Spanish));
    assert_eq!(a.lang, Language::Spanish);
    assert_eq!(PUBLISHED.load(Ordering::SeqCst), 2);
    assert!(a.notice.is_none());
    assert_eq!(pref.load(), Language::Spanish);
    // A later launch starts with the remembered language.
    let (b, _d2) = lingual(&pref, &[]);
    assert_eq!(b.lang, Language::Spanish);
    let _ = a.update(Message::SetLanguage(Language::English));
    assert_eq!(
        (a.lang, pref.load()),
        (Language::English, Language::English)
    );
    assert_eq!(PUBLISHED.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read(store_dir.0.join("discos.json")).unwrap(), disks);
    assert!(matches!(a.slots[0], Slot::Idle) && a.pending.is_none() && a.prompt.is_none());
    assert_eq!(a.mode, Mode::Dark, "the theme is independent");
}

#[test]
fn an_unavailable_settings_folder_keeps_the_language_switch_and_explains_it_in_the_new_language() {
    let (mut a, _d) = lingual(&language::Preference::unavailable(), &[]);
    let _ = a.update(Message::SetLanguage(Language::Spanish));
    assert_eq!(a.lang, Language::Spanish);
    let n = a.notice.as_ref().expect("the user is told");
    assert!(
        !n.error && n.text.contains("el idioma no se recordará"),
        "{}",
        n.text
    );
    let _ = a.update(Message::SetLanguage(Language::English));
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.text.contains("the language will not be remembered"),
        "{}",
        n.text
    );
}

#[test]
fn a_failed_language_save_does_not_replace_shutdown_warnings() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    quit(&mut a);
    assert!(a.closing);
    let before = a.notice.as_ref().map(|n| n.text.clone());
    let _ = a.update(Message::SetLanguage(Language::Spanish));
    assert_eq!(a.lang, Language::Spanish);
    assert_eq!(a.notice.as_ref().map(|n| n.text.clone()), before);
}

#[test]
fn spanish_fixtures_keep_the_current_spanish_texts() {
    let (mut a, _d) = spanish(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(mounted(0));
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| n.text == "A (P:) · Montado")
    );
    let _ = a.update(Message::Toggle(0));
    yes(&mut a);
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("x".into())));
    let n = a.notice.as_ref().unwrap();
    assert!(
        n.error && n.text.contains("Desmontado, pero no se puede garantizar"),
        "{}",
        n.text
    );

    assert!(no_letters(Language::Spanish).starts_with("No quedan letras libres"));
    assert!(no_letters(Language::English).starts_with("No free letters are left"));
}

#[test]
fn spanish_form_errors_use_the_explicit_language() {
    let mut f = Form::new(&['Z']);
    (f.name, f.host, f.user, f.method) = ("a".into(), "h".into(), "u".into(), Method::Key);
    assert_eq!(
        f.submit(Language::Spanish).unwrap_err(),
        "Selecciona una clave privada."
    );
    f.method = Method::Password;
    f.port = "70000".into();
    assert_eq!(
        f.submit(Language::Spanish).unwrap_err(),
        "Comprueba el servidor y el puerto SSH."
    );
    f.port = "22".into();
    f.letter = None;
    assert_eq!(
        f.submit(Language::Spanish).unwrap_err(),
        "Selecciona una letra de unidad."
    );
}

#[test]
fn the_snapshot_carries_the_language_and_changing_it_republishes_without_changing_actions() {
    let (mut a, _d) = app(&[saved("A", 'P'), saved("B", 'Q')]);
    let english = a.snapshot();
    assert_eq!(english.language, Language::English);
    let _ = a.update(Message::SetLanguage(Language::Spanish));
    let spanish = a.snapshot();
    assert_eq!(spanish.language, Language::Spanish);
    assert_eq!(a.published.as_ref(), Some(&spanish));
    assert_ne!(english, spanish);
    assert_eq!(
        (&english.mount, &english.unmount),
        (&spanish.mount, &spanish.unmount)
    );
    // A stale choice made in either language is still checked and never reversed.
    let _ = a.update(Message::Tray(Action::Unmount(0)));
    assert!(a.prompt.is_none() && matches!(a.slots[0], Slot::Idle));
    let _ = a.update(Message::Tray(Action::Mount(0)));
    assert_eq!(pending_mount(&a).0.letter, 'P');
}

#[test]
fn a_busy_snapshot_still_names_the_language() {
    let (mut a, _d) = spanish(&[saved("A", 'P')]);
    let _ = a.update(Message::Toggle(0));
    let s = a.snapshot();
    assert!(!s.can_quit && s.mount.is_empty());
    assert_eq!(s.language, Language::Spanish);
}

#[test]
fn every_screen_builds_in_both_languages() {
    for lang in [Language::English, Language::Spanish] {
        let (mut a, _d) = app(&[ask("Uno", 'P'), keyed("Dos", 'Q'), saved("Tres", 'R')]);
        let _ = a.update(Message::SetLanguage(lang));
        let _ = a.view();
        let _ = a.update(Message::Toggle(0));
        let _ = a.view();
        let _ = a.update(Message::PromptCancel);
        let _ = a.update(Message::Toggle(1));
        let _ = a.view();
        let _ = a.update(Message::PromptCancel);
        let _ = a.update(Message::Edit(1));
        let _ = a.view();
        let _ = a.update(Message::Method(Method::Password));
        let _ = a.update(Message::SaveToggled(true));
        let _ = a.view();
        let _ = a.update(Message::Toggle(2));
        let _ = a.update(mounted(2));
        let _ = a.update(Message::Edit(2));
        let _ = a.view();
        let _ = a.update(Message::Toggle(2));
        let _ = a.view();
        let _ = a.update(Message::PromptCancel);
        let (mut e, _d) = app(&[]);
        let _ = e.update(Message::SetLanguage(lang));
        let _ = e.view();
        let _ = e.update(Message::Create);
        let _ = e.view();
    }
}

// ---- licenses window, empty state and card controls ----

#[test]
fn licenses_window_opens_and_closes_with_button_and_escape() {
    let (mut a, _d) = app(&[]);
    assert!(!a.licenses);
    let _ = a.update(Message::Licenses);
    assert!(a.licenses);
    let _ = a.view(); // both palettes and languages build the window
    let _ = a.update(Message::Escape);
    assert!(!a.licenses);
    let _ = a.update(Message::Licenses);
    let _ = a.update(Message::LicensesClose);
    assert!(!a.licenses);
    for (mode, lang) in [
        (Mode::Light, Language::Spanish),
        (Mode::Dark, Language::English),
    ] {
        a.mode = mode;
        a.lang = lang;
        let _ = a.update(Message::Licenses);
        let _ = a.view();
        let _ = a.update(Message::LicensesClose);
    }
}

#[test]
fn licenses_escape_leaves_the_editor_and_the_notice_alone() {
    let (mut a, _d) = app(&[ask("A", 'E')]);
    let _ = a.update(Message::Edit(0));
    a.notice = Some(Notice {
        text: "kept".into(),
        error: true,
    });
    let _ = a.update(Message::Licenses);
    let _ = a.update(Message::Escape);
    assert!(!a.licenses && matches!(a.panel, Panel::Edit { .. }));
    assert_eq!(a.notice.as_ref().map(|n| n.text.as_str()), Some("kept"));
    let _ = a.update(Message::Escape); // now it is the editor's turn
    assert!(matches!(a.panel, Panel::Empty));
}

#[test]
fn licenses_never_replace_a_prompt_nor_start_a_mount() {
    let (mut a, _d) = app(&[ask("A", 'E')]);
    let _ = a.update(Message::Toggle(0));
    assert!(matches!(a.prompt, Some(Prompt::Secret { .. })));
    let _ = a.update(Message::Licenses);
    assert!(!a.licenses && matches!(a.prompt, Some(Prompt::Secret { .. })));
    assert!(a.pending.is_none());
    // A prompt that arrives over the open window is answered first by Escape.
    let _ = a.update(Message::PromptCancel);
    let _ = a.update(Message::Licenses);
    let _ = a.update(Message::Toggle(0));
    assert!(a.licenses && a.prompt.is_some());
    let _ = a.update(Message::Escape);
    assert!(a.licenses && a.prompt.is_none() && a.pending.is_none());
    assert!(matches!(a.slots[0], Slot::Idle));
    let _ = a.update(Message::Escape);
    assert!(!a.licenses);
}

#[test]
fn licenses_text_is_the_real_one() {
    use crate::view::licenses::*;
    assert!(GPL.trim_start().starts_with("GNU GENERAL PUBLIC LICENSE"));
    assert_eq!(
        WINFSP,
        "WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos"
    );
    assert_eq!(WINFSP_URL, "https://github.com/winfsp/winfsp");
    let lock = include_str!("../../../Cargo.lock").replace("\r\n", "\n");
    for (name, version, license) in CRATES {
        let entry = format!("name = \"{name}\"\nversion = \"{version}\"\n");
        assert!(
            lock.contains(&entry),
            "{name} {version} is not what Cargo.lock locks"
        );
        assert!(!license.is_empty());
    }
    let gpl = |n: &str| CRATES.iter().any(|c| c.0 == n && c.2 == "GPL-3.0");
    assert!(gpl("winfsp") && gpl("winfsp-sys"));
}

#[test]
fn first_run_shows_one_create_call_to_action() {
    let (mut a, _d) = app(&[]);
    assert!(a.first_run());
    let _ = a.view();
    let _ = a.update(Message::Create);
    assert!(!a.first_run() && matches!(a.panel, Panel::Edit { index: None, .. }));
    assert_eq!(layers(&a), 2, "the first editor is a modal");
    let _ = a.update(Message::Close); // cancel returns to the empty state
    assert!(a.first_run() && a.store.profiles().is_empty());
    fill(&mut a, "Primero", 'E');
    let _ = a.update(Message::Submit); // one submit creates it
    assert_eq!(a.store.profiles().len(), 1);
    assert!(!a.first_run());
    let (with, _d) = app(&[ask("A", 'E')]);
    assert!(!with.first_run());
}

#[test]
fn card_shows_only_name_and_address_with_remote_path() {
    use crate::view::identity;
    let p = stored(&ask("Datos", 'E'));
    assert_eq!(identity(&p), "dev@10.0.0.1:22/datos");
    let root = Profile {
        root: "/".into(),
        ..p.clone()
    };
    assert_eq!(identity(&root), "dev@10.0.0.1:22/");
    let bare = Profile {
        root: "x/y".into(),
        ..p
    };
    assert_eq!(identity(&bare), "dev@10.0.0.1:22/x/y");
}

#[test]
fn card_has_no_status_row_nor_auth_label_in_normal_states() {
    let (mut a, _d) = app(&[ask("A", 'E'), saved("B", 'F'), keyed("C", 'G')]);
    for lang in [Language::English, Language::Spanish] {
        a.lang = lang;
        for i in 0..3 {
            assert!(a.status_note(i).is_none(), "idle disk {i} shows a row");
        }
        let profile = a.store.profiles()[0].clone();
        a.slots[0] = Slot::Mounted {
            profile,
            preferred: 'E',
            guard: Some(Box::new(Ends(Teardown::Released))),
        };
        assert!(a.status_note(0).is_none());
        let _ = a.view();
    }
}

#[test]
fn card_keeps_every_exceptional_state_visible_in_both_languages() {
    let (mut a, _d) = app(&[ask("A", 'E')]);
    let profile = a.store.profiles()[0].clone();
    let auth = ["password", "contraseña", "private key", "clave privada"];
    let mut seen = Vec::new();
    for lang in [Language::English, Language::Spanish] {
        a.lang = lang;
        let temporary = Profile {
            letter: 'H',
            ..profile.clone()
        };
        a.slots[0] = Slot::Mounted {
            profile: temporary,
            preferred: 'E',
            guard: Some(Box::new(Ends(Teardown::Released))),
        };
        let (note, tone) = a.status_note(0).expect("temporary letter");
        assert!(note.contains('H') && note.contains('E'));
        seen.push(note);
        assert_eq!(tone, crate::style::Tone::On);
        a.slots[0] = Slot::Lost {
            profile: profile.clone(),
            preferred: 'E',
            guard: None,
            warning: None,
        };
        assert_eq!(a.status_note(0).unwrap().1, crate::style::Tone::Warn);
        seen.push(a.status_note(0).unwrap().0);
        a.slots[0] = Slot::Lost {
            profile: profile.clone(),
            preferred: 'E',
            guard: None,
            warning: Some("w".into()),
        };
        assert_eq!(a.status_note(0).unwrap().1, crate::style::Tone::Danger);
        seen.push(a.status_note(0).unwrap().0);
        a.slots[0] = Slot::Unconfirmed {
            profile: profile.clone(),
        };
        assert_eq!(a.status_note(0).unwrap().1, crate::style::Tone::Warn);
        seen.push(a.status_note(0).unwrap().0);
        a.slots[0] = Slot::Idle;
        a.pending = Some(Pending {
            index: 0,
            op: Op::Unmount,
        });
        seen.push(a.status_note(0).unwrap().0);
        a.pending = None;
        let _ = a.view();
        for note in seen.drain(..) {
            assert!(
                !auth.iter().any(|w| note.to_lowercase().contains(w)),
                "{note}"
            );
        }
    }
}

#[test]
fn card_buttons_keep_the_old_safety_gating() {
    use crate::view::Toggle;
    let (mut a, _d) = app(&[ask("A", 'E')]);
    let profile = a.store.profiles()[0].clone();
    let c = a.controls(0);
    assert_eq!(
        (c.toggle, c.toggle_on, c.reconnect),
        (Toggle::Mount, true, None)
    );
    // A prompt or an operation in flight disables everything that mounts or unmounts.
    a.pending = Some(Pending {
        index: 0,
        op: Op::Unmount,
    });
    assert!(!a.controls(0).toggle_on);
    a.pending = None;
    a.slots[0] = Slot::Mounted {
        profile: profile.clone(),
        preferred: 'E',
        guard: Some(Box::new(Ends(Teardown::Released))),
    };
    let c = a.controls(0);
    assert_eq!((c.toggle, c.toggle_on), (Toggle::Unmount, true));
    a.slots[0] = Slot::Unconfirmed {
        profile: profile.clone(),
    };
    assert!(!a.controls(0).toggle_on);
    a.slots[0] = Slot::Lost {
        profile: profile.clone(),
        preferred: 'E',
        guard: None,
        warning: None,
    };
    let c = a.controls(0);
    assert_eq!(
        (c.toggle, c.reconnect, c.reconnect_on),
        (Toggle::Unmount, Some(false), true)
    );
    a.slots[0] = Slot::Lost {
        profile,
        preferred: 'E',
        guard: None,
        warning: Some("w".into()),
    };
    assert_eq!(a.controls(0).reconnect, Some(true));
    a.prompt = Some(Prompt::Release {
        purpose: Purpose::Unmount,
        disks: vec![0],
        asked: 0,
    });
    let c = a.controls(0);
    assert!(!c.toggle_on && !c.reconnect_on);
}

fn layers(a: &App) -> usize {
    a.view().as_widget().children().len()
}

#[test]
fn licenses_and_a_late_prompt_never_render_as_two_overlays() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    assert_eq!(layers(&a), 1);
    let _ = a.update(Message::Licenses);
    assert_eq!(layers(&a), 2);
    tray(&mut a, Action::Mount(0)); // a prompt arrives while licenses are open
    assert!(a.licenses && matches!(a.prompt, Some(Prompt::Secret { .. })));
    assert_eq!(layers(&a), 2, "prompt replaces the licenses overlay");
    let _ = a.update(Message::Escape); // the prompt answers first
    assert!(a.prompt.is_none() && a.licenses);
    assert_eq!(layers(&a), 2);
    let _ = a.update(Message::Escape); // then the licenses
    assert!(!a.licenses && a.pending.is_none() && matches!(a.slots[0], Slot::Idle));
}

/// A hidden app (tray ready) holding the given disks, none of them asked about yet.
fn hidden_app(profiles: &[String]) -> (App, Dir) {
    let (mut a, d) = mounted_app(profiles);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden);
    (a, d)
}

/// The ticket of the native confirmation in flight.
fn ticket(a: &App) -> u64 {
    a.native.expect("a native confirmation is in flight")
}

fn answer(a: &mut App, ticket: u64, disk: usize, yes: bool) {
    let _ = a.update(Message::Confirmed(ticket, disk, yes));
}

#[test]
fn hidden_tray_unmount_no_keeps_the_disk_and_the_window_hidden() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P'), saved("B", 'Q')]);
    tray(&mut a, Action::Unmount(1));
    assert!(a.hidden, "the dialog is native: the panel stays hidden");
    assert_eq!(asking(&a), Some((Purpose::Unmount, 1)));
    let t = ticket(&a);
    // A repeated menu choice while the dialog is open neither re-asks nor changes it.
    tray(&mut a, Action::Unmount(0));
    tray(&mut a, Action::Quit);
    assert_eq!(asking(&a), Some((Purpose::Unmount, 1)));
    assert_eq!(a.native, Some(t));
    answer(&mut a, t, 1, false);
    assert!(a.hidden && a.prompt.is_none() && a.native.is_none());
    assert!(
        guards_kept(&a)
            && a.pending.is_none()
            && a.notice.as_ref().is_none_or(|n| !n.error)
            && !a.closing
    );
}

#[test]
fn hidden_tray_unmount_yes_releases_only_that_disk_and_a_clean_end_stays_hidden() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P'), saved("B", 'Q')]);
    tray(&mut a, Action::Unmount(1));
    let t = ticket(&a);
    answer(&mut a, t, 1, true);
    assert!(a.hidden && a.prompt.is_none() && a.native.is_none());
    assert!(matches!(a.slots[1], Slot::Mounted { guard: None, .. }));
    assert!(guards_kept_for(&a, 0));
    assert!(matches!(&a.pending, Some(p) if p.index == 1 && matches!(p.op, Op::Unmount)));
    let _ = a.update(Message::Unmounted(1, Teardown::Released));
    assert!(a.hidden, "a clean unmount never restores the window");
    assert!(matches!(a.slots[1], Slot::Idle) && guards_kept_for(&a, 0));
    assert!(a.notice.as_ref().is_some_and(|n| !n.error));
}

#[test]
fn a_serious_failure_after_a_hidden_unmount_does_show_the_panel() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P')]);
    tray(&mut a, Action::Unmount(0));
    let t = ticket(&a);
    answer(&mut a, t, 0, true);
    assert!(a.hidden);
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
    assert!(!a.hidden, "the warning needs the panel");
    assert!(
        a.notice
            .as_ref()
            .is_some_and(|n| n.error && n.text.contains("(w)"))
    );
}

#[test]
fn stale_or_duplicated_native_replies_never_unmount_anything() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P'), saved("B", 'Q')]);
    // No dialog in flight: any reply is ignored.
    answer(&mut a, 1, 0, true);
    assert!(a.prompt.is_none() && a.pending.is_none() && guards_kept(&a));
    tray(&mut a, Action::Unmount(0));
    let old = ticket(&a);
    answer(&mut a, old, 0, false);
    tray(&mut a, Action::Unmount(1));
    let new = ticket(&a);
    assert_ne!(old, new);
    // The first dialog's late Yes (its answer arrived twice) must not touch disk 1 or 0.
    answer(&mut a, old, 0, true);
    answer(&mut a, old, 1, true);
    answer(&mut a, new, 0, true);
    assert_eq!(asking(&a), Some((Purpose::Unmount, 1)));
    assert!(a.pending.is_none() && guards_kept(&a) && a.native == Some(new));
    answer(&mut a, new, 1, true);
    assert!(matches!(a.slots[1], Slot::Mounted { guard: None, .. }) && guards_kept_for(&a, 0));
    // A duplicate of the accepted answer finds nothing to confirm.
    answer(&mut a, new, 1, true);
    assert!(guards_kept_for(&a, 0) && a.native.is_none());
}

#[test]
fn the_x_or_the_panel_answer_invalidates_the_native_dialog() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P')]);
    tray(&mut a, Action::Unmount(0));
    let t = ticket(&a);
    // The user opens the panel meanwhile and answers there: the dialog's Yes is stale.
    tray(&mut a, Action::Open);
    assert!(!a.hidden && asking(&a).is_some());
    let _ = a.update(Message::PromptCancel);
    answer(&mut a, t, 0, true);
    assert!(a.prompt.is_none() && a.pending.is_none() && guards_kept(&a));
    // The X dismisses the question: a late Yes releases nothing.
    let _ = a.update(Message::CloseRequest);
    tray(&mut a, Action::Unmount(0));
    let t = ticket(&a);
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden && a.prompt.is_none());
    answer(&mut a, t, 0, true);
    assert!(a.pending.is_none() && guards_kept(&a));
}

#[test]
fn hidden_tray_quit_asks_each_disk_in_turn_and_one_no_aborts_all() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P'), saved("B", 'Q'), saved("C", 'R')]);
    tray(&mut a, Action::Quit);
    assert!(a.hidden && !a.closing);
    assert_eq!(asking(&a), Some((Purpose::Quit, 0)));
    let first = ticket(&a);
    answer(&mut a, first, 0, true);
    assert_eq!(asking(&a), Some((Purpose::Quit, 1)), "one dialog per disk");
    let second = ticket(&a);
    assert_ne!(first, second);
    assert!(a.hidden && guards_kept(&a) && !a.closing);
    answer(&mut a, first, 1, true);
    assert_eq!(
        a.native,
        Some(second),
        "the previous disk's answer is stale"
    );
    answer(&mut a, second, 1, true);
    let third = ticket(&a);
    assert_eq!(asking(&a), Some((Purpose::Quit, 2)));
    answer(&mut a, third, 2, false);
    assert!(a.hidden && a.prompt.is_none() && a.native.is_none());
    assert!(
        guards_kept(&a)
            && !a.closing
            && a.pending.is_none()
            && a.notice.as_ref().is_none_or(|n| !n.error)
    );
}

#[test]
fn hidden_tray_quit_releases_only_after_every_disk_said_yes_without_showing() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P'), saved("B", 'Q')]);
    tray(&mut a, Action::Quit);
    let t = ticket(&a);
    answer(&mut a, t, 0, true);
    assert!(guards_kept(&a), "nothing is released before the last yes");
    let t = ticket(&a);
    answer(&mut a, t, 1, true);
    assert!(a.closing && a.hidden && a.native.is_none());
    assert!(
        a.slots
            .iter()
            .all(|s| matches!(s, Slot::Mounted { guard: None, .. }))
    );
    let _ = a.update(Message::Unmounted(0, Teardown::Released));
    let _ = a.update(Message::Unmounted(1, Teardown::Released));
    assert!(
        a.hidden && !a.closing,
        "a clean exit never restores the window"
    );
}

#[test]
fn hidden_tray_quit_with_a_warning_shows_the_panel() {
    let (mut a, _d) = hidden_app(&[saved("A", 'P')]);
    tray(&mut a, Action::Quit);
    let t = ticket(&a);
    answer(&mut a, t, 0, true);
    let _ = a.update(Message::Unmounted(0, Teardown::Warning("w".into())));
    assert!(!a.hidden && !a.closing);
}

#[test]
fn hidden_prompts_for_secrets_and_host_trust_still_use_the_panel() {
    let (mut a, _d) = app(&[ask("A", 'P')]);
    a.tray_ready = true;
    let _ = a.update(Message::CloseRequest);
    tray(&mut a, Action::Mount(0));
    assert!(!a.hidden && matches!(a.prompt, Some(Prompt::Secret { .. })));
    assert!(a.native.is_none());
    let _ = a.update(Message::PromptCancel);
    let _ = a.update(Message::CloseRequest);
    assert!(a.hidden);
    let _ = a.update(Message::Toggle(0));
    let _ = a.update(Message::PromptInput(Secret::new("x")));
    let _ = a.update(Message::PromptSubmit);
    let _ = a.update(Message::Finished(0, Outcome::Trust("SHA256:abc".into())));
    assert!(!a.hidden && matches!(a.prompt, Some(Prompt::Trust { .. })));
}

#[test]
fn a_visible_tray_unmount_keeps_the_iced_confirmation() {
    let (mut a, _d) = mounted_app(&[saved("A", 'P')]);
    tray(&mut a, Action::Unmount(0));
    assert!(!a.hidden && a.native.is_none());
    assert_eq!(asking(&a), Some((Purpose::Unmount, 0)));
    yes(&mut a);
    assert!(a.pending.is_some());
}

#[test]
fn the_native_question_names_the_disk_in_both_languages() {
    use crate::app::confirmation::Question;
    let q = Question::new(
        Language::English,
        Purpose::Quit,
        "netdisk-synthetic (Z:)",
        2,
        3,
    );
    assert_eq!(q.title, "NetDisk - Exit");
    assert!(
        q.text
            .contains("Unmount netdisk-synthetic (Z:) and exit NetDisk?")
    );
    assert!(q.text.contains("Disk 2 of 3"));
    let q = Question::new(
        Language::Spanish,
        Purpose::Unmount,
        "netdisk-synthetic (Z:)",
        1,
        1,
    );
    assert_eq!(q.title, "NetDisk - Desmontar");
    assert!(q.text.contains("¿Desmontar netdisk-synthetic (Z:)?"));
    assert!(!q.text.contains("Disco"));
}

/// Opt-in, interactive: shows the real native dialog with a synthetic label so a person or
/// script can answer it. Run with `--ignored`; the expected answer is No.
#[test]
#[ignore = "shows a real native dialog titled \"NetDisk - Unmount\"; answer No"]
fn native_confirmation_dialog_answers_no_when_declined() {
    use crate::app::confirmation::{Question, confirm};
    let q = Question::new(
        Language::English,
        Purpose::Unmount,
        "netdisk-synthetic (Z:)",
        1,
        1,
    );
    assert_eq!(q.title, "NetDisk - Unmount");
    assert!(!confirm(&q), "the dialog was not declined");
}

#[test]
fn a_duplicate_session_end_does_not_return_before_the_first_release_finishes() {
    use std::sync::mpsc;
    use std::time::Duration;

    static GATE: Mutex<Option<mpsc::Receiver<()>>> = Mutex::new(None);
    static RELEASED: AtomicBool = AtomicBool::new(false);
    struct Disk;
    impl Mount for Disk {
        fn release(self: Box<Self>) -> Teardown {
            let gate = GATE.lock().unwrap().take().unwrap();
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            RELEASED.store(true, Ordering::SeqCst);
            Teardown::Released
        }
    }

    let (open, gate) = mpsc::channel();
    *GATE.lock().unwrap() = Some(gate);
    let session = Session::default();
    let mounted = block_on(mount_off_ui(
        session.clone(),
        |_, _, _| Ok(Box::new(Disk)),
        stored(&saved("A", 'P')),
        None,
        None,
        Language::English,
    ));
    assert!(matches!(mounted, Outcome::Mounted(_)));
    let (s1, s2) = (session.clone(), session.clone());
    let first = thread::spawn(move || s1.end());
    while !session.ending() {
        thread::yield_now();
    }
    let second = thread::spawn(move || {
        s2.end();
        RELEASED.load(Ordering::SeqCst)
    });
    thread::sleep(Duration::from_millis(200));
    assert!(!second.is_finished() && !first.is_finished());
    open.send(()).unwrap();
    first.join().unwrap();
    assert!(
        second.join().unwrap(),
        "duplicate end() returned before release finished"
    );
}
