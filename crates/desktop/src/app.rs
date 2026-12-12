//! Application state and its update loop. Pure state transitions: the only
//! effects are the `Task`s returned by `update`, which tests never run.

use crate::form::{Field, Form, LETTERS, Method};
use iced::futures::channel::oneshot;
use iced::widget::text_input;
use iced::{Subscription, Task, keyboard};
use netdisk::profile::{Auth, Profile, Store};
use netdisk::remote::{MountError, MountFn};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use zeroize::Zeroizing;

pub const PROMPT_INPUT: &str = "prompt-input";
pub const NAME_INPUT: &str = "name-input";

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
pub struct Guard(Arc<Mutex<Option<Box<dyn Send>>>>);

impl Guard {
    pub fn new(guard: Box<dyn Send>) -> Self {
        Self(Arc::new(Mutex::new(Some(guard))))
    }

    fn take(&self) -> Option<Box<dyn Send>> {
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
    Unmounted(usize, bool),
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
        guard: Option<Box<dyn Send>>,
    },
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
        };
        if !app.slots.is_empty() {
            app.open(0);
        }
        app
    }

    pub fn subscription(&self) -> Subscription<Message> {
        keyboard::on_key_press(|key, modifiers| match key.as_ref() {
            keyboard::Key::Named(keyboard::key::Named::Tab) => {
                Some(Message::Focus(!modifiers.shift()))
            }
            keyboard::Key::Named(keyboard::key::Named::Escape) => Some(Message::Escape),
            _ => None,
        })
    }

    /// Letters not taken by another saved, mounting or mounted disk.
    pub fn free_letters(&self, index: Option<usize>) -> Vec<char> {
        let other = |i: usize| Some(i) != index;
        let saved = |l: char| {
            (self.store.profiles().iter().enumerate()).any(|(i, p)| other(i) && p.letter == l)
        };
        let mounted = |l: char| {
            (self.slots.iter().enumerate()).any(|(i, s)| {
                other(i) && matches!(s, Slot::Mounted { profile, .. } if profile.letter == l)
            })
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
        if matches!(
            message,
            Message::Create | Message::Edit(_) | Message::Submit | Message::Toggle(_)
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
            Message::Finished(i, outcome) => return self.finished(i, outcome),
            Message::Unmounted(i, ok) => self.unmounted(i, ok),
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
        if self.pending.is_some() || self.prompt.is_some() || i >= self.slots.len() {
            return Task::none();
        }
        if let Slot::Mounted { guard, .. } = &mut self.slots[i] {
            let Some(guard) = guard.take() else {
                return Task::none();
            };
            self.pending = Some(Pending {
                index: i,
                op: Op::Unmount,
            });
            return Task::perform(release(guard), move |ok| Message::Unmounted(i, ok));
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
                    .map_or_else(Task::none, |g| Task::future(release(g)).discard()),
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
                    self.info(format!("{label} · Montado"));
                }
                None => self.fail(format!("{label} · El montaje no devolvió ningún volumen.")),
            },
            Outcome::Trust(fingerprint) => {
                self.prompt = Some(Prompt::Trust {
                    index: i,
                    profile,
                    password,
                    fingerprint,
                });
            }
            Outcome::Failed(reason) => self.fail(format!("{label} · {reason}")),
        }
        Task::none()
    }

    fn unmounted(&mut self, i: usize, ok: bool) {
        if self.pending.as_ref().is_some_and(|p| p.index == i) {
            self.pending = None;
        }
        let label = match std::mem::replace(&mut self.slots[i], Slot::Idle) {
            Slot::Mounted { profile, .. } => format!("{} ({}:)", profile.name, profile.letter),
            Slot::Idle => return,
        };
        if ok {
            self.info(format!("{label} · Desmontado"));
        } else {
            self.fail(format!("{label} · No se pudo confirmar el desmontaje."));
        }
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

/// Drops the guard (which unmounts) on its own thread; `false` if that thread panicked.
pub async fn release(guard: Box<dyn Send>) -> bool {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        drop(guard);
        let _ = tx.send(());
    });
    rx.await.is_ok()
}
