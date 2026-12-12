//! Application state and its update loop. Pure state transitions: the only
//! effects are the `Task`s returned by `update`, which tests never run.

use crate::form::{Field, Form, LETTERS, Method};
use iced::futures::channel::oneshot;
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
    /// The window asked to close; mounts are released before exiting.
    CloseRequest,
    Dismiss,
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

pub enum Prompt {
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
        };
        if !app.slots.is_empty() {
            app.open(0);
        }
        app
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

    fn fail(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: true,
        });
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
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
            Message::CloseRequest => return self.close_request(),
            Message::Dismiss => self.notice = None,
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
        if let Slot::Mounted { guard, .. } | Slot::Lost { guard, .. } = &mut self.slots[i] {
            let Some(guard) = guard.take() else {
                return Task::none();
            };
            self.pending = Some(Pending {
                index: i,
                op: Op::Unmount,
            });
            return Task::perform(release(guard), move |t| Message::Unmounted(i, t));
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
        let Some(Prompt::Secret {
            index,
            profile,
            input,
        }) = self.prompt.take()
        else {
            return Task::none();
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
            Slot::Lost {
                guard: guard @ Some(_),
                ..
            } => {
                let Some(guard) = guard.take() else {
                    return Task::none();
                };
                self.pending = Some(Pending {
                    index: i,
                    op: Op::Reconnect,
                });
                Task::perform(release(guard), move |t| Message::Reconnected(i, t))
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
    fn close_request(&mut self) -> Task<Message> {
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
