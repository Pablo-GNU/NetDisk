//! Layout of design/netdisk-ssh/03-panel.html: header, disk list and side editor.

use crate::app::*;
use crate::form::{Field, Form, Method};
use crate::style::{self, Kind};
use iced::font::Weight;
use iced::widget::{
    Column, Space, button, checkbox, column, container, opaque, pick_list, row, scrollable, stack,
    text, text_input,
};
use iced::{Element, Fill, Font, Length, Theme, alignment::Vertical};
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

#[derive(Clone, Copy, PartialEq)]
struct Letter(char);

impl fmt::Display for Letter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.0)
    }
}

fn faint<'a>(t: impl text::IntoFragment<'a>, size: u16) -> text::Text<'a> {
    text(t).size(size).color(style::SUB)
}

fn button_for<'a>(
    label: &'a str,
    kind: Kind,
    msg: Option<Message>,
) -> iced::widget::Button<'a, Message> {
    button(text(label).size(14).font(SEMI).center())
        .padding([10, 16])
        .style(style::action(kind))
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
        let logo = container(text("N").size(20).font(BOLD).color(style::WHITE).center())
            .center(36)
            .style(|_: &Theme| container::Style {
                background: Some(style::ACTION.into()),
                border: iced::Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        container(
            row![
                logo,
                text("NetDisk").size(21).font(BOLD),
                Space::with_width(Fill),
                faint("Este equipo", 14)
            ]
            .spacing(10)
            .align_y(Vertical::Center),
        )
        .padding([14, 28])
        .width(Fill)
        .style(style::header)
        .into()
    }

    fn main(&self) -> Ui<'_> {
        let busy = self.pending.is_some();
        let intro = row![
            text("Mis discos").size(28).font(BOLD),
            Space::with_width(Fill),
            button_for("Crear disco", Kind::Primary, Some(Message::Create)),
        ]
        .align_y(Vertical::Center);
        let mut page = Column::new().spacing(16).push(intro);
        if let Some(n) = &self.notice {
            page = page.push(
                container(
                    row![
                        text(&n.text).size(14).width(Fill),
                        button_for("Cerrar", Kind::Plain, Some(Message::Dismiss)),
                    ]
                    .align_y(Vertical::Center),
                )
                .padding([6, 14])
                .width(Fill)
                .style(style::notice(n.error)),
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
        let footer = row![
            container(Space::new(7, 7)).style(style::dot(style::GREEN)),
            faint(
                format!("{mounted} de {} discos montados", self.slots.len()),
                13
            ),
            Space::with_width(Fill),
            faint(
                if busy {
                    "Operación en curso…"
                } else {
                    "Las contraseñas guardadas usan el Administrador de credenciales de Windows."
                },
                13,
            ),
        ]
        .spacing(8)
        .align_y(Vertical::Center);
        let page = page.push(scrollable(body).height(Fill)).push(footer);
        container(container(page).max_width(1120))
            .center_x(Fill)
            .padding([20, 24])
            .height(Fill)
            .into()
    }

    fn list(&self) -> container::Container<'_, Message> {
        let profiles = self.store.profiles();
        if profiles.is_empty() {
            return container(
                column![
                    text("Todavía no hay discos").size(18).font(SEMI),
                    faint("Crea un disco para montar una carpeta de un servidor SSH como unidad de Windows.", 14),
                    button_for("Crear disco", Kind::Primary, Some(Message::Create)),
                ]
                .spacing(10)
                .align_x(iced::Center),
            )
            .padding(40)
            .center_x(Fill)
            .style(style::surface);
        }
        let entries = profiles.iter().enumerate().map(|(i, p)| self.entry(i, p));
        container(Column::with_children(entries).spacing(10))
    }

    fn entry<'a>(&'a self, i: usize, p: &'a Profile) -> Ui<'a> {
        let (state, on) = match (&self.slots[i], &self.pending) {
            (
                _,
                Some(Pending {
                    index,
                    op: Op::Mount { .. },
                }),
            ) if *index == i => ("Montando…".to_owned(), false),
            (
                _,
                Some(Pending {
                    index,
                    op: Op::Unmount,
                }),
            ) if *index == i => ("Desmontando…".to_owned(), true),
            (
                _,
                Some(Pending {
                    index,
                    op: Op::Reconnect,
                }),
            ) if *index == i => ("Reconectando…".to_owned(), false),
            (
                Slot::Lost {
                    profile,
                    warning: None,
                    ..
                },
                _,
            ) => (
                format!(
                    "Desconectado · {}: sin conexión con el servidor",
                    profile.letter
                ),
                false,
            ),
            (Slot::Lost { profile, .. }, _) => (
                format!(
                    "Desconectado · {}: escrituras sin confirmar",
                    profile.letter
                ),
                false,
            ),
            (Slot::Mounted { profile, .. }, _) if self.has_pending_changes(i) => (
                format!("Montado en {}: · cambios sin aplicar", profile.letter),
                true,
            ),
            (Slot::Mounted { profile, .. }, _) => (format!("Montado en {}:", profile.letter), true),
            (Slot::Unconfirmed { profile }, _) => (
                format!(
                    "Desmontaje sin confirmar · {}: puede seguir montada",
                    profile.letter
                ),
                false,
            ),
            (Slot::Idle, _) => ("Sin montar".to_owned(), false),
        };
        let mounted = matches!(self.slots[i], Slot::Mounted { .. });
        let unconfirmed = matches!(self.slots[i], Slot::Unconfirmed { .. });
        let lost = match &self.slots[i] {
            Slot::Lost { warning, .. } => Some(warning.is_some()),
            _ => None,
        };
        let access = match p.auth {
            Auth::Key(_) => "Clave privada",
            Auth::Saved(_) => "Contraseña guardada",
            Auth::Ask => "Pedir contraseña",
        };
        let ready = self.pending.is_none() && self.prompt.is_none();
        let icon = container(
            column![
                text(format!("{}:", p.letter)).size(16).font(BOLD).center(),
                container(Space::new(5, 5)).style(style::dot(if mounted {
                    color_on()
                } else {
                    style::WHITE
                })),
            ]
            .spacing(2)
            .align_x(iced::Center),
        )
        .center(Length::Fixed(46.0))
        .style(style::drive(mounted));
        // The release warning belongs to the disk: it stays here when the banner changes.
        let warning = match &self.slots[i] {
            Slot::Lost {
                warning: Some(w), ..
            } => Some(text(w.as_str()).size(13).color(style::DANGER)),
            _ => None,
        };
        let info = column![
            text(&p.name).size(16).font(SEMI),
            text(address(p))
                .size(13)
                .font(Font::MONOSPACE)
                .color(style::SUB),
            row![
                container(
                    row![
                        container(Space::new(7, 7)).style(style::dot(if on {
                            style::GREEN
                        } else {
                            style::SUB
                        })),
                        text(state).size(13).font(SEMI)
                    ]
                    .spacing(7)
                    .align_y(Vertical::Center)
                )
                .padding([3, 10])
                .style(style::pill(on)),
                faint(access, 13),
            ]
            .spacing(10)
            .align_y(Vertical::Center),
        ]
        .push_maybe(warning)
        .spacing(4)
        .width(Fill);
        let toggle = button_for(
            if mounted || lost.is_some() {
                "Desmontar"
            } else {
                "Montar"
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
                if warned {
                    "Reconocer y reconectar"
                } else {
                    "Reconectar"
                },
                Kind::Primary,
                ready.then_some(Message::Reconnect(i)),
            )
        });
        let edit = button_for(
            "Editar",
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
        .style(style::entry(self.selected == Some(i)))
        .into()
    }

    fn editor(&self) -> container::Container<'_, Message> {
        let Panel::Edit { index, form, error } = &self.panel else {
            let hint = if self.store.profiles().is_empty() {
                "Cuando crees un disco podrás configurarlo aquí."
            } else {
                "Selecciona Editar en un disco o crea uno nuevo."
            };
            return container(faint(hint, 14))
                .padding(28)
                .width(Fill)
                .style(style::surface);
        };
        let fresh = index.is_none();
        let submit_label = if fresh {
            "Crear disco"
        } else {
            "Guardar cambios"
        };
        let mut f = Column::new().spacing(12);
        f = f.push(
            row![
                text(if fresh { "Crear disco" } else { "Editar disco" })
                    .size(23)
                    .font(SEMI)
                    .width(Fill),
                button_for("Cerrar", Kind::Plain, Some(Message::Close)),
            ]
            .align_y(Vertical::Center),
        );
        if index.is_some_and(|i| matches!(self.slots[i], Slot::Mounted { .. })) {
            f = f.push(
                container(text("Este disco está montado. Los cambios se aplicarán al desmontarlo y volver a montarlo.").size(14))
                    .padding([10, 12])
                    .width(Fill)
                    .style(style::notice(false)),
            );
        }
        let letters: Vec<Letter> = self.free_letters(*index).into_iter().map(Letter).collect();
        f = f
            .push(
                row![
                    labeled(
                        "Nombre",
                        input("Ej. Proyectos", &form.name, Field::Name).id(NAME_INPUT)
                    )
                    .width(Fill),
                    labeled(
                        "Unidad",
                        pick_list(letters, form.letter.map(Letter), |l| Message::Letter(l.0))
                            .width(Fill)
                    )
                    .width(104),
                ]
                .spacing(14),
            )
            .push(
                row![
                    labeled(
                        "Servidor (IP)",
                        input("192.168.1.24", &form.host, Field::Host)
                    )
                    .width(Fill),
                    labeled("Puerto", input("22", &form.port, Field::Port)).width(104),
                ]
                .spacing(14),
            )
            .push(
                row![
                    labeled("Usuario SSH", input("dev", &form.user, Field::User)).width(Fill),
                    labeled("Carpeta remota", input("/datos", &form.root, Field::Root)).width(Fill),
                ]
                .spacing(14),
            )
            .push(auth_section(form));
        if let Some(e) = error {
            f = f.push(text(e).size(14).color(style::DANGER));
        }
        f = f.push(
            row![
                Space::with_width(Fill),
                button_for("Cancelar", Kind::Secondary, Some(Message::Close)),
                button_for(submit_label, Kind::Primary, Some(Message::Submit)),
            ]
            .spacing(10),
        );
        container(f)
            .padding([22, 25])
            .width(Fill)
            .style(style::surface)
    }

    fn modal<'a>(&'a self, prompt: &'a Prompt) -> Ui<'a> {
        let card: Ui<'a> = match prompt {
            Prompt::Secret { profile, input, .. } => {
                let ask = matches!(profile.auth, Auth::Ask);
                let label = if ask { "Contraseña SSH" } else { "Frase de la clave (opcional)" };
                let hint = if ask { "Se solicitará en cada montaje y no se guardará." } else { "Déjala vacía si la clave no tiene frase. No se guardará." };
                let field = text_input("", input.as_str())
                    .secure(true)
                    .id(PROMPT_INPUT)
                    .on_input(|s| Message::PromptInput(Secret::new(s)))
                    .on_submit(Message::PromptSubmit)
                    .padding(10)
                    .style(style::input);
                column![
                    text(format!("Montar {} ({}:)", profile.name, profile.letter)).size(23).font(SEMI),
                    container(text(format!("{} · {}", address(profile), profile.root)).size(13).font(Font::MONOSPACE))
                        .padding([8, 12]).width(Fill).style(style::notice(false)),
                    labeled(label, field),
                    faint(hint, 13),
                    buttons("Cancelar", "Montar", Message::PromptCancel, (!(ask && input.is_empty())).then_some(Message::PromptSubmit)),
                ]
                .spacing(12)
                .into()
            }
            Prompt::Release { purpose, disks, asked } => {
                let label = self
                    .mounted_profile(disks[*asked])
                    .map_or_else(String::new, |p| format!("{} ({}:)", p.name, p.letter));
                let (title, detail) = match purpose {
                    Purpose::Unmount => (format!("¿Desmontar {label}?"), "La unidad dejará de estar disponible en este equipo."),
                    Purpose::Reconnect => (format!("¿Desmontar {label} para reconectar?"), "Se libera la conexión anterior y después se vuelve a montar el disco."),
                    Purpose::Quit => (format!("¿Desmontar {label} y cerrar NetDisk?"), "NetDisk no se cierra ni desmonta nada hasta que confirmes todos los discos."),
                };
                let progress = (disks.len() > 1).then(|| faint(format!("Disco {} de {}", asked + 1, disks.len()), 13));
                column![
                    text(title).size(23).font(SEMI),
                    text(detail).size(14),
                ]
                .push_maybe(progress)
                .push(buttons("No", "Sí", Message::PromptCancel, Some(Message::ConsentYes)))
                .spacing(12)
                .into()
            }
            Prompt::Trust { profile, fingerprint, .. } => column![
                text("¿Confiar en este servidor?").size(23).font(SEMI),
                text(format!("NetDisk no reconoce la huella de {}. Comprueba que coincide con la del servidor antes de continuar.", address(profile))).size(14),
                container(text(fingerprint).size(14).font(Font::MONOSPACE)).padding([8, 12]).width(Fill).style(style::notice(false)),
                buttons("Cancelar", "Confiar y montar", Message::PromptCancel, Some(Message::TrustAccept)),
            ]
            .spacing(12)
            .into(),
        };
        container(
            container(card)
                .padding([22, 25])
                .max_width(528)
                .style(style::surface),
        )
        .center(Fill)
        .padding(16)
        .style(style::backdrop)
        .into()
    }
}

