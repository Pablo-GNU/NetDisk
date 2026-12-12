use crate::locale::{Language, current, tr};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Security::Credentials::*;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Auth {
    Ask,
    // Opaque revision, never the password. Bound to the SSH endpoint below.
    Saved(String),
    Key(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub letter: char,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub root: String,
    pub auth: Auth,
}

impl Profile {
    pub fn validate(&self) -> Result<(), String> {
        self.validate_in(current())
    }

    fn validate_in(&self, lang: Language) -> Result<(), String> {
        if self.name.trim().is_empty() || self.name.chars().any(char::is_control) {
            return Err(lang
                .pick("Enter a disk name.", "Indica un nombre de disco.")
                .into());
        }
        if !self.letter.is_ascii_uppercase() {
            return Err(lang
                .pick("Select a drive letter.", "Selecciona una letra de unidad.")
                .into());
        }
        if self.user.trim().is_empty() || self.user.chars().any(char::is_control) {
            return Err(lang
                .pick("Enter the SSH user.", "Indica el usuario SSH.")
                .into());
        }
        if self.host.is_empty()
            || !self
                .host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:_".contains(c))
            || self.port == 0
        {
            return Err(lang
                .pick(
                    "Check the SSH server and port.",
                    "Comprueba el servidor y el puerto SSH.",
                )
                .into());
        }
        if !self.root.starts_with('/')
            || self.root.contains(['\0', '\\'])
            || self.root.split('/').any(|p| p == "..")
        {
            return Err(lang
                .pick(
                    "Enter an absolute remote folder, for example /data.",
                    "Indica una carpeta remota absoluta, por ejemplo /datos.",
                )
                .into());
        }
        match &self.auth {
            Auth::Key(path) if !path.is_absolute() => Err(lang
                .pick("Select a private key.", "Selecciona una clave privada.")
                .into()),
            Auth::Saved(id) if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) => {
                Err(lang
                    .pick(
                        "The saved password is missing.",
                        "Falta la contraseña guardada.",
                    )
                    .into())
            }
            _ => Ok(()),
        }
    }

    fn target(&self) -> Option<String> {
        match &self.auth {
            Auth::Saved(id) => Some(format!(
                "NetDisk/{id}/{}@[{}]:{}",
                self.user, self.host, self.port
            )),
            _ => None,
        }
    }

    pub fn saved_password(&self) -> Result<Zeroizing<String>, String> {
        self.validate()?;
        let target = wide(&self.target().ok_or(tr(
            "This disk does not store a password.",
            "Este disco no guarda contraseña.",
        ))?);
        let mut ptr = ptr::null_mut();
        // CredRead allocates the credential and its blob as one block until CredFree.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
                return Err(tr("The Windows password was not found. Edit the disk to save it again.", "No se encontró la contraseña de Windows. Edita el disco para guardarla de nuevo.").into());
            }
            let cred = &*ptr;
            let result = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Err(tr("Empty credential.", "Credencial vacía.").to_owned())
            } else {
                let bytes = std::slice::from_raw_parts_mut(
                    cred.CredentialBlob,
                    cred.CredentialBlobSize as usize,
                );
                let text = std::str::from_utf8(bytes)
                    .map(|p| Zeroizing::new(p.to_owned()))
                    .map_err(|_| tr("Invalid credential.", "Credencial no válida.").to_owned());
                bytes.zeroize();
                text
            };
            CredFree(ptr.cast());
            result
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn store_password(target: &str, user: &str, password: &str) -> Result<(), String> {
    if password.is_empty() || password.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(tr(
            "Check the password length.",
            "Comprueba la longitud de la contraseña.",
        )
        .into());
    }
    let mut name = wide(target);
    let mut account = wide(user);
    let mut bytes = Zeroizing::new(password.as_bytes().to_vec());
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        UserName: account.as_mut_ptr(),
        CredentialBlob: bytes.as_mut_ptr(),
        CredentialBlobSize: bytes.len() as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // All pointers refer to owned buffers kept alive for this synchronous call.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(format!(
            "{}: {}",
            tr(
                "Could not save the password",
                "No se pudo guardar la contraseña"
            ),
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn forget(target: &str) -> Result<(), String> {
    // The target belongs to a single NetDisk profile revision.
    if unsafe { CredDeleteW(wide(target).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(1168) {
            return Err(format!(
                "{}: {error}",
                tr(
                    "Could not remove the previous credential",
                    "No se pudo retirar la credencial anterior"
                )
            ));
        }
    }
    Ok(())
}

pub struct Store {
    file: PathBuf,
    profiles: Vec<Profile>,
}

impl Store {
    pub fn load(file: PathBuf) -> Result<Self, String> {
        let profiles: Vec<Profile> = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                format!(
                    "{}: {e}",
                    tr("Invalid configuration", "Configuración no válida")
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        for (i, p) in profiles.iter().enumerate() {
            p.validate()?;
            unique(&profiles[..i], p, None)?;
        }
        Ok(Self { file, profiles })
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn save(
        &mut self,
        index: Option<usize>,
        mut disk: Profile,
        password: Option<&str>,
    ) -> Result<(), String> {
        if password.is_some() && !matches!(disk.auth, Auth::Saved(_)) {
            return Err(tr(
                "A password can only be saved with saved authentication.",
                "Solo se puede guardar contraseña con autenticación guardada.",
            )
            .into());
        }
        let previous = match index {
            Some(i) => Some(
                self.profiles
                    .get(i)
                    .ok_or(tr("The disk does not exist.", "Disco inexistente."))?,
            ),
            None => None,
        };
        unique(&self.profiles, &disk, index)?;
        let old = previous.and_then(Profile::target);
        let revision = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos()
            .to_string();
        if matches!(disk.auth, Auth::Saved(_)) {
            if password.is_some() {
                disk.auth = Auth::Saved(revision.clone());
            } else if old.is_none() || old != disk.target() {
                return Err(tr(
                    "Enter the password for this connection.",
                    "Introduce la contraseña para esta conexión.",
                )
                .into());
            }
        }
        disk.validate()?;
        unique(&self.profiles, &disk, index)?;
        let new = disk.target();
        let mut next = self.profiles.clone();
        if let Some(i) = index {
            next[i] = disk;
        } else {
            next.push(disk);
        }
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        let temp = self.file.with_extension(format!("{revision}.tmp"));
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut handle = fs::File::create_new(&temp).map_err(|e| e.to_string())?;
        let mut written = false;
        let result = (|| -> Result<(), String> {
            handle
                .write_all(&data)
                .and_then(|_| handle.sync_all())
                .map_err(|e| e.to_string())?;
            drop(handle);
            if let (Some(target), Some(secret)) = (&new, password) {
                store_password(target, &next[index.unwrap_or(next.len() - 1)].user, secret)?;
                written = true;
            }
            fs::rename(&temp, &self.file).map_err(|e| e.to_string())
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(temp);
            if written && let Some(target) = &new {
                forget(target)?;
            }
            return Err(e);
        }
        self.profiles = next;
        if old != new
            && let Some(target) = old
        {
            forget(&target)?;
        }
        Ok(())
    }
}

fn unique(profiles: &[Profile], disk: &Profile, index: Option<usize>) -> Result<(), String> {
    if profiles
        .iter()
        .enumerate()
        .any(|(i, p)| Some(i) != index && p.letter == disk.letter)
    {
        return Err(tr(
            "That letter is already configured in NetDisk.",
            "Esa letra ya está configurada en NetDisk.",
        )
        .into());
    }
    // Windows compares credential targets case-insensitively, so the revision alone must be unique.
    if let Auth::Saved(id) = &disk.auth
        && profiles
            .iter()
            .enumerate()
            .any(|(i, p)| Some(i) != index && matches!(&p.auth, Auth::Saved(o) if o == id))
    {
        return Err(tr(
            "That saved password already belongs to another disk.",
            "Esa contraseña guardada ya pertenece a otro disco.",
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk() -> Profile {
        Profile {
            name: "Demo".into(),
            letter: 'P',
            host: "192.0.2.1".into(),
            port: 22,
            user: "dev".into(),
            root: "/data".into(),
            auth: Auth::Ask,
        }
    }

    #[test]
    fn validation_messages_follow_the_requested_language() {
        type Edit = fn(&mut Profile);
        let cases: [(Edit, &str, &str); 7] = [
            (
                |p| p.name = " ".into(),
                "Enter a disk name.",
                "Indica un nombre de disco.",
            ),
            (
                |p| p.letter = 'p',
                "Select a drive letter.",
                "Selecciona una letra de unidad.",
            ),
            (
                |p| p.user = " ".into(),
                "Enter the SSH user.",
                "Indica el usuario SSH.",
            ),
            (
                |p| p.port = 0,
                "Check the SSH server and port.",
                "Comprueba el servidor y el puerto SSH.",
            ),
            (
                |p| p.root = "data".into(),
                "Enter an absolute remote folder, for example /data.",
                "Indica una carpeta remota absoluta, por ejemplo /datos.",
            ),
            (
                |p| p.auth = Auth::Key("key".into()),
                "Select a private key.",
                "Selecciona una clave privada.",
            ),
            (
                |p| p.auth = Auth::Saved(String::new()),
                "The saved password is missing.",
                "Falta la contraseña guardada.",
            ),
        ];
        for (edit, en, es) in cases {
            let mut p = disk();
            edit(&mut p);
            assert_eq!(p.validate_in(Language::English).unwrap_err(), en);
            assert_eq!(p.validate_in(Language::Spanish).unwrap_err(), es);
            assert_eq!(p.validate().unwrap_err(), en, "English is the default");
        }
        assert!(disk().validate_in(Language::Spanish).is_ok());
    }
}
