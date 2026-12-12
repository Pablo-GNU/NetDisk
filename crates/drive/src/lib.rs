//! WinFsp volume adapter over `netdisk::remote::Remote`.
//!
//! [`mount`] must run on a thread where the caller has already loaded WinFsp's
//! DLL from a trusted location (this crate delay-loads it and never searches
//! for it). Unmounting releases the drive letter, waits briefly for unflushed
//! writes, stops the file system and reports what it could not confirm
//! ([`Teardown`]); merely dropping the returned guard does the same, silently.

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

use netdisk::locale::{Language, current, tr};
use netdisk::profile::Profile;
use netdisk::remote::{Remote, Teardown, Unmount};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use winfsp::host::{FileSystemHost, FineGuard, VolumeParams};

use rules::{describe_failure, filetime, letter_free, status_of_hresult};
use volume::{Ledger, Volume};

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
    /// `None` once torn down, so the fallback in `Drop` never repeats it.
    host: Option<FileSystemHost<Volume>>,
    ledger: Arc<Ledger>,
}

impl Drive {
    fn teardown(&mut self) -> Option<Teardown> {
        let mut host = self.host.take()?;
        // No new opens once the letter is gone.
        host.unmount();
        // Count the files left now: stopping closes them and would zero the counter.
        let stuck = match drain(&self.ledger.pending, DRAIN) {
            true => 0,
            false => self.ledger.pending.load(SeqCst).max(1),
        };
        // Stopping may close files still open: those are counted before reporting.
        drop(host);
        Some(outcome(&self.ledger, stuck))
    }
}

impl Unmount for Drive {
    fn unmount(mut self) -> Teardown {
        self.teardown().unwrap_or(Teardown::Released)
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let _ = self.teardown();
    }
}

/// Released cleanly, or released with every reason written data is uncertain.
/// `stuck` is how many files still had unflushed writes when the wait ran out (0 if it did not).
fn outcome(ledger: &Ledger, stuck: usize) -> Teardown {
    let mut reasons = ledger.warnings();
    if stuck != 0 {
        reasons.push(drain_timeout(current(), stuck, DRAIN.as_secs()));
    }
    if reasons.is_empty() {
        Teardown::Released
    } else {
        Teardown::Warning(reasons.join("; "))
    }
}

fn drain_timeout(lang: Language, stuck: usize, secs: u64) -> String {
    match lang {
        Language::English => {
            format!("{stuck} files still had unconfirmed writes after waiting {secs} s")
        }
        Language::Spanish => {
            format!("{stuck} archivos seguían con escrituras sin confirmar tras esperar {secs} s")
        }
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
        return Err(tr(
            "WinFsp is not loaded. Check that WinFsp is installed and restart NetDisk.",
            "WinFsp no está cargado. Comprueba que WinFsp está instalado y reinicia NetDisk.",
        )
        .into());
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
pub fn mount(profile: &Profile, remote: Arc<dyn Remote>) -> Result<impl Unmount + use<>, String> {
    profile.validate()?;
    require_winfsp_loaded()?;
    let letter = profile.letter;
    // Advisory: the mount below is the authority and also refuses a busy letter.
    letter_free(unsafe { GetLogicalDrives() }, letter)?;

    let ledger = Arc::new(Ledger::default());
    let volume = Volume::new(
        remote,
        profile.name.clone(),
        security::user_only()?,
        ledger.clone(),
    );
    let mut host: FileSystemHost<Volume, FineGuard> = FileSystemHost::new(volume_params(), volume)
        .map_err(|e| describe_failure(letter, status_of_hresult(e.code().0), true))?;
    host.mount(format!("{letter}:"))
        .map_err(|e| describe_failure(letter, status_of_hresult(e.code().0), false))?;
    host.start()
        .map_err(|e| describe_failure(letter, status_of_hresult(e.code().0), false))?;
    Ok(Drive {
        host: Some(host),
        ledger,
    })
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

    #[test]
    fn outcome_keeps_warnings_after_pending_clears_and_reports_drain_timeout() {
        let ledger = Ledger::default();
        assert_eq!(outcome(&ledger, 0), Teardown::Released);
        // The counter is already back to zero (files closed while stopping):
        // the timeout still reports how many were stuck.
        let Teardown::Warning(text) = outcome(&ledger, 2) else {
            panic!("a drain timeout must warn");
        };
        assert!(text.contains("2 files") && text.contains("5 s"), "{text}");
        assert!(!text.contains("0 files"), "{text}");
        assert_eq!(
            drain_timeout(Language::Spanish, 2, 5),
            "2 archivos seguían con escrituras sin confirmar tras esperar 5 s"
        );
    }
}
