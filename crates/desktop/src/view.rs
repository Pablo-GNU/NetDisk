//! Layout of design/netdisk-ssh/03-panel.html: header, disk list and side editor.

use crate::app::*;
use crate::form::{Field, Form, Method};
use crate::language::say;
use crate::style::{self, Kind, Tone};
use crate::theme::{Mode, Pal};
use iced::font::Weight;
use iced::widget::{
    Column, Space, button, checkbox, column, container, opaque, pick_list, row, scrollable, stack,
    text, text_input,
};
use iced::{Element, Fill, Font, Length, alignment::Vertical};
use netdisk::locale::Language;
use netdisk::profile::{Auth, Profile};
use std::fmt;

type Ui<'a> = Element<'a, Message>;

const BOLD: Font = Font {
    weight: Weight::Bold,
    ..Font::DEFAULT
};
const SEMI: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};
const SLANT: Font = Font {
    weight: Weight::Bold,
    style: iced::font::Style::Italic,
    ..Font::DEFAULT
};

const WINFSP: &str = "WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos";
const WINFSP_URL: &str = "https://github.com/winfsp/winfsp";

/// Small caps label with thin spaces between letters: the instrument-panel caption.
fn spaced<'a>(p: Pal, label: &str) -> text::Text<'a> {
    let mut out = String::new();
    for c in label.to_uppercase().chars() {
        if !out.is_empty() && c != ' ' && !out.ends_with('\u{2002}') {
            out.push('\u{2009}');
        }
        out.push(if c == ' ' { '\u{2002}' } else { c });
    }
    text(out).size(11).font(SEMI).color(p.sub)
}

#[derive(Clone, Copy, PartialEq)]
struct Letter(char);

impl fmt::Display for Letter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.0)
    }
}

fn faint<'a>(p: Pal, t: impl text::IntoFragment<'a>, size: u16) -> text::Text<'a> {
    text(t).size(size).color(p.sub)
}

fn button_for<'a>(
    p: Pal,
    label: &'a str,
    kind: Kind,
    msg: Option<Message>,
) -> iced::widget::Button<'a, Message> {
    button(text(label).size(14).font(SEMI).center())
        .padding([10, 16])
        .style(style::action(p, kind))
        .on_press_maybe(msg)
}

fn address(p: &Profile) -> String {
    format!("{}@{}:{}", p.user, p.host, p.port)
}

