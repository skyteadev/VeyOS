//! VFS — VeyOS Virtual Filesystem Architecture.
//!
//! Provides a unified, thread-safe, filesystem-independent abstraction layer above
//! concrete storage backends (VDFS, RAMFS, future filesystems), with POSIX/VeyOS file handles,
//! directory streams, path resolution, credential checks, and mount management.

pub mod bootfs;
pub mod dir;
pub mod error;
pub mod file;
pub mod inode;
pub mod mount;
pub mod path;
pub mod tests;

use crate::heap::IrqSpinlock;
pub use crate::vfs::dir::{DirHandle, VfsDirEntry, MAX_OPEN_DIRS};
pub use crate::vfs::error::{VfsError, VfsResult};
pub use crate::vfs::file::{FileHandle, OpenFlags, SeekWhence, MAX_OPEN_FILES};
pub use crate::vfs::inode::{Credentials, VfsFileType, VfsMetadata};
pub use crate::vfs::mount::{FileSystem, MountInfo, VdfsFileSystem, VfsStatFs, MAX_MOUNTS};
pub use crate::vfs::path::{is_valid_component, normalize_path, split_path, MAX_NAME, MAX_PATH};

static VFS_LOCK: IrqSpinlock = IrqSpinlock::new();
// One complete cursor operation, not just its two table snapshots. BSP only.
static FILE_IO_LOCK: IrqSpinlock = IrqSpinlock::new();
struct FileIoGuard(u64);
impl Drop for FileIoGuard {
    fn drop(&mut self) {
        FILE_IO_LOCK.unlock(self.0);
    }
}

// Serialize the entire mutable SATA/VDFS borrow, including mount and sync.
// Driver completion uses bounded polling, not an IRQ-dependent wait.
static FS_DEVICE_LOCK: IrqSpinlock = IrqSpinlock::new();
struct FsDeviceGuard(u64);
impl Drop for FsDeviceGuard {
    fn drop(&mut self) {
        FS_DEVICE_LOCK.unlock(self.0);
    }
}
struct VfsGuard(u64);
impl Drop for VfsGuard {
    fn drop(&mut self) {
        VFS_LOCK.unlock(self.0);
    }
}
static mut VFS_INITIALIZED: bool = false;
static mut FILE_TABLE: file::FileHandleTable = file::FileHandleTable::new();
static mut DIR_TABLE: dir::DirHandleTable = dir::DirHandleTable::new();
static mut MOUNTS: [MountInfo; MAX_MOUNTS] = [MountInfo::empty(); MAX_MOUNTS];

/// Initialize the Virtual Filesystem layer.
pub fn init() {
    let guard = VfsGuard(VFS_LOCK.lock());
    unsafe {
        if VFS_INITIALIZED {
            drop(guard);
            return;
        }

        // Register root mount info
        MOUNTS[0] = MountInfo {
            mount_id: 1,
            path_len: 1,
            path: {
                let mut p = [0u8; 64];
                p[0] = b'/';
                p
            },
            fs_name: "vdfs",
            in_use: true,
        };

        VFS_INITIALIZED = true;
    }
    drop(guard);
    crate::serial_write(
        b"[VFS] Virtual Filesystem Subsystem initialized (Root mount '/')->vdfs\r\n",
    );
}

/// Publish the immutable optional /boot mount after its image has been loaded.
pub fn register_bootfs() {
    let _guard = VfsGuard(VFS_LOCK.lock());
    let mut path = [0; 64];
    path[..5].copy_from_slice(b"/boot");
    unsafe {
        MOUNTS[1] = MountInfo {
            mount_id: 2,
            path_len: 5,
            path,
            fs_name: "bootfs",
            in_use: true,
        };
    }
}

/// Query if VFS is initialized.
pub fn is_initialized() -> bool {
    let guard = VfsGuard(VFS_LOCK.lock());
    let init = unsafe { VFS_INITIALIZED };
    drop(guard);
    init
}

