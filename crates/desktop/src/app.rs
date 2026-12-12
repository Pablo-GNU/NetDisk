//! Application state and its update loop. Pure state transitions: the only
//! effects are the `Task`s returned by `update`, which tests never run.

use crate::form::{Field, Form, LETTERS, Method};
use crate::theme::{Mode, Preference};
use crate::tray::{Action, Snapshot, Tray};
use iced::futures::channel::{mpsc::UnboundedReceiver, oneshot};
use iced::widget::text_input;
use iced::{Subscription, Task, keyboard, window};
use netdisk::profile::{Auth, Profile, Store};
use netdisk::remote::{Mount, MountError, MountFn, Teardown};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use zeroize::Zeroizing;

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
    /// "Sí" in the unmount confirmation for the disk being asked about.
    ConsentYes,
    Tray(Action),
    Dismiss,
    /// Header switch: show this theme and remember it.
    SetTheme(Mode),
    Escape,
    Focus(bool),
}

pub enum Slot {
    Idle,
    /// `profile` is what was mounted; later edits do not change it. `guard`
    /// is `None` only while unmounting.
    Mounted {
        profile: Profile,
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
        guard: Option<Box<dyn Mount>>,
        warning: Option<String>,
    },
}

impl Slot {
    fn claimed_letter(&self) -> Option<char> {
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
        profile: Profile,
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
    pub slots: Vec<Slot>,
    pub pending: Option<Pending>,
    pub prompt: Option<Prompt>,
    pub panel: Panel,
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
    /// Counts error notices so a new one can bring a hidden window back.
    notice_seq: u64,
    /// Last snapshot given to the tray, to publish only changes.
    pub(crate) published: Option<Snapshot>,
    /// Windows' bitmap of letters in use (bit 0 is `A:`); tests supply their own.
    pub(crate) drives: fn() -> u32,
    pub(crate) mode: Mode,
    theme_file: Preference,
}

impl App {
    pub fn new(store: Store, mount: MountFn) -> Self {
        let slots = store.profiles().iter().map(|_| Slot::Idle).collect();
        let mut app = Self {
            store,
            mount,
            slots,
            pending: None,
            prompt: None,
            panel: Panel::Empty,
            selected: None,
            notice: None,
            closing: false,
            close_warned: false,
            tray: None,
            tray_ready: false,
            hidden: false,
            notice_seq: 0,
            published: None,
            drives: logical_drives,
            mode: Mode::default(),
            theme_file: Preference::unavailable(),
        };
        if !app.slots.is_empty() {
            app.open(0);
        }
        app
    }

    /// Starts with the remembered theme. Only reads: nothing is written until the user switches.
    pub(crate) fn with_theme(mut self, file: Preference) -> Self {
        self.mode = file.load();
        self.theme_file = file;
        self
    }

