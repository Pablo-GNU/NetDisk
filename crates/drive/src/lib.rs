//! WinFsp volume adapter over `netdisk::remote::Remote`.
//!
//! [`mount`] must run on a thread where the caller has already loaded WinFsp's
//! DLL from a trusted location (this crate delay-loads it and never searches
//! for it). Dropping the returned guard releases the drive letter, waits
//! briefly for unflushed writes and stops the file system.

mod rules;
mod security;
#[cfg(test)]
mod smoke_test;
mod volume;
#[cfg(test)]
mod volume_tests;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant, SystemTime};

use netdisk::profile::Profile;
use netdisk::remote::Remote;
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use winfsp::host::{FileSystemHost, FineGuard, VolumeParams};

use rules::{describe_failure, filetime, letter_free, status_of_hresult};
use volume::Volume;

const WINFSP_DLL: &str = if cfg!(target_arch = "aarch64") {
    "winfsp-a64.dll"
} else if cfg!(target_arch = "x86") {
    "winfsp-x86.dll"
} else {
    "winfsp-x64.dll"
};

/// Longest wait on unmount for files with unflushed writes.
const DRAIN: Duration = Duration::from_secs(5);

/// A mounted drive; dropping it unmounts. Not `Send`: keep it on the mounting thread.
struct Drive {
    host: FileSystemHost<Volume>,
    pending: Arc<AtomicUsize>,
}

impl Drop for Drive {
    fn drop(&mut self) {
        // No new opens once the letter is gone; the host stops after this body.
        self.host.unmount();
        drain(&self.pending, DRAIN);
    }
}

/// Waits until no open file has unflushed writes; false on timeout.
fn drain(pending: &AtomicUsize, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while pending.load(SeqCst) != 0 {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

fn require_winfsp_loaded() -> Result<(), String> {
    let name: Vec<u16> = WINFSP_DLL.encode_utf16().chain([0]).collect();
    // Only asks whether the caller loaded it; nothing is searched or loaded here.
    if unsafe { GetModuleHandleW(name.as_ptr()) }.is_null() {
        return Err(
            "WinFsp no está cargado. Comprueba que WinFsp está instalado y reinicia NetDisk."
                .into(),
        );
    }
    Ok(())
}

fn volume_params() -> VolumeParams {
    let mut p = VolumeParams::new();
    p.filesystem_name("NetDisk")
        .sector_size(512)
        .sectors_per_allocation_unit(8)
        .max_component_length(255)
        .volume_creation_time(filetime(Some(SystemTime::now())))
        .case_sensitive_search(true)
        .case_preserved_names(true)
        .unicode_on_disk(true)
        // ACLs are what restrict the drive to the mounting user.
        .persistent_acls(true)
        .post_cleanup_when_modified_only(true)
        .flush_and_purge_on_cleanup(true);
    p
}

/// Mounts `remote` as the drive letter of `profile`. An unavailable letter is an
/// error: an existing drive is never replaced.
pub fn mount(profile: &Profile, remote: Arc<dyn Remote>) -> Result<impl Sized + use<>, String> {
    profile.validate()?;
    require_winfsp_loaded()?;
    let letter = profile.letter;
    // Advisory: the mount below is the authority and also refuses a busy letter.
    letter_free(unsafe { GetLogicalDrives() }, letter)?;

    let pending = Arc::new(AtomicUsize::new(0));
    let volume = Volume::new(
        remote,
        profile.name.clone(),
        security::user_only()?,
        pending.clone(),
    );
    let mut host: FileSystemHost<Volume, FineGuard> = FileSystemHost::new(volume_params(), volume)
        .map_err(|e| describe_failure(letter, status_of_hresult(e.code().0), true))?;
    host.mount(format!("{letter}:"))
        .map_err(|e| describe_failure(letter, status_of_hresult(e.code().0), false))?;
    host.start()
        .map_err(|e| describe_failure(letter, status_of_hresult(e.code().0), false))?;
    Ok(Drive { host, pending })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_returns_at_once_when_clean_and_waits_for_flushes() {
        let pending = Arc::new(AtomicUsize::new(0));
        assert!(drain(&pending, Duration::ZERO));
        pending.store(1, SeqCst);
        assert!(!drain(&pending, Duration::from_millis(30)));
        let flusher = pending.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            flusher.store(0, SeqCst);
        });
        assert!(drain(&pending, Duration::from_secs(5)));
        t.join().unwrap();
    }
}
