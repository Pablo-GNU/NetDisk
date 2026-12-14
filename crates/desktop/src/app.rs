//! Application state and its update loop. Native session end must also be able to
//! release mounts synchronously, without waiting for the iced event loop.

use crate::form::{Field, Form, LETTERS, Method};
use crate::language::{self, say};
use crate::theme::{Mode, Preference};
use crate::tray::{Action, Snapshot, Tray};
use iced::futures::channel::{mpsc::UnboundedReceiver, oneshot};
use iced::widget::text_input;
use iced::{Subscription, Task, keyboard, window};
use netdisk::locale::{self, Language};
use netdisk::profile::{Auth, Profile, Store};
use netdisk::remote::{Mount, MountError, MountFn, Teardown};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use zeroize::Zeroizing;

#[path = "confirmation.rs"]
pub(crate) mod confirmation;

pub const PROMPT_INPUT: &str = "prompt-input";
pub const NAME_INPUT: &str = "name-input";
/// Reading each mount's loss flag is an atomic load; this only bounds how stale it is.
const LINK_POLL: std::time::Duration = std::time::Duration::from_secs(2);

/// Text that must never reach logs: `Debug` prints nothing of it.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Zeroizing::new(text.into()))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Both Windows message threads can receive WM_ENDSESSION. Neither may return while
/// another thread is still releasing a drive, including a normal unmount in flight.
/// Keep weak references so the UI remains the sole owner during ordinary operation.
#[derive(Clone, Default)]
pub(crate) struct Session {
    ending: Arc<AtomicBool>,
    state: Arc<Mutex<SessionState>>,
}

#[derive(Default)]
struct SessionState {
    mounts: Vec<Weak<Mutex<Option<Box<dyn Mount>>>>>,
    exit: Option<oneshot::Sender<()>>,
}

struct Tracked(Arc<Mutex<Option<Box<dyn Mount>>>>);

impl Mount for Tracked {
    fn lost(&self) -> bool {
        self.0
            .try_lock()
            .is_ok_and(|guard| guard.as_ref().is_some_and(|m| m.lost()))
    }

    fn release(self: Box<Self>) -> Teardown {
        // Hold the lock through release (including the owner thread join), not just take().
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.take().map_or(Teardown::Released, |m| m.release())
    }
}

impl Session {
    /// Register before calling MountFn: shutdown must also cover a mount that has not
    /// reached its slot yet, even if its Finished message never reaches iced.
    fn mount(
        &self,
        make: impl FnOnce() -> Result<Box<dyn Mount>, MountError>,
    ) -> Result<Box<dyn Mount>, MountError> {
        if self.ending() {
            return Err(MountError::Failed(String::new()));
        }
        let tracked = Tracked(Arc::default());
        let mut guard = tracked.0.lock().unwrap();
        {
            // Recheck under the registration lock: shutdown may have begun in between.
            let mut state = self.state.lock().unwrap();
            if self.ending() {
                return Err(MountError::Failed(String::new()));
            }
            state.mounts.retain(|m| m.strong_count() != 0);
            state.mounts.push(Arc::downgrade(&tracked.0));
        }
        *guard = Some(make()?);
        drop(guard);
        Ok(Box::new(tracked))
    }

    pub(crate) fn listen(&self) -> Task<Message> {
        let (tx, rx) = oneshot::channel();
        self.state.lock().unwrap().exit = Some(tx);
        Task::perform(rx, |_| Message::EndSession)
    }

    pub(crate) fn ending(&self) -> bool {
        self.ending.load(Ordering::Acquire)
    }

    pub(crate) fn end(&self) {
        // App::update and reentrant window callbacks must never wait for the state lock.
        self.ending.store(true, Ordering::Release);
        let session = self.clone();
        match thread::Builder::new().spawn(move || session.release_all()) {
            Ok(worker) => crate::tray::wait_for_shutdown(worker),
            // Even if Windows cannot create a thread, don't abandon the drives.
            Err(_) => self.release_all(),
        }
    }

    fn release_all(&self) {
        let mut state = self.state.lock().unwrap();
        // As with explicit Quit, release in parallel so flush deadlines don't add up.
        // Keep the session locked until every worker finishes, even on duplicate requests.
        thread::scope(|scope| {
            let workers: Vec<_> = state
                .mounts
                .drain(..)
                .filter_map(|m| m.upgrade())
                .filter_map(|m| {
                    let disk = Tracked(m.clone());
                    match thread::Builder::new()
                        .spawn_scoped(scope, move || Box::new(disk).release())
                    {
                        Ok(worker) => Some(worker),
                        Err(_) => {
                            let _ = Box::new(Tracked(m)).release();
                            None
                        }
                    }
                })
                .collect();
            for worker in workers {
                let _ = worker.join();
            }
        });
        if let Some(exit) = state.exit.take() {
            let _ = exit.send(());
        }
    }
}

/// Mount guard in transit through a (cloneable) message; `take` moves it out once.
#[derive(Clone)]
pub struct Guard(Arc<Mutex<Option<Box<dyn Mount>>>>);

impl Guard {
    pub fn new(guard: Box<dyn Mount>) -> Self {
        Self(Arc::new(Mutex::new(Some(guard))))
    }

    fn take(&self) -> Option<Box<dyn Mount>> {
        self.0.lock().ok()?.take()
    }
}

#[derive(Clone)]
pub enum Outcome {
    Mounted(Guard),
    Trust(String),
    Failed(String),
}

impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mounted(_) => f.write_str("Mounted"),
            Self::Trust(fp) => write!(f, "Trust({fp})"),
            Self::Failed(m) => write!(f, "Failed({m})"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    Create,
    Edit(usize),
    Close,
    Text(Field, String),
    Letter(char),
    Method(Method),
    SaveToggled(bool),
    Password(Secret),
    PickKey,
    KeyPicked(Option<PathBuf>),
    Submit,
    Toggle(usize),
    PromptInput(Secret),
    PromptSubmit,
    PromptCancel,
    TrustAccept,
    ConflictAuto,
    ConflictManual,
    ConflictPick(char),
    Finished(usize, Outcome),
    Unmounted(usize, Teardown),
    /// Polls every mount's cheap connection-loss flag.
    Tick,
    /// Reconnect a drive whose connection was lost (or acknowledge its release warning).
    Reconnect(usize),
    /// The lost drive's old guard ended; only a clean release continues to a fresh mount.
    Reconnected(usize, Teardown),
    /// A mount nobody was waiting for ended; it never owned a slot.
    Orphan(Teardown),
    /// The window's X: hides the window to the notification area (or, without a
    /// working tray, asks to quit). It never releases anything by itself.
    CloseRequest,
    /// Windows has committed to ending the session, including Restart Manager shutdown.
    EndSession,
    /// "Sí" in the unmount confirmation for the disk being asked about.
    ConsentYes,
    /// The native dialog's answer: (ticket, disk asked about, yes). Only the dialog in
    /// flight for that very disk counts.
    Confirmed(u64, usize, bool),
    Tray(Action),
    /// The window was just shown again: change the background by an invisible step.
    Repaint,
    Dismiss,
    /// Header switch: show this theme and remember it.
    SetTheme(Mode),
    /// Header switch: show this language, tell the backend and remember it.
    SetLanguage(Language),
    Escape,
    Focus(bool),
    /// Header icon: open the licenses window (never over a prompt).
    Licenses,
    LicensesClose,
}

