//! The WinFSP file system: Windows requests translated to `Remote` calls.
//!
//! Each open file keeps one remote handle; directories keep none. Reads and
//! writes go straight between WinFsp's buffers and the handle, so memory stays
//! bounded by the request size whatever the file size.

use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::SystemTime;

use netdisk::locale::{Language, current};
use netdisk::remote::{Disposition, Handle, Metadata, OpenMode, Remote};
use winfsp::filesystem::{
    DirBuffer, DirInfo, DirMarker, FileInfo, FileSecurity, FileSystemContext, OpenFileInfo,
    VolumeInfo, WideNameInfo,
};
use winfsp::{FspError, U16CStr};
use winfsp_sys::{FILE_ACCESS_RIGHTS, FILE_FLAGS_AND_ATTRIBUTES};

use crate::rules::*;

const FILE_DIRECTORY_FILE: u32 = 0x1;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const CLEANUP_DELETE: u32 = 0x1;
const ATTRIBUTE_DIRECTORY: u32 = 0x10;
const ATTRIBUTE_NORMAL: u32 = 0x80;
/// Reported when the server cannot tell (1 PiB), so Windows never refuses a copy for lack of space.
const UNKNOWN_SPACE: u64 = 1 << 50;

fn st(e: io::Error) -> St {
    status_of(&e)
}

fn fsp(status: St) -> FspError {
    FspError::NTSTATUS(status)
}

/// A missing parent is a path error, not a missing name.
fn creating(e: io::Error) -> St {
    match e.kind() {
        io::ErrorKind::NotFound => STATUS_OBJECT_PATH_NOT_FOUND,
        _ => status_of(&e),
    }
}

fn file_info(is_dir: bool, len: u64, written: u64, accessed: u64) -> FileInfo {
    let len = if is_dir { 0 } else { len };
    FileInfo {
        file_attributes: if is_dir {
            ATTRIBUTE_DIRECTORY
        } else {
            ATTRIBUTE_NORMAL
        },
        allocation_size: allocation_size(len),
        file_size: len,
        creation_time: written,
        last_access_time: accessed,
        last_write_time: written,
        change_time: written,
        ..FileInfo::default()
    }
}

fn meta_info(m: &Metadata) -> FileInfo {
    let written = filetime(m.modified);
    file_info(
        m.is_dir,
        m.len,
        written,
        m.accessed.map_or(written, |t| filetime(Some(t))),
    )
}

