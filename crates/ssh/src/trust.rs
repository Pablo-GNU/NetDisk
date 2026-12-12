//! Host-key pinning by `host:port`, stored in a JSON file that fails closed.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use netdisk::locale::{Language, current, tr};
use russh::client;
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use serde_json::Value;

/// Pin key of an endpoint; IPv6 literals are bracketed.
pub(crate) fn pin_key(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Matches the stored pin.
    Trusted,
    /// Unpinned, but the user accepted exactly this fingerprint: persist it.
    Accept,
    /// Unpinned and not accepted: ask the user.
    Unknown,
    /// Pinned to a different key: refuse.
    Changed,
}

pub(crate) fn decide(pin: Option<&str>, fingerprint: &str, accepted: Option<&str>) -> Decision {
    match (pin, accepted) {
        (Some(pin), _) if pin == fingerprint => Decision::Trusted,
        (Some(_), _) => Decision::Changed,
        (None, Some(accepted)) if accepted == fingerprint => Decision::Accept,
        (None, _) => Decision::Unknown,
    }
}

/// `SHA256:` plus 43 unpadded base64 characters, as `ssh-keygen -l` prints.
fn valid_fingerprint(text: &str) -> bool {
    text.strip_prefix("SHA256:").is_some_and(|b64| {
        b64.len() == 43
            && b64
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

fn invalid(file: &Path) -> String {
    let file = file.display();
    match current() {
        Language::English => {
            format!("The trusted keys file is not valid ({file}). Review it before connecting.")
        }
        Language::Spanish => format!(
            "El archivo de claves de confianza no es válido ({file}). Revísalo antes de conectar."
        ),
    }
}

/// Reads the pin file; a missing file is empty, anything malformed is an error.
pub(crate) fn load_pins(file: &Path) -> Result<BTreeMap<String, String>, String> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => {
            return Err(match current() {
                Language::English => format!("Could not read the trusted keys file: {e}"),
                Language::Spanish => {
                    format!("No se pudo leer el archivo de claves de confianza: {e}")
                }
            });
        }
    };
    let parsed: Value = serde_json::from_slice(&bytes).map_err(|_| invalid(file))?;
    let Some(root) = parsed.as_object() else {
        return Err(invalid(file));
    };
    let hosts = root.get("hosts").and_then(Value::as_object);
    match (
        root.len(),
        root.get("version").and_then(Value::as_u64),
        hosts,
    ) {
        (2, Some(1), Some(hosts)) => hosts
            .iter()
            .map(|(host, fp)| match fp.as_str() {
                Some(fp) if valid_fingerprint(fp) => Ok((host.clone(), fp.to_owned())),
                _ => Err(invalid(file)),
            })
            .collect(),
        _ => Err(invalid(file)),
    }
}

/// Adds a pin atomically (temporary file + rename), keeping the other pins.
pub(crate) fn save_pin(file: &Path, key: &str, fingerprint: &str) -> Result<(), String> {
    let mut pins = load_pins(file)?;
    match pins.get(key) {
        Some(pin) if pin == fingerprint => return Ok(()),
        Some(_) => {
            return Err(tr(
                "There is already another trusted key for this server.",
                "Ya hay otra clave de confianza para este servidor.",
            )
            .into());
        }
        None => {}
    }
    pins.insert(key.to_owned(), fingerprint.to_owned());
    let text = serde_json::to_vec_pretty(&serde_json::json!({ "version": 1, "hosts": pins }))
        .map_err(|e| e.to_string())?;
    let fail = |e: io::Error| match current() {
        Language::English => format!("Could not save the trusted key: {e}"),
        Language::Spanish => format!("No se pudo guardar la clave de confianza: {e}"),
    };
    if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(fail)?;
    }
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp = file.with_file_name(name);
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&temp, file));
    if let Err(e) = written {
        let _ = fs::remove_file(&temp);
        return Err(fail(e));
    }
    Ok(())
}

/// Why the handshake was refused, for `connect` to report.
#[derive(Debug)]
pub(crate) enum Verdict {
    Unknown(String),
    Changed,
    Failed(String),
}

/// Checks the server key during key exchange, before any credential is sent.
pub(crate) struct Verifier {
    pub(crate) key: String,
    pub(crate) pin: Option<String>,
    pub(crate) accepted: Option<String>,
    pub(crate) file: PathBuf,
    pub(crate) verdict: Arc<Mutex<Option<Verdict>>>,
}

