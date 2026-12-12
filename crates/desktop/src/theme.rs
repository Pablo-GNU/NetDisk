//! Light and dark palettes, and the remembered choice between them.
//! The choice lives in its own small `theme` file next to the disk list; reading never
//! writes, and an unavailable folder only means the choice is not remembered.

use iced::{Color, color};
use netdisk::locale::Language;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Light,
    #[default]
    Dark,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn palette(self) -> Pal {
        match self {
            Self::Light => LIGHT,
            Self::Dark => DARK,
        }
    }
}

/// Every colour the panel uses. Each foreground is meant for the backgrounds named beside it.
#[derive(Clone, Copy)]
pub struct Pal {
    /// Window.
    pub bg: Color,
    /// Cards, header, editor and modal.
    pub panel: Color,
    /// Hover, tile and inset areas on a panel.
    pub raised: Color,
    pub line: Color,
    /// Input and checkbox outlines (3:1 against `panel`).
    pub border: Color,
    pub ink: Color,
    pub sub: Color,
    /// Active borders, focus and the brand mark.
    pub accent: Color,
    /// Accent-coloured text on `soft` or `panel`.
    pub accent_text: Color,
    pub soft: Color,
    pub primary: Color,
    pub primary_hover: Color,
    /// Text on `primary`.
    pub on_primary: Color,
    /// Connected status text and LED, on `ok_bg` or `panel`.
    pub ok: Color,
    pub ok_bg: Color,
    pub warn: Color,
    pub warn_bg: Color,
    pub danger: Color,
    pub danger_bg: Color,
    pub backdrop: Color,
    pub shadow: Color,
}

pub const DARK: Pal = Pal {
    bg: color!(0x111021),
    panel: color!(0x1a1830),
    raised: color!(0x232042),
    line: color!(0x3a3566),
    border: color!(0x7a74b0),
    ink: color!(0xeeebff),
    sub: color!(0xaaa6cf),
    accent: color!(0x9d6bff),
    accent_text: color!(0xc9b6ff),
    soft: color!(0x2b2556),
    primary: color!(0xb4ff41),
    primary_hover: color!(0xcaff7a),
    on_primary: color!(0x0b0a18),
    ok: color!(0xb4ff41),
    ok_bg: color!(0x1f3a16),
    warn: color!(0xffb52e),
    warn_bg: color!(0x3a2a0c),
    danger: color!(0xff7a70),
    danger_bg: color!(0x401a22),
    backdrop: color!(0x05040e, 0.72),
    shadow: color!(0x000000, 0.35),
};

pub const LIGHT: Pal = Pal {
    bg: color!(0xf1f3fb),
    panel: color!(0xfbfcff),
    raised: color!(0xe9ecf9),
    line: color!(0xd3d6ec),
    border: color!(0x7f82a8),
    ink: color!(0x1c1b4b),
    sub: color!(0x51527a),
    accent: color!(0x5b34d6),
    accent_text: color!(0x4a26bd),
    soft: color!(0xe8e3ff),
    primary: color!(0x5b34d6),
    primary_hover: color!(0x4a26bd),
    on_primary: color!(0xffffff),
    ok: color!(0x0a6b43),
    ok_bg: color!(0xd9f3e4),
    warn: color!(0x7d4a00),
    warn_bg: color!(0xfff0d1),
    danger: color!(0xb3261e),
    danger_bg: color!(0xfde6e3),
    backdrop: color!(0x1c1b4b, 0.45),
    shadow: color!(0x1c1b4b, 0.08),
};

/// Where the choice is kept; `None` when there is no usable settings folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preference(Option<PathBuf>);

impl Preference {
    #[cfg(test)]
    pub fn at(file: PathBuf) -> Self {
        Self(Some(file))
    }

    /// `%LOCALAPPDATA%\NetDisk\theme`; an unset or relative base means "not remembered".
    pub fn in_local_app_data(base: Option<OsString>) -> Self {
        Self(
            base.map(PathBuf::from)
                .filter(|b| b.is_absolute())
                .map(|b| b.join("NetDisk").join("theme")),
        )
    }

    pub fn unavailable() -> Self {
        Self(None)
    }

    /// Reads the saved choice; anything missing, unreadable or unknown is the default.
    /// Never creates or changes a file.
    pub fn load(&self) -> Mode {
        let Some(path) = &self.0 else {
            return Mode::default();
        };
        let mut text = String::new();
        let read = fs::File::open(path).and_then(|f| f.take(16).read_to_string(&mut text));
        read.ok()
            .and_then(|_| Mode::parse(&text))
            .unwrap_or_default()
    }

    pub fn save(&self, mode: Mode, lang: Language) -> Result<(), String> {
        let path = self.0.as_deref().ok_or_else(|| {
            lang.pick(
                "The LOCALAPPDATA folder was not found: the theme will not be remembered after a restart.",
                "No se encontró la carpeta LOCALAPPDATA: el tema no se recordará al reiniciar.",
            )
            .to_owned()
        })?;
        write(path, mode).map_err(|e| {
            crate::language::say!(
                lang,
                "Could not remember the theme in {}: {e}",
                "No se pudo recordar el tema en {}: {e}",
                path.display()
            )
        })
    }
}

fn write(path: &Path, mode: Mode) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, mode.name())
}
