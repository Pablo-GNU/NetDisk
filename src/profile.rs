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
        if self.name.trim().is_empty() || self.name.chars().any(char::is_control) {
            return Err("Indica un nombre de disco.".into());
        }
        if !self.letter.is_ascii_uppercase() {
            return Err("Selecciona una letra de unidad.".into());
        }
        if self.user.trim().is_empty() || self.user.chars().any(char::is_control) {
            return Err(crate::locale::tr("Enter the SSH user.", "Indica el usuario SSH.").into());
        }
        if self.host.is_empty()
            || !self
                .host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:_".contains(c))
            || self.port == 0
        {
            return Err("Comprueba el servidor y el puerto SSH.".into());
        }
        if !self.root.starts_with('/')
            || self.root.contains(['\0', '\\'])
            || self.root.split('/').any(|p| p == "..")
        {
            return Err("Indica una carpeta remota absoluta, por ejemplo /datos.".into());
        }
        match &self.auth {
            Auth::Key(path) if !path.is_absolute() => Err("Selecciona una clave privada.".into()),
            Auth::Saved(id) if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) => {
                Err("Falta la contraseña guardada.".into())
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
        let target = wide(&self.target().ok_or("Este disco no guarda contraseña.")?);
        let mut ptr = ptr::null_mut();
        // CredRead allocates the credential and its blob as one block until CredFree.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
                return Err("No se encontró la contraseña de Windows. Edita el disco para guardarla de nuevo.".into());
            }
            let cred = &*ptr;
            let result = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Err("Credencial vacía.".to_owned())
            } else {
                let bytes = std::slice::from_raw_parts_mut(
                    cred.CredentialBlob,
                    cred.CredentialBlobSize as usize,
                );
                let text = std::str::from_utf8(bytes)
                    .map(|p| Zeroizing::new(p.to_owned()))
                    .map_err(|_| "Credencial no válida.".to_owned());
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
        return Err("Comprueba la longitud de la contraseña.".into());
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
            "No se pudo guardar la contraseña: {}",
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
                "No se pudo retirar la credencial anterior: {error}"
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
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("Configuración no válida: {e}"))?,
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
            return Err("Solo se puede guardar contraseña con autenticación guardada.".into());
        }
        let previous = match index {
            Some(i) => Some(self.profiles.get(i).ok_or("Disco inexistente.")?),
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
                return Err("Introduce la contraseña para esta conexión.".into());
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
        return Err("Esa letra ya está configurada en NetDisk.".into());
    }
    // Windows compares credential targets case-insensitively, so the revision alone must be unique.
    if let Auth::Saved(id) = &disk.auth
        && profiles
            .iter()
            .enumerate()
            .any(|(i, p)| Some(i) != index && matches!(&p.auth, Auth::Saved(o) if o == id))
    {
        return Err("Esa contraseña guardada ya pertenece a otro disco.".into());
    }
    Ok(())
}
