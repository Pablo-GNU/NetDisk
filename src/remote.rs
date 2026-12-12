//! Seam shared by the WinFsp drive and the SFTP client.
//!
//! Paths are UTF-8 POSIX, relative to the mounted root and starting with `/`
//! (`"/"` is the root). The SSH implementation owns translation to the real
//! remote root; callers must pass paths accepted by [`check_path`].

use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use crate::profile::Profile;

/// How an entry is opened; `write` is false for read-only access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenMode {
    pub write: bool,
    pub disposition: Disposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    /// Existing file only.
    Open,
    /// New file; fails with `AlreadyExists` otherwise.
    CreateNew,
    OpenOrCreate,
    /// Create, or truncate to zero if it exists.
    CreateOrTruncate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub is_dir: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// Final path component only.
    pub name: String,
    pub metadata: Metadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

/// Set once a connection is known to be gone; it holds no connection, so keeping it
/// never keeps a session, runtime or handle alive. Reading it never blocks.
pub type LostFlag = Arc<AtomicBool>;

/// Open file. Offsets are 64-bit; implementations may be called concurrently.
pub trait Handle: Send + Sync {
    /// Reads at `offset`; returns 0 only at end of file.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
    fn write_at(&self, offset: u64, data: &[u8]) -> io::Result<usize>;
    fn len(&self) -> io::Result<u64>;
    fn truncate(&self, len: u64) -> io::Result<()>;
    fn flush(&self) -> io::Result<()>;
}

pub trait Remote: Send + Sync {
    fn metadata(&self, path: &str) -> io::Result<Metadata>;
    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>>;
    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Box<dyn Handle>>;
    fn create_dir(&self, path: &str) -> io::Result<()>;
    fn remove_file(&self, path: &str) -> io::Result<()>;
    fn remove_dir(&self, path: &str) -> io::Result<()>;
    /// With `replace` false an existing target fails with `AlreadyExists`.
    fn rename(&self, from: &str, to: &str, replace: bool) -> io::Result<()>;
    /// Volume space; `Unsupported` when the server cannot report it.
    fn space(&self) -> io::Result<Space>;
    /// Becomes true when the connection dropped or the file channel died (not on
    /// ordinary errors such as permission or not found). Never reset.
    fn lost_flag(&self) -> LostFlag {
        LostFlag::default()
    }
}

/// Accepts `/` or `/a/b`: no empty, `.` or `..` components, NUL or `\`.
pub fn check_path(path: &str) -> io::Result<()> {
    let bad = |m: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, m.to_owned()));
    if !path.starts_with('/') {
        return bad("path must start with '/'");
    }
    if path.contains(['\0', '\\']) {
        return bad("path contains an invalid character");
    }
    if path != "/" && path[1..].split('/').any(|c| matches!(c, "" | "." | "..")) {
        return bad("path has an empty or relative component");
    }
    Ok(())
}

#[test]
fn paths_must_stay_relative_to_the_drive_root() {
    for path in ["/", "/informes/enero.csv"] {
        check_path(path).unwrap();
    }
    for path in ["", "a", "/..", "/a/../b", "/a/.", "//b", "/a\\b", "/a\0b"] {
        assert_eq!(
            check_path(path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[derive(Debug)]
pub enum MountError {
    /// Unrecognized host key; carries its `SHA256:...` fingerprint for the user to accept.
    Trust(String),
    Failed(String),
}

/// How a mount ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Teardown {
    /// The drive is gone and every write is confirmed.
    Released,
    /// The drive is gone, but the Spanish text names writes that may not have reached the server.
    Warning(String),
    /// The release could not be confirmed (the Spanish text says why); the drive may still be there.
    Unconfirmed(String),
}

/// A mounted drive living on the thread that mounted it.
pub trait Unmount {
    fn unmount(self) -> Teardown;
    /// The connection-loss flag of the remote behind this drive, if it has one.
    fn lost_flag(&self) -> Option<LostFlag> {
        None
    }
}

/// A mounted drive that can travel between threads. `release` reports how it
/// ended; dropping it instead still unmounts, but reports nothing.
pub trait Mount: Send {
    fn release(self: Box<Self>) -> Teardown;
    /// The connection behind the drive is gone, though the drive letter may still exist.
    /// Cheap and nonblocking.
    fn lost(&self) -> bool {
        false
    }
}

/// Mounts a profile with an optional password and optional accepted host-key
/// fingerprint. Dropping the returned guard unmounts.
pub type MountFn = fn(
    Profile,
    Option<zeroize::Zeroizing<String>>,
    Option<String>,
) -> Result<Box<dyn Mount>, MountError>;