pub enum Slot {
    Idle,
    /// `profile` is what was mounted; later edits do not change it. `guard`
    /// is `None` only while unmounting.
    Mounted {
        profile: Profile,
        /// The letter saved when it was mounted; `profile.letter` is the one really mapped.
        preferred: char,
        guard: Option<Box<dyn Mount>>,
    },
    /// The release could not be confirmed: the drive may still be mapped, so
    /// its letter stays reserved and nothing is mounted or unmounted blindly.
    Unconfirmed {
        profile: Profile,
    },
    /// The connection died but the drive letter may still exist and the guard is still
    /// owned: the letter stays reserved until a release ends. `guard` is `None` only while
    /// releasing, or after a release that ended with `warning`, which must be acknowledged.
    Lost {
        profile: Profile,
        preferred: char,
        guard: Option<Box<dyn Mount>>,
        warning: Option<String>,
    },
}

impl Slot {
    pub(crate) fn claimed_letter(&self) -> Option<char> {
        match self {
            Slot::Mounted { profile, .. }
            | Slot::Unconfirmed { profile }
            | Slot::Lost { profile, .. } => Some(profile.letter),
            Slot::Idle => None,
        }
    }
}

pub enum Op {
    Mount {
        /// Carries the letter of this attempt, which may be a temporary alternative.
        profile: Profile,
        /// The saved letter when the attempt started.
        preferred: char,
        password: Option<Zeroizing<String>>,
        /// Accepted host-key fingerprint sent with this attempt (read by tests).
        #[cfg_attr(not(test), allow(dead_code))]
        fingerprint: Option<String>,
    },
    Unmount,
    /// Releasing the guard of a lost drive before a fresh mount.
    Reconnect,
}

pub struct Pending {
    pub index: usize,
    pub op: Op,
}

/// Why a mounted disk is about to be released; every one needs the user's consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Unmount,
    Reconnect,
    Quit,
}

pub enum Prompt {
    /// Asks about `disks[asked]`; nothing is released until every disk said yes.
    Release {
        purpose: Purpose,
        disks: Vec<usize>,
        asked: usize,
    },
    /// Password for `Auth::Ask`, optional passphrase for `Auth::Key`.
    Secret {
        index: usize,
        profile: Profile,
        input: Zeroizing<String>,
    },
    /// The configured letter is taken: asks how to mount this once.
    Conflict {
        index: usize,
        manual: bool,
        choice: Option<char>,
        error: Option<String>,
    },
    Trust {
        index: usize,
        profile: Profile,
        password: Option<Zeroizing<String>>,
        fingerprint: String,
    },
}

pub enum Panel {
    Empty,
    Edit {
        index: Option<usize>,
        form: Form,
        error: Option<String>,
    },
}

pub struct Notice {
    pub text: String,
    pub error: bool,
}

pub struct App {
    pub store: Store,
    mount: MountFn,
    pub(crate) session: Session,
    pub slots: Vec<Slot>,
    pub pending: Option<Pending>,
    pub prompt: Option<Prompt>,
    pub panel: Panel,
    /// The licenses window is open. Only a view: it never owns state a mount depends on.
    pub(crate) licenses: bool,
    pub selected: Option<usize>,
    pub notice: Option<Notice>,
    /// The window asked to close and mounts are still being released.
    pub(crate) closing: bool,
    /// A release during closing ended with a warning: stay open to show it.
    close_warned: bool,
    tray: Option<Tray>,
    /// The tray works, so the X may hide the window without stranding the app.
    pub(crate) tray_ready: bool,
    /// The window is hidden in the notification area.
    pub(crate) hidden: bool,
    /// Ticket of the native confirmation in flight for the current `Prompt::Release`.
    pub(crate) native: Option<u64>,
    native_seq: u64,
    /// Flips after each restore so the presenter sees a new background and repaints.
    pub(crate) repaint: bool,
    /// Counts error notices so a new one can bring a hidden window back.
    notice_seq: u64,
    /// Last snapshot given to the tray, to publish only changes.
    pub(crate) published: Option<Snapshot>,
    /// Windows' bitmap of letters in use (bit 0 is `A:`); tests supply their own.
    pub(crate) drives: fn() -> u32,
    pub(crate) mode: Mode,
    theme_file: Preference,
    /// Language every text of the panel, the tray and the notices is written in.
    pub(crate) lang: Language,
    language_file: language::Preference,
    /// Tells the backend which language to use; tests replace it so they never touch the global.
    pub(crate) publish_language: fn(Language),
}

impl App {
    pub fn new(store: Store, mount: MountFn) -> Self {
        let slots = store.profiles().iter().map(|_| Slot::Idle).collect();
        Self {
            store,
            mount,
            session: Session::default(),
            slots,
            pending: None,
            prompt: None,
            panel: Panel::Empty,
            licenses: false,
            selected: None,
            notice: None,
            closing: false,
            close_warned: false,
            tray: None,
            tray_ready: false,
            hidden: false,
            native: None,
            native_seq: 0,
            repaint: false,
            notice_seq: 0,
            published: None,
            drives: logical_drives,
            mode: Mode::default(),
            theme_file: Preference::unavailable(),
            lang: Language::default(),
            language_file: language::Preference::unavailable(),
            publish_language: locale::set_current,
        }
    }

    /// Starts with the remembered theme. Only reads: nothing is written until the user switches.
    pub(crate) fn with_theme(mut self, file: Preference) -> Self {
        self.mode = file.load();
        self.theme_file = file;
        self
    }

    /// Starts with the remembered language. Only reads: nothing is written until the user
    /// switches. The backend's language is set earlier, by `init_language`.
    pub(crate) fn with_language(mut self, file: language::Preference) -> Self {
        self.lang = file.load();
        self.language_file = file;
        self
    }

    pub fn theme(&self) -> iced::Theme {
        crate::style::theme(self.mode)
    }

    /// The theme's own colours, except that after every other restore the background is one
    /// float step higher: the same 8-bit colour, but unequal, so iced does not skip the frame
    /// that Windows lost while the window was hidden.
    pub fn appearance(&self, theme: &iced::Theme) -> iced::application::Appearance {
        let palette = theme.palette();
        let mut background_color = palette.background;
        if self.repaint {
            background_color.r = f32::from_bits(background_color.r.to_bits() + 1);
        }
        iced::application::Appearance {
            background_color,
            text_color: palette.text,
        }
    }

