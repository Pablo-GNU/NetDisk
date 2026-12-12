//! Layout of design/netdisk-ssh/03-panel.html: header, disk list and side editor.

use crate::app::*;
use crate::ellipsis::ellipsis;
use crate::form::{Field, Form, Method};
use crate::glyphs::{self, Symbol};
use crate::language::say;
use crate::style::{self, Kind, Tone};
use crate::theme::{Mode, Pal};
use iced::font::Weight;
use iced::widget::tooltip::Position;
use iced::widget::{
    Column, Row, Space, button, checkbox, column, container, opaque, pick_list, row, scrollable,
    stack, text, text_input, tooltip,
};
use iced::{Color, Element, Fill, Font, Length, Size, alignment::Vertical};
use netdisk::locale::Language;
use netdisk::profile::{Auth, Profile};
use std::fmt;

#[path = "licenses.rs"]
pub(crate) mod licenses;

type Ui<'a> = Element<'a, Message>;

/// Width of the editor column; the disk list takes the rest.
pub(crate) const EDITOR_WIDTH: f32 = 580.0;

/// Id of the editor's container: the tests measure everything inside it.
pub(crate) fn editor_id() -> container::Id {
    container::Id::new("editor")
}

/// Smallest window the panel allows: the largest editor (see `layout_tests`) fits whole.
pub(crate) const MIN_SIZE: Size = Size::new(1100.0, 680.0);
/// Size of a new window.
pub(crate) const DEFAULT_SIZE: Size = Size::new(1180.0, 700.0);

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
        .padding([9, 16])
        .style(style::action(p, kind))
        .on_press_maybe(msg)
}

/// A single-line label with the full text in a tooltip.
fn clipped<'a>(p: Pal, full: String, line: crate::ellipsis::Ellipsis<iced::Renderer>) -> Ui<'a> {
    tooltip(
        line,
        container(text(full).size(13).wrapping(text::Wrapping::WordOrGlyph))
            .padding([5, 10])
            .max_width(480)
            .style(style::tip(p)),
        Position::Bottom,
    )
    .gap(6)
    .snap_within_viewport(true)
    .into()
}

/// The page's frame: centred, at most 1120 wide, filling the height.
fn frame(content: Ui<'_>) -> Ui<'_> {
    container(container(content).max_width(1120).height(Fill))
        .center_x(Fill)
        .padding([10, 24])
        .height(Fill)
        .into()
}

fn address(p: &Profile) -> String {
    format!("{}@{}:{}", p.user, p.host, p.port)
}

/// Second line of a card: who connects where, and to which remote folder.
pub(crate) fn identity(p: &Profile) -> String {
    let slash = if p.root.starts_with('/') { "" } else { "/" };
    format!("{}{slash}{}", address(p), p.root)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Toggle {
    Mount,
    Unmount,
}

/// What a card's buttons are for and whether they can be pressed (see `App::controls`).
pub(crate) struct Controls {
    pub toggle: Toggle,
    pub toggle_on: bool,
    /// `Some(true)` when the release ended with a write warning that must be acknowledged.
    pub reconnect: Option<bool>,
    pub reconnect_on: bool,
}

/// Glyph colour that reads on this button's background in either palette.
fn glyph_color(p: Pal, kind: Kind, enabled: bool) -> Color {
    match (enabled, kind) {
        (false, _) => Color { a: 0.6, ..p.sub },
        (_, Kind::Primary) => p.on_primary,
        (_, Kind::Secondary) => p.ink,
        _ => p.accent_text,
    }
}

/// An icon-only button with a generous target and a tooltip in the current language.
fn icon_button<'a>(
    p: Pal,
    symbol: Symbol,
    size: f32,
    kind: Kind,
    tip: &'a str,
    msg: Option<Message>,
) -> Ui<'a> {
    icon_button_sized(p, symbol, size, (size * 2.0).max(48.0), kind, tip, msg)
}

/// Same, with an explicit square target (the compact action row of a card).
fn icon_button_sized<'a>(
    p: Pal,
    symbol: Symbol,
    size: f32,
    side: f32,
    kind: Kind,
    tip: &'a str,
    msg: Option<Message>,
) -> Ui<'a> {
    let face = container(glyphs::glyph(
        symbol,
        size,
        glyph_color(p, kind, msg.is_some()),
    ))
    .center(Length::Fixed(side));
    tooltip(
        button(face)
            .padding(0)
            .style(style::action(p, kind))
            .on_press_maybe(msg),
        container(text(tip).size(13))
            .padding([5, 10])
            .style(style::tip(p)),
        Position::Bottom,
    )
    .gap(6)
    .snap_within_viewport(true)
    .into()
}

