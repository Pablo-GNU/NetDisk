//! Volume rules over an in-memory remote with deliberately short reads and writes.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use netdisk::remote::*;

use crate::rules::*;
use crate::volume::{Ledger, Node, Volume};

const DIRECTORY_FILE: u32 = 0x1;
const NON_DIRECTORY_FILE: u32 = 0x40;
const READ: u32 = 0x1;
const WRITE: u32 = 0x2;

#[derive(Default)]
struct State {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    space: Option<Space>,
    /// Pause after each length lookup, so unprotected appends overlap.
    len_delay: std::time::Duration,
    fail_writes: bool,
    fail_flush: bool,
    fail_remove: bool,
    /// Truncations apply, then report a timeout: the reply was lost.
    lose_truncate_ack: bool,
}
#[derive(Default, Clone)]
pub(crate) struct Fake(Arc<Mutex<State>>);

fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &path[..i],
    }
}
fn not_found() -> io::Error {
    ErrorKind::NotFound.into()
}

impl Fake {
    fn parent_exists(s: &State, path: &str) -> io::Result<()> {
        let p = parent(path);
        if p == "/" || s.dirs.contains(p) {
            Ok(())
        } else {
            Err(not_found())
        }
    }
    pub(crate) fn bytes(&self, path: &str) -> Vec<u8> {
        self.0.lock().unwrap().files[path].clone()
    }
    pub(crate) fn put(&self, path: &str, data: &[u8]) {
        self.0
            .lock()
            .unwrap()
            .files
            .insert(path.into(), data.to_vec());
    }
    pub(crate) fn mkdir(&self, path: &str) {
        self.0.lock().unwrap().dirs.insert(path.into());
    }
    pub(crate) fn exists(&self, path: &str) -> bool {
        let s = self.0.lock().unwrap();
        s.files.contains_key(path) || s.dirs.contains(path)
    }
}