    /// Attaches the notification-area icon, or explains why the X will quit instead.
    pub(crate) fn with_tray(
        mut self,
        started: Result<(Tray, UnboundedReceiver<Action>), String>,
    ) -> (Self, Task<Message>) {
        match started {
            Ok((tray, actions)) => {
                self.tray = Some(tray);
                self.tray_ready = true;
                self.sync_tray();
                (self, Task::run(actions, Message::Tray))
            }
            Err(why) => {
                self.fail(say!(
                    self.lang,
                    "Could not create the notification area icon ({why}). Closing the window will exit NetDisk, asking for confirmation before unmounting.",
                    "No se pudo crear el icono de la bandeja del sistema ({why}). Cerrar la ventana saldrá de NetDisk, pidiendo confirmación antes de desmontar."
                ));
                (self, Task::none())
            }
        }
    }

    /// What the tray menu offers right now: only actions that can run.
    pub(crate) fn snapshot(&self) -> Snapshot {
        let idle = !self.closing && self.pending.is_none() && self.prompt.is_none();
        let label = |p: &Profile| format!("{} ({}:)", p.name, p.letter);
        let used = (self.drives)();
        let mut snapshot = Snapshot {
            has_mounts: (0..self.slots.len()).any(|i| self.holds_guard(i)),
            can_quit: idle,
            language: self.lang,
            ..Snapshot::default()
        };
        if !idle {
            return snapshot;
        }
        for (i, slot) in self.slots.iter().enumerate() {
            match slot {
                Slot::Idle => {
                    if let (Some(p), true) = (self.store.profiles().get(i), self.mountable(i, used))
                    {
                        snapshot.mount.push((i, label(p)));
                    }
                }
                // The letter shown is the mounted one, not whatever was edited since.
                Slot::Mounted {
                    profile,
                    guard: Some(_),
                    ..
                }
                | Slot::Lost {
                    profile,
                    guard: Some(_),
                    ..
                } => snapshot.unmount.push((i, label(profile))),
                _ => {}
            }
        }
        snapshot
    }

    fn sync_tray(&mut self) {
        let snapshot = self.snapshot();
        if self.published.as_ref() == Some(&snapshot) {
            return;
        }
        if let Some(tray) = &self.tray {
            tray.publish(snapshot.clone());
        }
        self.published = Some(snapshot);
    }

    /// An idle disk whose letter nobody holds. Advisory only: the mount itself, through
    /// WinFsp, stays the authority.
    fn mountable(&self, i: usize, used: u32) -> bool {
        let Some(p) = self.store.profiles().get(i) else {
            return false;
        };
        matches!(self.slots.get(i), Some(Slot::Idle)) && !self.taken(used, Some(i), p.letter)
    }

    /// Whether `letter` cannot be mapped for disk `index` (`None`: a new disk) right now:
    /// used by Windows, saved for another disk (mounted or not), mapped by another disk in
    /// any state, or claimed by another mount in flight. Only the disk's own established
    /// mapping is not a collision, though Windows shows it as used; its own attempt in
    /// flight proves nothing, so Windows' bit still counts.
    fn taken(&self, used: u32, index: Option<usize>, letter: char) -> bool {
        let other = |i: usize| Some(i) != index;
        let own =
            index.is_some_and(|i| self.slots.get(i).and_then(Slot::claimed_letter) == Some(letter));
        !letter.is_ascii_uppercase()
            || (used >> (letter as u32 - 'A' as u32) & 1 == 1 && !own)
            || (self.store.profiles().iter().enumerate())
                .any(|(i, p)| other(i) && p.letter == letter)
            || (self.slots.iter().enumerate())
                .any(|(i, s)| other(i) && s.claimed_letter() == Some(letter))
            || matches!(&self.pending, Some(Pending { index: p, op: Op::Mount { profile, .. } })
                if other(*p) && profile.letter == letter)
    }

    fn holds_guard(&self, i: usize) -> bool {
        matches!(
            self.slots.get(i),
            Some(Slot::Mounted { guard: Some(_), .. } | Slot::Lost { guard: Some(_), .. })
        )
    }