    pub fn theme(&self) -> iced::Theme {
        crate::style::theme(self.mode)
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
                self.fail(format!(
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

    /// An idle disk whose letter is neither used by Windows (`used`) nor held by another
    /// active mapping. Advisory only: the mount itself, through WinFsp, stays the authority.
    fn mountable(&self, i: usize, used: u32) -> bool {
        let Some(p) = self.store.profiles().get(i) else {
            return false;
        };
        let held = (self.slots.iter().enumerate())
            .any(|(j, s)| j != i && s.claimed_letter() == Some(p.letter));
        matches!(self.slots.get(i), Some(Slot::Idle))
            && p.letter.is_ascii_uppercase()
            && used >> (p.letter as u32 - 'A' as u32) & 1 == 0
            && !held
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

    /// Letters not taken by another saved, mounting or mounted disk.
    pub fn free_letters(&self, index: Option<usize>) -> Vec<char> {
        let other = |i: usize| Some(i) != index;
        let saved = |l: char| {
            (self.store.profiles().iter().enumerate()).any(|(i, p)| other(i) && p.letter == l)
        };
        let mounted = |l: char| {
            (self.slots.iter().enumerate()).any(|(i, s)| other(i) && s.claimed_letter() == Some(l))
        };
        // A mount in flight already claims its letter.
        let mounting = |l: char| match &self.pending {
            Some(Pending {
                index: i,
                op: Op::Mount { profile, .. },
            }) => other(*i) && profile.letter == l,
            _ => false,
        };
        LETTERS
            .chars()
            .filter(|&l| !saved(l) && !mounted(l) && !mounting(l))
            .collect()
    }

    /// The saved profile differs from what is mounted right now.
    pub fn has_pending_changes(&self, index: usize) -> bool {
        matches!((&self.slots[index], self.store.profiles().get(index)),
            (Slot::Mounted { profile, .. }, Some(saved)) if profile != saved)
    }

    fn open(&mut self, index: usize) {
        self.selected = Some(index);
        self.panel = Panel::Edit {
            index: Some(index),
            form: Form::from_profile(&self.store.profiles()[index]),
            error: None,
        };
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
        if let Err(why) = self.theme_file.save(mode)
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
        let errors = self.notice_seq;
        let hiding = matches!(message, Message::CloseRequest);
        let task = self.step(message);
        self.sync_tray();
        // A hidden window comes back when it needs the user: a prompt or a new error.
        // Hiding on purpose never pops back up for the notice its own cancellation made.
        if self.hidden && !hiding && (self.prompt.is_some() || self.notice_seq != errors) {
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
            Message::Close | Message::Escape if self.prompt.is_none() => {
                self.panel = Panel::Empty;
                self.selected = None;
            }
            Message::Close | Message::Escape | Message::PromptCancel => self.cancel_prompt(),
            Message::Text(field, value) => self.edit(|f| match field {
                Field::Name => f.name = value,
                Field::Host => f.host = value,
                Field::Port => f.port = value,
                Field::User => f.user = value,
                Field::Root => f.root = value,
            }),
            Message::Letter(l) => self.edit(|f| f.letter = Some(l)),
            Message::Method(m) => self.edit(|f| f.method = m),
            Message::SaveToggled(on) => self.edit(|f| f.save = on),
            Message::Password(s) => self.edit(|f| f.password = s.0),
            Message::PickKey => return Task::perform(pick_key(), Message::KeyPicked),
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
            Message::ConsentYes => return self.consent_yes(),
            Message::Tray(action) => return self.tray_action(action),
            Message::Dismiss => self.notice = None,
            Message::SetTheme(mode) => self.set_theme(mode),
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

    fn create(&mut self) -> Task<Message> {
        let free = self.free_letters(None);
        if free.is_empty() {
            self.fail("No quedan letras de unidad disponibles.");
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
        let saved = form.submit().and_then(|(profile, password)| {
            self.store
                .save(index, profile, password.as_ref().map(|p| p.as_str()))
        });
        match saved {
            Ok(()) => {
                let i = index.unwrap_or(self.store.profiles().len() - 1);
                while self.slots.len() < self.store.profiles().len() {
                    self.slots.push(Slot::Idle);
                }
                self.open(i);
                let name = self.store.profiles()[i].name.clone();
                if self.has_pending_changes(i) {
                    self.info(format!(
                        "{name} sigue montado con la configuración anterior. Desmóntalo y vuelve a montarlo para aplicar los cambios."
                    ));
                } else {
                    self.info(format!(
                        "{name} · {}",
                        if index.is_some() {
                            "Cambios guardados"
                        } else {
                            "Disco creado"
                        }
                    ));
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
            self.ask_release(Purpose::Unmount, vec![i]);
            return Task::none();
        }
        let profile = self.store.profiles()[i].clone();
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

    fn submit_prompt(&mut self) -> Task<Message> {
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
        if matches!(self.prompt.take(), Some(Prompt::Trust { .. })) {
            self.fail("No se montó el disco: la huella del servidor no fue aceptada.");
        }
    }

    /// The one place that asks before releasing a mounted disk, whatever its origin.
    fn ask_release(&mut self, purpose: Purpose, disks: Vec<usize>) {
        if self.closing || self.pending.is_some() || self.prompt.is_some() || disks.is_empty() {
            return;
        }
        self.prompt = Some(Prompt::Release {
            purpose,
            disks,
            asked: 0,
        });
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
            return Task::none();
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
        Task::perform(release(guard), move |t| {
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
        self.hidden = false;
        window::get_oldest().and_then(|id| {
            Task::batch([
                window::change_mode(id, window::Mode::Windowed),
                window::minimize(id, false),
                window::gain_focus(id),
            ])
        })
    }

    /// Explicit exit: nothing mounted exits at once; otherwise every disk is asked about
    /// and nothing is released until all of them said yes.
    fn quit(&mut self) -> Task<Message> {
        if self.closing || self.prompt.is_some() {
            return Task::none();
        }
        if self.pending.is_some() {
            self.fail("Espera a que termine la operación en curso antes de salir de NetDisk.");
            return Task::none();
        }
        let disks: Vec<usize> = (0..self.slots.len())
            .filter(|&i| self.holds_guard(i))
            .collect();
        if disks.is_empty() {
            return self.close_request();
        }
        self.ask_release(Purpose::Quit, disks);
        Task::none()
    }

    /// Menu choices may be stale: each is revalidated and never turns into the opposite action.
    fn tray_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Open => self.show(),
            Action::Quit => self.quit(),
            Action::Mount(i) if self.mountable(i, (self.drives)()) => self.toggle(i),
            Action::Unmount(i) if self.holds_guard(i) => {
                self.ask_release(Purpose::Unmount, vec![i]);
                Task::none()
            }
            Action::Mount(_) | Action::Unmount(_) => Task::none(),
            Action::Failed(why) => {
                self.tray = None;
                self.tray_ready = false;
                self.problem(format!(
                    "La bandeja del sistema dejó de funcionar ({why}). Cerrar la ventana saldrá de NetDisk."
                ));
                self.show()
            }
        }
    }

    fn start_mount(
        &mut self,
        index: usize,
        profile: Profile,
        password: Option<Zeroizing<String>>,
        fingerprint: Option<String>,
    ) -> Task<Message> {
        let task = Task::perform(
            mount_off_ui(
                self.mount,
                profile.clone(),
                password.clone(),
                fingerprint.clone(),
            ),
            move |outcome| Message::Finished(index, outcome),
        );
        self.pending = Some(Pending {
            index,
            op: Op::Mount {
                profile,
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
            profile, password, ..
        }) = op
        else {
            // Nobody is waiting for this result: still release a mount.
            return match outcome {
                Outcome::Mounted(g) => g
                    .take()
                    .map_or_else(Task::none, |g| Task::perform(release(g), Message::Orphan)),
                _ => Task::none(),
            };
        };
        let label = format!("{} ({}:)", profile.name, profile.letter);
        match outcome {
            Outcome::Mounted(g) => match g.take() {
                Some(guard) => {
                    self.slots[i] = Slot::Mounted {
                        profile,
                        guard: Some(guard),
                    };
                    // A shutdown warning must stay on screen.
                    if !self.closing {
                        self.info(format!("{label} · Montado"));
                    }
                }
                None => self.problem(format!("{label} · El montaje no devolvió ningún volumen.")),
            },
            Outcome::Trust(_) if self.closing => self.problem(format!(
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
            Outcome::Failed(reason) => self.problem(format!("{label} · {reason}")),
        }
        Task::none()
    }

    fn unmounted(&mut self, i: usize, teardown: Teardown) {
        // Only the slot that was unmounting ends here; anything else is stale and must
        // not clear whatever else is pending for the same disk.
        let Some(profile) = self.take_releasing(i) else {
            return;
        };
        if matches!(&self.pending, Some(p) if p.index == i && matches!(p.op, Op::Unmount)) {
            self.pending = None;
        }
        let label = format!("{} ({}:)", profile.name, profile.letter);
        let (text, error) = describe(&label, &teardown);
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
    fn take_releasing(&mut self, i: usize) -> Option<Profile> {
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
            Slot::Mounted { profile, .. } | Slot::Lost { profile, .. } => Some(profile),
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
            let Slot::Mounted { profile, guard } =
                std::mem::replace(&mut self.slots[i], Slot::Idle)
            else {
                continue;
            };
            let label = format!("{} ({}:)", profile.name, profile.letter);
            self.slots[i] = Slot::Lost {
                profile,
                guard,
                warning: None,
            };
            let mut text = format!(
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
            Slot::Lost { guard: Some(_), .. } => {
                self.ask_release(Purpose::Reconnect, vec![i]);
                Task::none()
            }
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
        let Some(profile) = self.take_releasing(i) else {
            return Task::none();
        };
        let label = format!("{} ({}:)", profile.name, profile.letter);
        let (text, error) = describe(&label, &teardown);
        match teardown {
            // Closing wins: the drive is gone and nothing is mounted again.
            Teardown::Released if self.closing => return self.settle(),
            Teardown::Released => return self.toggle(i),
            Teardown::Warning(_) if self.closing => {}
            Teardown::Warning(_) => {
                let warning = format!("{text} Pulsa Reconocer y reconectar para continuar.");
                self.problem(warning.clone());
                self.slots[i] = Slot::Lost {
                    profile,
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
        let (text, error) = describe("Un montaje no solicitado", &teardown);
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
        let mut releases = Vec::new();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Slot::Mounted { guard, .. } | Slot::Lost { guard, .. } = slot {
                if let Some(guard) = guard.take() {
                    releases.push(Task::perform(release(guard), move |t| {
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

fn logical_drives() -> u32 {
    // SAFETY: takes no arguments and only reads the process-visible drive bitmap.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
}

fn describe(label: &str, teardown: &Teardown) -> (String, bool) {
    match teardown {
        Teardown::Released => (format!("{label} · Desmontado"), false),
        Teardown::Warning(why) => (
            format!(
                "{label} · Desmontado, pero no se puede garantizar que todas las escrituras llegaran al servidor ({why}). Comprueba los archivos antes de borrar los originales."
            ),
            true,
        ),
        Teardown::Unconfirmed(why) => (
            format!(
                "{label} · No se pudo confirmar el desmontaje ({why}). La unidad puede seguir presente: comprueba la unidad y los archivos antes de continuar."
            ),
            true,
        ),
    }
}

async fn pick_key() -> Option<PathBuf> {
    let file = rfd::AsyncFileDialog::new()
        .set_title("Selecciona una clave privada")
        .pick_file()
        .await;
    file.map(|f| f.path().to_path_buf())
}

/// Runs the blocking `MountFn` on its own thread, outside any async runtime.
pub async fn mount_off_ui(
    mount: MountFn,
    profile: Profile,
    password: Option<Zeroizing<String>>,
    fingerprint: Option<String>,
) -> Outcome {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        let _ = tx.send(mount(profile, password, fingerprint));
    });
    match rx.await {
        Ok(Ok(guard)) => Outcome::Mounted(Guard::new(guard)),
        Ok(Err(MountError::Trust(fingerprint))) => Outcome::Trust(fingerprint),
        Ok(Err(MountError::Failed(reason))) => Outcome::Failed(reason),
        Err(_) => Outcome::Failed("El montaje terminó de forma inesperada.".into()),
    }
}

/// Releases the guard on its own thread; `Unconfirmed` if that thread panicked.
pub async fn release(guard: Box<dyn Mount>) -> Teardown {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        let _ = tx.send(guard.release());
    });
    rx.await.unwrap_or_else(|_| {
        Teardown::Unconfirmed("la liberación terminó de forma inesperada".into())
    })
}
