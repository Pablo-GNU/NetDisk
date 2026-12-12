//! Editor state and its translation into a `Profile` for `Store::save`.

use netdisk::locale::Language;
use netdisk::profile::{Auth, Profile};
use std::path::PathBuf;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Password,
    Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Host,
    Port,
    User,
    Root,
}

/// Letters offered to the user, in the order of the design.
pub const LETTERS: &str = "ZYXWVUTSRQPONMLKJIHGFEDB";

pub struct Form {
    pub name: String,
    pub letter: Option<char>,
    pub host: String,
    pub port: String,
    pub user: String,
    pub root: String,
    pub method: Method,
    pub save: bool,
    /// Typed password; only sent when `save` is set under `Method::Password`.
    pub password: Zeroizing<String>,
    pub keyfile: Option<PathBuf>,
    /// Revision of the password already stored for the edited profile.
    revision: Option<String>,
}

impl Form {
    pub fn new(free: &[char]) -> Self {
        Self {
            name: String::new(),
            letter: free.first().copied(),
            host: String::new(),
            port: "22".into(),
            user: String::new(),
            root: "/".into(),
            method: Method::Password,
            save: false,
            password: Zeroizing::new(String::new()),
            keyfile: None,
            revision: None,
        }
    }

    pub fn from_profile(p: &Profile) -> Self {
        let mut form = Self::new(&[p.letter]);
        form.name = p.name.clone();
        form.host = p.host.clone();
        form.port = p.port.to_string();
        form.user = p.user.clone();
        form.root = p.root.clone();
        match &p.auth {
            Auth::Ask => {}
            Auth::Saved(revision) => {
                form.save = true;
                form.revision = Some(revision.clone());
            }
            Auth::Key(path) => {
                form.method = Method::Key;
                form.keyfile = Some(path.clone());
            }
        }
        form
    }

    pub fn has_saved_password(&self) -> bool {
        self.revision.is_some()
    }

    /// Profile plus the password for `Store::save`, which is only `Some` for a
    /// newly typed password under `Auth::Saved`. Remaining validation is the store's.
    pub fn submit(&self, lang: Language) -> Result<(Profile, Option<Zeroizing<String>>), String> {
        let port = self.port.trim().parse::<u16>().map_err(|_| {
            lang.pick(
                "Check the SSH server and port.",
                "Comprueba el servidor y el puerto SSH.",
            )
            .to_owned()
        })?;
        let letter = self.letter.ok_or_else(|| {
            lang.pick("Select a drive letter.", "Selecciona una letra de unidad.")
                .to_owned()
        })?;
        let mut password = None;
        let auth = match (self.method, self.save) {
            (Method::Key, _) => Auth::Key(self.keyfile.clone().ok_or_else(|| {
                lang.pick("Select a private key.", "Selecciona una clave privada.")
                    .to_owned()
            })?),
            (Method::Password, true) if !self.password.is_empty() => {
                password = Some(self.password.clone());
                Auth::Saved(String::new())
            }
            (Method::Password, true) => Auth::Saved(self.revision.clone().unwrap_or_default()),
            (Method::Password, false) => Auth::Ask,
        };
        let profile = Profile {
            name: self.name.trim().to_owned(),
            letter,
            host: self.host.trim().to_owned(),
            port,
            user: self.user.trim().to_owned(),
            root: self.root.trim().to_owned(),
            auth,
        };
        Ok((profile, password))
    }
}