    /// The profile a disk was actually mounted with.
    pub(crate) fn mounted_profile(&self, i: usize) -> Option<&Profile> {
        match self.slots.get(i)? {
            Slot::Mounted { profile, .. } | Slot::Lost { profile, .. } => Some(profile),
            _ => None,
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            keyboard::on_key_press(|key, modifiers| match key.as_ref() {
                keyboard::Key::Named(keyboard::key::Named::Tab) => {
                    Some(Message::Focus(!modifiers.shift()))
                }
                keyboard::Key::Named(keyboard::key::Named::Escape) => Some(Message::Escape),
                _ => None,
            }),
            window::close_requests().map(|_| Message::CloseRequest),
            iced::time::every(LINK_POLL).map(|_| Message::Tick),
        ])
    }

    /// Letters nobody holds for disk `index` (`None`: a new disk).
    pub fn free_letters(&self, index: Option<usize>) -> Vec<char> {
        let used = (self.drives)();
        (LETTERS.chars())
            .filter(|&l| !self.taken(used, index, l))
            .collect()
    }

    /// Letters a conflicting disk may use for this mount only; its own preferred one is
    /// not an alternative.
    pub fn alternatives(&self, index: usize) -> Vec<char> {
        let preferred = self.store.profiles().get(index).map(|p| p.letter);
        (self.free_letters(Some(index)).into_iter())
            .filter(|&l| Some(l) != preferred)
            .collect()
    }

    /// What the editor may offer: the free letters plus the disk's own saved one, which
    /// stays selectable even while something else holds it.
    pub fn letter_choices(&self, index: Option<usize>) -> Vec<char> {
        let mut free = self.free_letters(index);
        if let Some(p) = index.and_then(|i| self.store.profiles().get(i))
            && !free.contains(&p.letter)
        {
            free.insert(0, p.letter);
        }
        free
    }

    /// The saved letter of the disk being edited when it is kept but taken right now.
    pub fn unavailable_preferred(&self) -> Option<char> {
        let Panel::Edit {
            index: Some(i),
            form,
            ..
        } = &self.panel
        else {
            return None;
        };
        let saved = self.store.profiles().get(*i)?.letter;
        (form.letter == Some(saved) && self.taken((self.drives)(), Some(*i), saved))
            .then_some(saved)
    }

    /// The saved profile differs from what is mounted right now; a temporary letter does not count.
    pub fn has_pending_changes(&self, index: usize) -> bool {
        matches!((&self.slots[index], self.store.profiles().get(index)),
            (Slot::Mounted { profile, preferred, .. }, Some(saved))
                if Profile { letter: *preferred, ..profile.clone() } != *saved)
    }
    fn open(&mut self, index: usize) {
        self.selected = Some(index);
        self.panel = Panel::Edit {
            index: Some(index),
            form: Form::from_profile(&self.store.profiles()[index]),
            error: None,
        };
    }

    fn close_editor(&mut self) {
        self.panel = Panel::Empty;
        self.selected = None;
    }

    fn info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: false,
        });
    }

    fn set_theme(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        // The switch always applies; if it cannot be remembered, say so, but never over
        // the notices that explain how a shutdown ended.
        if let Err(why) = self.theme_file.save(mode, self.lang)
            && !self.closing
        {
            self.info(why);
        }
    }

    fn set_language(&mut self, lang: Language) {
        if self.lang == lang {
            return;
        }
        self.lang = lang;
        (self.publish_language)(lang);
        // The switch always applies; if it cannot be remembered, say so, but never over
        // the notices that explain how a shutdown ended.
        if let Err(why) = self.language_file.save(lang)
            && !self.closing
        {
            self.info(why);
        }
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.notice_seq += 1;
        self.notice = Some(Notice {
            text: text.into(),
            error: true,
        });
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        if self.session.ending() && !matches!(message, Message::EndSession) {
            return Task::none();
        }
        let errors = self.notice_seq;
        let hiding = matches!(message, Message::CloseRequest);
        let task = self.step(message);
        self.sync_tray();
        // A hidden window comes back when it needs the user: a prompt or a new error.
        // Hiding on purpose never pops back up for the notice its own cancellation made.
        if self.hidden && !hiding && (self.needs_panel() || self.notice_seq != errors) {
            return Task::batch([task, self.show()]);
        }
        task
    }

    fn step(&mut self, message: Message) -> Task<Message> {
        // While closing, nothing may replace the notices about how mounts ended.
        if self.closing
            && matches!(
                message,
                Message::Create
                    | Message::Edit(_)
                    | Message::Submit
                    | Message::Toggle(_)
                    | Message::Reconnect(_)
                    | Message::Dismiss
            )
        {
            return Task::none();
        }
        if matches!(
            message,
            Message::Create
                | Message::Edit(_)
                | Message::Submit
                | Message::Toggle(_)
                | Message::Reconnect(_)
        ) {
            self.notice = None;
        }
        match message {
            Message::Create => return self.create(),
            Message::Edit(i) if i < self.slots.len() => {
                self.open(i);
                return text_input::focus(NAME_INPUT);
            }
            Message::Edit(_) => {}
            Message::Licenses => self.licenses |= self.prompt.is_none(),
            Message::LicensesClose => self.licenses = false,
            // A prompt answers Escape first; then the licenses window; then the editor.
            Message::Escape if self.prompt.is_none() && self.licenses => self.licenses = false,
            Message::Close | Message::Escape if self.prompt.is_none() => self.close_editor(),
            Message::Close | Message::Escape | Message::PromptCancel => self.cancel_prompt(),
            Message::Text(field, value) => self.edit(|f| match field {
                Field::Name => f.name = value,
                Field::Host => f.host = value,
                Field::Port => f.port = value,
                Field::User => f.user = value,
                Field::Root => f.root = value,
            }),
            Message::Letter(l) => self.pick_letter(l),
            Message::Method(m) => self.edit(|f| f.method = m),
            Message::SaveToggled(on) => self.edit(|f| f.save = on),
            Message::Password(s) => self.edit(|f| f.password = s.0),
            Message::PickKey => return Task::perform(pick_key(self.lang), Message::KeyPicked),
            Message::KeyPicked(path) => self.edit(|f| f.keyfile = path.or(f.keyfile.take())),
            Message::Submit => self.submit(),
            Message::Toggle(i) => return self.toggle(i),
            Message::PromptInput(s) => {
                if let Some(Prompt::Secret { input, .. }) = &mut self.prompt {
                    *input = s.0;
                }
            }
            Message::PromptSubmit => return self.submit_prompt(),
            Message::TrustAccept => return self.accept_trust(),
            Message::ConflictAuto => return self.resolve(None),
            Message::ConflictManual => self.conflict_manual(),
            Message::ConflictPick(l) => self.conflict_pick(l),
            Message::Finished(i, outcome) => {
                let task = self.finished(i, outcome);
                return if self.closing {
                    Task::batch([task, self.close_request()])
                } else {
                    task
                };
            }
            Message::Unmounted(i, teardown) => {
                self.unmounted(i, teardown);
                return self.settle();
            }
            Message::Tick => self.poll_links(),
            Message::Reconnect(i) => return self.reconnect(i),
            Message::Reconnected(i, teardown) => return self.reconnected(i, teardown),
            Message::Orphan(teardown) => self.orphan(teardown),
            Message::CloseRequest => return self.close_window(),
            Message::EndSession => {
                // The native handler already waited for every release. No warning, prompt
                // or stale native reply may keep the process alive or show the panel.
                self.closing = true;
                self.prompt = None;
                self.native = None;
                self.pending = None;
                self.slots.fill_with(|| Slot::Idle);
                return iced::exit();
            }
            Message::ConsentYes => return self.consent_yes(),
            Message::Confirmed(ticket, disk, yes) => return self.confirmed(ticket, disk, yes),
            Message::Tray(action) => return self.tray_action(action),
            Message::Repaint => self.repaint = !self.repaint,
            Message::Dismiss => self.notice = None,
            Message::SetTheme(mode) => self.set_theme(mode),
            Message::SetLanguage(lang) => self.set_language(lang),
            Message::Focus(next) => {
                return if next {
                    iced::widget::focus_next()
                } else {
                    iced::widget::focus_previous()
                };
            }
        }
        Task::none()
    }

    fn edit(&mut self, change: impl FnOnce(&mut Form)) {
        if let Panel::Edit { form, error, .. } = &mut self.panel {
            change(form);
            *error = None;
        }
    }

    /// A letter picked in the editor: only one that is still available is taken.
    fn pick_letter(&mut self, letter: char) {
        let Panel::Edit { index, .. } = &self.panel else {
            return;
        };
        if self.letter_choices(*index).contains(&letter) {
            return self.edit(|f| f.letter = Some(letter));
        }
        if let Panel::Edit { error, .. } = &mut self.panel {
            *error = Some(unavailable(self.lang, letter));
        }
    }

    fn create(&mut self) -> Task<Message> {
        let free = self.free_letters(None);
        if free.is_empty() {
            self.fail(
                self.lang
                    .pick(
                        "No drive letters are available.",
                        "No quedan letras de unidad disponibles.",
                    )
                    .to_owned(),
            );
            return Task::none();
        }
        self.selected = None;
        self.panel = Panel::Edit {
            index: None,
            form: Form::new(&free),
            error: None,
        };
        text_input::focus(NAME_INPUT)
    }

    fn submit(&mut self) {
        let Panel::Edit { index, form, .. } = &self.panel else {
            return;
        };
        let index = *index;
        // The list the user chose from may be stale: check the letter again.
        let choices = self.letter_choices(index);
        let lang = self.lang;
        let saved = form.submit(lang).and_then(|(profile, password)| {
            if !choices.contains(&profile.letter) {
                return Err(unavailable(lang, profile.letter));
            }
            self.store
                .save(index, profile, password.as_ref().map(|p| p.as_str()))
        });
        match saved {
            Ok(()) => {
                let i = index.unwrap_or(self.store.profiles().len() - 1);
                while self.slots.len() < self.store.profiles().len() {
                    self.slots.push(Slot::Idle);
                }
                self.close_editor();
                let name = self.store.profiles()[i].name.clone();
                if self.has_pending_changes(i) {
                    self.info(say!(
                        lang,
                        "{name} is still mounted with the previous configuration. Unmount it and mount it again to apply the changes.",
                        "{name} sigue montado con la configuración anterior. Desmóntalo y vuelve a montarlo para aplicar los cambios."
                    ));
                } else {
                    let done = if index.is_some() {
                        lang.pick("Changes saved", "Cambios guardados")
                    } else {
                        lang.pick("Disk created", "Disco creado")
                    };
                    self.info(format!("{name} · {done}"));
                }
            }
            Err(e) => {
                if let Panel::Edit { error, .. } = &mut self.panel {
                    *error = Some(e);
                }
            }
        }
    }

    fn toggle(&mut self, i: usize) -> Task<Message> {
        if self.pending.is_some()
            || self.prompt.is_some()
            || i >= self.slots.len()
            || matches!(self.slots[i], Slot::Unconfirmed { .. })
        {
            return Task::none();
        }
        if let Slot::Lost {
            guard: None,
            warning: Some(_),
            ..
        } = self.slots[i]
        {
            // Desmontar acknowledges the warning; nothing is mounted.
            self.slots[i] = Slot::Idle;
            return Task::none();
        }
        if self.holds_guard(i) {
            return self.ask_release(Purpose::Unmount, vec![i]);
        }
        let profile = self.store.profiles()[i].clone();
        // Ask about the letter before asking for any secret.
        if self.taken((self.drives)(), Some(i), profile.letter) {
            self.conflict(i, None);
            return Task::none();
        }
        self.begin(i, profile)
    }

    /// Continues a mount whose letter is settled: a saved password mounts, anything else asks.
    fn begin(&mut self, i: usize, profile: Profile) -> Task<Message> {
        if matches!(profile.auth, Auth::Saved(_)) {
            return self.start_mount(i, profile, None, None);
        }
        self.prompt = Some(Prompt::Secret {
            index: i,
            profile,
            input: Zeroizing::new(String::new()),
        });
        text_input::focus(PROMPT_INPUT)
    }

    /// Asks how to mount disk `i` this once. Nothing else is kept from the attempt, so a
    /// secret typed for it is never reused for another letter or an edited endpoint.
    fn conflict(&mut self, i: usize, error: Option<String>) {
        self.prompt = Some(Prompt::Conflict {
            index: i,
            manual: false,
            choice: None,
            error,
        });
    }

    fn conflict_manual(&mut self) {
        let Some(Prompt::Conflict { index, .. }) = &self.prompt else {
            return;
        };
        let choice = self.alternatives(*index).first().copied();
        let lang = self.lang;
        if let Some(Prompt::Conflict {
            manual,
            choice: chosen,
            error,
            ..
        }) = &mut self.prompt
        {
            *manual = choice.is_some();
            *chosen = choice;
            *error = choice.is_none().then(|| no_letters(lang).to_owned());
        }
    }

    fn conflict_pick(&mut self, letter: char) {
        let Some(Prompt::Conflict { index, .. }) = &self.prompt else {
            return;
        };
        let free = self.alternatives(*index).contains(&letter);
        let lang = self.lang;
        if let Some(Prompt::Conflict { choice, error, .. }) = &mut self.prompt {
            if free {
                *choice = Some(letter);
                *error = None;
            } else {
                *error = Some(unavailable(lang, letter));
            }
        }
    }

    /// Mounts with the saved letter if it is free again, else with the chosen alternative
    /// (the first one for Autoasignar). Everything is checked now, not when it was offered.
    fn resolve(&mut self, pick: Option<char>) -> Task<Message> {
        let Some(Prompt::Conflict { index, .. }) = &self.prompt else {
            return Task::none();
        };
        let i = *index;
        let mut profile = self.store.profiles()[i].clone();
        let free = self.alternatives(i);
        let letter = match pick {
            _ if pick.is_none() && !self.taken((self.drives)(), Some(i), profile.letter) => {
                profile.letter
            }
            Some(l) if free.contains(&l) => l,
            _ if pick.is_none() && !free.is_empty() => free[0],
            _ => {
                let lang = self.lang;
                let why =
                    pick.map_or_else(|| no_letters(lang).to_owned(), |l| unavailable(lang, l));
                self.prompt = Some(Prompt::Conflict {
                    index: i,
                    manual: pick.is_some(),
                    choice: pick.and(free.first().copied()),
                    error: Some(why),
                });
                return Task::none();
            }
        };
        self.prompt = None;
        profile.letter = letter;
        self.begin(i, profile)
    }

    fn submit_prompt(&mut self) -> Task<Message> {
        if let Some(Prompt::Conflict { choice, .. }) = &self.prompt {
            return self.resolve(*choice);
        }
        let (index, profile, input) = match self.prompt.take() {
            Some(Prompt::Secret {
                index,
                profile,
                input,
            }) => (index, profile, input),
            other => {
                self.prompt = other;
                return Task::none();
            }
        };
        if input.is_empty() && matches!(profile.auth, Auth::Ask) {
            self.prompt = Some(Prompt::Secret {
                index,
                profile,
                input,
            });
            return Task::none();
        }
        let password = (!input.is_empty()).then_some(input);
        self.start_mount(index, profile, password, None)
    }

    fn accept_trust(&mut self) -> Task<Message> {
        match self.prompt.take() {
            Some(Prompt::Trust {
                index,
                profile,
                password,
                fingerprint,
            }) => self.start_mount(index, profile, password, Some(fingerprint)),
            other => {
                self.prompt = other;
                Task::none()
            }
        }
    }

    fn cancel_prompt(&mut self) {
        self.native = None;
        match self.prompt.take() {
            Some(Prompt::Trust { .. }) => {
                self.fail(
                    self.lang
                        .pick(
                            "The disk was not mounted: the server fingerprint was not accepted.",
                            "No se montó el disco: la huella del servidor no fue aceptada.",
                        )
                        .to_owned(),
                );
            }
            Some(Prompt::Conflict { index, .. }) => {
                let name = self.store.profiles()[index].name.clone();
                self.info(say!(
                    self.lang,
                    "{name} · Not mounted. The saved letter has not changed.",
                    "{name} · No se montó. La letra guardada no ha cambiado."
                ));
            }
            _ => {}
        }
    }

    /// The one place that asks before releasing a mounted disk, whatever its origin.
    /// While the window is hidden the question is a native dialog, so the panel stays hidden.
    fn ask_release(&mut self, purpose: Purpose, disks: Vec<usize>) -> Task<Message> {
        if self.closing || self.pending.is_some() || self.prompt.is_some() || disks.is_empty() {
            return Task::none();
        }
        self.prompt = Some(Prompt::Release {
            purpose,
            disks,
            asked: 0,
        });
        self.ask_natively()
    }

    /// Opens the native dialog for the disk the release prompt is asking about, if the
    /// window is hidden. Each dialog gets a fresh ticket, so any older answer is stale.
    fn ask_natively(&mut self) -> Task<Message> {
        self.native = None;
        let Some(Prompt::Release {
            purpose,
            disks,
            asked,
        }) = &self.prompt
        else {
            return Task::none();
        };
        let (purpose, disk, position, total) = (*purpose, disks[*asked], asked + 1, disks.len());
        let Some(profile) = self.mounted_profile(disk).filter(|_| self.hidden) else {
            return Task::none();
        };
        let label = format!("{} ({}:)", profile.name, profile.letter);
        let question = confirmation::Question::new(self.lang, purpose, &label, position, total);
        self.native_seq += 1;
        let ticket = self.native_seq;
        self.native = Some(ticket);
        Task::perform(confirmation::ask(question), move |yes| {
            Message::Confirmed(ticket, disk, yes)
        })
    }

    /// A native answer counts only for the dialog still in flight, for the disk the prompt
    /// is asking about right now; anything else is stale and changes nothing.
    fn confirmed(&mut self, ticket: u64, disk: usize, yes: bool) -> Task<Message> {
        let current = matches!(
            &self.prompt,
            Some(Prompt::Release { disks, asked, .. }) if disks.get(*asked) == Some(&disk)
        );
        if self.native != Some(ticket) || !current {
            return Task::none();
        }
        if yes {
            self.consent_yes()
        } else {
            self.cancel_prompt();
            Task::none()
        }
    }

    /// Whether the open prompt needs the panel: a release question in a native dialog does not.
    fn needs_panel(&self) -> bool {
        match &self.prompt {
            None => false,
            Some(Prompt::Release { .. }) => self.native.is_none(),
            Some(_) => true,
        }
    }

    /// "Sí": next disk to ask about, or, once all agreed, the release itself.
    fn consent_yes(&mut self) -> Task<Message> {
        let Some(Prompt::Release {
            purpose,
            disks,
            mut asked,
        }) = self.prompt.take_if(|p| matches!(p, Prompt::Release { .. }))
        else {
            return Task::none();
        };
        self.native = None;
        asked += 1;
        while asked < disks.len() && !self.holds_guard(disks[asked]) {
            asked += 1;
        }
        if asked < disks.len() {
            self.prompt = Some(Prompt::Release {
                purpose,
                disks,
                asked,
            });
            return self.ask_natively();
        }
        match purpose {
            Purpose::Quit => self.close_request(),
            Purpose::Unmount => self.release_for(disks[0], Op::Unmount),
            Purpose::Reconnect => self.release_for(disks[0], Op::Reconnect),
        }
    }

    /// Takes the guard of disk `i` out and releases it off the UI thread.
    fn release_for(&mut self, i: usize, op: Op) -> Task<Message> {
        let Some(Slot::Mounted { guard, .. } | Slot::Lost { guard, .. }) = self.slots.get_mut(i)
        else {
            return Task::none();
        };
        let Some(guard) = guard.take() else {
            return Task::none();
        };
        let reconnect = matches!(op, Op::Reconnect);
        self.pending = Some(Pending { index: i, op });
        Task::perform(release(guard, self.lang), move |t| {
            if reconnect {
                Message::Reconnected(i, t)
            } else {
                Message::Unmounted(i, t)
            }
        })
    }

    /// The X: a hidden app keeps its session; only an explicit Quit ends it.
    fn close_window(&mut self) -> Task<Message> {
        if self.closing {
            return Task::none();
        }
        if !self.tray_ready {
            return self.quit();
        }
        // The X always hides: an open prompt is declined like No, releasing nothing.
        self.cancel_prompt();
        self.hidden = true;
        window::get_oldest().and_then(|id| window::change_mode(id, window::Mode::Hidden))
    }

    fn show(&mut self) -> Task<Message> {
        let restored = self.hidden;
        self.hidden = false;
        let shown = window::get_oldest().and_then(|id| {
            window::change_mode::<Message>(id, window::Mode::Windowed)
                .chain(window::minimize(id, false))
                .chain(window::gain_focus(id))
        });
        // Only after the window is visible again may the background step reach the presenter.
        if restored {
            shown.chain(Task::done(Message::Repaint))
        } else {
            shown
        }
    }

    /// Explicit exit: nothing mounted exits at once; otherwise every disk is asked about
    /// and nothing is released until all of them said yes.
    fn quit(&mut self) -> Task<Message> {
        if self.closing || self.prompt.is_some() {
            return Task::none();
        }
        if self.pending.is_some() {
            self.fail(
                self.lang
                    .pick(
                        "Wait for the operation in progress to finish before exiting NetDisk.",
                        "Espera a que termine la operación en curso antes de salir de NetDisk.",
                    )
                    .to_owned(),
            );
            return Task::none();
        }
        let disks: Vec<usize> = (0..self.slots.len())
            .filter(|&i| self.holds_guard(i))
            .collect();
        if disks.is_empty() {
            return self.close_request();
        }
        self.ask_release(Purpose::Quit, disks)
    }

    /// Menu choices may be stale: each is revalidated and never turns into the opposite action.
    fn tray_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Open => self.show(),
            Action::Quit => self.quit(),
            // A stale Montar of a disk whose letter has been taken asks about the letter.
            Action::Mount(i) if matches!(self.slots.get(i), Some(Slot::Idle)) && !self.closing => {
                let task = self.toggle(i);
                self.forward(task)
            }
            Action::Unmount(i) if self.holds_guard(i) => {
                let task = self.ask_release(Purpose::Unmount, vec![i]);
                self.forward(task)
            }
            Action::Mount(_) | Action::Unmount(_) => Task::none(),
            Action::Failed(why) => {
                self.tray = None;
                self.tray_ready = false;
                self.problem(say!(
                    self.lang,
                    "The notification area icon stopped working ({why}). Closing the window will exit NetDisk.",
                    "La bandeja del sistema dejó de funcionar ({why}). Cerrar la ventana saldrá de NetDisk."
                ));
                self.show()
            }
        }
    }

    /// A prompt raised from the tray must be seen, even if the window is only behind others.
    fn forward(&mut self, task: Task<Message>) -> Task<Message> {
        if self.needs_panel() {
            return Task::batch([task, self.show()]);
        }
        task
    }

    fn start_mount(
        &mut self,
        index: usize,
        profile: Profile,
        password: Option<Zeroizing<String>>,
        fingerprint: Option<String>,
    ) -> Task<Message> {
        // Prompts took time: the letter must still be free right before the attempt.
        if self.taken((self.drives)(), Some(index), profile.letter) {
            let why = (self.store.profiles().get(index))
                .is_some_and(|p| p.letter != profile.letter)
                .then(|| unavailable(self.lang, profile.letter));
            self.conflict(index, why);
            return Task::none();
        }
        let preferred = (self.store.profiles().get(index)).map_or(profile.letter, |p| p.letter);
        let task = Task::perform(
            mount_off_ui(
                self.session.clone(),
                self.mount,
                profile.clone(),
                password.clone(),
                fingerprint.clone(),
                self.lang,
            ),
            move |outcome| Message::Finished(index, outcome),
        );
        self.pending = Some(Pending {
            index,
            op: Op::Mount {
                profile,
                preferred,
                password,
                fingerprint,
            },
        });
        task
    }

    fn finished(&mut self, i: usize, outcome: Outcome) -> Task<Message> {
        let op = match self.pending.take() {
            Some(p) if p.index == i => Some(p.op),
            other => {
                self.pending = other;
                None
            }
        };
        let Some(Op::Mount {
            profile,
            preferred,
            password,
            ..
        }) = op
        else {
            // Nobody is waiting for this result: still release a mount.
            return match outcome {
                Outcome::Mounted(g) => g.take().map_or_else(Task::none, |g| {
                    Task::perform(release(g, self.lang), Message::Orphan)
                }),
                _ => Task::none(),
            };
        };
        let label = format!("{} ({}:)", profile.name, profile.letter);
        let lang = self.lang;
        match outcome {
            Outcome::Mounted(g) => match g.take() {
                Some(guard) => {
                    let temporary = profile.letter != preferred;
                    self.slots[i] = Slot::Mounted {
                        profile,
                        preferred,
                        guard: Some(guard),
                    };
                    // A shutdown warning must stay on screen.
                    if !self.closing {
                        self.info(if temporary {
                            say!(
                                lang,
                                "{label} · Mounted with a temporary letter; {preferred}: is still the preferred one.",
                                "{label} · Montado con letra temporal; {preferred}: sigue siendo la preferida."
                            )
                        } else {
                            say!(lang, "{label} · Mounted", "{label} · Montado")
                        });
                    }
                }
                None => self.problem(say!(
                    lang,
                    "{label} · The mount returned no volume.",
                    "{label} · El montaje no devolvió ningún volumen."
                )),
            },
            Outcome::Trust(_) if self.closing => self.problem(say!(
                lang,
                "{label} · The disk was not mounted: the server fingerprint was not accepted.",
                "{label} · No se montó el disco: la huella del servidor no fue aceptada."
            )),
            Outcome::Trust(fingerprint) => {
                self.prompt = Some(Prompt::Trust {
                    index: i,
                    profile,
                    password,
                    fingerprint,
                });
            }
            // WinFsp reports a busy letter only as text. Windows' drive map is the evidence.
            Outcome::Failed(_)
                if !self.closing && self.taken((self.drives)(), Some(i), profile.letter) =>
            {
                self.conflict(
                    i,
                    Some(say!(
                        lang,
                        "Drive letter {}: was taken just before mounting.",
                        "La letra {}: se ocupó justo antes de montar.",
                        profile.letter
                    )),
                );
            }
            Outcome::Failed(reason) => self.problem(format!("{label} · {reason}")),
        }
        Task::none()
    }

    fn unmounted(&mut self, i: usize, teardown: Teardown) {
        // Only the slot that was unmounting ends here; anything else is stale and must
        // not clear whatever else is pending for the same disk.
        let Some((profile, _)) = self.take_releasing(i) else {
            return;
        };
        if matches!(&self.pending, Some(p) if p.index == i && matches!(p.op, Op::Unmount)) {
            self.pending = None;
        }
        let label = format!("{} ({}:)", profile.name, profile.letter);
        let (text, error) = describe(self.lang, &label, &teardown);
        if matches!(teardown, Teardown::Unconfirmed(_)) {
            self.slots[i] = Slot::Unconfirmed { profile };
        }
        if error {
            self.problem(text);
        } else if !self.closing {
            self.info(text);
        }
    }

    /// The profile of slot `i` when its guard is out for release (and the slot becomes
    /// idle); `None` for any other slot, so stale results change nothing.
    fn take_releasing(&mut self, i: usize) -> Option<(Profile, char)> {
        if !matches!(
            self.slots[i],
            Slot::Mounted { guard: None, .. }
                | Slot::Lost {
                    guard: None,
                    warning: None,
                    ..
                }
        ) {
            return None;
        }
        match std::mem::replace(&mut self.slots[i], Slot::Idle) {
            Slot::Mounted {
                profile, preferred, ..
            }
            | Slot::Lost {
                profile, preferred, ..
            } => Some((profile, preferred)),
            _ => None,
        }
    }

    /// Marks drives whose connection died; a drive being released is left alone.
    fn poll_links(&mut self) {
        if self.closing {
            return;
        }
        for i in 0..self.slots.len() {
            let Slot::Mounted {
                guard: Some(guard), ..
            } = &self.slots[i]
            else {
                continue;
            };
            if !guard.lost() {
                continue;
            }
            let Slot::Mounted {
                profile,
                preferred,
                guard,
            } = std::mem::replace(&mut self.slots[i], Slot::Idle)
            else {
                continue;
            };
            let label = format!("{} ({}:)", profile.name, profile.letter);
            self.slots[i] = Slot::Lost {
                profile,
                preferred,
                guard,
                warning: None,
            };
            let mut text = say!(
                self.lang,
                "{label} · Connection to the server lost. Press Reconnect or Unmount; pending writes are not resent.",
                "{label} · Conexión perdida con el servidor. Pulsa Reconectar o Desmontar; las escrituras pendientes no se reenvían."
            );
            // An earlier error (such as an unmount write warning) must stay on screen.
            if let Some(Notice {
                text: prev,
                error: true,
            }) = &self.notice
            {
                text = format!("{prev}\n{text}");
            }
            self.fail(text);
        }
    }

    /// Tears the old guard down off the UI thread first; the new mount starts only from
    /// `reconnected`, after a clean release.
    fn reconnect(&mut self, i: usize) -> Task<Message> {
        if self.closing || self.pending.is_some() || self.prompt.is_some() || i >= self.slots.len()
        {
            return Task::none();
        }
        match &mut self.slots[i] {
            Slot::Lost {
                guard: None,
                warning: Some(_),
                ..
            } => {
                // The warning was shown; proceeding is the acknowledgement.
                self.slots[i] = Slot::Idle;
                self.toggle(i)
            }
            Slot::Lost { guard: Some(_), .. } => self.ask_release(Purpose::Reconnect, vec![i]),
            _ => Task::none(),
        }
    }

    fn reconnected(&mut self, i: usize, teardown: Teardown) -> Task<Message> {
        // Only the reconnect release of this very disk may end here.
        let waited =
            matches!(&self.pending, Some(p) if p.index == i && matches!(p.op, Op::Reconnect));
        if !waited || i >= self.slots.len() {
            return Task::none();
        }
        self.pending = None;
        let Some((profile, preferred)) = self.take_releasing(i) else {
            return Task::none();
        };
        let label = format!("{} ({}:)", profile.name, profile.letter);
        let (text, error) = describe(self.lang, &label, &teardown);
        match teardown {
            // Closing wins: the drive is gone and nothing is mounted again.
            Teardown::Released if self.closing => return self.settle(),
            Teardown::Released => return self.toggle(i),
            Teardown::Warning(_) if self.closing => {}
            Teardown::Warning(_) => {
                let warning = say!(
                    self.lang,
                    "{text} Press Acknowledge and reconnect to continue.",
                    "{text} Pulsa Reconocer y reconectar para continuar."
                );
                self.problem(warning.clone());
                self.slots[i] = Slot::Lost {
                    profile,
                    preferred,
                    guard: None,
                    warning: Some(warning),
                };
                return Task::none();
            }
            Teardown::Unconfirmed(_) => self.slots[i] = Slot::Unconfirmed { profile },
        }
        if error {
            self.problem(text);
        }
        self.settle()
    }

    /// A mount nobody waited for was released: only a problem is worth showing.
    fn orphan(&mut self, teardown: Teardown) {
        let (text, error) = describe(
            self.lang,
            self.lang
                .pick("An unrequested mount", "Un montaje no solicitado"),
            &teardown,
        );
        if error {
            self.problem(text);
        }
    }

    /// An error notice; while closing, every one is kept and the window stays open.
    fn problem(&mut self, mut text: String) {
        if self.closing {
            if let (true, Some(n)) = (self.close_warned, &self.notice) {
                text = format!("{}\n{text}", n.text);
            }
            self.close_warned = true;
        }
        self.fail(text);
    }

    /// Releases every mount off the UI thread; the window exits only once all
    /// of them have ended without a warning.
    pub(crate) fn close_request(&mut self) -> Task<Message> {
        self.closing = true;
        self.prompt = None;
        self.native = None;
        let mut releases = Vec::new();
        let lang = self.lang;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Slot::Mounted { guard, .. } | Slot::Lost { guard, .. } = slot {
                if let Some(guard) = guard.take() {
                    releases.push(Task::perform(release(guard, lang), move |t| {
                        Message::Unmounted(i, t)
                    }));
                }
            }
        }
        releases.push(self.settle());
        Task::batch(releases)
    }

    fn settle(&mut self) -> Task<Message> {
        let busy = self.pending.is_some()
            || (self.slots.iter())
                .any(|s| matches!(s, Slot::Mounted { .. } | Slot::Lost { warning: None, .. }));
        if !self.closing || busy {
            return Task::none();
        }
        self.closing = false;
        if std::mem::take(&mut self.close_warned) {
            return Task::none();
        }
        iced::exit()
    }
}