struct FakeHandle(Fake, String);
impl Handle for FakeHandle {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let s = self.0.0.lock().unwrap();
        let data = s.files.get(&self.1).ok_or_else(not_found)?;
        let start = (offset as usize).min(data.len());
        let n = buf.len().min(3).min(data.len() - start);
        buf[..n].copy_from_slice(&data[start..start + n]);
        Ok(n)
    }
    fn write_at(&self, offset: u64, data: &[u8]) -> io::Result<usize> {
        let mut s = self.0.0.lock().unwrap();
        if s.fail_writes {
            return Err(ErrorKind::StorageFull.into());
        }
        let file = s.files.get_mut(&self.1).ok_or_else(not_found)?;
        let n = data.len().min(4);
        let end = offset as usize + n;
        if file.len() < end {
            file.resize(end, 0);
        }
        file[offset as usize..end].copy_from_slice(&data[..n]);
        Ok(n)
    }
    fn len(&self) -> io::Result<u64> {
        let len = self.0.bytes(&self.1).len() as u64;
        // Read the delay first: the storage lock must not be held while sleeping.
        let delay = self.0.0.lock().unwrap().len_delay;
        std::thread::sleep(delay);
        Ok(len)
    }
    fn truncate(&self, len: u64) -> io::Result<()> {
        let mut s = self.0.0.lock().unwrap();
        s.files
            .get_mut(&self.1)
            .ok_or_else(not_found)?
            .resize(len as usize, 0);
        if s.lose_truncate_ack {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    }
    fn flush(&self) -> io::Result<()> {
        if self.0.0.lock().unwrap().fail_flush {
            return Err(ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

impl Remote for Fake {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let s = self.0.lock().unwrap();
        let (is_dir, len) = match s.files.get(path) {
            Some(f) => (false, f.len() as u64),
            None if path == "/" || s.dirs.contains(path) => (true, 0),
            None => return Err(not_found()),
        };
        Ok(Metadata {
            is_dir,
            len,
            modified: None,
            accessed: None,
        })
    }
    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        self.metadata(path)?;
        let s = self.0.lock().unwrap();
        let dir = |n: &str| n.to_owned();
        let kids = s
            .files
            .keys()
            .map(|k| (k, false))
            .chain(s.dirs.iter().map(|k| (k, true)));
        let mut out: Vec<DirEntry> = kids
            .filter(|(k, _)| parent(k) == path && *k != "/")
            .map(|(k, is_dir)| DirEntry {
                name: dir(k.rsplit('/').next().unwrap()),
                metadata: Metadata {
                    is_dir,
                    len: 0,
                    modified: None,
                    accessed: None,
                },
            })
            .collect();
        if path == "/l" {
            let metadata = Metadata {
                is_dir: false,
                len: 0,
                modified: None,
                accessed: None,
            };
            out.push(DirEntry {
                name: "bad:name".into(),
                metadata,
            });
        }
        Ok(out)
    }
    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Box<dyn Handle>> {
        check_path(path)?;
        let mut s = self.0.lock().unwrap();
        match mode.disposition {
            Disposition::Open if !s.files.contains_key(path) => return Err(not_found()),
            Disposition::CreateNew => {
                Fake::parent_exists(&s, path)?;
                if s.files.contains_key(path) || s.dirs.contains(path) {
                    return Err(ErrorKind::AlreadyExists.into());
                }
                s.files.insert(path.into(), vec![]);
            }
            _ => {}
        }
        Ok(Box::new(FakeHandle(self.clone(), path.into())))
    }
    fn create_dir(&self, path: &str) -> io::Result<()> {
        let mut s = self.0.lock().unwrap();
        Fake::parent_exists(&s, path)?;
        if !s.dirs.insert(path.into()) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        Ok(())
    }
    fn remove_file(&self, path: &str) -> io::Result<()> {
        if self.0.lock().unwrap().fail_remove {
            return Err(ErrorKind::PermissionDenied.into());
        }
        self.0
            .lock()
            .unwrap()
            .files
            .remove(path)
            .map(|_| ())
            .ok_or_else(not_found)
    }
    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.0
            .lock()
            .unwrap()
            .dirs
            .remove(path)
            .then_some(())
            .ok_or_else(not_found)
    }
    fn rename(&self, from: &str, to: &str, replace: bool) -> io::Result<()> {
        let mut s = self.0.lock().unwrap();
        if !replace && (s.files.contains_key(to) || s.dirs.contains(to)) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        let data = s.files.remove(from).ok_or_else(not_found)?;
        s.files.insert(to.into(), data);
        Ok(())
    }
    fn space(&self) -> io::Result<Space> {
        self.0
            .lock()
            .unwrap()
            .space
            .ok_or_else(|| ErrorKind::Unsupported.into())
    }
}

fn setup() -> (Fake, Volume, Arc<Ledger>) {
    let fake = Fake::default();
    let pending = Arc::new(Ledger::default());
    let volume = Volume::new(
        Arc::new(fake.clone()),
        "Proyectos".into(),
        vec![1, 2, 3],
        pending.clone(),
    );
    (fake, volume, pending)
}

fn names(v: &[(String, winfsp::filesystem::FileInfo)]) -> Vec<&str> {
    v.iter().map(|(n, _)| n.as_str()).collect()
}

#[test]
fn files_round_trip_through_short_reads_and_writes() {
    let (fake, vol, _) = setup();
    let (node, info) = vol.create_new("/a.txt", 0).unwrap();
    assert_eq!((info.file_attributes, info.file_size), (0x80, 0));
    let (n, info) = vol
        .write_node(&node, b"hello world", 0, false, false)
        .unwrap();
    assert_eq!((n, info.file_size, info.allocation_size), (11, 11, 4096));
    vol.flush_node(&node).unwrap();
    assert_eq!(fake.bytes("/a.txt"), b"hello world");

    let (reader, info) = vol.open_existing("/a.txt", 0, READ).unwrap();
    assert_eq!(info.file_size, 11);
    let mut buf = [0u8; 5];
    assert_eq!(vol.read_node(&reader, &mut buf, 6).unwrap(), 5);
    assert_eq!(&buf, b"world");
    assert_eq!(vol.read_node(&reader, &mut buf, 9).unwrap(), 2);
    assert_eq!(
        vol.read_node(&reader, &mut buf, 11),
        Err(STATUS_END_OF_FILE)
    );
    assert_eq!(vol.read_node(&reader, &mut [], 11).unwrap(), 0);
}

#[test]
fn opens_and_creates_report_the_windows_status() {
    let (fake, vol, _) = setup();
    fake.put("/f", b"x");
    fake.mkdir("/d");
    assert_eq!(
        vol.create_new("/f", 0).err(),
        Some(STATUS_OBJECT_NAME_COLLISION)
    );
    assert_eq!(
        vol.create_new("/d", DIRECTORY_FILE).err(),
        Some(STATUS_OBJECT_NAME_COLLISION)
    );
    assert_eq!(
        vol.create_new("/nope/x", 0).err(),
        Some(STATUS_OBJECT_PATH_NOT_FOUND)
    );
    assert_eq!(
        vol.create_new("/nope/x", DIRECTORY_FILE).err(),
        Some(STATUS_OBJECT_PATH_NOT_FOUND)
    );
    assert_eq!(
        vol.open_existing("/missing", 0, READ).err(),
        Some(STATUS_OBJECT_NAME_NOT_FOUND)
    );
    assert_eq!(
        vol.open_existing("/f", DIRECTORY_FILE, READ).err(),
        Some(STATUS_NOT_A_DIRECTORY)
    );
    assert_eq!(
        vol.open_existing("/d", NON_DIRECTORY_FILE, READ).err(),
        Some(STATUS_FILE_IS_A_DIRECTORY)
    );
    let (dir, info) = vol.create_new("/made", DIRECTORY_FILE).unwrap();
    assert_eq!(info.file_attributes, 0x10);
    assert!(fake.exists("/made"));
    assert_eq!(
        vol.read_node(&dir, &mut [0u8; 1], 0),
        Err(STATUS_FILE_IS_A_DIRECTORY)
    );
}

#[test]
fn append_and_constrained_writes_never_lose_or_invent_data() {
    let (fake, vol, _) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    vol.write_node(&a, b"abc", 0, false, false).unwrap();
    let (n, info) = vol.write_node(&a, b"XY", 0, true, false).unwrap();
    assert_eq!((n, info.file_size), (2, 5));
    assert_eq!(fake.bytes("/a"), b"abcXY");

    let (n, _) = vol.write_node(&a, b"12345", 3, false, true).unwrap();
    assert_eq!(n, 2, "constrained io is clipped at the end of file");
    assert_eq!(vol.write_node(&a, b"zz", 9, false, true).unwrap().0, 0);
    assert_eq!(fake.bytes("/a"), b"abc12");

    // Another handle extends the file; this one's cached size is stale but must not clip.
    let (b, _) = vol.open_existing("/a", 0, WRITE).unwrap();
    vol.write_node(&a, b"0123456789", 5, false, false).unwrap();
    assert_eq!(vol.write_node(&b, b"WXYZ", 6, false, true).unwrap().0, 4);
    assert_eq!(fake.bytes("/a"), b"abc120WXYZ56789");
}

#[test]
fn large_offsets_are_not_truncated() {
    let (_, vol, _) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    let far = 7 * (1u64 << 32);
    assert_eq!(
        vol.read_node(&a, &mut [0u8; 4], far),
        Err(STATUS_END_OF_FILE)
    );
    assert_eq!(
        vol.write_node(&a, b"x", u64::MAX, false, false).err(),
        Some(STATUS_OBJECT_NAME_INVALID)
    );
}

#[test]
fn resizing_overwriting_and_read_only_handles() {
    let (fake, vol, _) = setup();
    fake.put("/a", b"abcdef");
    let (w, _) = vol.open_existing("/a", 0, WRITE).unwrap();
    assert_eq!(vol.resize(&w, 2, false).unwrap().file_size, 2);
    assert_eq!(vol.resize(&w, 5, false).unwrap().file_size, 5);
    assert_eq!(fake.bytes("/a"), b"ab\0\0\0");
    assert_eq!(
        vol.resize(&w, 100, true).unwrap().file_size,
        5,
        "allocation hints never grow the file"
    );
    assert_eq!(
        vol.resize(&w, 1, true).unwrap().file_size,
        1,
        "a smaller allocation truncates"
    );
    assert_eq!(vol.overwrite_node(&w).unwrap().file_size, 0);
    assert!(fake.bytes("/a").is_empty());

    fake.put("/ro", b"keep");
    let (r, _) = vol.open_existing("/ro", 0, READ).unwrap();
    assert_eq!(
        vol.write_node(&r, b"x", 0, false, false).err(),
        Some(STATUS_ACCESS_DENIED)
    );
    assert_eq!(vol.resize(&r, 0, false).err(), Some(STATUS_ACCESS_DENIED));
    assert_eq!(vol.overwrite_node(&r).err(), Some(STATUS_ACCESS_DENIED));
    let (attrs_only, _) = vol.open_existing("/ro", 0, 0x80).unwrap();
    assert_eq!(
        vol.read_node(&attrs_only, &mut [0u8; 1], 0),
        Err(STATUS_ACCESS_DENIED)
    );
    assert_eq!(fake.bytes("/ro"), b"keep");
}

#[test]
fn rename_honours_replace_and_follows_the_handle() {
    let (fake, vol, _) = setup();
    fake.put("/a", b"A");
    fake.put("/b", b"B");
    fake.mkdir("/d");
    let (a, _) = vol.open_existing("/a", 0, READ).unwrap();
    assert_eq!(
        vol.rename_node(&a, "/a", "/b", false),
        Err(STATUS_OBJECT_NAME_COLLISION)
    );
    assert_eq!(
        vol.rename_node(&a, "/a", "/d", true),
        Err(STATUS_ACCESS_DENIED)
    );
    assert_eq!(fake.bytes("/a"), b"A");
    vol.rename_node(&a, "/a", "/b", true).unwrap();
    assert_eq!(fake.bytes("/b"), b"A");
    assert!(!fake.exists("/a"));
    vol.finish(&a, true, Some("/b"));
    assert!(!fake.exists("/b"), "delete after rename uses the new name");
}

#[test]
fn deletes_are_validated_first_and_performed_on_cleanup() {
    let (fake, vol, _) = setup();
    fake.mkdir("/d");
    fake.put("/d/f", b"1");
    let (d, _) = vol.open_existing("/d", 0, 0x10000).unwrap();
    assert_eq!(
        vol.check_delete(&d, "/d", true),
        Err(STATUS_DIRECTORY_NOT_EMPTY)
    );
    vol.check_delete(&d, "/d", false).unwrap();
    let (f, _) = vol.open_existing("/d/f", 0, 0x10000).unwrap();
    vol.check_delete(&f, "/d/f", true).unwrap();
    assert!(fake.exists("/d/f"), "set_delete alone never deletes");
    vol.finish(&f, true, Some("/d/f"));
    assert!(!fake.exists("/d/f"));
    vol.check_delete(&d, "/d", true).unwrap();
    vol.finish(&d, true, Some("/d"));
    assert!(!fake.exists("/d"));
}

#[test]
fn listings_hide_unrepresentable_names_and_add_dot_entries() {
    let (fake, vol, _) = setup();
    fake.mkdir("/l");
    fake.put("/l/a.txt", b"12");
    fake.put("/top", b"");
    let (d, _) = vol.open_existing("/l", 0, 1).unwrap();
    let list = vol.entries(&d).unwrap();
    assert_eq!(names(&list), [".", "..", "a.txt"]);
    assert_eq!(list[0].1.file_attributes, 0x10);
    let (root, _) = vol.open_existing("/", 0, 1).unwrap();
    let mut top = names(&vol.entries(&root).unwrap())
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    top.sort();
    assert_eq!(top, ["l", "top"]);
    let (f, _) = vol.open_existing("/top", 0, 0).unwrap();
    assert_eq!(vol.entries(&f).err(), Some(STATUS_NOT_A_DIRECTORY));
}

#[test]
fn unflushed_writes_are_counted_until_flushed_or_closed() {
    let (_, vol, pending) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    vol.write_node(&a, b"1", 0, false, false).unwrap();
    vol.write_node(&a, b"2", 1, false, false).unwrap();
    assert_eq!(pending.pending.load(Ordering::SeqCst), 1);
    vol.flush_node(&a).unwrap();
    assert_eq!(pending.pending.load(Ordering::SeqCst), 0);
    vol.write_node(&a, b"3", 2, false, false).unwrap();
    vol.finish(&a, false, None);
    assert_eq!(pending.pending.load(Ordering::SeqCst), 0);
    vol.write_node(&a, b"4", 3, false, false).unwrap();
    drop::<Node>(a);
    assert_eq!(pending.pending.load(Ordering::SeqCst), 0);
}

#[test]
fn volume_space_and_security_descriptor() {
    let (fake, vol, _) = setup();
    let (total, free) = vol.space().unwrap();
    assert!(
        total >= free && free > 0,
        "unknown space must not block copies"
    );
    fake.0.lock().unwrap().space = Some(Space { total: 10, free: 4 });
    assert_eq!(vol.space(), Ok((10, 4)));

    assert_eq!(vol.security_into(None), Ok(3));
    assert_eq!(
        vol.security_into(Some(&mut [0u8; 2])),
        Err(STATUS_BUFFER_OVERFLOW)
    );
    let mut big = [9u8; 5];
    assert_eq!(vol.security_into(Some(&mut big)), Ok(3));
    assert_eq!(big, [1, 2, 3, 9, 9]);
}

#[test]
fn refreshed_info_follows_the_server_unless_writes_are_pending() {
    let (fake, vol, _) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    vol.write_node(&a, b"abc", 0, false, false).unwrap();
    fake.put("/a", b"abcdefgh");
    assert_eq!(
        vol.refresh(&a).unwrap().file_size,
        3,
        "our unflushed view wins"
    );
    vol.flush_node(&a).unwrap();
    assert_eq!(vol.refresh(&a).unwrap().file_size, 8);
    fake.0.lock().unwrap().files.remove("/a");
    assert_eq!(vol.refresh(&a).err(), Some(STATUS_OBJECT_NAME_NOT_FOUND));
}

#[test]
fn constrained_writes_see_the_real_end_after_another_handle_shrinks_the_file() {
    let (fake, vol, _) = setup();
    fake.put("/a", b"abcdefgh");
    let (a, _) = vol.open_existing("/a", 0, WRITE).unwrap();
    let (b, _) = vol.open_existing("/a", 0, WRITE).unwrap();
    assert_eq!(vol.resize(&a, 2, false).unwrap().file_size, 2);
    let (n, info) = vol.write_node(&b, b"XY", 4, false, true).unwrap();
    assert_eq!((n, info.file_size), (0, 2));
    assert_eq!(fake.bytes("/a"), b"ab");
}

#[test]
fn cleanup_deletes_the_name_windows_supplies_not_a_stale_path() {
    use winfsp::U16CString;
    use winfsp::filesystem::FileSystemContext;
    let (fake, vol, _) = setup();
    fake.put("/a", b"original");
    let (a, _) = vol.open_existing("/a", 0, 0x10000).unwrap();
    let (b, _) = vol.open_existing("/a", 0, 0x10000).unwrap();
    vol.rename_node(&a, "/a", "/b", false).unwrap();
    fake.put("/a", b"replacement");

    let name = U16CString::from_str("\\b").unwrap();
    vol.set_delete(&b, name.as_ucstr(), true).unwrap();
    vol.cleanup(&b, Some(name.as_ucstr()), 1);
    assert!(!fake.exists("/b"));
    assert_eq!(fake.bytes("/a"), b"replacement");

    // Without a usable name nothing is deleted: no fallback to the handle's own path.
    let (c, _) = vol.open_existing("/a", 0, 0x10000).unwrap();
    vol.cleanup(&c, None, 1);
    let bad = U16CString::from_str("\\a\\..\\a").unwrap();
    vol.cleanup(&c, Some(bad.as_ucstr()), 1);
    assert_eq!(fake.bytes("/a"), b"replacement");
}

#[test]
fn concurrent_appends_never_overwrite_each_other_nor_serialize_other_writes() {
    let (fake, vol, _) = setup();
    fake.put("/log", b"");
    fake.0.lock().unwrap().len_delay = std::time::Duration::from_millis(20);
    let vol = Arc::new(vol);
    let nodes: Vec<_> = (0..4)
        .map(|_| vol.open_existing("/log", 0, WRITE).unwrap().0)
        .collect();
    std::thread::scope(|scope| {
        for (i, node) in nodes.iter().enumerate() {
            let vol = &vol;
            scope.spawn(move || {
                for _ in 0..3 {
                    vol.write_node(node, &[b'a' + i as u8; 4], 0, true, false)
                        .unwrap();
                }
            });
        }
    });
    let bytes = fake.bytes("/log");
    assert_eq!(
        bytes.len(),
        48,
        "every append must land after the previous one"
    );
    for chunk in bytes.chunks(4) {
        assert!(
            chunk.iter().all(|b| *b == chunk[0]),
            "interleaved: {bytes:?}"
        );
    }
    for writer in 0..4u8 {
        let count = bytes.iter().filter(|b| **b == b'a' + writer).count();
        assert_eq!(count, 12, "writer {writer} lost data: {bytes:?}");
    }

    // A positioned write is not held back by another positioned write.
    let (a, _) = vol.open_existing("/log", 0, WRITE).unwrap();
    let guard = vol.length.read().unwrap();
    vol.write_node(&a, b"zz", 0, false, false).unwrap();
    drop(guard);
}

#[test]
fn appends_use_the_whole_64_bit_length() {
    let (fake, vol, _) = setup();
    fake.put("/a", b"abc");
    let (a, _) = vol.open_existing("/a", 0, WRITE).unwrap();
    let (n, info) = vol.write_node(&a, b"de", 0, true, false).unwrap();
    assert_eq!((n, info.file_size), (2, 5));
    assert_eq!(fake.bytes("/a"), b"abcde");
}

#[test]
fn failed_writes_flushes_and_cleanups_stay_in_the_warnings_after_pending_clears() {
    let (fake, vol, ledger) = setup();
    assert!(ledger.warnings().is_empty());
    let (a, _) = vol.create_new("/a", 0).unwrap();
    fake.0.lock().unwrap().fail_writes = true;
    assert_eq!(
        vol.write_node(&a, b"x", 0, false, false).map(|_| ()),
        Err(STATUS_DISK_FULL)
    );
    fake.0.lock().unwrap().fail_writes = false;
    assert_eq!(
        ledger.pending.load(Ordering::SeqCst),
        1,
        "may be partly on the server"
    );
    vol.flush_node(&a).unwrap();
    assert_eq!(ledger.pending.load(Ordering::SeqCst), 0);
    assert_eq!(ledger.warnings().len(), 1, "the failed write is remembered");

    vol.write_node(&a, b"y", 0, false, false).unwrap();
    fake.0.lock().unwrap().fail_flush = true;
    assert!(vol.flush_node(&a).is_err());
    vol.finish(&a, false, None);
    assert_eq!(ledger.pending.load(Ordering::SeqCst), 0);
    assert_eq!(ledger.warnings().len(), 3, "flush and cleanup both failed");

    fake.0.lock().unwrap().fail_remove = true;
    let (b, _) = vol.open_existing("/a", 0, 0x10000).unwrap();
    vol.finish(&b, true, Some("/a"));
    assert_eq!(ledger.warnings().len(), 3, "same kind of warning, counted");
    assert!(ledger.warnings()[2].starts_with("2 "));
}

#[test]
fn warnings_are_worded_in_the_requested_language() {
    let (_, vol, ledger) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    vol.write_node(&a, b"1", 0, false, false).unwrap();
    drop(a);
    assert_eq!(
        ledger.warnings_in(netdisk::locale::Language::English),
        ["1 files closed without confirming their write"]
    );
    assert_eq!(
        ledger.warnings_in(netdisk::locale::Language::Spanish),
        ["1 archivos cerrados sin confirmar su escritura"]
    );
    assert_eq!(
        ledger.warnings(),
        ledger.warnings_in(netdisk::locale::Language::English)
    );
}

#[test]
fn a_file_dropped_while_dirty_is_reported_but_a_flushed_one_is_not() {
    let (_, vol, ledger) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    vol.write_node(&a, b"1", 0, false, false).unwrap();
    vol.flush_node(&a).unwrap();
    drop(a);
    assert!(ledger.warnings().is_empty());
    let (b, _) = vol.create_new("/b", 0).unwrap();
    vol.write_node(&b, b"1", 0, false, false).unwrap();
    drop(b);
    assert_eq!(ledger.pending.load(Ordering::SeqCst), 0);
    assert_eq!(ledger.warnings().len(), 1);
}

#[test]
fn an_explicit_flush_failure_is_remembered_after_a_later_flush_succeeds() {
    let (fake, vol, ledger) = setup();
    let (a, _) = vol.create_new("/a", 0).unwrap();
    vol.write_node(&a, b"1", 0, false, false).unwrap();
    fake.0.lock().unwrap().fail_flush = true;
    assert!(vol.flush_node(&a).is_err());
    fake.0.lock().unwrap().fail_flush = false;
    vol.flush_node(&a).unwrap();
    assert_eq!(ledger.pending.load(Ordering::SeqCst), 0);
    assert_eq!(ledger.warnings().len(), 1, "{:?}", ledger.warnings());
}

#[test]
fn a_truncation_whose_reply_is_lost_is_remembered_after_clean_flush_and_drop() {
    let (fake, vol, ledger) = setup();
    fake.put("/a", b"abcdefgh");
    let (a, _) = vol.open_existing("/a", 0, WRITE).unwrap();
    fake.0.lock().unwrap().lose_truncate_ack = true;
    assert!(vol.resize(&a, 2, false).is_err());
    assert_eq!(fake.bytes("/a"), b"ab", "the server did apply it");
    assert!(vol.overwrite_node(&a).is_err());
    assert_eq!(fake.bytes("/a"), b"");
    fake.0.lock().unwrap().lose_truncate_ack = false;
    vol.flush_node(&a).unwrap();
    vol.finish(&a, false, None);
    drop(a);
    assert_eq!(ledger.pending.load(Ordering::SeqCst), 0);
    assert_eq!(ledger.warnings().len(), 1, "{:?}", ledger.warnings());
    assert!(matches!(crate::outcome(&ledger, 0), Teardown::Warning(_)));
}