impl App {
    pub fn view(&self) -> Ui<'_> {
        let page = column![self.header(), self.main()];
        match &self.prompt {
            Some(prompt) => stack![page, opaque(self.modal(prompt))].into(),
            None => page.into(),
        }
    }

    fn header(&self) -> Ui<'_> {
        let p = self.mode.palette();
        let l = self.lang;
        // Cut-corner disk of the application icon: slanted N, lime status marks.
        let logo = container(
            column![
                text("N").size(22).font(SLANT).center(),
                row![
                    container(Space::new(4, 4)).style(style::dot(p.ok)),
                    Space::with_width(Fill),
                    container(Space::new(12, 3)).style(style::bar(p.sub)),
                ]
                .align_y(Vertical::Center),
            ]
            .spacing(0)
            .align_x(iced::Center)
            .width(Fill),
        )
        .padding([2, 6])
        .center_x(Length::Fixed(44.0))
        .center_y(Length::Fixed(40.0))
        .style(style::brand(p));
        let language = |label: &'static str, lang: Language| {
            let kind = if self.lang == lang {
                Kind::Selected
            } else {
                Kind::Plain
            };
            button(text(label).size(13).font(SEMI).center())
                .padding([5, 12])
                .style(style::action(p, kind))
                .on_press(Message::SetLanguage(lang))
        };
        let switch = |label: &'static str, mode: Mode| {
            let kind = if self.mode == mode {
                Kind::Selected
            } else {
                Kind::Plain
            };
            button(text(label).size(13).font(SEMI).center())
                .padding([5, 12])
                .style(style::action(p, kind))
                .on_press(Message::SetTheme(mode))
        };
        container(
            row![
                logo,
                column![
                    text("NetDisk").size(21).font(BOLD),
                    spaced(p, l.pick("SSH · SFTP drives", "Unidades SSH · SFTP")),
                ]
                .spacing(1),
                Space::with_width(Fill),
                spaced(p, l.pick("Language", "Idioma")),
                container(
                    row![
                        language("English", Language::English),
                        language("Español", Language::Spanish)
                    ]
                    .spacing(2)
                )
                .padding(3)
                .style(style::inset(p)),
                spaced(p, l.pick("Theme", "Tema")),
                container(
                    row![
                        switch(l.pick("Light", "Claro"), Mode::Light),
                        switch(l.pick("Dark", "Oscuro"), Mode::Dark)
                    ]
                    .spacing(2)
                )
                .padding(3)
                .style(style::inset(p)),
                faint(p, l.pick("This PC", "Este equipo"), 14),
            ]
            .spacing(12)
            .align_y(Vertical::Center),
        )
        .padding([12, 28])
        .width(Fill)
        .style(style::header(p))
        .into()
    }

    fn main(&self) -> Ui<'_> {
        let p = self.mode.palette();
        let l = self.lang;
        let busy = self.pending.is_some();
        let intro = row![
            text(l.pick("My disks", "Mis discos")).size(28).font(BOLD),
            Space::with_width(Fill),
            button_for(
                p,
                l.pick("Create disk", "Crear disco"),
                Kind::Primary,
                Some(Message::Create),
            ),
        ]
        .align_y(Vertical::Center);
        let mut page = Column::new().spacing(16).push(intro);
        if let Some(n) = &self.notice {
            page = page.push(
                container(
                    row![
                        text(&n.text).size(14).width(Fill),
                        button_for(
                            p,
                            l.pick("Close", "Cerrar"),
                            Kind::Plain,
                            Some(Message::Dismiss)
                        ),
                    ]
                    .align_y(Vertical::Center),
                )
                .padding([6, 14])
                .width(Fill)
                .style(style::notice(p, n.error)),
            );
        }
        let body = row![
            self.list().width(Length::FillPortion(10)),
            self.editor().width(Length::FillPortion(11)),
        ]
        .spacing(22);
        let mounted = self
            .slots
            .iter()
            .filter(|s| matches!(s, Slot::Mounted { .. }))
            .count();
        let status = row![
            container(Space::new(7, 7)).style(style::dot(if mounted > 0 { p.ok } else { p.sub })),
            faint(
                p,
                say!(
                    l,
                    "{mounted} of {} disks mounted",
                    "{mounted} de {} discos montados",
                    self.slots.len()
                ),
                13
            ),
            Space::with_width(Fill),
            faint(
                p,
                if busy {
                    l.pick("Operation in progress…", "Operación en curso…")
                } else {
                    l.pick(
                        "Saved passwords use Windows Credential Manager.",
                        "Las contraseñas guardadas usan el Administrador de credenciales de Windows.",
                    )
                },
                13,
            ),
        ]
        .spacing(8)
        .align_y(Vertical::Center);
        let credits = row![
            text(WINFSP).size(11).color(p.sub),
            text(WINFSP_URL)
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.accent_text),
        ]
        .spacing(10);
        let footer = column![status, credits].spacing(3);
        let page = page.push(scrollable(body).height(Fill)).push(footer);
        container(container(page).max_width(1120))
            .center_x(Fill)
            .padding([20, 24])
            .height(Fill)
            .into()
    }

    fn list(&self) -> container::Container<'_, Message> {
        let p = self.mode.palette();
        let l = self.lang;
        let profiles = self.store.profiles();
        if profiles.is_empty() {
            return container(
                column![
                    text(l.pick("No disks yet", "Todavía no hay discos")).size(18).font(SEMI),
                    faint(p, l.pick("Create a disk to mount a folder from an SSH server as a Windows drive.", "Crea un disco para montar una carpeta de un servidor SSH como unidad de Windows."), 14),
                    button_for(p, l.pick("Create disk", "Crear disco"), Kind::Primary, Some(Message::Create)),
                ]
                .spacing(10)
                .align_x(iced::Center),
            )
            .padding(40)
            .center_x(Fill)
            .style(style::surface(p));
        }
        let entries = profiles.iter().enumerate().map(|(i, p)| self.entry(i, p));
        container(Column::with_children(entries).spacing(10))
    }

    fn entry<'a>(&'a self, i: usize, p: &'a Profile) -> Ui<'a> {
        let pal = self.mode.palette();
        let l = self.lang;
        let (state, tone) = match (&self.slots[i], &self.pending) {
            (
                _,
                Some(Pending {
                    index,
                    op: Op::Mount { .. },
                }),
            ) if *index == i => (l.pick("Mounting…", "Montando…").to_owned(), Tone::Off),
            (
                _,
                Some(Pending {
                    index,
                    op: Op::Unmount,
                }),
            ) if *index == i => (l.pick("Unmounting…", "Desmontando…").to_owned(), Tone::On),
            (
                _,
                Some(Pending {
                    index,
                    op: Op::Reconnect,
                }),
            ) if *index == i => (
                l.pick("Reconnecting…", "Reconectando…").to_owned(),
                Tone::Off,
            ),
            (
                Slot::Lost {
                    profile,
                    warning: None,
                    ..
                },
                _,
            ) => (
                say!(
                    l,
                    "Disconnected · {}: no connection to the server",
                    "Desconectado · {}: sin conexión con el servidor",
                    profile.letter
                ),
                Tone::Warn,
            ),
            (Slot::Lost { profile, .. }, _) => (
                say!(
                    l,
                    "Disconnected · {}: unconfirmed writes",
                    "Desconectado · {}: escrituras sin confirmar",
                    profile.letter
                ),
                Tone::Danger,
            ),
            (
                Slot::Mounted {
                    profile, preferred, ..
                },
                _,
            ) => {
                let mut state = say!(l, "Mounted on {}:", "Montado en {}:", profile.letter);
                if profile.letter != *preferred {
                    state += &say!(
                        l,
                        " · temporary (preferred {preferred}:)",
                        " · temporal (preferida {preferred}:)"
                    );
                }
                if self.has_pending_changes(i) {
                    state += l.pick(" · changes not applied", " · cambios sin aplicar");
                }
                (state, Tone::On)
            }
            (Slot::Unconfirmed { profile }, _) => (
                say!(
                    l,
                    "Unmount not confirmed · {}: may still be mounted",
                    "Desmontaje sin confirmar · {}: puede seguir montada",
                    profile.letter
                ),
                Tone::Warn,
            ),
            (Slot::Idle, _) => (l.pick("Not mounted", "Sin montar").to_owned(), Tone::Off),
        };
        let mounted = matches!(self.slots[i], Slot::Mounted { .. });
        let (tone_fg, _) = style::tone(pal, tone);
        let unconfirmed = matches!(self.slots[i], Slot::Unconfirmed { .. });
        let lost = match &self.slots[i] {
            Slot::Lost { warning, .. } => Some(warning.is_some()),
            _ => None,
        };
        let access = match p.auth {
            Auth::Key(_) => l.pick("Private key", "Clave privada"),
            Auth::Saved(_) => l.pick("Saved password", "Contraseña guardada"),
            Auth::Ask => l.pick("Ask for password", "Pedir contraseña"),
        };
        let ready = self.pending.is_none() && self.prompt.is_none();
        let icon = container(
            column![
                // The letter really mapped, not the saved one, while a drive holds one.
                text(format!(
                    "{}:",
                    self.slots[i].claimed_letter().unwrap_or(p.letter)
                ))
                .size(16)
                .font(BOLD)
                .center(),
                container(Space::new(5, 5)).style(style::dot(tone_fg)),
            ]
            .spacing(2)
            .align_x(iced::Center),
        )
        .center(Length::Fixed(46.0))
        .style(style::drive(pal, tone));
        // The release warning belongs to the disk: it stays here when the banner changes.
        let warning = match &self.slots[i] {
            Slot::Lost {
                warning: Some(w), ..
            } => Some(text(w.as_str()).size(13).color(pal.danger)),
            _ => None,
        };
        let info = column![
            text(&p.name).size(16).font(SEMI),
            text(address(p))
                .size(13)
                .font(Font::MONOSPACE)
                .color(pal.accent_text),
            row![
                container(
                    row![
                        container(Space::new(7, 7)).style(style::dot(tone_fg)),
                        text(state).size(13).font(SEMI)
                    ]
                    .spacing(7)
                    .align_y(Vertical::Center)
                )
                .padding([3, 10])
                .style(style::pill(pal, tone)),
                faint(pal, access, 13),
            ]
            .spacing(10)
            .align_y(Vertical::Center),
        ]
        .push_maybe(warning)
        .spacing(4)
        .width(Fill);
        let toggle = button_for(
            pal,
            if mounted || lost.is_some() {
                l.pick("Unmount", "Desmontar")
            } else {
                l.pick("Mount", "Montar")
            },
            if mounted || lost.is_some() {
                Kind::Secondary
            } else {
                Kind::Soft
            },
            (ready && !unconfirmed).then_some(Message::Toggle(i)),
        )
        .width(112);
        let reconnect = lost.map(|warned| {
            button_for(
                pal,
                if warned {
                    l.pick("Acknowledge and reconnect", "Reconocer y reconectar")
                } else {
                    l.pick("Reconnect", "Reconectar")
                },
                Kind::Primary,
                ready.then_some(Message::Reconnect(i)),
            )
        });
        let edit = button_for(
            pal,
            l.pick("Edit", "Editar"),
            if self.selected == Some(i) {
                Kind::Selected
            } else {
                Kind::Plain
            },
            Some(Message::Edit(i)),
        );
        container(
            row![
                icon,
                info,
                Column::new()
                    .push_maybe(reconnect)
                    .push(toggle)
                    .push(edit)
                    .spacing(6)
                    .align_x(iced::Center)
            ]
            .spacing(12)
            .align_y(Vertical::Center),
        )
        .padding([14, 16])
        .width(Fill)
        .style(style::entry(pal, self.selected == Some(i)))
        .into()
    }

    fn editor(&self) -> container::Container<'_, Message> {
        let p = self.mode.palette();
        let l = self.lang;
        let Panel::Edit { index, form, error } = &self.panel else {
            let hint = if self.store.profiles().is_empty() {
                l.pick(
                    "When you create a disk you can configure it here.",
                    "Cuando crees un disco podrás configurarlo aquí.",
                )
            } else {
                l.pick(
                    "Select Edit on a disk or create a new one.",
                    "Selecciona Editar en un disco o crea uno nuevo.",
                )
            };
            return container(faint(p, hint, 14))
                .padding(28)
                .width(Fill)
                .style(style::surface(p));
        };
        let fresh = index.is_none();
        let submit_label = if fresh {
            l.pick("Create disk", "Crear disco")
        } else {
            l.pick("Save changes", "Guardar cambios")
        };
        let mut f = Column::new().spacing(12);
        f = f.push(
            row![
                column![
                    spaced(p, l.pick("Settings", "Configuración")),
                    text(if fresh {
                        l.pick("Create disk", "Crear disco")
                    } else {
                        l.pick("Edit disk", "Editar disco")
                    })
                    .size(23)
                    .font(SEMI),
                ]
                .spacing(2)
                .width(Fill),
                button_for(
                    p,
                    l.pick("Close", "Cerrar"),
                    Kind::Plain,
                    Some(Message::Close)
                ),
            ]
            .align_y(Vertical::Center),
        );
        if index.is_some_and(|i| matches!(self.slots[i], Slot::Mounted { .. })) {
            f = f.push(
                container(text(l.pick("This disk is mounted. Changes apply after you unmount it and mount it again.", "Este disco está montado. Los cambios se aplicarán al desmontarlo y volver a montarlo.")).size(14))
                    .padding([10, 12])
                    .width(Fill)
                    .style(style::notice(p, false)),
            );
        }
        let letters: Vec<Letter> = (self.letter_choices(*index).into_iter())
            .map(Letter)
            .collect();
        f = f
            .push(
                row![
                    labeled(
                        p,
                        l.pick("Name", "Nombre"),
                        input(
                            p,
                            l.pick("e.g. Projects", "Ej. Proyectos"),
                            &form.name,
                            Field::Name
                        )
                        .id(NAME_INPUT)
                    )
                    .width(Fill),
                    labeled(
                        p,
                        l.pick("Drive", "Unidad"),
                        pick_list(letters, form.letter.map(Letter), |l| Message::Letter(l.0))
                            .width(Fill)
                            .padding(10)
                            .style(style::pick(p))
                            .menu_style(style::menu(p))
                    )
                    .width(104),
                ]
                .spacing(14),
            )
            .push(
                row![
                    labeled(
                        p,
                        l.pick("Server (IP)", "Servidor (IP)"),
                        input(p, "192.168.1.24", &form.host, Field::Host)
                    )
                    .width(Fill),
                    labeled(
                        p,
                        l.pick("Port", "Puerto"),
                        input(p, "22", &form.port, Field::Port)
                    )
                    .width(104),
                ]
                .spacing(14),
            )
            .push(
                row![
                    labeled(
                        p,
                        l.pick("SSH user", "Usuario SSH"),
                        input(p, "dev", &form.user, Field::User)
                    )
                    .width(Fill),
                    labeled(
                        p,
                        l.pick("Remote folder", "Carpeta remota"),
                        input(p, l.pick("/data", "/datos"), &form.root, Field::Root)
                    )
                    .width(Fill),
                ]
                .spacing(14),
            )
            .push(auth_section(p, form, l));
        if let Some(letter) = self.unavailable_preferred() {
            f = f.push(
                container(text(say!(l, "{letter}: is in use right now by Windows or another disk. It stays saved as the preferred letter and will not change when you edit other fields; choose another letter here if you want to change it.", "{letter}: está ocupada ahora por Windows u otro disco. Sigue guardada como letra preferida y no cambiará aunque edites otros campos; elige otra letra aquí si quieres cambiarla.")).size(14))
                    .padding([8, 12])
                    .width(Fill)
                    .style(style::notice(p, false)),
            );
        }
        if let Some(e) = error {
            f = f.push(
                container(text(e).size(14))
                    .padding([8, 12])
                    .width(Fill)
                    .style(style::notice(p, true)),
            );
        }
        f = f.push(
            row![
                Space::with_width(Fill),
                button_for(
                    p,
                    l.pick("Cancel", "Cancelar"),
                    Kind::Secondary,
                    Some(Message::Close)
                ),
                button_for(p, submit_label, Kind::Primary, Some(Message::Submit)),
            ]
            .spacing(10),
        );
        container(f)
            .padding([22, 25])
            .width(Fill)
            .style(style::surface(p))
    }

    fn modal<'a>(&'a self, prompt: &'a Prompt) -> Ui<'a> {
        let p = self.mode.palette();
        let l = self.lang;
        let card: Ui<'a> = match prompt {
            Prompt::Secret { profile, input, .. } => {
                let ask = matches!(profile.auth, Auth::Ask);
                let label = if ask { l.pick("SSH password", "Contraseña SSH") } else { l.pick("Key passphrase (optional)", "Frase de la clave (opcional)") };
                let hint = if ask { l.pick("It will be requested at every mount and will not be saved.", "Se solicitará en cada montaje y no se guardará.") } else { l.pick("Leave it empty if the key has no passphrase. It will not be saved.", "Déjala vacía si la clave no tiene frase. No se guardará.") };
                let field = text_input("", input.as_str())
                    .secure(true)
                    .id(PROMPT_INPUT)
                    .on_input(|s| Message::PromptInput(Secret::new(s)))
                    .on_submit(Message::PromptSubmit)
                    .padding(10)
                    .style(style::input(p));
                column![
                    text(say!(l, "Mount {} ({}:)", "Montar {} ({}:)", profile.name, profile.letter)).size(23).font(SEMI),
                    container(text(format!("{} · {}", address(profile), profile.root)).size(13).font(Font::MONOSPACE))
                        .padding([8, 12]).width(Fill).style(style::notice(p, false)),
                    labeled(p, label, field),
                    faint(p, hint, 13),
                    buttons(p, l.pick("Cancel", "Cancelar"), l.pick("Mount", "Montar"), Message::PromptCancel, (!(ask && input.is_empty())).then_some(Message::PromptSubmit)),
                ]
                .spacing(12)
                .into()
            }
            Prompt::Release { purpose, disks, asked } => {
                let label = self
                    .mounted_profile(disks[*asked])
                    .map_or_else(String::new, |p| format!("{} ({}:)", p.name, p.letter));
                let (title, detail) = match purpose {
                    Purpose::Unmount => (say!(l, "Unmount {label}?", "¿Desmontar {label}?"), l.pick("The drive will no longer be available on this PC.", "La unidad dejará de estar disponible en este equipo.")),
                    Purpose::Reconnect => (say!(l, "Unmount {label} to reconnect?", "¿Desmontar {label} para reconectar?"), l.pick("The previous connection is released, then the disk is mounted again.", "Se libera la conexión anterior y después se vuelve a montar el disco.")),
                    Purpose::Quit => (say!(l, "Unmount {label} and exit NetDisk?", "¿Desmontar {label} y cerrar NetDisk?"), l.pick("NetDisk will not exit or unmount anything until you confirm every disk.", "NetDisk no se cierra ni desmonta nada hasta que confirmes todos los discos.")),
                };
                let progress = (disks.len() > 1).then(|| faint(p, say!(l, "Disk {} of {}", "Disco {} de {}", asked + 1, disks.len()), 13));
                column![
                    text(title).size(23).font(SEMI),
                    text(detail).size(14),
                ]
                .push_maybe(progress)
                .push(buttons(p, l.pick("No", "No"), l.pick("Yes", "Sí"), Message::PromptCancel, Some(Message::ConsentYes)))
                .spacing(12)
                .into()
            }
            Prompt::Conflict { index, manual, choice, error } => {
                let profile = &self.store.profiles()[*index];
                let letters: Vec<Letter> = self.alternatives(*index).into_iter().map(Letter).collect();
                let none = letters.is_empty();
                let mut card = column![
                    text(say!(l, "Drive {}: is not available", "La unidad {}: no está disponible", profile.letter)).size(23).font(SEMI),
                    text(say!(l, "“{}” is configured on {}:, but Windows or another disk is using that letter right now. You can mount it on another letter just this once: {}: stays saved as the preferred one and NetDisk will use it again when it is free.", "«{}» está configurado en {}:, pero esa letra la usa ahora Windows u otro disco. Puedes montarlo en otra letra solo esta vez: {}: seguirá guardada como preferida y NetDisk la volverá a usar cuando esté libre.", profile.name, profile.letter, profile.letter)).size(14),
                ]
                .spacing(12);
                if *manual {
                    card = card.push(labeled(
                        p,
                        l.pick("Alternative letter", "Letra alternativa"),
                        pick_list(letters, choice.map(Letter), |l| Message::ConflictPick(l.0))
                            .width(Fill)
                            .padding(10)
                            .style(style::pick(p))
                            .menu_style(style::menu(p)),
                    ));
                }
                if let Some(e) = error {
                    card = card.push(container(text(e).size(14)).padding([8, 12]).width(Fill).style(style::notice(p, true)));
                } else if none {
                    card = card.push(container(text(no_letters(l)).size(14)).padding([8, 12]).width(Fill).style(style::notice(p, true)));
                }
                let mut actions = row![
                    Space::with_width(Fill),
                    button_for(p, l.pick("Cancel", "Cancelar"), Kind::Secondary, Some(Message::PromptCancel)),
                ]
                .spacing(10);
                actions = if *manual {
                    actions.push(button_for(p, l.pick("Mount on this letter", "Montar en esta letra"), Kind::Primary, choice.map(|_| Message::PromptSubmit)))
                } else {
                    actions
                        .push(button_for(p, l.pick("Assign manually", "Asignar manualmente"), Kind::Secondary, (!none).then_some(Message::ConflictManual)))
                        .push(button_for(p, l.pick("Auto-assign", "Autoasignar"), Kind::Primary, (!none).then_some(Message::ConflictAuto)))
                };
                card.push(actions).into()
            }
            Prompt::Trust { profile, fingerprint, .. } => column![
                text(l.pick("Trust this server?", "¿Confiar en este servidor?")).size(23).font(SEMI),
                text(say!(l, "NetDisk does not recognize the fingerprint of {}. Check that it matches the server's before continuing.", "NetDisk no reconoce la huella de {}. Comprueba que coincide con la del servidor antes de continuar.", address(profile))).size(14),
                container(text(fingerprint).size(14).font(Font::MONOSPACE)).padding([8, 12]).width(Fill).style(style::notice(p, false)),
                buttons(p, l.pick("Cancel", "Cancelar"), l.pick("Trust and mount", "Confiar y montar"), Message::PromptCancel, Some(Message::TrustAccept)),
            ]
            .spacing(12)
            .into(),
        };
        container(
            container(card)
                .padding([22, 25])
                .max_width(528)
                .style(style::surface(p)),
        )
        .center(Fill)
        .padding(16)
        .style(style::backdrop(p))
        .into()
    }
}