pub fn no_letters(lang: Language) -> &'static str {
    lang.pick(
        "No free letters are left: Windows or other NetDisk disks are using them all. Free a drive or unmount another disk and try again.",
        "No quedan letras libres: Windows u otros discos de NetDisk las usan todas. Libera una unidad o desmonta otro disco y vuelve a intentarlo.",
    )
}

fn unavailable(lang: Language, letter: char) -> String {
    say!(
        lang,
        "Drive letter {letter}: is no longer available. Choose another letter.",
        "La letra {letter}: ya no está disponible. Elige otra letra."
    )
}

fn logical_drives() -> u32 {
    // SAFETY: takes no arguments and only reads the process-visible drive bitmap.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
}

fn describe(lang: Language, label: &str, teardown: &Teardown) -> (String, bool) {
    match teardown {
        Teardown::Released => (
            say!(lang, "{label} · Unmounted", "{label} · Desmontado"),
            false,
        ),
        Teardown::Warning(why) => (
            say!(
                lang,
                "{label} · Unmounted, but it cannot be guaranteed that all writes reached the server ({why}). Check the files before deleting the originals.",
                "{label} · Desmontado, pero no se puede garantizar que todas las escrituras llegaran al servidor ({why}). Comprueba los archivos antes de borrar los originales."
            ),
            true,
        ),
        Teardown::Unconfirmed(why) => (
            say!(
                lang,
                "{label} · Could not confirm the unmount ({why}). The drive may still be present: check the drive and the files before continuing.",
                "{label} · No se pudo confirmar el desmontaje ({why}). La unidad puede seguir presente: comprueba la unidad y los archivos antes de continuar."
            ),
            true,
        ),
    }
}

