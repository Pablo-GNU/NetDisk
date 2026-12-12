//! Deterministic rules shared by the WinFsp adapter: path and status mapping,
//! time and size conversion, drive letters and bounded I/O loops.

use std::io;
use std::time::SystemTime;

use netdisk::locale::{Language, current};
use netdisk::remote::{Handle, check_path};

pub(crate) type St = i32;

const fn nt(code: u32) -> St {
    code as i32
}
pub(crate) const STATUS_BUFFER_OVERFLOW: St = nt(0x8000_0005);
pub(crate) const STATUS_END_OF_FILE: St = nt(0xC000_0011);
pub(crate) const STATUS_ACCESS_DENIED: St = nt(0xC000_0022);
pub(crate) const STATUS_OBJECT_NAME_INVALID: St = nt(0xC000_0033);
pub(crate) const STATUS_OBJECT_NAME_NOT_FOUND: St = nt(0xC000_0034);
pub(crate) const STATUS_OBJECT_NAME_COLLISION: St = nt(0xC000_0035);
pub(crate) const STATUS_OBJECT_PATH_NOT_FOUND: St = nt(0xC000_003A);
pub(crate) const STATUS_SHARING_VIOLATION: St = nt(0xC000_0043);
pub(crate) const STATUS_DISK_FULL: St = nt(0xC000_007F);
pub(crate) const STATUS_MEDIA_WRITE_PROTECTED: St = nt(0xC000_00A2);
pub(crate) const STATUS_IO_TIMEOUT: St = nt(0xC000_00B5);
pub(crate) const STATUS_FILE_IS_A_DIRECTORY: St = nt(0xC000_00BA);
pub(crate) const STATUS_NOT_SUPPORTED: St = nt(0xC000_00BB);
pub(crate) const STATUS_UNEXPECTED_IO_ERROR: St = nt(0xC000_00E9);
pub(crate) const STATUS_DIRECTORY_NOT_EMPTY: St = nt(0xC000_0101);
pub(crate) const STATUS_NOT_A_DIRECTORY: St = nt(0xC000_0103);
pub(crate) const STATUS_CONNECTION_DISCONNECTED: St = nt(0xC000_020C);
pub(crate) const STATUS_DISK_QUOTA_EXCEEDED: St = nt(0xC000_0211);

/// Converts a WinFsp name (`\dir\file`) to a validated POSIX path (`/dir/file`).
pub(crate) fn posix_path(name: &[u16]) -> Result<String, St> {
    let text = String::from_utf16(name).map_err(|_| STATUS_OBJECT_NAME_INVALID)?;
    if !text.starts_with('\\') || text.contains(['/', ':', '\0']) {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    let path = text.replace('\\', "/");
    check_path(&path).map_err(|_| STATUS_OBJECT_NAME_INVALID)?;
    Ok(path)
}

/// Whether a remote name can round-trip through Windows (it is otherwise hidden).
pub(crate) fn listable(name: &str) -> bool {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let device = RESERVED.contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        });
    !(name.is_empty()
        || matches!(name, "." | "..")
        || name.encode_utf16().count() > 255
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
        || device)
}

pub(crate) fn status_of(e: &io::Error) -> St {
    use io::ErrorKind::*;
    match e.kind() {
        NotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        PermissionDenied => STATUS_ACCESS_DENIED,
        AlreadyExists => STATUS_OBJECT_NAME_COLLISION,
        InvalidInput => STATUS_OBJECT_NAME_INVALID,
        NotADirectory => STATUS_NOT_A_DIRECTORY,
        IsADirectory => STATUS_FILE_IS_A_DIRECTORY,
        DirectoryNotEmpty => STATUS_DIRECTORY_NOT_EMPTY,
        Unsupported => STATUS_NOT_SUPPORTED,
        TimedOut => STATUS_IO_TIMEOUT,
        StorageFull => STATUS_DISK_FULL,
        QuotaExceeded => STATUS_DISK_QUOTA_EXCEEDED,
        ReadOnlyFilesystem => STATUS_MEDIA_WRITE_PROTECTED,
        ResourceBusy => STATUS_SHARING_VIOLATION,
        BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected | UnexpectedEof => {
            STATUS_CONNECTION_DISCONNECTED
        }
        _ => STATUS_UNEXPECTED_IO_ERROR,
    }
}

