//! Pure translation rules between `Remote` and SFTP: root scope, names, flags, errors.

use std::io;
use std::time::{Duration, UNIX_EPOCH};

use netdisk::locale::{Language, current};
use netdisk::remote::{Disposition, Metadata, OpenMode};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, StatusCode};

/// Real remote path of a mount path (`/` or `/a/b`) below the canonical `root`.
pub(crate) fn join_root(root: &str, path: &str) -> String {
    match (root, path) {
        (_, "/") => root.to_owned(),
        ("/", _) => path.to_owned(),
        _ => format!("{root}{path}"),
    }
}

/// Whether the canonical path `real` is `root` or lies below it (component-wise).
pub(crate) fn within(root: &str, real: &str) -> bool {
    match real.strip_prefix(root) {
        Some("") => true,
        Some(rest) => root.ends_with('/') || rest.starts_with('/'),
        None => false,
    }
}

/// Splits a checked non-root path into parent (`/` or `/a`) and final name.
pub(crate) fn parent_and_name(path: &str) -> (&str, &str) {
    let at = path.rfind('/').unwrap_or(0);
    (if at == 0 { "/" } else { &path[..at] }, &path[at + 1..])
}

/// A directory entry name Windows can show: UTF-8, one component.
pub(crate) fn valid_name(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    // U+FFFD marks bytes the SFTP layer already replaced: that name cannot be addressed.
    let bad = matches!(name, "" | "." | "..") || name.contains(['/', '\\', '\0', '\u{FFFD}']);
    (!bad).then(|| name.to_owned())
}

/// SFTP flags for a mode. Creating or truncating needs write access, so those
/// dispositions are refused on a read-only mode instead of silently writing.
pub(crate) fn open_flags(mode: OpenMode) -> io::Result<OpenFlags> {
    let mut flags = OpenFlags::READ;
    if mode.write {
        flags |= OpenFlags::WRITE;
    }
    flags |= match mode.disposition {
        Disposition::Open => OpenFlags::empty(),
        _ if !mode.write => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Crear o truncar requiere acceso de escritura.",
            ));
        }
        Disposition::CreateNew => OpenFlags::CREATE | OpenFlags::EXCLUDE,
        Disposition::OpenOrCreate => OpenFlags::CREATE,
        Disposition::CreateOrTruncate => OpenFlags::CREATE | OpenFlags::TRUNCATE,
    };
    Ok(flags)
}

/// `None` for entries that are neither regular files nor directories.
pub(crate) fn metadata(attrs: &FileAttributes) -> Option<Metadata> {
    // A server that omits the mode is treated as exposing a regular file.
    let is_dir = match (attrs.permissions, attrs.file_type()) {
        (None, _) | (_, FileType::File) => false,
        (_, FileType::Dir) => true,
        _ => return None,
    };
    let time = |secs: Option<u32>| secs.map(|s| UNIX_EPOCH + Duration::from_secs(s.into()));
    Some(Metadata {
        is_dir,
        len: attrs.size.unwrap_or(0),
        modified: time(attrs.mtime),
        accessed: time(attrs.atime),
    })
}

/// Spanish `io::Error` with the closest `ErrorKind` for an SFTP failure.
pub(crate) fn map_err(error: SftpError) -> io::Error {
    map_err_in(current(), error)
}

fn map_err_in(lang: Language, error: SftpError) -> io::Error {
    let tr = |en: &'static str, es: &'static str| -> &'static str { lang.pick(en, es) };
    use io::ErrorKind as K;
    let (kind, text) = match error {
        SftpError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => (
                K::NotFound,
                tr(
                    "It does not exist on the server.",
                    "No existe en el servidor.",
                ),
            ),
            StatusCode::PermissionDenied => (
                K::PermissionDenied,
                tr(
                    "Permission denied by the server.",
                    "Permiso denegado por el servidor.",
                ),
            ),
            StatusCode::OpUnsupported => (
                K::Unsupported,
                tr(
                    "The server does not support this operation.",
                    "El servidor no admite esta operación.",
                ),
            ),
            StatusCode::Eof => (
                K::UnexpectedEof,
                tr("Unexpected end of file.", "Fin de archivo inesperado."),
            ),
            StatusCode::BadMessage => (
                K::InvalidData,
                tr(
                    "The server sent an invalid response.",
                    "El servidor envió una respuesta no válida.",
                ),
            ),
            StatusCode::NoConnection | StatusCode::ConnectionLost => (
                K::BrokenPipe,
                tr(
                    "The connection to the server was lost.",
                    "Se perdió la conexión con el servidor.",
                ),
            ),
            StatusCode::Ok | StatusCode::Failure => (
                K::Other,
                tr(
                    "The server rejected the operation.",
                    "El servidor rechazó la operación.",
                ),
            ),
        },
        SftpError::Timeout => (
            K::TimedOut,
            tr(
                "The server timed out.",
                "Se agotó el tiempo de espera del servidor.",
            ),
        ),
        SftpError::Limited(_) => (
            K::InvalidInput,
            tr(
                "Operation exceeds the server limit.",
                "Operación por encima del límite del servidor.",
            ),
        ),
        SftpError::UnexpectedPacket => (
            K::InvalidData,
            tr(
                "Unexpected response from the server.",
                "Respuesta inesperada del servidor.",
            ),
        ),
        SftpError::IO(_) | SftpError::UnexpectedBehavior(_) => (
            K::BrokenPipe,
            tr(
                "The connection to the server was lost.",
                "Se perdió la conexión con el servidor.",
            ),
        ),
    };
    io::Error::new(kind, text)
}