async fn pick_key(lang: Language) -> Option<PathBuf> {
    let file = rfd::AsyncFileDialog::new()
        .set_title(lang.pick("Select a private key", "Selecciona una clave privada"))
        .pick_file()
        .await;
    file.map(|f| f.path().to_path_buf())
}

/// Runs the blocking `MountFn` on its own thread, outside any async runtime.
pub async fn mount_off_ui(
    session: Session,
    mount: MountFn,
    profile: Profile,
    password: Option<Zeroizing<String>>,
    fingerprint: Option<String>,
    lang: Language,
) -> Outcome {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        let _ = tx.send(session.mount(|| mount(profile, password, fingerprint)));
    });
    match rx.await {
        Ok(Ok(guard)) => Outcome::Mounted(Guard::new(guard)),
        Ok(Err(MountError::Trust(fingerprint))) => Outcome::Trust(fingerprint),
        Ok(Err(MountError::Failed(reason))) => Outcome::Failed(reason),
        Err(_) => Outcome::Failed(
            lang.pick(
                "The mount ended unexpectedly.",
                "El montaje terminó de forma inesperada.",
            )
            .into(),
        ),
    }
}

/// Releases the guard on its own thread; `Unconfirmed` if that thread panicked.
pub async fn release(guard: Box<dyn Mount>, lang: Language) -> Teardown {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        let _ = tx.send(guard.release());
    });
    rx.await.unwrap_or_else(|_| {
        Teardown::Unconfirmed(
            lang.pick(
                "the release ended unexpectedly",
                "la liberación terminó de forma inesperada",
            )
            .into(),
        )
    })
}