/// 100 ns ticks since 1601; unknown times show as the Unix epoch.
pub(crate) fn filetime(t: Option<SystemTime>) -> u64 {
    const UNIX: u64 = 116_444_736_000_000_000;
    let ticks = |d: std::time::Duration| u64::try_from(d.as_nanos() / 100).unwrap_or(u64::MAX);
    match t.map(|t| t.duration_since(SystemTime::UNIX_EPOCH)) {
        None => UNIX,
        Some(Ok(d)) => UNIX.saturating_add(ticks(d)),
        Some(Err(e)) => UNIX.saturating_sub(ticks(e.duration())),
    }
}

/// Allocation unit reported to Windows: 512-byte sectors x 8.
pub(crate) const ALLOCATION_UNIT: u64 = 4096;

pub(crate) fn allocation_size(len: u64) -> u64 {
    len.saturating_add(ALLOCATION_UNIT - 1) & !(ALLOCATION_UNIT - 1)
}

const FILE_READ_DATA: u32 = 0x1;
const FILE_WRITE_DATA: u32 = 0x2;
const FILE_APPEND_DATA: u32 = 0x4;
const FILE_EXECUTE: u32 = 0x20;

/// Attribute-only opens (the common Explorer probe) need no remote handle.
pub(crate) fn wants_data(access: u32) -> bool {
    access & (FILE_READ_DATA | FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_EXECUTE) != 0
}

pub(crate) fn wants_write(access: u32) -> bool {
    access & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0
}

/// `mask` is the `GetLogicalDrives` bitmap (bit 0 is `A:`).
pub(crate) fn letter_free(mask: u32, letter: char) -> Result<(), String> {
    letter_free_in(current(), mask, letter)
}

fn letter_free_in(lang: Language, mask: u32, letter: char) -> Result<(), String> {
    if !letter.is_ascii_uppercase() {
        return Err(lang
            .pick("Select a drive letter.", "Selecciona una letra de unidad.")
            .into());
    }
    if mask >> (letter as u32 - 'A' as u32) & 1 == 1 {
        return Err(in_use(lang, letter));
    }
    Ok(())
}

fn in_use(lang: Language, letter: char) -> String {
    match lang {
        Language::English => format!("Drive {letter}: is already in use. Choose another letter."),
        Language::Spanish => format!("La unidad {letter}: ya está en uso. Elige otra letra."),
    }
}

/// Owner, group and the only ACE: the mounting user, full access, no inheritance.
pub(crate) fn sddl(sid: &str) -> String {
    format!("O:{sid}G:{sid}D:P(A;;FA;;;{sid})")
}

pub(crate) fn read_full(h: &dyn Handle, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        let at = offset.checked_add(done as u64).ok_or_else(overflow)?;
        match h.read_at(at, &mut buf[done..])? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

pub(crate) fn write_full(h: &dyn Handle, offset: u64, data: &[u8]) -> io::Result<()> {
    offset.checked_add(data.len() as u64).ok_or_else(overflow)?;
    let mut done = 0;
    while done < data.len() {
        match h.write_at(offset + done as u64, &data[done..])? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => done += n,
        }
    }
    Ok(())
}

fn overflow() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "offset beyond 64 bits")
}

/// Explanation of a failed host creation (`creating`) or mount, in the current language.
pub(crate) fn describe_failure(letter: char, status: St, creating: bool) -> String {
    describe_failure_in(current(), letter, status, creating)
}

