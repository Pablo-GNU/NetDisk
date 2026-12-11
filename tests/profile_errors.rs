use netdisk::profile::{Auth, Profile, Store};
use std::{fs, path::PathBuf};

fn disk(name: &str, letter: char, host: &str, user: &str, auth: Auth) -> Profile {
    Profile {
        name: name.into(),
        letter,
        host: host.into(),
        port: 22,
        user: user.into(),
        root: "/datos".into(),
        auth,
    }
}

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "netdisk-profile-errors-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

fn write(profiles: &[Profile]) -> (PathBuf, PathBuf) {
    let dir = temp();
    let file = dir.join("profiles.json");
    fs::write(&file, serde_json::to_vec_pretty(profiles).unwrap()).unwrap();
    (dir, file)
}

#[test]
fn rejects_password_with_ask_or_key_before_any_write() {
    for auth in [
        Auth::Ask,
        Auth::Key(PathBuf::from("C:\\synthetic\\id_test")),
    ] {
        let (dir, file) = write(&[disk("A", 'Z', "a.test", "u", Auth::Ask)]);
        let before = fs::read(&file).unwrap();
        let mut store = Store::load(file.clone()).unwrap();
        let new = disk("B", 'Y', "b.test", "u", auth.clone());
        assert!(store.save(None, new.clone(), Some("synthetic")).is_err());
        assert!(store.save(Some(0), new, Some("synthetic")).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(store.profiles().len(), 1);
        assert_eq!(store.profiles()[0].name, "A");
        let names: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file left");
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn rejects_repeated_saved_revision_at_load_ignoring_endpoint_case() {
    let a = disk("A", 'Z', "Host.Test", "User", Auth::Saved("1".into()));
    for (host, user) in [
        ("Host.Test", "User"),
        ("host.test", "user"),
        ("other.test", "x"),
    ] {
        let b = disk("B", 'Y', host, user, Auth::Saved("1".into()));
        let (dir, file) = write(&[a.clone(), b]);
        let before = fs::read(&file).unwrap();
        assert!(Store::load(file.clone()).is_err(), "{host}/{user}");
        assert_eq!(fs::read(&file).unwrap(), before);
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn rejects_saved_revision_of_another_disk_on_save_leaving_state_unchanged() {
    let a = disk("A", 'Z', "Host.Test", "User", Auth::Saved("1".into()));
    let b = disk("B", 'Y', "b.test", "u", Auth::Saved("2".into()));
    let (dir, file) = write(&[a.clone(), b]);
    let before = fs::read(&file).unwrap();
    let mut store = Store::load(file.clone()).unwrap();
    let mut copy = a;
    copy.name = "C".into();
    copy.letter = 'X';
    copy.host = "host.test".into();
    copy.user = "user".into();
    assert!(store.save(None, copy.clone(), None).is_err());
    assert!(store.save(Some(1), copy, None).is_err());
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(store.profiles().len(), 2);
    assert_eq!(store.profiles()[1].auth, Auth::Saved("2".into()));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn edits_own_saved_profile_without_password() {
    let a = disk("A", 'Z', "a.test", "u", Auth::Saved("1".into()));
    let (dir, file) = write(std::slice::from_ref(&a));
    let mut store = Store::load(file).unwrap();
    let mut edited = a;
    edited.name = "Renamed".into();
    store.save(Some(0), edited, None).unwrap();
    assert_eq!(store.profiles()[0].name, "Renamed");
    assert_eq!(store.profiles()[0].auth, Auth::Saved("1".into()));
    let _ = fs::remove_dir_all(dir);
}