impl App {
    pub fn view(&self) -> Ui<'_> {
        let mut page = stack![column![self.header(), self.main()]];
        // One overlay at a time. The licenses window is only a reading layer: a prompt takes
        // its place, and the licenses (still open in the state) reappear once it is answered.
        if let Some(prompt) = &self.prompt {
            page = page.push(opaque(self.modal(prompt)));
        } else if self.licenses {
            page = page.push(opaque(self.licenses_modal()));
        }
        page.into()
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
                icon_button(
                    p,
                    Symbol::Licenses,
                    20.0,
                    Kind::Plain,
                    l.pick("Licenses", "Licencias"),
                    self.prompt.is_none().then_some(Message::Licenses),
                ),
            ]
            .spacing(12)
            .align_y(Vertical::Center),
        )
        .padding([8, 24])
        .width(Fill)
        .style(style::header(p))
        .into()
    }

    fn main(&self) -> Ui<'_> {
        let p = self.mode.palette();
        let l = self.lang;
        // The message about the last operation. It sits in the disk column, never above the
        // editor, so however long it is it cannot take height from the form.
        let notice = self.notice.as_ref().map(|n| {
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
            .style(style::notice(p, n.error))
        });
        if self.store.profiles().is_empty() {
            // Nothing configured: one large call to action, or the first editor.
            if self.first_run() {
                let tip = l.pick(
                    "Create your first disk: mount a folder from an SSH server as a Windows drive",
                    "Crea tu primer disco: monta una carpeta de un servidor SSH como unidad de Windows",
                );
                let create = icon_button(
                    p,
                    Symbol::Create,
                    64.0,
                    Kind::Primary,
                    tip,
                    Some(Message::Create),
                );
                return frame(
                    Column::new()
                        .spacing(16)
                        .push_maybe(notice)
                        .push(container(create).center(Fill))
                        .into(),
                );
            }
            // The editor is centred; a notice takes the free column beside it.
            let left: Ui<'_> = match notice {
                Some(n) => n.into(),
                None => Space::with_width(Fill).into(),
            };
            let right = self.notice.is_none().then(|| Space::with_width(Fill));
            return frame(
                row![left, self.editor()]
                    .push_maybe(right)
                    .spacing(22)
                    .height(Fill)
                    .into(),
            );
        }
        // The header and the editor stay put: only the list of disks scrolls.
        let entries = (0..self.slots.len()).map(|i| self.entry(i, &self.store.profiles()[i]));
        let list = Column::new()
            .spacing(12)
            .push(
                row![
                    text(l.pick("My disks", "Mis discos")).size(28).font(BOLD),
                    Space::with_width(Fill),
                    icon_button(
                        p,
                        Symbol::Create,
                        24.0,
                        Kind::Primary,
                        l.pick("Create disk", "Crear disco"),
                        Some(Message::Create),
                    ),
                ]
                .align_y(Vertical::Center),
            )
            .push_maybe(notice)
            .push(
                scrollable(Column::with_children(entries).spacing(10).padding([4, 2]))
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().spacing(8),
                    ))
                    .width(Fill)
                    .height(Fill),
            )
            .width(Fill)
            .height(Fill);
        let body = row![list, self.editor()].spacing(22).height(Fill);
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
                if self.pending.is_some() {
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
        frame(column![body, status].spacing(10).height(Fill).into())
    }

    /// Nothing configured and no editor open: the screen is one create button.
    pub(crate) fn first_run(&self) -> bool {
        self.store.profiles().is_empty() && matches!(self.panel, Panel::Empty)
    }

    /// What the buttons of card `i` do and whether they may be pressed right now.
    pub(crate) fn controls(&self, i: usize) -> Controls {
        let lost = match &self.slots[i] {
            Slot::Lost { warning, .. } => Some(warning.is_some()),
            _ => None,
        };
        let ready = self.pending.is_none() && self.prompt.is_none();
        let unconfirmed = matches!(self.slots[i], Slot::Unconfirmed { .. });
        Controls {
            toggle: if matches!(self.slots[i], Slot::Mounted { .. }) || lost.is_some() {
                Toggle::Unmount
            } else {
                Toggle::Mount
            },
            toggle_on: ready && !unconfirmed,
            reconnect: lost,
            reconnect_on: ready,
        }
    }

    /// The only line a card shows besides name and address: everything that is not the
    /// ordinary "not mounted" / "mounted" (those are the drive glyph and the button).
    pub(crate) fn status_note(&self, i: usize) -> Option<(String, Tone)> {
        let l = self.lang;
        let doing = match &self.pending {
            Some(Pending { index, op }) if *index == i => Some(match op {
                Op::Mount { .. } => (l.pick("Mounting…", "Montando…"), Tone::Off),
                Op::Unmount => (l.pick("Unmounting…", "Desmontando…"), Tone::On),
                Op::Reconnect => (l.pick("Reconnecting…", "Reconectando…"), Tone::Off),
            }),
            _ => None,
        };
        if let Some((text, tone)) = doing {
            return Some((text.to_owned(), tone));
        }
        match &self.slots[i] {
            Slot::Lost {
                profile,
                warning: None,
                ..
            } => Some((
                say!(
                    l,
                    "Disconnected · {}: no connection to the server",
                    "Desconectado · {}: sin conexión con el servidor",
                    profile.letter
                ),
                Tone::Warn,
            )),
            Slot::Lost { profile, .. } => Some((
                say!(
                    l,
                    "Disconnected · {}: unconfirmed writes",
                    "Desconectado · {}: escrituras sin confirmar",
                    profile.letter
                ),
                Tone::Danger,
            )),
            Slot::Mounted {
                profile, preferred, ..
            } => {
                let temporary = profile.letter != *preferred;
                let changed = self.has_pending_changes(i);
                if !temporary && !changed {
                    return None;
                }
                let mut state = say!(l, "Mounted on {}:", "Montado en {}:", profile.letter);
                if temporary {
                    state += &say!(
                        l,
                        " · temporary (preferred {preferred}:)",
                        " · temporal (preferida {preferred}:)"
                    );
                }
                if changed {
                    state += l.pick(" · changes not applied", " · cambios sin aplicar");
                }
                Some((state, Tone::On))
            }
            Slot::Unconfirmed { profile } => Some((
                say!(
                    l,
                    "Unmount not confirmed · {}: may still be mounted",
                    "Desmontaje sin confirmar · {}: puede seguir montada",
                    profile.letter
                ),
                Tone::Warn,
            )),
            Slot::Idle => None,
        }
    }

    fn entry<'a>(&'a self, i: usize, p: &'a Profile) -> Ui<'a> {
        let pal = self.mode.palette();
        let l = self.lang;
        let c = self.controls(i);
        let mounted = matches!(self.slots[i], Slot::Mounted { .. });
        // The letter really mapped, not the saved one, while a drive holds one.
        let letter = self.slots[i].claimed_letter().unwrap_or(p.letter);
        let drive = glyphs::drive(letter, mounted, self.mode == Mode::Dark);
        // One line each, cut with "…" at the width the card really has; the tooltip has it all.
        let full = identity(p);
        let info = column![
            clipped(pal, p.name.clone(), ellipsis(&p.name).size(17).font(SEMI)),
            clipped(
                pal,
                full.clone(),
                ellipsis(&full)
                    .size(13)
                    .font(Font::MONOSPACE)
                    .color(pal.accent_text)
            ),
        ]
        .spacing(4)
        .width(Fill);
        // Exceptions sit below the identity row, so they never squeeze the text or controls.
        let mut extra = Column::new().spacing(6);
        let mut has_extra = false;
        if let Some((note, tone)) = self.status_note(i) {
            let (fg, _) = style::tone(pal, tone);
            has_extra = true;
            extra = extra.push(
                container(
                    row![
                        container(Space::new(7, 7)).style(style::dot(fg)),
                        text(note).size(13).font(SEMI)
                    ]
                    .spacing(7)
                    .align_y(Vertical::Center),
                )
                .padding([3, 10])
                .style(style::pill(pal, tone)),
            );
        }
        // The release warning belongs to the disk: it stays here when the banner changes.
        if let Slot::Lost {
            warning: Some(w), ..
        } = &self.slots[i]
        {
            has_extra = true;
            extra = extra.push(text(w.as_str()).size(13).color(pal.danger));
        }
        let msg = c.reconnect_on.then_some(Message::Reconnect(i));
        // A write warning is acknowledged by a full-width, spelled-out control of its own.
        let acknowledge = (c.reconnect == Some(true)).then(|| {
            let color = glyph_color(pal, Kind::Primary, msg.is_some());
            button(
                row![
                    glyphs::glyph(Symbol::Reconnect, 22.0, color),
                    text(l.pick("Acknowledge and reconnect", "Reconocer y reconectar"))
                        .size(13)
                        .font(SEMI)
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            )
            .width(Fill)
            .padding([10, 14])
            .style(style::action(pal, Kind::Primary))
            .on_press_maybe(msg.clone())
        });
        let side = 40.0;
        let reconnect = (c.reconnect == Some(false)).then(|| {
            icon_button_sized(
                pal,
                Symbol::Reconnect,
                22.0,
                side,
                Kind::Primary,
                l.pick("Reconnect", "Reconectar"),
                msg,
            )
        });
        let toggle = match c.toggle {
            Toggle::Mount => (Symbol::Mount, Kind::Soft, l.pick("Mount", "Montar")),
            Toggle::Unmount => (
                Symbol::Unmount,
                Kind::Secondary,
                l.pick("Unmount", "Desmontar"),
            ),
        };
        let toggle = icon_button_sized(
            pal,
            toggle.0,
            22.0,
            side,
            toggle.1,
            toggle.2,
            c.toggle_on.then_some(Message::Toggle(i)),
        );
        let edit = icon_button_sized(
            pal,
            Symbol::Edit,
            22.0,
            side,
            if self.selected == Some(i) {
                Kind::Selected
            } else {
                Kind::Plain
            },
            l.pick("Edit", "Editar"),
            Some(Message::Edit(i)),
        );
        // [drive | name over address | actions], the actions centred against both lines.
        container(
            column![
                row![
                    drive,
                    info,
                    Row::new()
                        .push_maybe(reconnect)
                        .push(toggle)
                        .push(edit)
                        .spacing(8)
                        .align_y(Vertical::Center),
                ]
                .spacing(16)
                .align_y(Vertical::Center),
            ]
            .push_maybe(has_extra.then_some(extra))
            .push_maybe(acknowledge)
            .spacing(8),
        )
        .padding([12, 16])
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
                .id(editor_id())
                .padding(28)
                .width(EDITOR_WIDTH)
                .style(style::surface(p));
        };
        let fresh = index.is_none();
        let submit_label = if fresh {
            l.pick("Create disk", "Crear disco")
        } else {
            l.pick("Save changes", "Guardar cambios")
        };
        let mut f = Column::new().spacing(8);
        f = f.push(
            row![
                text(if fresh {
                    l.pick("Create disk", "Crear disco")
                } else {
                    l.pick("Edit disk", "Editar disco")
                })
                .size(22)
                .font(SEMI)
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
        // Mounted and the saved letter held by something else (the disk runs on a temporary
        // letter): one short banner says both, so the form keeps its height.
        let occupied = self.unavailable_preferred();
        let mounted = index.is_some_and(|i| matches!(self.slots[i], Slot::Mounted { .. }));
        let banner = match (mounted, occupied) {
            (true, Some(letter)) => Some(say!(l, "Mounted; {letter}: is in use by Windows or another disk and stays preferred unless you pick another here. Changes apply after you unmount and mount it again.", "Montado; {letter}: está ocupada por Windows u otro disco y sigue como preferida salvo que elijas otra aquí. Los cambios se aplican al desmontar y volver a montar.")),
            (true, None) => Some(l.pick("This disk is mounted. Changes apply after you unmount it and mount it again.", "Este disco está montado. Los cambios se aplicarán al desmontarlo y volver a montarlo.").to_owned()),
            (false, Some(letter)) => Some(say!(l, "{letter}: is in use by Windows or another disk. It stays saved as the preferred letter unless you choose another one here.", "{letter}: está ocupada por Windows u otro disco. Sigue guardada como letra preferida salvo que elijas otra aquí.")),
            (false, None) => None,
        };
        if let Some(banner) = banner {
            f = f.push(
                container(text(banner).size(13))
                    .padding([6, 10])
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
                            .padding(8)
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
        // One line, so an unexpected long error cannot push the buttons away; the tooltip
        // has all of it.
        if let Some(e) = error {
            f = f.push(
                container(clipped(p, e.clone(), ellipsis(e).size(13)))
                    .padding([6, 10])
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
            .id(editor_id())
            .padding([12, 16])
            .width(EDITOR_WIDTH)
            .style(style::surface(p))
    }

    fn licenses_modal(&self) -> Ui<'_> {
        use licenses::*;
        let p = self.mode.palette();
        let l = self.lang;
        let link = |url: &'static str| {
            text(url)
                .size(13)
                .font(Font::MONOSPACE)
                .color(p.accent_text)
        };
        let mut deps = Column::new().spacing(3);
        for (name, version, license) in CRATES {
            deps = deps.push(
                row![
                    text(name)
                        .size(13)
                        .font(Font::MONOSPACE)
                        .width(Length::FillPortion(4)),
                    text(version)
                        .size(13)
                        .font(Font::MONOSPACE)
                        .color(p.sub)
                        .width(Length::FillPortion(4)),
                    text(license)
                        .size(13)
                        .color(p.accent_text)
                        .width(Length::FillPortion(4)),
                ]
                .spacing(8),
            );
        }
        let body = column![
            spaced(p, "NetDisk"),
            text(l.pick("NetDisk's original source is licensed under GPL-3.0-only (GNU General Public License version 3 only, not “or later”). No WinFsp-specific exception is granted.", "El código original de NetDisk se licencia bajo GPL-3.0-only (Licencia Pública General de GNU versión 3 únicamente, no «o posterior»). No se concede ninguna excepción específica para WinFsp.")).size(14),
            spaced(p, "WinFsp"),
            text(WINFSP).size(14),
            link(WINFSP_URL),
            text(l.pick("NetDisk uses WinFsp through the winfsp-rs bindings, which are licensed GPLv3:", "NetDisk usa WinFsp mediante los bindings winfsp-rs, licenciados GPLv3:")).size(14),
            link(WINFSP_RS_URL),
            spaced(p, l.pick("Direct dependencies", "Dependencias directas")),
            faint(p, l.pick("Version locked in Cargo.lock and license declared by that crate version. Transitive dependencies are not listed.", "Versión fijada en Cargo.lock y licencia declarada por esa versión del crate. No se listan las dependencias transitivas."), 13),
            deps,
            spaced(p, l.pick("GNU General Public License, version 3", "Licencia Pública General de GNU, versión 3")),
            text(GPL).size(12).font(Font::MONOSPACE),
        ]
        .spacing(10);
        let card = column![
            row![
                text(l.pick("Licenses", "Licencias"))
                    .size(23)
                    .font(SEMI)
                    .width(Fill),
                button_for(
                    p,
                    l.pick("Close", "Cerrar"),
                    Kind::Secondary,
                    Some(Message::LicensesClose)
                ),
            ]
            .align_y(Vertical::Center),
            scrollable(container(body).padding([0, 14])).height(Fill),
        ]
        .spacing(14);
        container(
            container(card)
                .padding([22, 25])
                .max_width(760)
                .height(Fill)
                .style(style::surface(p)),
        )
        .center(Fill)
        .padding(20)
        .style(style::backdrop(p))
        .into()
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
    container(column![spaced(p, label), input.into()].spacing(4))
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
        .padding(8)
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
                            .padding(8)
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
                    labeled(p, l.pick("Private key path", "Ruta de la clave privada"), text_input(l.pick("Select a file", "Selecciona un archivo"), &shown).padding(8).style(style::input(p))).width(Fill),
                    column![Space::with_height(Fill), button_for(p, l.pick("Browse…", "Examinar…"), Kind::Secondary, Some(Message::PickKey))].height(62),
                ]
                .spacing(10),
                faint(p, l.pick("Only the path is saved, not the file's contents. The key passphrase is requested when mounting.", "Solo se guarda la ruta, no el contenido del archivo. La frase de la clave se pide al montar."), 13),
            ]
            .spacing(8)
            .into()
        }
    };
    column![
        row![
            spaced(p, l.pick("Authentication", "Autenticación")),
            methods.width(Fill)
        ]
        .spacing(12)
        .align_y(Vertical::Center),
        detail
    ]
    .spacing(8)
    .into()
}