/// Helper to execute a closure with the active VDFS filesystem instance.
fn with_fs<
    R,
    F: FnOnce(&mut VdfsFileSystem<'_, crate::drivers::ahci::SataDrive>) -> Result<R, VfsError>,
>(
    f: F,
) -> Result<R, VfsError> {
    let _guard = FsDeviceGuard(FS_DEVICE_LOCK.lock());
    let Some(drive) = crate::drivers::ahci::get_active_drive() else {
        return Err(VfsError::NotMounted);
    };

    let vdfs = match crate::vdfs::Vdfs::mount(drive) {
        Ok(vdfs) => vdfs,
        Err(crate::vdfs::VdfsError::RecoveryRequired) => {
            crate::serial_write(
                b"[VDFS] dirty filesystem rejected; v1 recovery unavailable; media unchanged\r\n",
            );
            return Err(VfsError::Corrupted);
        }
        Err(error) => return Err(VfsError::from(error)),
    };
    let mut vfs_fs = VdfsFileSystem::new(vdfs);
    let res = f(&mut vfs_fs);
    match res {
        Err(operation_error) if vfs_fs.inner.is_journaled() => {
            // M18 stages all writes until the redo transaction is committed.
            // An operation-level failure discards its uncommitted overlay.
            vfs_fs.inner.abort_transaction();
            Err(operation_error)
        }
        // The operation may have partially changed blocks before the device
        // reported an error. Leave the on-disk dirty marker intact so v1
        // refuses a later writable mount instead of blessing uncertain state.
        Err(error @ (VfsError::IoError | VfsError::Corrupted)) => {
            crate::serial_write(
                b"[VFS] I/O or metadata failure; preserving dirty marker for safe rejection\r\n",
            );
            Err(error)
        }
        Err(operation_error) => match vfs_fs.inner.unmount().map_err(VfsError::from) {
            Ok(()) => Err(operation_error),
            Err(flush_error) => Err(flush_error),
        },
        Ok(value) => {
            vfs_fs.inner.unmount().map_err(VfsError::from)?;
            Ok(value)
        }
    }
}

/// Resolve a path (with CWD and `~` expansion) to its target inode number.
pub fn resolve_path_ino(path: &str, cwd: &str, creds: &Credentials) -> Result<u64, VfsError> {
    let mut path_buf = [0u8; MAX_PATH];
    let canonical = normalize_path(path, cwd, &mut path_buf)?;

    if canonical == "/" {
        return with_fs(|fs| Ok(fs.root_inode()));
    }

    with_fs(|fs| {
        let mut curr_ino = fs.root_inode();
        let comp_iter = canonical.trim_start_matches('/').split('/');

        for comp in comp_iter {
            if comp.is_empty() {
                continue;
            }
            let meta = fs.stat(curr_ino)?;
            if !meta.can_execute(creds) {
                return Err(VfsError::PermissionDenied);
            }
            curr_ino = fs.lookup(curr_ino, comp)?;
        }
        Ok(curr_ino)
    })
}

/// Open a file at `path` with specified `flags` and `mode`, returning a kernel `FileHandle`.
pub fn open(
    path: &str,
    flags: OpenFlags,
    mode: u16,
    cwd: &str,
    creds: &Credentials,
) -> Result<FileHandle, VfsError> {
    let mut path_buf = [0u8; MAX_PATH];
    let canonical = normalize_path(path, cwd, &mut path_buf)?;

    if canonical == bootfs::PATH {
        bootfs::metadata()?;
        if flags.0 != OpenFlags::READ.0 {
            return Err(VfsError::ReadOnly);
        }
        let _guard = VfsGuard(VFS_LOCK.lock());
        return unsafe { FILE_TABLE.allocate(2, 1, flags, 0) };
    }

    if canonical == "/boot" && bootfs::metadata().is_ok() {
        return Err(VfsError::IsADirectory);
    }
    let (parent_path_opt, basename) = split_path(canonical);

    with_fs(|fs| {
        let parent_ino = match parent_path_opt {
            Some(p) => {
                let mut p_buf = [0u8; MAX_PATH];
                let c_parent = normalize_path(p, "/", &mut p_buf)?;
                if c_parent == "/" {
                    fs.root_inode()
                } else {
                    let mut curr = fs.root_inode();
                    for comp in c_parent.trim_start_matches('/').split('/') {
                        if !comp.is_empty() {
                            curr = fs.lookup(curr, comp)?;
                        }
                    }
                    curr
                }
            }
            None => fs.root_inode(),
        };

        let parent_meta = fs.stat(parent_ino)?;
        if !parent_meta.can_execute(creds) {
            return Err(VfsError::PermissionDenied);
        }

        let ino_res = fs.lookup(parent_ino, basename);
        let ino = match ino_res {
            Ok(existing_ino) => {
                let meta = fs.stat(existing_ino)?;
                if meta.is_dir() {
                    return Err(VfsError::IsADirectory);
                }
                if flags.can_read() && !meta.can_read(creds) {
                    return Err(VfsError::PermissionDenied);
                }
                if flags.can_write() && !meta.can_write(creds) {
                    return Err(VfsError::PermissionDenied);
                }
                if flags.must_truncate() {
                    fs.truncate_file(existing_ino, 0)?;
                }
                existing_ino
            }
            Err(VfsError::NotFound) => {
                if !flags.must_create() {
                    return Err(VfsError::NotFound);
                }
                if !parent_meta.can_write(creds) {
                    return Err(VfsError::PermissionDenied);
                }
                fs.create_file(parent_ino, basename, mode, creds.uid, creds.gid)?
            }
            Err(e) => return Err(e),
        };

        let initial_offset = if flags.is_append() {
            let meta = fs.stat(ino)?;
            meta.size
        } else {
            0
        };

        let guard = VfsGuard(VFS_LOCK.lock());
        let handle_res = unsafe { FILE_TABLE.allocate(1, ino, flags, initial_offset) };
        drop(guard);

        handle_res
    })
}

/// Retain the shared open description (including its shared seek cursor).
pub fn retain(handle: FileHandle) -> Result<(), VfsError> {
    let _guard = VfsGuard(VFS_LOCK.lock());
    unsafe { FILE_TABLE.retain(handle) }
}

/// Close an open file descriptor.
pub fn close(handle: FileHandle) -> Result<(), VfsError> {
    let guard = VfsGuard(VFS_LOCK.lock());
    let res = unsafe { FILE_TABLE.free(handle) };
    drop(guard);
    res
}

/// Flush data and metadata associated with an open file description.
pub fn sync_handle(handle: FileHandle) -> Result<(), VfsError> {
    let _operation = FileIoGuard(FILE_IO_LOCK.lock());
    let guard = VfsGuard(VFS_LOCK.lock());
    let mount = unsafe { FILE_TABLE.get(handle)?.mount_id };
    drop(guard);
    if mount == 2 {
        return Ok(());
    }
    with_fs(|fs| fs.sync())
}

/// Read from an open file handle into `buf`.
pub fn read(handle: FileHandle, buf: &mut [u8]) -> Result<usize, VfsError> {
    let _operation = FileIoGuard(FILE_IO_LOCK.lock());
    let guard = VfsGuard(VFS_LOCK.lock());
    let (ino, offset, can_read, mount) = unsafe {
        let file = FILE_TABLE.get(handle)?;
        (file.ino, file.offset, file.flags.can_read(), file.mount_id)
    };
    if mount == 2 {
        if !can_read {
            return Err(VfsError::PermissionDenied);
        }
        let n = bootfs::read(offset, buf)?;
        unsafe {
            FILE_TABLE.get_mut(handle)?.offset += n as u64;
        }
        return Ok(n);
    }
    drop(guard);

    if !can_read {
        return Err(VfsError::PermissionDenied);
    }

    let bytes_read = with_fs(|fs| fs.read_file(ino, offset, buf))?;

    let guard = VfsGuard(VFS_LOCK.lock());
    unsafe {
        if let Ok(file) = FILE_TABLE.get_mut(handle) {
            file.offset = file.offset.saturating_add(bytes_read as u64);
        }
    }
    drop(guard);

    Ok(bytes_read)
}

/// Write `data` to an open file handle.
pub fn write(handle: FileHandle, data: &[u8]) -> Result<usize, VfsError> {
    let _operation = FileIoGuard(FILE_IO_LOCK.lock());
    let guard = VfsGuard(VFS_LOCK.lock());
    let (ino, offset, can_write) = unsafe {
        let file = FILE_TABLE.get(handle)?;
        (file.ino, file.offset, file.flags.can_write())
    };
    drop(guard);

    if !can_write {
        return Err(VfsError::PermissionDenied);
    }

    let bytes_written = with_fs(|fs| fs.write_file(ino, offset, data))?;

    let guard = VfsGuard(VFS_LOCK.lock());
    unsafe {
        if let Ok(file) = FILE_TABLE.get_mut(handle) {
            file.offset = file.offset.saturating_add(bytes_written as u64);
        }
    }
    drop(guard);

    Ok(bytes_written)
}

/// Reposition the read/write file offset.
pub fn seek(handle: FileHandle, whence: SeekWhence) -> Result<u64, VfsError> {
    let _operation = FileIoGuard(FILE_IO_LOCK.lock());
    let guard = VfsGuard(VFS_LOCK.lock());
    let (ino, current_offset, mount) = unsafe {
        let file = FILE_TABLE.get(handle)?;
        (file.ino, file.offset, file.mount_id)
    };
    drop(guard);

    let file_size = if mount == 2 {
        bootfs::metadata()?.size
    } else {
        with_fs(|fs| Ok(fs.stat(ino)?.size))?
    };

    let new_offset = match whence {
        SeekWhence::Start(off) => off,
        SeekWhence::Current(delta) => {
            if delta < 0 {
                let abs = delta.unsigned_abs();
                if abs > current_offset {
                    return Err(VfsError::BadSeek);
                }
                current_offset - abs
            } else {
                current_offset
                    .checked_add(delta as u64)
                    .ok_or(VfsError::BadSeek)?
            }
        }
        SeekWhence::End(delta) => {
            if delta < 0 {
                let abs = delta.unsigned_abs();
                if abs > file_size {
                    return Err(VfsError::BadSeek);
                }
                file_size - abs
            } else {
                file_size
                    .checked_add(delta as u64)
                    .ok_or(VfsError::BadSeek)?
            }
        }
    };

    let guard = VfsGuard(VFS_LOCK.lock());
    unsafe {
        if let Ok(file) = FILE_TABLE.get_mut(handle) {
            file.offset = new_offset;
        }
    }
    drop(guard);

    Ok(new_offset)
}

/// Truncate an open file to `new_size` bytes.
pub fn truncate(handle: FileHandle, new_size: u64) -> Result<(), VfsError> {
    let guard = VfsGuard(VFS_LOCK.lock());
    let (ino, can_write) = unsafe {
        let file = FILE_TABLE.get(handle)?;
        (file.ino, file.flags.can_write())
    };
    drop(guard);

    if !can_write {
        return Err(VfsError::PermissionDenied);
    }

    with_fs(|fs| fs.truncate_file(ino, new_size))
}

/// Retrieve metadata for a file or directory at `path`.
pub fn stat(path: &str, cwd: &str, creds: &Credentials) -> Result<VfsMetadata, VfsError> {
    let mut buf = [0; MAX_PATH];
    let canonical = normalize_path(path, cwd, &mut buf)?;
    if canonical == bootfs::PATH || canonical == "/boot" {
        return bootfs::metadata_path(canonical);
    }
    let ino = resolve_path_ino(path, cwd, creds)?;
    with_fs(|fs| fs.stat(ino))
}

/// Retrieve metadata for an open file descriptor.
pub fn fstat(handle: FileHandle) -> Result<VfsMetadata, VfsError> {
    let guard = VfsGuard(VFS_LOCK.lock());
    let ino = unsafe {
        let file = FILE_TABLE.get(handle)?;
        if file.mount_id == 2 {
            return bootfs::metadata();
        }
        file.ino
    };
    drop(guard);

    with_fs(|fs| fs.stat(ino))
}

/// Create a new directory at `path`.
pub fn mkdir(path: &str, mode: u16, cwd: &str, creds: &Credentials) -> Result<(), VfsError> {
    let mut path_buf = [0u8; MAX_PATH];
    let canonical = normalize_path(path, cwd, &mut path_buf)?;

    let (parent_opt, base) = split_path(canonical);
    let parent_path = parent_opt.unwrap_or("/");

    let parent_ino = resolve_path_ino(parent_path, "/", creds)?;

    with_fs(|fs| {
        let parent_meta = fs.stat(parent_ino)?;
        if !parent_meta.can_write(creds) {
            return Err(VfsError::PermissionDenied);
        }
        if fs.lookup(parent_ino, base).is_ok() {
            return Err(VfsError::AlreadyExists);
        }
        fs.mkdir(parent_ino, base, mode, creds.uid, creds.gid)?;
        Ok(())
    })
}

/// Remove an empty directory at `path`.
pub fn rmdir(path: &str, cwd: &str, creds: &Credentials) -> Result<(), VfsError> {
    let mut path_buf = [0u8; MAX_PATH];
    let canonical = normalize_path(path, cwd, &mut path_buf)?;
    if canonical == "/" {
        return Err(VfsError::Busy);
    }

    let (parent_opt, base) = split_path(canonical);
    let parent_path = parent_opt.unwrap_or("/");
    let parent_ino = resolve_path_ino(parent_path, "/", creds)?;

    with_fs(|fs| {
        let parent_meta = fs.stat(parent_ino)?;
        if !parent_meta.can_write(creds) {
            return Err(VfsError::PermissionDenied);
        }
        fs.rmdir(parent_ino, base)
    })
}

/// Remove a regular file at `path`.
pub fn unlink(path: &str, cwd: &str, creds: &Credentials) -> Result<(), VfsError> {
    let mut path_buf = [0u8; MAX_PATH];
    let canonical = normalize_path(path, cwd, &mut path_buf)?;
    if canonical == "/" {
        return Err(VfsError::IsADirectory);
    }

    let (parent_opt, base) = split_path(canonical);
    let parent_path = parent_opt.unwrap_or("/");
    let parent_ino = resolve_path_ino(parent_path, "/", creds)?;

    with_fs(|fs| {
        let parent_meta = fs.stat(parent_ino)?;
        if !parent_meta.can_write(creds) {
            return Err(VfsError::PermissionDenied);
        }
        fs.unlink(parent_ino, base)
    })
}

/// Change mode permission bits of a file or directory.
pub fn chmod(path: &str, mode: u16, cwd: &str, creds: &Credentials) -> Result<(), VfsError> {
    let ino = resolve_path_ino(path, cwd, creds)?;
    with_fs(|fs| {
        let meta = fs.stat(ino)?;
        if !creds.is_root() && creds.uid != meta.uid {
            return Err(VfsError::PermissionDenied);
        }
        fs.chmod(ino, mode)
    })
}

/// Change ownership of a file or directory.
pub fn chown(
    path: &str,
    owner: u32,
    group: u32,
    cwd: &str,
    creds: &Credentials,
) -> Result<(), VfsError> {
    let ino = resolve_path_ino(path, cwd, creds)?;
    with_fs(|fs| {
        if !creds.is_root() {
            return Err(VfsError::PermissionDenied);
        }
        fs.chown(ino, owner, group)
    })
}

/// Open a directory stream for iteration.
pub fn open_dir(path: &str, cwd: &str, creds: &Credentials) -> Result<DirHandle, VfsError> {
    let ino = resolve_path_ino(path, cwd, creds)?;
    with_fs(|fs| {
        let meta = fs.stat(ino)?;
        if !meta.is_dir() {
            return Err(VfsError::NotADirectory);
        }
        if !meta.can_read(creds) || !meta.can_execute(creds) {
            return Err(VfsError::PermissionDenied);
        }
        let guard = VfsGuard(VFS_LOCK.lock());
        let handle_res = unsafe { DIR_TABLE.allocate(1, ino) };
        drop(guard);
        handle_res
    })
}

/// Read the next directory entry from an open directory stream.
pub fn read_dir(handle: DirHandle) -> Result<Option<VfsDirEntry>, VfsError> {
    let guard = VfsGuard(VFS_LOCK.lock());
    let (ino, cursor) = unsafe {
        let dir = DIR_TABLE
            .get_mut(handle)
            .map_err(|_| VfsError::InvalidHandle)?;
        (dir.ino, dir.cursor)
    };
    drop(guard);

    let mut entry = VfsDirEntry::empty();
    let has_entry = with_fs(|fs| fs.read_dir(ino, cursor, &mut entry))?;

    if has_entry {
        let guard = VfsGuard(VFS_LOCK.lock());
        unsafe {
            if let Ok(dir) = DIR_TABLE.get_mut(handle) {
                dir.cursor += 1;
            }
        }
        drop(guard);
        Ok(Some(entry))
    } else {
        Ok(None)
    }
}

/// Close an open directory handle.
pub fn close_dir(handle: DirHandle) -> Result<(), VfsError> {
    let guard = VfsGuard(VFS_LOCK.lock());
    let res = unsafe { DIR_TABLE.free(handle) };
    drop(guard);
    res
}

/// Flush all filesystem pending metadata and caches to storage.
pub fn sync() -> Result<(), VfsError> {
    with_fs(|fs| fs.sync())
}

/// Query filesystem capacity statistics.
pub fn statfs(_path: &str) -> Result<VfsStatFs, VfsError> {
    with_fs(|fs| fs.statfs())
}

/// Read entire small file directly into a buffer.
pub fn read_to_buf(
    path: &str,
    cwd: &str,
    creds: &Credentials,
    buf: &mut [u8],
) -> Result<usize, VfsError> {
    let handle = open(path, OpenFlags::READ, 0, cwd, creds)?;
    let n = read(handle, buf)?;
    close(handle)?;
    Ok(n)
}

/// Write entire buffer directly to a file (creating or truncating).
pub fn write_from_buf(
    path: &str,
    cwd: &str,
    creds: &Credentials,
    data: &[u8],
) -> Result<(), VfsError> {
    let handle = open(
        path,
        OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
        0o644,
        cwd,
        creds,
    )?;
    write(handle, data)?;
    close(handle)?;
    Ok(())
}

/// Iterate over all registered mount points.
pub fn for_each_mount<F: FnMut(&MountInfo)>(mut f: F) {
    let guard = VfsGuard(VFS_LOCK.lock());
    unsafe {
        for mount in MOUNTS.iter() {
            if mount.in_use {
                f(mount);
            }
        }
    }
    drop(guard);
}

/// Run VFS automated self-tests and verification.
pub fn run_selftests() {
    tests::run_all();
}
