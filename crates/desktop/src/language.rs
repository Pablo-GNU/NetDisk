//! The remembered interface language: `en` or `es` in its own small `language` file next to
//! the disk list and the theme. English is the default; reading never writes, and an
//! unavailable folder only means the choice is not remembered.

use netdisk::locale::Language;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// `format!` in the chosen language: only the selected text is formatted.
macro_rules! say {
    ($lang:expr, $en:literal, $es:literal $(, $arg:expr)* $(,)?) => {
        match $lang {
            netdisk::locale::Language::English => format!($en $(, $arg)*),
            netdisk::locale::Language::Spanish => format!($es $(, $arg)*),
        }
    };
}
pub(crate) use say;

pub fn code(lang: Language) -> &'static str {
    lang.pick("en", "es")
}

pub fn parse(text: &str) -> Option<Language> {
    match text.trim() {
        "en" => Some(Language::English),
        "es" => Some(Language::Spanish),
        _ => None,
    }
}

/// Where the choice is kept; `None` when there is no usable settings folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preference(Option<PathBuf>);

impl Preference {
    #[cfg(test)]
    pub fn at(file: PathBuf) -> Self {
        Self(Some(file))
    }

    /// `%LOCALAPPDATA%\NetDisk\language`; an unset or relative base means "not remembered".
    pub fn in_local_app_data(base: Option<OsString>) -> Self {
        Self(
            base.map(PathBuf::from)
                .filter(|b| b.is_absolute())
                .map(|b| b.join("NetDisk").join("language")),
        )
    }

    pub fn unavailable() -> Self {
        Self(None)
    }

    /// Reads the saved choice; anything missing, unreadable or unknown is English.
    /// Never creates or changes a file.
    pub fn load(&self) -> Language {
        let Some(path) = &self.0 else {
            return Language::default();
        };
        let mut text = String::new();
        let read = fs::File::open(path).and_then(|f| f.take(16).read_to_string(&mut text));
        read.ok().and_then(|_| parse(&text)).unwrap_or_default()
    }

    /// Remembers `lang`; the error is written in that same language.
    pub fn save(&self, lang: Language) -> Result<(), String> {
        let path = self.0.as_deref().ok_or_else(|| {
            lang.pick(
                "The LOCALAPPDATA folder was not found: the language will not be remembered after a restart.",
                "No se encontró la carpeta LOCALAPPDATA: el idioma no se recordará al reiniciar.",
            )
            .to_owned()
        })?;
        write(path, lang).map_err(|e| {
            say!(
                lang,
                "Could not remember the language in {}: {e}",
                "No se pudo recordar el idioma en {}: {e}",
                path.display()
            )
        })
    }
}

fn write(path: &Path, lang: Language) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, code(lang))
}
