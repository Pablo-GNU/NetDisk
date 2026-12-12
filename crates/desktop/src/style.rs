//! Palette and widget styles taken from design/netdisk-ssh/03-panel.html.

use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector, color, theme};

pub const BG: Color = color!(0xf6f5fa);
pub const INK: Color = color!(0x25233a);
pub const SUB: Color = color!(0x635f78);
pub const LINE: Color = color!(0xe1dfec);
pub const SOFT: Color = color!(0xeeeaff);
pub const ACTION: Color = color!(0x6243ce);
pub const GREEN: Color = color!(0x067452);
pub const PALE: Color = color!(0xe5f7ef);
pub const BORDER: Color = color!(0x928ba8);
pub const DRIVE: Color = color!(0x532aaf);
pub const DANGER: Color = color!(0xb3261e);
pub const WHITE: Color = Color::WHITE;

pub fn theme() -> Theme {
    Theme::custom(
        "NetDisk".into(),
        theme::Palette {
            background: BG,
            text: INK,
            primary: ACTION,
            success: GREEN,
            danger: DANGER,
        },
    )
}

fn border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

fn shade() -> Shadow {
    Shadow {
        color: color!(0x1d3860, 0.06),
        offset: Vector::new(0.0, 2.0),
        blur_radius: 6.0,
    }
}

pub fn surface(_: &Theme) -> container::Style {
    container::Style {
        background: Some(WHITE.into()),
        border: border(LINE, 14.0),
        shadow: shade(),
        ..Default::default()
    }
}

pub fn header(_: &Theme) -> container::Style {
    container::Style {
        background: Some(WHITE.into()),
        border: Border {
            color: LINE,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

pub fn entry(current: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(if current { color!(0xfcfbff) } else { WHITE }.into()),
        border: border(if current { ACTION } else { LINE }, 12.0),
        shadow: shade(),
        ..Default::default()
    }
}

pub fn notice(error: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(if error { DANGER } else { INK }),
        background: Some(if error { color!(0xfdecea) } else { SOFT }.into()),
        border: border(if error { DANGER } else { SOFT }, 8.0),
        ..Default::default()
    }
}

pub fn pill(on: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(if on { GREEN } else { SUB }),
        background: Some(if on { PALE } else { BG }.into()),
        border: Border {
            radius: 20.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn dot(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color.into()),
        border: Border {
            radius: 4.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn drive(on: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(WHITE),
        background: Some(if on { DRIVE } else { color!(0x8b88a0) }.into()),
        border: Border {
            radius: 10.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn backdrop(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(color!(0x09162d, 0.38))),
        ..Default::default()
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Secondary,
    /// Soft call to action, used for "Montar" on an unmounted disk.
    Soft,
    Plain,
    Selected,
}

pub fn action(kind: Kind) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (mut bg, mut fg, mut line) = match kind {
            Kind::Primary => (ACTION, WHITE, ACTION),
            Kind::Secondary => (WHITE, INK, LINE),
            Kind::Soft => (SOFT, ACTION, SOFT),
            Kind::Plain => (Color::TRANSPARENT, SUB, Color::TRANSPARENT),
            Kind::Selected => (WHITE, ACTION, LINE),
        };
        if hovered {
            match kind {
                Kind::Primary => bg = color!(0x5538b6),
                _ => (bg, fg, line) = (SOFT, ACTION, ACTION),
            }
        }
        if matches!(status, button::Status::Disabled) {
            (bg, fg) = (BG, color!(0xa9a5ba));
            line = LINE;
        }
        button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: border(line, 8.0),
            shadow: Shadow::default(),
        }
    }
}

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    let disabled = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: if disabled { BG } else { WHITE }.into(),
        border: Border {
            width: if focused { 2.0 } else { 1.0 },
            ..border(if focused { ACTION } else { BORDER }, 7.0)
        },
        icon: SUB,
        placeholder: SUB,
        value: if disabled { SUB } else { INK },
        selection: SOFT,
    }
}