/// Whether `error` proves the transport or SFTP channel is gone. A slow reply
/// (`Timeout`) and every ordinary status (not found, permission, EOF, failure) are not.
pub(crate) fn connection_lost(error: &SftpError) -> bool {
    match error {
        SftpError::IO(_) | SftpError::UnexpectedBehavior(_) => true,
        SftpError::Status(s) => matches!(
            s.status_code,
            StatusCode::NoConnection | StatusCode::ConnectionLost
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{FileMode, Status};

    #[test]
    fn only_transport_failures_count_as_connection_loss() {
        let status = |status_code| {
            SftpError::Status(Status {
                id: 1,
                status_code,
                error_message: String::new(),
                language_tag: String::new(),
            })
        };
        for lost in [
            SftpError::IO("eof".into()),
            SftpError::UnexpectedBehavior("session closed".into()),
            status(StatusCode::ConnectionLost),
            status(StatusCode::NoConnection),
        ] {
            assert!(connection_lost(&lost), "{lost:?}");
        }
        for fine in [
            SftpError::Timeout,
            SftpError::UnexpectedPacket,
            status(StatusCode::Eof),
            status(StatusCode::NoSuchFile),
            status(StatusCode::PermissionDenied),
            status(StatusCode::Failure),
            status(StatusCode::OpUnsupported),
        ] {
            assert!(!connection_lost(&fine), "{fine:?}");
        }
    }

    #[test]
    fn root_translation_and_scope() {
        assert_eq!(join_root("/srv/x", "/"), "/srv/x");
        assert_eq!(join_root("/srv/x", "/a/b"), "/srv/x/a/b");
        assert_eq!(join_root("/", "/a"), "/a");
        assert_eq!(join_root("/", "/"), "/");
        assert!(within("/srv/x", "/srv/x"));
        assert!(within("/srv/x", "/srv/x/a/b"));
        assert!(!within("/srv/x", "/srv/x2"));
        assert!(!within("/srv/x", "/srv"));
        assert!(!within("/srv/x", "/etc/passwd"));
        assert!(within("/", "/anything"));
    }

    #[test]
    fn splits_parent_and_name() {
        assert_eq!(parent_and_name("/a"), ("/", "a"));
        assert_eq!(parent_and_name("/a/b/c"), ("/a/b", "c"));
    }

    #[test]
    fn names_must_be_single_utf8_components() {
        assert_eq!(
            valid_name("ñandú.txt".as_bytes()).as_deref(),
            Some("ñandú.txt")
        );
        for bad in [
            &b""[..],
            b".",
            b"..",
            b"a/b",
            b"a\\b",
            b"a\0b",
            b"\xff\xfe",
            "a\u{FFFD}".as_bytes(),
        ] {
            assert_eq!(valid_name(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn open_flags_per_disposition() {
        let m = |write, disposition| OpenMode { write, disposition };
        let f = |m| open_flags(m).unwrap().bits();
        assert_eq!(f(m(false, Disposition::Open)), OpenFlags::READ.bits());
        let rw = (OpenFlags::READ | OpenFlags::WRITE).bits();
        assert_eq!(f(m(true, Disposition::Open)), rw);
        let create = rw | OpenFlags::CREATE.bits();
        assert_eq!(f(m(true, Disposition::OpenOrCreate)), create);
        assert_eq!(
            f(m(true, Disposition::CreateNew)),
            create | OpenFlags::EXCLUDE.bits()
        );
        assert_eq!(
            f(m(true, Disposition::CreateOrTruncate)),
            create | OpenFlags::TRUNCATE.bits()
        );
        for d in [
            Disposition::CreateNew,
            Disposition::OpenOrCreate,
            Disposition::CreateOrTruncate,
        ] {
            assert_eq!(
                open_flags(m(false, d)).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn metadata_keeps_u64_size_and_filters_special_files() {
        let attrs = |mode: FileMode, size| FileAttributes {
            size: Some(size),
            permissions: Some(mode.bits() | 0o644),
            mtime: Some(1_000),
            atime: Some(2_000),
            ..Default::default()
        };
        let big = 100u64 << 30;
        let file = metadata(&attrs(FileMode::REG, big)).unwrap();
        assert_eq!((file.is_dir, file.len), (false, big));
        assert_eq!(file.modified, Some(UNIX_EPOCH + Duration::from_secs(1_000)));
        assert_eq!(file.accessed, Some(UNIX_EPOCH + Duration::from_secs(2_000)));
        assert!(metadata(&attrs(FileMode::DIR, 4096)).unwrap().is_dir);
        assert!(metadata(&attrs(FileMode::FIFO, 0)).is_none());
        assert!(metadata(&attrs(FileMode::CHR, 0)).is_none());
        let bare = FileAttributes {
            size: Some(5),
            ..Default::default()
        };
        let bare = metadata(&bare).unwrap();
        assert_eq!((bare.is_dir, bare.len, bare.modified), (false, 5, None));
    }

    fn status(code: StatusCode) -> SftpError {
        SftpError::Status(Status {
            id: 1,
            status_code: code,
            error_message: "server text".into(),
            language_tag: String::new(),
        })
    }

    #[test]
    fn errors_map_to_kinds_with_text_in_each_language() {
        use io::ErrorKind as K;
        let lost = (
            "The connection to the server was lost.",
            "Se perdió la conexión con el servidor.",
        );
        let cases = [
            (
                status(StatusCode::NoSuchFile),
                K::NotFound,
                (
                    "It does not exist on the server.",
                    "No existe en el servidor.",
                ),
            ),
            (
                status(StatusCode::PermissionDenied),
                K::PermissionDenied,
                (
                    "Permission denied by the server.",
                    "Permiso denegado por el servidor.",
                ),
            ),
            (
                status(StatusCode::OpUnsupported),
                K::Unsupported,
                (
                    "The server does not support this operation.",
                    "El servidor no admite esta operación.",
                ),
            ),
            (
                status(StatusCode::Eof),
                K::UnexpectedEof,
                ("Unexpected end of file.", "Fin de archivo inesperado."),
            ),
            (
                status(StatusCode::Failure),
                K::Other,
                (
                    "The server rejected the operation.",
                    "El servidor rechazó la operación.",
                ),
            ),
            (
                status(StatusCode::BadMessage),
                K::InvalidData,
                (
                    "The server sent an invalid response.",
                    "El servidor envió una respuesta no válida.",
                ),
            ),
            (status(StatusCode::ConnectionLost), K::BrokenPipe, lost),
            (
                SftpError::Timeout,
                K::TimedOut,
                (
                    "The server timed out.",
                    "Se agotó el tiempo de espera del servidor.",
                ),
            ),
            (SftpError::IO("x".into()), K::BrokenPipe, lost),
            (
                SftpError::Limited("x".into()),
                K::InvalidInput,
                (
                    "Operation exceeds the server limit.",
                    "Operación por encima del límite del servidor.",
                ),
            ),
            (
                SftpError::UnexpectedPacket,
                K::InvalidData,
                (
                    "Unexpected response from the server.",
                    "Respuesta inesperada del servidor.",
                ),
            ),
        ];
        for (err, kind, (en, es)) in cases {
            let copy = |e: &SftpError| match e {
                SftpError::Status(s) => status(s.status_code),
                SftpError::Timeout => SftpError::Timeout,
                SftpError::IO(_) => SftpError::IO("x".into()),
                SftpError::Limited(_) => SftpError::Limited("x".into()),
                _ => SftpError::UnexpectedPacket,
            };
            let spanish = map_err_in(Language::Spanish, copy(&err));
            let english = map_err(err);
            assert_eq!((english.kind(), spanish.kind()), (kind, kind));
            assert_eq!(english.to_string(), en);
            assert_eq!(spanish.to_string(), es);
            assert!(!english.to_string().contains("server text"));
        }
    }
}