fn color_on() -> iced::Color {
    iced::color!(0x83ffd0)
}

fn buttons<'a>(cancel: &'a str, ok: &'a str, no: Message, yes: Option<Message>) -> Ui<'a> {
    row![
        Space::with_width(Fill),
        button_for(cancel, Kind::Secondary, Some(no)),
        button_for(ok, Kind::Primary, yes)
    ]
    .spacing(10)
    .into()
}

fn labeled<'a>(label: &'a str, input: impl Into<Ui<'a>>) -> container::Container<'a, Message> {
    container(column![text(label).size(14).font(SEMI), input.into()].spacing(6))
}

fn input<'a>(hint: &'a str, value: &'a str, field: Field) -> text_input::TextInput<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| Message::Text(field, s))
        .on_submit(Message::Submit)
        .padding(10)
        .style(style::input)
}

fn auth_section(form: &Form) -> Ui<'_> {
    let tab = |label: &'static str, method| {
        let kind = if form.method == method {
            Kind::Selected
        } else {
            Kind::Plain
        };
        button_for(label, kind, Some(Message::Method(method))).width(Fill)
    };
    let methods = container(
        row![
            tab("Contraseña", Method::Password),
            tab("Clave privada", Method::Key)
        ]
        .spacing(4),
    )
    .padding(4)
    .style(|_: &Theme| container::Style {
        background: Some(style::BG.into()),
        border: iced::Border {
            color: style::LINE,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    });
    let detail: Ui<'_> = match form.method {
        Method::Password => {
            let mut c = column![
                checkbox("Guardar contraseña en Windows", form.save)
                    .on_toggle(Message::SaveToggled)
            ]
            .spacing(8);
            if form.save {
                let hint = if form.has_saved_password() {
                    "Déjala vacía para conservar la contraseña guardada."
                } else {
                    "Se guardará en el Administrador de credenciales de Windows."
                };
                c = c
                    .push(labeled(
                        "Contraseña SSH",
                        text_input("", form.password.as_str())
                            .secure(true)
                            .on_input(|s| Message::Password(Secret::new(s)))
                            .on_submit(Message::Submit)
                            .padding(10)
                            .style(style::input),
                    ))
                    .push(faint(hint, 13));
            } else {
                c = c.push(faint(
                    "Se pedirá la contraseña cada vez que montes este disco.",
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
                    labeled("Ruta de la clave privada", text_input("Selecciona un archivo", &shown).padding(10).style(style::input)).width(Fill),
                    column![Space::with_height(Fill), button_for("Examinar…", Kind::Secondary, Some(Message::PickKey))].height(66),
                ]
                .spacing(10),
                faint("Solo se guarda la ruta, no el contenido del archivo. La frase de la clave se pide al montar.", 13),
            ]
            .spacing(8)
            .into()
        }
    };
    column![text("Autenticación").size(14).font(SEMI), methods, detail]
        .spacing(10)
        .into()
}
