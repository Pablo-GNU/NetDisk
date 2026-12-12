use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Spanish,
}

impl Language {
    pub fn pick<'a>(self, en: &'a str, es: &'a str) -> &'a str {
        match self {
            Self::English => en,
            Self::Spanish => es,
        }
    }
}

static SPANISH: AtomicBool = AtomicBool::new(false);

pub fn current() -> Language {
    if SPANISH.load(Ordering::Relaxed) {
        Language::Spanish
    } else {
        Language::English
    }
}

pub fn set_current(lang: Language) {
    SPANISH.store(lang == Language::Spanish, Ordering::Relaxed);
}

pub fn tr<'a>(en: &'a str, es: &'a str) -> &'a str {
    current().pick(en, es)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_default_and_spanish_is_explicit() {
        assert_eq!(Language::default(), Language::English);
        assert_eq!(Language::English.pick("a", "b"), "a");
        assert_eq!(Language::Spanish.pick("a", "b"), "b");
    }
}