impl Verifier {
    fn refuse(&self, verdict: Verdict) -> Result<bool, russh::Error> {
        *self.verdict.lock().unwrap_or_else(|e| e.into_inner()) = Some(verdict);
        Ok(false)
    }
}

impl client::Handler for Verifier {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return self.refuse(Verdict::Failed(
                tr(
                    "The server uses a host certificate, which is not supported.",
                    "El servidor usa un certificado de host, que no está admitido.",
                )
                .into(),
            ));
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        match decide(self.pin.as_deref(), &fingerprint, self.accepted.as_deref()) {
            Decision::Trusted => Ok(true),
            Decision::Accept => match save_pin(&self.file, &self.key, &fingerprint) {
                Ok(()) => Ok(true),
                Err(e) => self.refuse(Verdict::Failed(e)),
            },
            Decision::Unknown => self.refuse(Verdict::Unknown(fingerprint)),
            Decision::Changed => self.refuse(Verdict::Changed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const FP: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";
    const FP2: &str = "SHA256:nThbg6kXUpJWGl7E1IGOCspRomTxdCARLviKw6E5SY8";

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let p = std::env::temp_dir().join(format!("netdisk-ssh-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pin_key_is_per_host_and_port() {
        assert_eq!(pin_key("Example.COM", 22), "example.com:22");
        assert_ne!(pin_key("example.com", 22), pin_key("example.com", 2222));
        assert_eq!(pin_key("::1", 22), "[::1]:22");
    }

    #[test]
    fn decisions() {
        assert_eq!(decide(Some(FP), FP, None), Decision::Trusted);
        assert_eq!(decide(Some(FP), FP, Some(FP2)), Decision::Trusted);
        assert_eq!(decide(Some(FP), FP2, Some(FP2)), Decision::Changed);
        assert_eq!(decide(None, FP, None), Decision::Unknown);
        assert_eq!(decide(None, FP, Some(FP2)), Decision::Unknown);
        assert_eq!(
            decide(
                None,
                FP,
                Some("sha256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s")
            ),
            Decision::Unknown
        );
        assert_eq!(decide(None, FP, Some(FP)), Decision::Accept);
    }

    #[test]
    fn missing_file_is_empty_and_save_creates_it() {
        let d = Dir::new("save");
        let file = d.0.join("sub").join("hosts.json");
        assert!(load_pins(&file).unwrap().is_empty());
        save_pin(&file, "a:22", FP).unwrap();
        save_pin(&file, "b:22", FP2).unwrap();
        let pins = load_pins(&file).unwrap();
        assert_eq!(pins.get("a:22").map(String::as_str), Some(FP));
        assert_eq!(pins.get("b:22").map(String::as_str), Some(FP2));
        let names: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file may remain");
    }

    #[test]
    fn a_different_pin_is_never_overwritten() {
        let d = Dir::new("overwrite");
        let file = d.0.join("hosts.json");
        save_pin(&file, "a:22", FP).unwrap();
        assert!(save_pin(&file, "a:22", FP2).is_err());
        assert_eq!(load_pins(&file).unwrap()["a:22"], FP);
        save_pin(&file, "a:22", FP).unwrap();
    }

    #[test]
    fn malformed_files_fail_closed_and_are_left_untouched() {
        let d = Dir::new("invalid");
        let file = d.0.join("hosts.json");
        let bad = [
            "".to_string(),
            "not json".to_string(),
            "[]".to_string(),
            r#"{"version":2,"hosts":{}}"#.to_string(),
            r#"{"version":1}"#.to_string(),
            r#"{"version":1,"hosts":{},"extra":1}"#.to_string(),
            r#"{"version":1,"hosts":{"a:22":5}}"#.to_string(),
            r#"{"version":1,"hosts":{"a:22":"SHA256:short"}}"#.to_string(),
            format!(r#"{{"version":1,"hosts":{{"a:22":"MD5:{}"}}}}"#, &FP[7..]),
        ];
        for text in bad {
            fs::write(&file, &text).unwrap();
            let e = load_pins(&file).unwrap_err();
            assert!(e.contains("trusted keys file is not valid"), "{e}");
            assert!(save_pin(&file, "b:22", FP).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
    }
}
