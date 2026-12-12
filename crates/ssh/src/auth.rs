//! Credentials for a profile: the password supplied by the parent, or a private key
//! read from the path stored in the profile.

use netdisk::locale::{Language, current};
use netdisk::profile::{Auth, Profile};
use russh::keys::{Error, PrivateKey, load_secret_key};
use zeroize::Zeroizing;

pub(crate) enum Credentials {
    Password(Zeroizing<String>),
    Key(PrivateKey),
}

/// `secret` is the password for `Saved`/`Ask` and the optional passphrase for `Key`.
pub(crate) fn credentials(profile: &Profile, secret: Option<&str>) -> Result<Credentials, String> {
    credentials_in(current(), profile, secret)
}

fn credentials_in(
    lang: Language,
    profile: &Profile,
    secret: Option<&str>,
) -> Result<Credentials, String> {
    let secret = secret.filter(|s| !s.is_empty());
    match &profile.auth {
        Auth::Ask | Auth::Saved(_) => secret
            .map(|p| Credentials::Password(Zeroizing::new(p.to_owned())))
            .ok_or_else(|| {
                lang.pick("The password is missing.", "Falta la contraseña.")
                    .to_owned()
            }),
        Auth::Key(path) => load_secret_key(path, secret)
            .map(Credentials::Key)
            .map_err(|e| match e {
                Error::IO(_) => lang.pick(
                    "Could not read the private key.",
                    "No se pudo leer la clave privada.",
                ),
                Error::KeyIsEncrypted => lang.pick(
                    "The private key is protected: enter its passphrase.",
                    "La clave privada está protegida: indica su frase de paso.",
                ),
                _ => lang.pick(
                    "The private key is invalid or the passphrase is incorrect.",
                    "La clave privada no es válida o la frase de paso es incorrecta.",
                ),
            })
            .map_err(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn profile(auth: Auth) -> Profile {
        Profile {
            name: "Prueba".into(),
            letter: 'P',
            host: "192.0.2.1".into(),
            port: 22,
            user: "dev".into(),
            root: "/srv".into(),
            auth,
        }
    }

    fn error(profile: &Profile, secret: Option<&str>) -> String {
        match credentials(profile, secret) {
            Ok(_) => panic!("expected an error"),
            Err(e) => e,
        }
    }

    #[test]
    fn password_modes_need_a_non_empty_password() {
        for auth in [Auth::Ask, Auth::Saved("7".into())] {
            let p = profile(auth);
            for secret in [None, Some("")] {
                assert_eq!(error(&p, secret), "The password is missing.");
                assert_eq!(
                    credentials_in(Language::Spanish, &p, secret).err().unwrap(),
                    "Falta la contraseña."
                );
            }
            match credentials(&p, Some("synthetic")) {
                Ok(Credentials::Password(pw)) => assert_eq!(pw.as_str(), "synthetic"),
                _ => panic!("expected a password"),
            }
        }
    }

    #[test]
    fn unreadable_or_invalid_key_files_give_localized_errors() {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("netdisk-ssh-{}-keys", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let missing = profile(Auth::Key(dir.join("missing")));
        assert!(error(&missing, None).starts_with("Could not read the private key"));
        let garbage = dir.join("garbage");
        fs::write(&garbage, "not a key").unwrap();
        let invalid = profile(Auth::Key(garbage));
        let text = error(&invalid, Some("synthetic"));
        assert!(text.starts_with("The private key is invalid"), "{text}");
        assert!(!text.contains("synthetic"));
        assert_eq!(
            credentials_in(Language::Spanish, &missing, None)
                .err()
                .unwrap(),
            "No se pudo leer la clave privada."
        );
        assert_eq!(
            credentials_in(Language::Spanish, &invalid, Some("synthetic"))
                .err()
                .unwrap(),
            "La clave privada no es válida o la frase de paso es incorrecta."
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