fn buttons<'a>(p: Pal, cancel: &'a str, ok: &'a str, no: Message, yes: Option<Message>) -> Ui<'a> {
    row![
        Space::with_width(Fill),
        button_for(p, cancel, Kind::Secondary, Some(no)),
        button_for(p, ok, Kind::Primary, yes)
    ]
    .spacing(10)
    .into()
}

fn labeled<'a>(p: Pal, label: &str, input: impl Into<Ui<'a>>) -> container::Container<'a, Message> {
    container(column![spaced(p, label), input.into()].spacing(6))
}

fn input<'a>(
    p: Pal,
    hint: &'a str,
    value: &'a str,
    field: Field,
) -> text_input::TextInput<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| Message::Text(field, s))
        .on_submit(Message::Submit)
        .padding(10)
        .style(style::input(p))
}

fn auth_section(p: Pal, form: &Form, l: Language) -> Ui<'_> {
    let tab = |label: &'static str, method| {
        let kind = if form.method == method {
            Kind::Selected
        } else {
            Kind::Plain
        };
        button_for(p, label, kind, Some(Message::Method(method))).width(Fill)
    };
    let methods = container(
        row![
            tab(l.pick("Password", "Contraseña"), Method::Password),
            tab(l.pick("Private key", "Clave privada"), Method::Key)
        ]
        .spacing(4),
    )
    .padding(4)
    .style(style::inset(p));
    let detail: Ui<'_> = match form.method {
        Method::Password => {
            let mut c = column![
                checkbox(
                    l.pick("Save password in Windows", "Guardar contraseña en Windows"),
                    form.save
                )
                .on_toggle(Message::SaveToggled)
                .style(style::check(p))
            ]
            .spacing(8);
            if form.save {
                let hint = if form.has_saved_password() {
                    l.pick(
                        "Leave it empty to keep the saved password.",
                        "Déjala vacía para conservar la contraseña guardada.",
                    )
                } else {
                    l.pick(
                        "It will be saved in Windows Credential Manager.",
                        "Se guardará en el Administrador de credenciales de Windows.",
                    )
                };
                c = c
                    .push(labeled(
                        p,
                        l.pick("SSH password", "Contraseña SSH"),
                        text_input("", form.password.as_str())
                            .secure(true)
                            .on_input(|s| Message::Password(Secret::new(s)))
                            .on_submit(Message::Submit)
                            .padding(10)
                            .style(style::input(p)),
                    ))
                    .push(faint(p, hint, 13));
            } else {
                c = c.push(faint(
                    p,
                    l.pick(
                        "You will be asked for the password each time you mount this disk.",
                        "Se pedirá la contraseña cada vez que montes este disco.",
                    ),
                    13,
                ));
            }
            c.into()
        }
        Method::Key => {
            let shown = form
                .keyfile
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            column![
                row![
                    labeled(p, l.pick("Private key path", "Ruta de la clave privada"), text_input(l.pick("Select a file", "Selecciona un archivo"), &shown).padding(10).style(style::input(p))).width(Fill),
                    column![Space::with_height(Fill), button_for(p, l.pick("Browse…", "Examinar…"), Kind::Secondary, Some(Message::PickKey))].height(66),
                ]
                .spacing(10),
                faint(p, l.pick("Only the path is saved, not the file's contents. The key passphrase is requested when mounting.", "Solo se guarda la ruta, no el contenido del archivo. La frase de la clave se pide al montar."), 13),
            ]
            .spacing(8)
            .into()
        }
    };
    column![
        spaced(p, l.pick("Authentication", "Autenticación")),
        methods,
        detail
    ]
    .spacing(10)
    .into()
}