/// Keeps whichever `length` guard a write took until it returns.
enum Held<'a> {
    Shared(#[allow(dead_code)] RwLockReadGuard<'a, ()>),
    Exclusive(#[allow(dead_code)] RwLockWriteGuard<'a, ()>),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What unmounting needs to know about writes. Warning counts only grow, so
/// they survive `pending` returning to zero.
#[derive(Default)]
pub(crate) struct Ledger {
    /// Open files with unflushed writes; the mount guard waits for zero before stopping.
    pub(crate) pending: AtomicUsize,
    failed_writes: AtomicUsize,
    failed_flushes: AtomicUsize,
    unconfirmed_drops: AtomicUsize,
    cleanup_failures: AtomicUsize,
}

impl Ledger {
    /// Descriptions, in the current language, of everything that leaves written data uncertain.
    pub(crate) fn warnings(&self) -> Vec<String> {
        self.warnings_in(current())
    }

    pub(crate) fn warnings_in(&self, lang: Language) -> Vec<String> {
        let kinds = [
            (
                &self.failed_writes,
                lang.pick(
                    "failed or incomplete writes",
                    "escrituras fallidas o incompletas",
                ),
            ),
            (
                &self.failed_flushes,
                lang.pick("failed write flushes", "vaciados de escritura fallidos"),
            ),
            (
                &self.unconfirmed_drops,
                lang.pick(
                    "files closed without confirming their write",
                    "archivos cerrados sin confirmar su escritura",
                ),
            ),
            (
                &self.cleanup_failures,
                lang.pick(
                    "errors saving or deleting when closing files",
                    "errores al guardar o borrar al cerrar archivos",
                ),
            ),
        ];
        kinds
            .iter()
            .filter(|(count, _)| count.load(SeqCst) != 0)
            .map(|(count, text)| format!("{} {text}", count.load(SeqCst)))
            .collect()
    }
}

/// An open file or directory.
pub(crate) struct Node {
    path: Mutex<String>,
    is_dir: bool,
    handle: Option<Arc<dyn Handle>>,
    write: bool,
    /// Size as last seen through this handle.
    size: AtomicU64,
    time: AtomicU64,
    /// Written through this handle and not yet flushed.
    dirty: AtomicBool,
    ledger: Arc<Ledger>,
    /// Created on first listing: WinFsp owns it, so tests never touch it.
    dir: OnceLock<DirBuffer>,
}

impl Node {
    fn new(
        path: &str,
        meta: &Metadata,
        handle: Option<Arc<dyn Handle>>,
        write: bool,
        ledger: &Arc<Ledger>,
    ) -> Self {
        Node {
            path: Mutex::new(path.to_owned()),
            is_dir: meta.is_dir,
            handle,
            write,
            size: AtomicU64::new(meta.len),
            time: AtomicU64::new(filetime(meta.modified)),
            dirty: AtomicBool::new(false),
            ledger: ledger.clone(),
            dir: OnceLock::new(),
        }
    }

    fn path(&self) -> String {
        lock(&self.path).clone()
    }

    fn info(&self) -> FileInfo {
        let time = self.time.load(SeqCst);
        file_info(self.is_dir, self.size.load(SeqCst), time, time)
    }

    fn mark_dirty(&self) {
        if !self.dirty.swap(true, SeqCst) {
            self.ledger.pending.fetch_add(1, SeqCst);
        }
        self.time.store(filetime(Some(SystemTime::now())), SeqCst);
    }

    fn clear_dirty(&self) {
        if self.dirty.swap(false, SeqCst) {
            self.ledger.pending.fetch_sub(1, SeqCst);
        }
    }

    fn reader(&self) -> Result<&Arc<dyn Handle>, St> {
        if self.is_dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        self.handle.as_ref().ok_or(STATUS_ACCESS_DENIED)
    }

    fn writer(&self) -> Result<&Arc<dyn Handle>, St> {
        match self.reader()? {
            _ if !self.write => Err(STATUS_ACCESS_DENIED),
            handle => Ok(handle),
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // Still dirty here means nobody confirmed the flush.
        if self.dirty.load(SeqCst) {
            self.ledger.unconfirmed_drops.fetch_add(1, SeqCst);
        }
        self.clear_dirty();
    }
}

pub(crate) struct Volume {
    remote: Arc<dyn Remote>,
    label: String,
    security: Vec<u8>,
    ledger: Arc<Ledger>,
    /// Writes hold it shared (constrained ones rely on the length they
    /// checked); appends and truncations hold it exclusively, so each reads
    /// the length and changes the file as one step.
    pub(crate) length: RwLock<()>,
}

impl Volume {
    pub(crate) fn new(
        remote: Arc<dyn Remote>,
        label: String,
        security: Vec<u8>,
        ledger: Arc<Ledger>,
    ) -> Self {
        Volume {
            remote,
            label,
            security,
            ledger,
            length: RwLock::new(()),
        }
    }

    pub(crate) fn open_existing(
        &self,
        path: &str,
        options: u32,
        access: u32,
    ) -> Result<(Node, FileInfo), St> {
        let meta = self.remote.metadata(path).map_err(st)?;
        match (meta.is_dir, options) {
            (true, o) if o & FILE_NON_DIRECTORY_FILE != 0 => {
                return Err(STATUS_FILE_IS_A_DIRECTORY);
            }
            (false, o) if o & FILE_DIRECTORY_FILE != 0 => return Err(STATUS_NOT_A_DIRECTORY),
            _ => {}
        }
        let write = !meta.is_dir && wants_write(access);
        let handle = if !meta.is_dir && wants_data(access) {
            let mode = OpenMode {
                write,
                disposition: Disposition::Open,
            };
            Some(Arc::from(self.remote.open(path, mode).map_err(st)?))
        } else {
            None
        };
        Ok((
            Node::new(path, &meta, handle, write, &self.ledger),
            meta_info(&meta),
        ))
    }

    pub(crate) fn create_new(&self, path: &str, options: u32) -> Result<(Node, FileInfo), St> {
        let is_dir = options & FILE_DIRECTORY_FILE != 0;
        let handle = if is_dir {
            self.remote.create_dir(path).map_err(creating)?;
            None
        } else {
            let mode = OpenMode {
                write: true,
                disposition: Disposition::CreateNew,
            };
            Some(Arc::from(self.remote.open(path, mode).map_err(creating)?))
        };
        let meta = Metadata {
            is_dir,
            len: 0,
            modified: Some(SystemTime::now()),
            accessed: None,
        };
        Ok((
            Node::new(path, &meta, handle, true, &self.ledger),
            meta_info(&meta),
        ))
    }

    /// Fresh information; our own unflushed size wins over the server's.
    pub(crate) fn refresh(&self, node: &Node) -> Result<FileInfo, St> {
        let meta = self.remote.metadata(&node.path()).map_err(st)?;
        if !node.dirty.load(SeqCst) {
            node.size.store(meta.len, SeqCst);
            node.time.store(filetime(meta.modified), SeqCst);
        }
        let mut info = meta_info(&meta);
        if node.dirty.load(SeqCst) {
            info = node.info();
        }
        Ok(info)
    }

    pub(crate) fn read_node(&self, node: &Node, buf: &mut [u8], offset: u64) -> Result<u32, St> {
        match read_full(node.reader()?.as_ref(), offset, buf).map_err(st)? {
            0 if !buf.is_empty() => Err(STATUS_END_OF_FILE),
            n => Ok(n as u32),
        }
    }

    pub(crate) fn write_node(
        &self,
        node: &Node,
        buf: &[u8],
        offset: u64,
        to_eof: bool,
        constrained: bool,
    ) -> Result<(u32, FileInfo), St> {
        let handle = node.writer()?;
        let (mut offset, mut data) = (offset, buf);
        let _held;
        if to_eof {
            // Length lookup and write are one step against other writers.
            let exclusive = self.length.write().unwrap_or_else(|e| e.into_inner());
            offset = handle.len().map_err(st)?;
            _held = Held::Exclusive(exclusive);
        } else {
            let shared = self.length.read().unwrap_or_else(|e| e.into_inner());
            if constrained {
                // Never extend: clip at the real end, which another handle may have
                // moved either way. The lock keeps truncations out until written.
                let known = handle.len().map_err(st)?;
                node.size.store(known, SeqCst);
                let room = known.saturating_sub(offset).min(buf.len() as u64);
                data = &buf[..room as usize];
            }
            _held = Held::Shared(shared);
        }
        if data.is_empty() {
            return Ok((0, node.info()));
        }
        if let Err(e) = write_full(handle.as_ref(), offset, data) {
            // Some bytes may have landed: the file needs a flush and the user a warning.
            self.ledger.failed_writes.fetch_add(1, SeqCst);
            node.mark_dirty();
            return Err(st(e));
        }
        node.mark_dirty();
        node.size.fetch_max(offset + data.len() as u64, SeqCst);
        Ok((data.len() as u32, node.info()))
    }

    pub(crate) fn resize(
        &self,
        node: &Node,
        size: u64,
        allocation_only: bool,
    ) -> Result<FileInfo, St> {
        let handle = node.writer()?;
        let _exclusive = self.length.write().unwrap_or_else(|e| e.into_inner());
        let current = handle.len().map_err(st)?;
        // An allocation hint only ever shrinks the file.
        let target = if allocation_only {
            size.min(current)
        } else {
            size
        };
        if target != current {
            self.truncate(node, handle.as_ref(), target)?;
        }
        node.size.store(target, SeqCst);
        Ok(node.info())
    }

    pub(crate) fn overwrite_node(&self, node: &Node) -> Result<FileInfo, St> {
        let handle = node.writer()?;
        let _exclusive = self.length.write().unwrap_or_else(|e| e.into_inner());
        self.truncate(node, handle.as_ref(), 0)?;
        node.size.store(0, SeqCst);
        Ok(node.info())
    }

    /// A failed truncation may still have been applied (the reply can be lost):
    /// like a failed write, it leaves the file dirty and the user warned.
    fn truncate(&self, node: &Node, handle: &dyn Handle, len: u64) -> Result<(), St> {
        if let Err(e) = handle.truncate(len) {
            self.ledger.failed_writes.fetch_add(1, SeqCst);
            node.mark_dirty();
            return Err(st(e));
        }
        node.mark_dirty();
        Ok(())
    }

    pub(crate) fn flush_node(&self, node: &Node) -> Result<FileInfo, St> {
        if let (Some(handle), true) = (&node.handle, node.write) {
            if let Err(e) = handle.flush() {
                // The file stays dirty, but the failure must outlive a later success.
                self.ledger.failed_flushes.fetch_add(1, SeqCst);
                return Err(st(e));
            }
            node.clear_dirty();
        }
        Ok(node.info())
    }

    pub(crate) fn rename_node(
        &self,
        node: &Node,
        from: &str,
        to: &str,
        replace: bool,
    ) -> Result<(), St> {
        if replace && self.remote.metadata(to).is_ok_and(|m| m.is_dir) {
            return Err(STATUS_ACCESS_DENIED);
        }
        self.remote.rename(from, to, replace).map_err(st)?;
        *lock(&node.path) = to.to_owned();
        Ok(())
    }

    /// `set_delete` must only validate: WinFsp deletes in cleanup. `path` is
    /// the name WinFsp supplied, which may differ from the handle's own after
    /// renames made through other handles.
    pub(crate) fn check_delete(&self, node: &Node, path: &str, delete: bool) -> Result<(), St> {
        if delete && node.is_dir && !self.remote.read_dir(path).map_err(st)?.is_empty() {
            return Err(STATUS_DIRECTORY_NOT_EMPTY);
        }
        Ok(())
    }

    /// Last handle closed. Cleanup cannot report failure, so a failed delete or
    /// flush is only visible to the user as the file still being there.
    /// A delete needs the validated name WinFsp supplied (`name`); without one
    /// nothing is deleted, never a guess from the handle's possibly stale path.
    pub(crate) fn finish(&self, node: &Node, delete: bool, name: Option<&str>) {
        if delete {
            if let Some(path) = name {
                let removed = if node.is_dir {
                    self.remote.remove_dir(path)
                } else {
                    self.remote.remove_file(path)
                };
                if removed.is_err() {
                    self.ledger.cleanup_failures.fetch_add(1, SeqCst);
                }
            }
            node.clear_dirty();
        } else if node.dirty.load(SeqCst) {
            if let Some(handle) = &node.handle {
                if handle.flush().is_err() {
                    self.ledger.cleanup_failures.fetch_add(1, SeqCst);
                }
            }
            node.clear_dirty();
        }
    }

    pub(crate) fn entries(&self, node: &Node) -> Result<Vec<(String, FileInfo)>, St> {
        if !node.is_dir {
            return Err(STATUS_NOT_A_DIRECTORY);
        }
        let path = node.path();
        let mut out = Vec::new();
        if path != "/" {
            let info = meta_info(&self.remote.metadata(&path).map_err(st)?);
            out.push((".".to_owned(), info.clone()));
            out.push(("..".to_owned(), info));
        }
        for entry in self.remote.read_dir(&path).map_err(st)? {
            if listable(&entry.name) {
                out.push((entry.name, meta_info(&entry.metadata)));
            }
        }
        Ok(out)
    }

    pub(crate) fn space(&self) -> Result<(u64, u64), St> {
        match self.remote.space() {
            Ok(s) => Ok((s.total, s.free)),
            Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok((UNKNOWN_SPACE, UNKNOWN_SPACE)),
            Err(e) => Err(st(e)),
        }
    }

    /// Copies the descriptor when `buf` is given; returns the size it needs.
    pub(crate) fn security_into(&self, buf: Option<&mut [u8]>) -> Result<u64, St> {
        if let Some(buf) = buf {
            let Some(dest) = buf.get_mut(..self.security.len()) else {
                return Err(STATUS_BUFFER_OVERFLOW);
            };
            dest.copy_from_slice(&self.security);
        }
        Ok(self.security.len() as u64)
    }

    fn security_bytes(&self, buf: Option<&mut [c_void]>) -> Result<u64, FspError> {
        // c_void is one byte wide, so the slice is a plain byte buffer.
        let bytes = buf.map(|b| unsafe {
            std::slice::from_raw_parts_mut(b.as_mut_ptr().cast::<u8>(), b.len())
        });
        self.security_into(bytes).map_err(fsp)
    }
}

fn path_of(name: &U16CStr) -> Result<String, FspError> {
    posix_path(name.as_slice()).map_err(fsp)
}

impl FileSystemContext for Volume {
    type FileContext = Node;

    fn get_security_by_name(
        &self,
        file_name: &U16CStr,
        security_descriptor: Option<&mut [c_void]>,
        _reparse_point_resolver: impl FnOnce(&U16CStr) -> Option<FileSecurity>,
    ) -> winfsp::Result<FileSecurity> {
        let meta = self
            .remote
            .metadata(&path_of(file_name)?)
            .map_err(|e| fsp(st(e)))?;
        Ok(FileSecurity {
            reparse: false,
            sz_security_descriptor: self.security_bytes(security_descriptor)?,
            attributes: meta_info(&meta).file_attributes,
        })
    }

    fn open(
        &self,
        file_name: &U16CStr,
        create_options: u32,
        granted_access: FILE_ACCESS_RIGHTS,
        file_info: &mut OpenFileInfo,
    ) -> winfsp::Result<Node> {
        let (node, info) = self
            .open_existing(&path_of(file_name)?, create_options, granted_access)
            .map_err(fsp)?;
        *file_info.as_mut() = info;
        Ok(node)
    }

    fn close(&self, context: Node) {
        drop(context);
    }

    fn create(
        &self,
        file_name: &U16CStr,
        create_options: u32,
        _granted_access: FILE_ACCESS_RIGHTS,
        _file_attributes: FILE_FLAGS_AND_ATTRIBUTES,
        _security_descriptor: Option<&[c_void]>,
        _allocation_size: u64,
        _extra_buffer: Option<&[u8]>,
        _extra_buffer_is_reparse_point: bool,
        file_info: &mut OpenFileInfo,
    ) -> winfsp::Result<Node> {
        let (node, info) = self
            .create_new(&path_of(file_name)?, create_options)
            .map_err(fsp)?;
        *file_info.as_mut() = info;
        Ok(node)
    }

    fn cleanup(&self, context: &Node, file_name: Option<&U16CStr>, flags: u32) {
        let name = file_name.and_then(|n| posix_path(n.as_slice()).ok());
        self.finish(context, flags & CLEANUP_DELETE != 0, name.as_deref());
    }

    fn flush(&self, context: Option<&Node>, file_info: &mut FileInfo) -> winfsp::Result<()> {
        if let Some(node) = context {
            *file_info = self.flush_node(node).map_err(fsp)?;
        }
        Ok(())
    }

    fn get_file_info(&self, context: &Node, file_info: &mut FileInfo) -> winfsp::Result<()> {
        *file_info = self.refresh(context).map_err(fsp)?;
        Ok(())
    }

    fn get_security(
        &self,
        _context: &Node,
        security_descriptor: Option<&mut [c_void]>,
    ) -> winfsp::Result<u64> {
        self.security_bytes(security_descriptor)
    }

    fn set_security(
        &self,
        _context: &Node,
        _information: u32,
        _descriptor: winfsp::filesystem::ModificationDescriptor,
    ) -> winfsp::Result<()> {
        Err(fsp(STATUS_NOT_SUPPORTED))
    }

    fn overwrite(
        &self,
        context: &Node,
        _file_attributes: FILE_FLAGS_AND_ATTRIBUTES,
        _replace_file_attributes: bool,
        _allocation_size: u64,
        _extra_buffer: Option<&[u8]>,
        file_info: &mut FileInfo,
    ) -> winfsp::Result<()> {
        *file_info = self.overwrite_node(context).map_err(fsp)?;
        Ok(())
    }

    fn read_directory(
        &self,
        context: &Node,
        _pattern: Option<&U16CStr>,
        marker: DirMarker,
        buffer: &mut [u8],
    ) -> winfsp::Result<u32> {
        let dir = context.dir.get_or_init(DirBuffer::new);
        match dir.acquire(marker.is_none(), None) {
            Ok(fill) => {
                for (name, info) in self.entries(context).map_err(fsp)? {
                    let mut entry = DirInfo::<255>::new();
                    *entry.file_info_mut() = info;
                    entry.set_name(&name)?;
                    fill.write(&mut entry)?;
                }
            }
            // The buffer is already filled: only a marker continues the listing.
            Err(FspError::NTSTATUS(0)) => {}
            Err(e) => return Err(e),
        }
        Ok(dir.read(marker, buffer))
    }

    fn rename(
        &self,
        context: &Node,
        file_name: &U16CStr,
        new_file_name: &U16CStr,
        replace_if_exists: bool,
    ) -> winfsp::Result<()> {
        self.rename_node(
            context,
            &path_of(file_name)?,
            &path_of(new_file_name)?,
            replace_if_exists,
        )
        .map_err(fsp)
    }

    /// Windows attributes and timestamps have no remote counterpart, so they are not stored.
    fn set_basic_info(
        &self,
        context: &Node,
        _attributes: u32,
        _creation: u64,
        _access: u64,
        _write: u64,
        _change: u64,
        file_info: &mut FileInfo,
    ) -> winfsp::Result<()> {
        *file_info = context.info();
        Ok(())
    }

    fn set_delete(
        &self,
        context: &Node,
        file_name: &U16CStr,
        delete_file: bool,
    ) -> winfsp::Result<()> {
        self.check_delete(context, &path_of(file_name)?, delete_file)
            .map_err(fsp)
    }

    fn set_file_size(
        &self,
        context: &Node,
        new_size: u64,
        set_allocation_size: bool,
        file_info: &mut FileInfo,
    ) -> winfsp::Result<()> {
        *file_info = self
            .resize(context, new_size, set_allocation_size)
            .map_err(fsp)?;
        Ok(())
    }

    fn read(&self, context: &Node, buffer: &mut [u8], offset: u64) -> winfsp::Result<u32> {
        self.read_node(context, buffer, offset).map_err(fsp)
    }

    fn write(
        &self,
        context: &Node,
        buffer: &[u8],
        offset: u64,
        write_to_eof: bool,
        constrained_io: bool,
        file_info: &mut FileInfo,
    ) -> winfsp::Result<u32> {
        let (written, info) = self
            .write_node(context, buffer, offset, write_to_eof, constrained_io)
            .map_err(fsp)?;
        *file_info = info;
        Ok(written)
    }

    fn get_volume_info(&self, out: &mut VolumeInfo) -> winfsp::Result<()> {
        let (total, free) = self.space().map_err(fsp)?;
        out.total_size = total;
        out.free_size = free;
        out.set_volume_label(&self.label);
        Ok(())
    }
}
