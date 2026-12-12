//! Opt-in smoke test: a real WinFsp mount of the synthetic in-memory remote.
//!
//! Run by hand with `cargo test --locked -p netdisk-drive -- --ignored --nocapture`.
//! It needs WinFsp installed, touches no network, SSH or user data, and only
//! writes inside the drive it mounts itself on a letter that was free.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Arc;
use std::time::{Duration, Instant};

use netdisk::profile::{Auth, Profile};
use netdisk::remote::{Teardown, Unmount};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::mount;
use crate::volume_tests::Fake;

const WINFSP_DLL: &str = r"C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll";

/// Loads WinFsp by its absolute installed path; the loader never searches the
/// current directory or `PATH` for it or for its dependencies.
fn load_winfsp() {
    let dll = PathBuf::from(WINFSP_DLL);
    assert!(
        dll.is_absolute() && dll.is_file(),
        "WinFsp is not installed at {WINFSP_DLL}"
    );
    let wide: Vec<u16> = WINFSP_DLL.encode_utf16().chain([0]).collect();
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), flags) };
    assert!(
        !module.is_null(),
        "could not load WinFsp: {}",
        std::io::Error::last_os_error()
    );
}

fn busy_letters() -> u32 {
    unsafe { GetLogicalDrives() }
}

/// The last free letter; aborts rather than reuse one.
fn free_letter() -> char {
    let mask = busy_letters();
    ('D'..='Z')
        .rev()
        .find(|l| mask >> (*l as u32 - 'A' as u32) & 1 == 0)
        .expect("no free drive letter; refusing to mount")
}

fn profile(letter: char) -> Profile {
    Profile {
        name: "NetDisk smoke".into(),
        letter,
        host: "192.0.2.1".into(),
        port: 22,
        user: "smoke".into(),
        root: "/".into(),
        auth: Auth::Ask,
    }
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

#[test]
#[ignore = "mounts a real WinFsp drive; run manually"]
fn real_mount_lists_reads_writes_and_unmounts() {
    load_winfsp();
    let letter = free_letter();
    let remote = Fake::default();
    remote.put("/hello.txt", b"hello");
    remote.mkdir("/sub");

    let drive = mount(&profile(letter), Arc::new(remote.clone())).expect("mount");
    let root = PathBuf::from(format!("{letter}:\\"));
    let bit = 1u32 << (letter as u32 - 'A' as u32);
    assert!(busy_letters() & bit != 0, "drive letter not visible");

    // A second mount on the same letter must be refused, never replace the drive.
    let again = mount(&profile(letter), Arc::new(remote.clone()));
    assert!(again.err().is_some_and(|e| e.contains("is already in use")));

    let mut names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["hello.txt", "sub"]);
    assert_eq!(fs::read(root.join("hello.txt")).unwrap(), b"hello");

    // Everything below happens in a uniquely named directory of our own drive.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let unique = format!("smoke-{}-{nanos}", std::process::id());
    let dir = root.join(&unique);
    fs::create_dir(&dir).unwrap();
    let file = dir.join("data.bin");
    let data = pattern(3 * 1024 * 1024 + 17);
    {
        let mut f = fs::File::create(&file).unwrap();
        f.write_all(&data).unwrap();
        f.sync_all().unwrap();
    }
    assert_eq!(fs::read(&file).unwrap(), data);
    assert_eq!(remote.bytes(&format!("/{unique}/data.bin")), data);

    {
        let mut f = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&file)
            .unwrap();
        f.seek(SeekFrom::End(0)).unwrap();
        f.write_all(b"tail").unwrap();
        f.set_len(100).unwrap();
        f.seek(SeekFrom::Start(90)).unwrap();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, data[90..100]);
    }
    let renamed = dir.join("renamed.bin");
    fs::rename(&file, &renamed).unwrap();
    assert_eq!(fs::metadata(&renamed).unwrap().len(), 100);
    assert!(fs::metadata(&file).is_err());
    fs::remove_file(&renamed).unwrap();
    fs::remove_dir(&dir).unwrap();
    assert!(!remote.exists(&format!("/{unique}")));

    assert_eq!(drive.unmount(), Teardown::Released);
    let deadline = Instant::now() + Duration::from_secs(10);
    while busy_letters() & bit != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        busy_letters() & bit == 0,
        "drive letter still present after drop"
    );
}
