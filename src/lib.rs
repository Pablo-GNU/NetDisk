pub mod locale;
pub mod profile;
pub mod remote;

#[cfg(test)]
mod tests {
    use super::profile::{Auth, Profile};

    fn example() -> Profile {
        Profile {
            name: "Proyectos".into(),
            letter: 'P',
            host: "192.0.2.1".into(),
            port: 22,
            user: "dev".into(),
            root: "/srv/proyectos".into(),
            auth: Auth::Ask,
        }
    }

    #[test]
    fn requires_ssh_user() {
        let mut disk = example();
        disk.user = "  ".into();
        assert!(disk.validate().is_err());
    }

    #[test]
    fn saved_edits_survive_restart_and_invalid_edits_leave_disk_unchanged() {
        use super::profile::Store;
        let file = std::env::temp_dir().join(format!("netdisk-test-{}.json", std::process::id()));
        assert!(!file.exists());
        let mut store = Store::load(file.clone()).unwrap();
        let mut disk = example();
        store.save(None, disk.clone(), None).unwrap();
        disk.name = "Trabajo".into();
        store.save(Some(0), disk.clone(), None).unwrap();
        assert!(store.save(None, disk.clone(), None).is_err());
        let mut invalid = disk.clone();
        invalid.auth = Auth::Saved(String::new());
        assert!(store.save(Some(0), invalid, None).is_err());
        assert_eq!(store.profiles(), std::slice::from_ref(&disk));
        assert_eq!(Store::load(file.clone()).unwrap().profiles(), &[disk]);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn profile_round_trips_key_path_without_key_material() {
        let mut disk = example();
        disk.auth = Auth::Key(r"C:\Demo\example".into());
        let json = serde_json::to_string(&disk).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&json).unwrap(), disk);
    }
}
