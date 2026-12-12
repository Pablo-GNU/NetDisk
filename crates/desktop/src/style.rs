//! Widget styles for design/netdisk-ssh/03-panel.html. Every style takes the palette of the
//! active theme, so no widget keeps a colour from the other one.

use crate::theme::{Mode, Pal};
use iced::overlay::menu;
use iced::widget::{button, checkbox, container, pick_list, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector, theme};

pub fn theme(mode: Mode) -> Theme {
    let p = mode.palette();
    Theme::custom(
        match mode {
            Mode::Light => "NetDisk Claro",
            Mode::Dark => "NetDisk Oscuro",
        }
        .into(),
        theme::Palette {
            background: p.bg,
            text: p.ink,
            primary: p.accent,
            success: p.ok,
            danger: p.danger,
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

fn faded(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

fn shade(p: Pal) -> Shadow {
    Shadow {
        color: p.shadow,
        offset: Vector::new(0.0, 2.0),
        blur_radius: 8.0,
    }
}

/// What a drive's state looks like: connected, idle, needs attention, or failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Off,
    On,
    Warn,
    Danger,
}

/// Foreground and background of a status in this palette.
pub fn tone(p: Pal, tone: Tone) -> (Color, Color) {
    match tone {
        Tone::Off => (p.sub, p.raised),
        Tone::On => (p.ok, p.ok_bg),
        Tone::Warn => (p.warn, p.warn_bg),
        Tone::Danger => (p.danger, p.danger_bg),
    }
}

pub fn surface(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.panel.into()),
        border: border(p.line, 10.0),
        shadow: shade(p),
        ..Default::default()
    }
}

pub fn header(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.panel.into()),
        border: Border {
            color: p.line,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

/// Brand mark and the inset track behind the theme switch.
pub fn brand(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.ink),
        background: Some(p.bg.into()),
        border: Border {
            width: 2.0,
            ..border(p.accent, 8.0)
        },
        ..Default::default()
    }
}

pub fn inset(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.bg.into()),
        border: border(p.line, 8.0),
        ..Default::default()
    }
}

pub fn entry(p: Pal, current: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(if current { p.raised } else { p.panel }.into()),
        border: Border {
            width: if current { 2.0 } else { 1.0 },
            ..border(if current { p.accent } else { p.line }, 10.0)
        },
        shadow: shade(p),
        ..Default::default()
    }
}

pub fn notice(p: Pal, error: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(if error { p.danger } else { p.ink }),
        background: Some(if error { p.danger_bg } else { p.soft }.into()),
        border: border(if error { p.danger } else { p.line }, 6.0),
        ..Default::default()
    }
}

pub fn pill(p: Pal, t: Tone) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let (fg, bg) = tone(p, t);
        container::Style {
            text_color: Some(fg),
            background: Some(bg.into()),
            border: border(faded(fg, 0.45), 4.0),
            ..Default::default()
        }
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

/// A flat bar, used for the brand's status marks.
pub fn bar(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color.into()),
        border: Border {
            radius: 1.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn drive(p: Pal, t: Tone) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let (fg, bg) = tone(p, t);
        container::Style {
            text_color: Some(fg),
            background: Some(bg.into()),
            border: Border {
                width: if t == Tone::Off { 1.0 } else { 2.0 },
                ..border(if t == Tone::Off { p.line } else { fg }, 6.0)
            },
            ..Default::default()
        }
    }
}

pub fn backdrop(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.backdrop)),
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

pub fn action(p: Pal, kind: Kind) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (mut bg, mut fg, mut line) = match kind {
            Kind::Primary => (p.primary, p.on_primary, p.primary),
            Kind::Secondary => (p.panel, p.ink, p.border),
            Kind::Soft => (p.soft, p.accent_text, p.accent),
            Kind::Plain => (Color::TRANSPARENT, p.sub, Color::TRANSPARENT),
            Kind::Selected => (p.raised, p.accent_text, p.accent),
        };
        if hovered {
            match kind {
                Kind::Primary => (bg, line) = (p.primary_hover, p.primary_hover),
                _ => (bg, fg, line) = (p.soft, p.accent_text, p.accent),
            }
        }
        if matches!(status, button::Status::Disabled) {
            (bg, fg, line) = (p.bg, faded(p.sub, 0.6), p.line);
        }
        button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: border(line, 6.0),
            shadow: Shadow::default(),
        }
    }
}

pub fn input(p: Pal) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let focused = matches!(status, text_input::Status::Focused { .. });
        let hovered = matches!(status, text_input::Status::Hovered);
        let disabled = matches!(status, text_input::Status::Disabled);
        text_input::Style {
            background: if disabled { p.raised } else { p.bg }.into(),
            border: Border {
                width: if focused { 2.0 } else { 1.0 },
                ..border(
                    if focused || hovered {
                        p.accent
                    } else {
                        p.border
                    },
                    6.0,
                )
            },
            icon: p.sub,
            placeholder: p.sub,
            value: if disabled { p.sub } else { p.ink },
            selection: faded(p.accent, 0.4),
        }
    }
}

pub fn check(p: Pal) -> impl Fn(&Theme, checkbox::Status) -> checkbox::Style {
    move |_, status| {
        let (checked, hovered) = match status {
            checkbox::Status::Active { is_checked } => (is_checked, false),
            checkbox::Status::Hovered { is_checked } => (is_checked, true),
            checkbox::Status::Disabled { is_checked } => (is_checked, false),
        };
        checkbox::Style {
            background: if checked { p.primary } else { p.bg }.into(),
            icon_color: p.on_primary,
            border: Border {
                width: 2.0,
                ..border(
                    if checked {
                        p.primary
                    } else if hovered {
                        p.accent
                    } else {
                        p.border
                    },
                    4.0,
                )
            },
            text_color: Some(p.ink),
        }
    }
}

pub fn pick(p: Pal) -> impl Fn(&Theme, pick_list::Status) -> pick_list::Style {
    move |_, status| {
        let open = matches!(status, pick_list::Status::Opened);
        let hovered = matches!(status, pick_list::Status::Hovered);
        pick_list::Style {
            text_color: p.ink,
            placeholder_color: p.sub,
            handle_color: if open { p.accent_text } else { p.sub },
            background: p.bg.into(),
            border: Border {
                width: if open { 2.0 } else { 1.0 },
                ..border(if open || hovered { p.accent } else { p.border }, 6.0)
            },
        }
    }
}

pub fn menu(p: Pal) -> impl Fn(&Theme) -> menu::Style {
    move |_| menu::Style {
        background: p.panel.into(),
        border: Border {
            width: 1.0,
            ..border(p.accent, 6.0)
        },
        text_color: p.ink,
        selected_text_color: p.on_primary,
        selected_background: p.primary.into(),
    }
}
