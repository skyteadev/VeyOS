//! VCL File Descriptor management, standard streams, and VFS abstractions.

use crate::vcl::error::{VclError, VclResult};
use crate::vdba::device::DeviceId;
use crate::vfs::FileHandle;

pub const MAX_FDS: usize = 32;

pub const STDIN_FILENO: i32 = 0;
pub const STDOUT_FILENO: i32 = 1;
pub const STDERR_FILENO: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleKind {
    Stdin,
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialDeviceKind {
    Null,
    Zero,
    Urandom,
}

/// Description of an open file, stream, device, or socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDescriptor {
    Console(ConsoleKind),
    SpecialDevice(SpecialDeviceKind),
    CharacterDevice {
        kind: SpecialDeviceKind,
        readable: bool,
        writable: bool,
    },
    VfsFile(FileHandle),
    Pipe {
        id: u64,
        write: bool,
    },
    BlockDevice {
        dev_id: DeviceId,
        offset: u64,
    },
    Socket {
        socket_id: u32,
    },
}

impl FileDescriptor {
    pub fn retain(self) -> VclResult<()> {
        match self {
            Self::VfsFile(h) => crate::vfs::retain(h).map_err(|_| VclError::BadFileDescriptor),
            Self::Pipe { id, write } => crate::vcl::ipc::pipe::retain(id, write),
            _ => Ok(()),
        }
    }
    pub fn release(self) {
        match self {
            Self::VfsFile(h) => {
                let _ = crate::vfs::close(h);
            }
            Self::Pipe { id, write } => crate::vcl::ipc::pipe::release(id, write),
            _ => (),
        }
    }
}

/// Per-process File Descriptor Table with reference management.
#[derive(Debug)]
pub struct FdTable {
    entries: [Option<FileDescriptor>; MAX_FDS],
}

impl Default for FdTable {
    fn default() -> Self {
        Self::new()
    }
}

impl FdTable {
    /// Create a new FdTable with standard stdin, stdout, stderr streams pre-populated.
    pub const fn new() -> Self {
        let mut entries = [None; MAX_FDS];
        entries[0] = Some(FileDescriptor::Console(ConsoleKind::Stdin));
        entries[1] = Some(FileDescriptor::Console(ConsoleKind::Stdout));
        entries[2] = Some(FileDescriptor::Console(ConsoleKind::Stderr));
        Self { entries }
    }

    /// Explicit ownership duplication; copying the table without retaining is forbidden.
    pub fn inherit(&self) -> VclResult<Self> {
        let mut child = Self {
            entries: [None; MAX_FDS],
        };
        for (i, desc) in self.entries.iter().enumerate() {
            if let Some(desc) = desc {
                if let Err(e) = desc.retain() {
                    child.close_all();
                    return Err(e);
                }
                child.entries[i] = Some(*desc);
            }
        }
        Ok(child)
    }

    /// Allocate the lowest available file descriptor for a new file entry.
    pub fn alloc_fd(&mut self, desc: FileDescriptor) -> VclResult<i32> {
        for (i, entry) in self.entries.iter_mut().enumerate() {
            if entry.is_none() {
                *entry = Some(desc);
                return Ok(i as i32);
            }
        }
        Err(VclError::TooManyOpenFiles)
    }

    /// Retrieve an immutable reference to the file descriptor at index `fd`.
    pub fn get(&self, fd: i32) -> VclResult<&FileDescriptor> {
        if fd < 0 || fd as usize >= MAX_FDS {
            return Err(VclError::BadFileDescriptor);
        }
        self.entries[fd as usize]
            .as_ref()
            .ok_or(VclError::BadFileDescriptor)
    }

    /// Retrieve a mutable reference to the file descriptor at index `fd`.
    pub fn get_mut(&mut self, fd: i32) -> VclResult<&mut FileDescriptor> {
        if fd < 0 || fd as usize >= MAX_FDS {
            return Err(VclError::BadFileDescriptor);
        }
        self.entries[fd as usize]
            .as_mut()
            .ok_or(VclError::BadFileDescriptor)
    }

    /// Close and release the file descriptor at index `fd`, releasing VFS handles.
    pub fn close(&mut self, fd: i32) -> VclResult<()> {
        if fd < 0 || fd as usize >= MAX_FDS {
            return Err(VclError::BadFileDescriptor);
        }
        let old = self.entries[fd as usize]
            .take()
            .ok_or(VclError::BadFileDescriptor)?;
        old.release();
        Ok(())
    }

    /// Close all open file descriptors and release underlying VFS handles.
    pub fn close_all(&mut self) {
        for entry in self.entries.iter_mut() {
            if let Some(desc) = entry.take() {
                desc.release();
            }
        }
    }

    /// Duplicate an existing file descriptor `oldfd` into the lowest available slot.
    pub fn dup(&mut self, oldfd: i32) -> VclResult<i32> {
        let desc = *self.get(oldfd)?;
        desc.retain()?;
        match self.alloc_fd(desc) {
            Ok(fd) => Ok(fd),
            Err(e) => {
                desc.release();
                Err(e)
            }
        }
    }

    /// Duplicate `oldfd` into a specific slot `newfd`.
    pub fn dup2(&mut self, oldfd: i32, newfd: i32) -> VclResult<i32> {
        if newfd < 0 || newfd as usize >= MAX_FDS {
            return Err(VclError::BadFileDescriptor);
        }
        if oldfd == newfd {
            let _ = self.get(oldfd)?;
            return Ok(newfd);
        }
        let desc = *self.get(oldfd)?;
        desc.retain()?;
        if let Some(old) = self.entries[newfd as usize] {
            old.release();
        }
        self.entries[newfd as usize] = Some(desc);
        Ok(newfd)
    }

    /// Duplicate `oldfd` into a specific slot `newfd` with flag validation.
    pub fn dup3(&mut self, oldfd: i32, newfd: i32, flags: u32) -> VclResult<i32> {
        if oldfd == newfd || flags != 0 {
            return Err(VclError::InvalidArgument);
        }
        self.dup2(oldfd, newfd)
    }

    /// Count number of currently active open file descriptors.
    pub fn open_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_some()).count()
    }
}

impl Drop for FdTable {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// Stat metadata structure for file status inquiries.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VclStat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_mode: u32,
    pub st_nlink: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_mtime: i64,
    pub st_ctime: i64,
}