fn describe_failure_in(lang: Language, letter: char, status: St, creating: bool) -> String {
    match status {
        STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND if creating => lang
            .pick(
                "The WinFsp driver was not found. Check that WinFsp is installed.",
                "No se encontró el controlador de WinFsp. Comprueba que WinFsp está instalado.",
            )
            .into(),
        STATUS_OBJECT_NAME_COLLISION => in_use(lang, letter),
        STATUS_ACCESS_DENIED => match lang {
            Language::English => {
                format!("Windows has not granted permission to mount drive {letter}:.")
            }
            Language::Spanish => {
                format!("Windows no ha dado permiso para montar la unidad {letter}:.")
            }
        },
        _ => match lang {
            Language::English => {
                format!(
                    "Could not mount drive {letter}: (error 0x{:08X}).",
                    status as u32
                )
            }
            Language::Spanish => format!(
                "No se pudo montar la unidad {letter}: (error 0x{:08X}).",
                status as u32
            ),
        },
    }
}

/// `windows` errors wrap an NTSTATUS with the `FACILITY_NT_BIT` set.
pub(crate) fn status_of_hresult(hresult: i32) -> St {
    (hresult as u32 & !0x1000_0000) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;
    use std::sync::Mutex;
    use std::time::Duration;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn windows_paths_become_validated_posix_paths() {
        assert_eq!(posix_path(&w("\\")).unwrap(), "/");
        assert_eq!(posix_path(&w("\\a\\b c\\ñ.txt")).unwrap(), "/a/b c/ñ.txt");
        for bad in [
            "",
            "a",
            "\\a\\",
            "\\a\\\\b",
            "\\a\\..\\b",
            "\\a\\.",
            "\\a/b",
            "\\a:s",
            "\\a\0b",
        ] {
            assert_eq!(
                posix_path(&w(bad)),
                Err(STATUS_OBJECT_NAME_INVALID),
                "{bad:?}"
            );
        }
        assert_eq!(posix_path(&[0x5C, 0xD800]), Err(STATUS_OBJECT_NAME_INVALID));
    }

    #[test]
    fn only_names_explorer_can_open_are_listed() {
        for ok in ["a.txt", "ñ", "a b", ".hidden", "COM10", "console"] {
            assert!(listable(ok), "{ok}");
        }
        let long = "x".repeat(256);
        for bad in [
            "",
            ".",
            "..",
            "a:b",
            "a\\b",
            "a*",
            "a?",
            "a\"",
            "a<",
            "a>",
            "a|",
            "a\tb",
            "end.",
            "end ",
            "CON",
            "nul",
            "Aux.txt",
            "com1",
            "LPT9.log",
            long.as_str(),
        ] {
            assert!(!listable(bad), "{bad:?}");
        }
    }

    #[test]
    fn io_errors_map_to_meaningful_statuses() {
        let k = |k: ErrorKind| status_of(&io::Error::from(k));
        assert_eq!(k(ErrorKind::NotFound), STATUS_OBJECT_NAME_NOT_FOUND);
        assert_eq!(k(ErrorKind::PermissionDenied), STATUS_ACCESS_DENIED);
        assert_eq!(k(ErrorKind::AlreadyExists), STATUS_OBJECT_NAME_COLLISION);
        assert_eq!(k(ErrorKind::InvalidInput), STATUS_OBJECT_NAME_INVALID);
        assert_eq!(k(ErrorKind::NotADirectory), STATUS_NOT_A_DIRECTORY);
        assert_eq!(k(ErrorKind::IsADirectory), STATUS_FILE_IS_A_DIRECTORY);
        assert_eq!(k(ErrorKind::DirectoryNotEmpty), STATUS_DIRECTORY_NOT_EMPTY);
        assert_eq!(k(ErrorKind::Unsupported), STATUS_NOT_SUPPORTED);
        assert_eq!(k(ErrorKind::TimedOut), STATUS_IO_TIMEOUT);
        assert_eq!(k(ErrorKind::StorageFull), STATUS_DISK_FULL);
        assert_eq!(k(ErrorKind::QuotaExceeded), STATUS_DISK_QUOTA_EXCEEDED);
        assert_eq!(
            k(ErrorKind::ReadOnlyFilesystem),
            STATUS_MEDIA_WRITE_PROTECTED
        );
        assert_eq!(k(ErrorKind::ResourceBusy), STATUS_SHARING_VIOLATION);
        for lost in [
            ErrorKind::BrokenPipe,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::NotConnected,
            ErrorKind::UnexpectedEof,
        ] {
            assert_eq!(k(lost), STATUS_CONNECTION_DISCONNECTED, "{lost:?}");
        }
        assert_eq!(k(ErrorKind::Other), STATUS_UNEXPECTED_IO_ERROR);
    }

    #[test]
    fn times_use_the_windows_epoch() {
        let unix = 116_444_736_000_000_000;
        assert_eq!(filetime(Some(SystemTime::UNIX_EPOCH)), unix);
        assert_eq!(
            filetime(Some(SystemTime::UNIX_EPOCH + Duration::new(1, 100))),
            unix + 10_000_001
        );
        assert_eq!(filetime(None), unix);
        assert_eq!(
            filetime(Some(SystemTime::UNIX_EPOCH - Duration::from_secs(1))),
            unix - 10_000_000
        );
    }

    #[test]
    fn allocation_rounds_up_to_4k_without_overflow() {
        assert_eq!(allocation_size(0), 0);
        assert_eq!(allocation_size(1), 4096);
        assert_eq!(allocation_size(4096), 4096);
        assert_eq!(allocation_size(4097), 8192);
        assert_eq!(allocation_size(u64::MAX), u64::MAX & !4095);
        assert_eq!(allocation_size(100 << 30), 100 << 30);
    }

    #[test]
    fn access_bits_decide_whether_a_remote_handle_is_needed() {
        const READ: u32 = 0x1;
        const WRITE: u32 = 0x2;
        const APPEND: u32 = 0x4;
        const EA_AND_ATTRS: u32 = 0x80 | 0x100 | 0x10_0000 | 0x20000 | 0x10000;
        const EXECUTE: u32 = 0x20;
        assert!(!wants_data(EA_AND_ATTRS));
        assert!(wants_data(READ) && wants_data(WRITE) && wants_data(APPEND) && wants_data(EXECUTE));
        assert!(!wants_write(READ | EA_AND_ATTRS | EXECUTE));
        assert!(wants_write(WRITE) && wants_write(APPEND));
    }

    #[test]
    fn busy_letters_are_refused_in_english_by_default_and_spanish_on_request() {
        let mask = 0b100; // C:
        assert!(letter_free(mask, 'D').is_ok());
        assert_eq!(
            letter_free(mask, 'C').unwrap_err(),
            "Drive C: is already in use. Choose another letter."
        );
        assert_eq!(
            letter_free_in(Language::Spanish, mask, 'C').unwrap_err(),
            "La unidad C: ya está en uso. Elige otra letra."
        );
        assert_eq!(
            letter_free_in(Language::Spanish, 0, '1').unwrap_err(),
            "Selecciona una letra de unidad."
        );
        assert_eq!(letter_free(0, '1').unwrap_err(), "Select a drive letter.");
        assert!(letter_free(0, 'a').is_err() && letter_free(0, '1').is_err());
        assert!(letter_free(1 << 25, 'Z').is_err() && letter_free(1 << 25, 'Y').is_ok());
    }

    #[test]
    fn descriptor_grants_full_access_to_the_mounting_user_only() {
        assert_eq!(
            sddl("S-1-5-21-1-2-3-1001"),
            "O:S-1-5-21-1-2-3-1001G:S-1-5-21-1-2-3-1001D:P(A;;FA;;;S-1-5-21-1-2-3-1001)"
        );
    }

    #[test]
    fn mount_failures_are_explained_in_both_languages() {
        assert!(
            describe_failure('P', STATUS_OBJECT_NAME_COLLISION, false)
                .contains("P: is already in use")
        );
        assert!(
            describe_failure_in(Language::Spanish, 'P', STATUS_OBJECT_NAME_COLLISION, false)
                .contains("P: ya está en uso")
        );
        assert!(describe_failure('P', STATUS_ACCESS_DENIED, false).contains("permission"));
        assert!(
            describe_failure_in(Language::Spanish, 'P', STATUS_ACCESS_DENIED, false)
                .contains("permiso")
        );
        assert!(describe_failure('P', STATUS_OBJECT_NAME_NOT_FOUND, true).contains("WinFsp"));
        assert!(
            describe_failure_in(Language::Spanish, 'P', STATUS_OBJECT_NAME_NOT_FOUND, true)
                .contains("controlador")
        );
        assert!(
            describe_failure_in(Language::Spanish, 'P', 0xC000_0001u32 as i32, false)
                .contains("No se pudo montar")
        );
        let other = describe_failure('P', 0xC000_0001u32 as i32, false);
        assert!(
            other.contains("P:") && other.contains("0xC0000001"),
            "{other}"
        );
    }

    #[test]
    fn host_errors_carry_the_nt_status_without_the_facility_bit() {
        assert_eq!(
            status_of_hresult(0xD000_0035u32 as i32),
            STATUS_OBJECT_NAME_COLLISION
        );
        assert_eq!(
            status_of_hresult(0xC000_0035u32 as i32),
            STATUS_OBJECT_NAME_COLLISION
        );
    }

    /// Serves at most `chunk` bytes per call at 64-bit offsets.
    struct Sparse {
        chunk: usize,
        log: Mutex<Vec<(u64, Vec<u8>)>>,
        fail_after: Option<usize>,
        stall: bool,
    }
    impl Handle for Sparse {
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf
                .len()
                .min(self.chunk)
                .min(10usize.saturating_sub(offset.min(10) as usize));
            buf[..n]
                .iter_mut()
                .enumerate()
                .for_each(|(i, b)| *b = (offset as u8).wrapping_add(i as u8));
            Ok(n)
        }
        fn write_at(&self, offset: u64, data: &[u8]) -> io::Result<usize> {
            let mut log = self.log.lock().unwrap();
            if self.stall || self.fail_after == Some(log.len()) {
                return if self.stall {
                    Ok(0)
                } else {
                    Err(io::Error::from(ErrorKind::StorageFull))
                };
            }
            let n = data.len().min(self.chunk);
            log.push((offset, data[..n].to_vec()));
            Ok(n)
        }
        fn len(&self) -> io::Result<u64> {
            Ok(0)
        }
        fn truncate(&self, _: u64) -> io::Result<()> {
            Ok(())
        }
        fn flush(&self) -> io::Result<()> {
            Ok(())
        }
    }
    fn sparse(chunk: usize) -> Sparse {
        Sparse {
            chunk,
            log: Mutex::new(vec![]),
            fail_after: None,
            stall: false,
        }
    }

    #[test]
    fn reads_fill_the_buffer_across_short_reads_and_stop_at_eof() {
        let mut buf = [0u8; 4];
        assert_eq!(read_full(&sparse(3), 2, &mut buf).unwrap(), 4);
        assert_eq!(buf, [2, 3, 4, 5]);
        assert_eq!(read_full(&sparse(3), 8, &mut buf).unwrap(), 2);
        assert_eq!(read_full(&sparse(3), 10, &mut buf).unwrap(), 0);
        assert_eq!(read_full(&sparse(3), 1 << 40, &mut buf).unwrap(), 0);
        assert_eq!(read_full(&sparse(3), 0, &mut []).unwrap(), 0);
    }

    #[test]
    fn writes_are_complete_at_64_bit_offsets_or_fail() {
        let h = sparse(3);
        let at = 5 * (1u64 << 32) + 1;
        write_full(&h, at, b"abcdefgh").unwrap();
        let log = h.log.lock().unwrap();
        assert_eq!(
            log.iter().map(|(o, d)| (*o, d.clone())).collect::<Vec<_>>(),
            vec![
                (at, b"abc".to_vec()),
                (at + 3, b"def".to_vec()),
                (at + 6, b"gh".to_vec())
            ]
        );
        drop(log);

        let mut broken = sparse(3);
        broken.fail_after = Some(1);
        assert_eq!(
            write_full(&broken, 0, b"abcdef").unwrap_err().kind(),
            ErrorKind::StorageFull
        );
        let mut stalled = sparse(3);
        stalled.stall = true;
        assert_eq!(
            write_full(&stalled, 0, b"a").unwrap_err().kind(),
            ErrorKind::WriteZero
        );
        assert_eq!(
            write_full(&sparse(3), u64::MAX, b"ab").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        write_full(&sparse(3), 0, b"").unwrap();
    }
}
