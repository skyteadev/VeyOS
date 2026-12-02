//! VCL Filesystem operations mapped to the unified VFS Layer and standard streams.

use crate::vcl::error::{VclError, VclResult};
use crate::vcl::io::{ConsoleKind, FileDescriptor, SpecialDeviceKind, VclStat};
use crate::vcl::process::with_current_process_mut;
use crate::vfs::{Credentials, OpenFlags, SeekWhence};

pub const O_RDONLY: u32 = 0x0000;
pub const O_WRONLY: u32 = 0x0001;
pub const O_RDWR: u32 = 0x0002;
pub const O_CREAT: u32 = 0x0040;
pub const O_TRUNC: u32 = 0x0200;
pub const O_APPEND: u32 = 0x0400;

pub const SEEK_SET: u32 = 0;
pub const SEEK_CUR: u32 = 1;
pub const SEEK_END: u32 = 2;

/// Linux x86_64 dirent64 header structure representation.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct LinuxDirent64Header {
    pub d_ino: u64,
    pub d_off: i64,
    pub d_reclen: u16,
    pub d_type: u8,
}

fn vfs_err_to_vcl(e: crate::vfs::VfsError) -> VclError {
    match e {
        crate::vfs::VfsError::NotFound => VclError::NotFound,
        crate::vfs::VfsError::PermissionDenied => VclError::PermissionDenied,
        crate::vfs::VfsError::AlreadyExists => VclError::AlreadyExists,
        crate::vfs::VfsError::IsADirectory => VclError::IsADirectory,
        crate::vfs::VfsError::NotADirectory => VclError::NotADirectory,
        crate::vfs::VfsError::InvalidArg | crate::vfs::VfsError::BadSeek => {
            VclError::InvalidArgument
        }
        crate::vfs::VfsError::TooManyOpenFiles => VclError::TooManyOpenFiles,
        crate::vfs::VfsError::InvalidHandle => VclError::BadFileDescriptor,
        crate::vfs::VfsError::NoSpace => VclError::OutOfMemory,
        _ => VclError::IoError,
    }
}

fn get_current_cwd_creds() -> ([u8; 128], usize, Credentials) {
    with_current_process_mut(|proc| {
        let mut buf = [0u8; 128];
        let len = proc.cwd_len.min(128);
        buf[..len].copy_from_slice(&proc.cwd[..len]);
        (buf, len, proc.credentials)
    })
    .unwrap_or(([b'/'; 128], 1, Credentials::ROOT))
}

fn character_device(kind: SpecialDeviceKind, flags: u32) -> FileDescriptor {
    FileDescriptor::CharacterDevice {
        kind,
        readable: flags & 3 != O_WRONLY,
        writable: flags & 3 != O_RDONLY,
    }
}
/// Open a path via VFS and return an initial FileDescriptor.
pub fn vcl_open(path: &str, flags: u32) -> VclResult<FileDescriptor> {
    if flags & !(3 | O_CREAT | O_TRUNC | O_APPEND) != 0 || flags & 3 == 3 {
        return Err(VclError::InvalidArgument);
    }
    let clean_path = path.trim_start_matches('/');

    // Handle special console and character device paths
    if clean_path == "dev/stdin" {
        return Ok(FileDescriptor::Console(ConsoleKind::Stdin));
    }
    if clean_path == "dev/stdout" || clean_path == "dev/tty" {
        return Ok(FileDescriptor::Console(ConsoleKind::Stdout));
    }
    if clean_path == "dev/stderr" {
        return Ok(FileDescriptor::Console(ConsoleKind::Stderr));
    }
    if clean_path == "dev/null" {
        return Ok(character_device(SpecialDeviceKind::Null, flags));
    }
    if clean_path == "dev/zero" {
        return Ok(character_device(SpecialDeviceKind::Zero, flags));
    }
    if clean_path == "dev/urandom" || clean_path == "dev/random" {
        return Ok(character_device(SpecialDeviceKind::Urandom, flags));
    }

    let mut open_flags = OpenFlags(0);
    if (flags & 0x3) == O_RDONLY {
        open_flags |= OpenFlags::READ;
    } else if (flags & 0x3) == O_WRONLY {
        open_flags |= OpenFlags::WRITE;
    } else if (flags & 0x3) == O_RDWR {
        open_flags |= OpenFlags::READ | OpenFlags::WRITE;
    }
    if (flags & O_CREAT) != 0 {
        open_flags |= OpenFlags::CREATE;
    }
    if (flags & O_TRUNC) != 0 {
        open_flags |= OpenFlags::TRUNCATE;
    }
    if (flags & O_APPEND) != 0 {
        open_flags |= OpenFlags::APPEND;
    }

    let (cwd_buf, cwd_len, creds) = get_current_cwd_creds();
    let cwd_str = core::str::from_utf8(&cwd_buf[..cwd_len]).unwrap_or("/");

    let handle =
        crate::vfs::open(path, open_flags, 0o644, cwd_str, &creds).map_err(vfs_err_to_vcl)?;
    Ok(FileDescriptor::VfsFile(handle))
}

/// Read from an open FileDescriptor.
pub fn vcl_read(desc: &mut FileDescriptor, buf: &mut [u8]) -> VclResult<usize> {
    if buf.is_empty() {
        return Ok(0);
    }

    match desc {
        FileDescriptor::Console(kind) => match kind {
            ConsoleKind::Stdin => {
                if let Some(ch) = crate::keyboard::read_key() {
                    buf[0] = ch;
                    Ok(1)
                } else {
                    Ok(0)
                }
            }
            ConsoleKind::Stdout | ConsoleKind::Stderr => Err(VclError::InvalidArgument),
        },
        FileDescriptor::CharacterDevice { kind, readable, .. } => {
            if !*readable {
                return Err(VclError::BadFileDescriptor);
            }
            vcl_read(&mut FileDescriptor::SpecialDevice(*kind), buf)
        }
        FileDescriptor::SpecialDevice(kind) => match kind {
            SpecialDeviceKind::Null => Ok(0), // EOF
            SpecialDeviceKind::Zero => {
                buf.fill(0);
                Ok(buf.len())
            }
            SpecialDeviceKind::Urandom => {
                let chunks = buf.len() / 8;
                for i in 0..chunks {
                    let r = crate::vcl::memory::stack::get_random_u64();
                    buf[i * 8..(i + 1) * 8].copy_from_slice(&r.to_le_bytes());
                }
                let rem = buf.len() % 8;
                if rem > 0 {
                    let r = crate::vcl::memory::stack::get_random_u64();
                    buf[chunks * 8..].copy_from_slice(&r.to_le_bytes()[..rem]);
                }
                Ok(buf.len())
            }
        },
        FileDescriptor::VfsFile(handle) => crate::vfs::read(*handle, buf).map_err(vfs_err_to_vcl),
        FileDescriptor::Pipe { id, write: false } => crate::vcl::ipc::pipe::read(*id, buf),
        FileDescriptor::Pipe { .. } => Err(VclError::BadFileDescriptor),
        FileDescriptor::BlockDevice { .. } => Err(VclError::NotImplemented),
        FileDescriptor::Socket { .. } => Err(VclError::NotImplemented),
    }
}

/// Write to an open FileDescriptor.
pub fn vcl_write(desc: &mut FileDescriptor, buf: &[u8]) -> VclResult<usize> {
    if buf.is_empty() {
        return Ok(0);
    }

    match desc {
        FileDescriptor::Console(kind) => match kind {
            ConsoleKind::Stdout | ConsoleKind::Stderr => {
                for &b in buf {
                    crate::serial_putb(b);
                }
                Ok(buf.len())
            }
            ConsoleKind::Stdin => Err(VclError::InvalidArgument),
        },
        FileDescriptor::CharacterDevice { kind, writable, .. } => {
            if !*writable {
                return Err(VclError::BadFileDescriptor);
            }
            vcl_write(&mut FileDescriptor::SpecialDevice(*kind), buf)
        }
        FileDescriptor::SpecialDevice(_) => Ok(buf.len()),
        FileDescriptor::VfsFile(handle) => crate::vfs::write(*handle, buf).map_err(vfs_err_to_vcl),
        FileDescriptor::Pipe { id, write: true } => crate::vcl::ipc::pipe::write(*id, buf),
        FileDescriptor::Pipe { .. } => Err(VclError::BadFileDescriptor),
        FileDescriptor::BlockDevice { .. } => Err(VclError::NotImplemented),
        FileDescriptor::Socket { .. } => Err(VclError::NotImplemented),
    }
}

/// Reposition read/write file offset on an open FileDescriptor.
pub fn vcl_sync(desc: &FileDescriptor) -> VclResult<()> {
    match desc {
        FileDescriptor::VfsFile(handle) => crate::vfs::sync_handle(*handle).map_err(vfs_err_to_vcl),
        FileDescriptor::Pipe { .. }
        | FileDescriptor::Console(_)
        | FileDescriptor::SpecialDevice(_)
        | FileDescriptor::CharacterDevice { .. } => Err(VclError::InvalidArgument),
        FileDescriptor::BlockDevice { .. } | FileDescriptor::Socket { .. } => {
            Err(VclError::NotImplemented)
        }
    }
}

/// Reposition read/write file offset on an open FileDescriptor.
pub fn vcl_seek(desc: &mut FileDescriptor, offset: i64, whence: u32) -> VclResult<u64> {
    match desc {
        FileDescriptor::Console(_)
        | FileDescriptor::SpecialDevice(_)
        | FileDescriptor::CharacterDevice { .. } => Err(VclError::InvalidArgument),
        FileDescriptor::VfsFile(handle) => {
            let seek_whence = match whence {
                SEEK_SET if offset >= 0 => SeekWhence::Start(offset as u64),
                SEEK_CUR => SeekWhence::Current(offset),
                SEEK_END => SeekWhence::End(offset),
                _ => return Err(VclError::InvalidArgument),
            };
            crate::vfs::seek(*handle, seek_whence).map_err(vfs_err_to_vcl)
        }
        FileDescriptor::Pipe { .. } => Err(VclError::InvalidArgument),
        FileDescriptor::BlockDevice { .. } => Err(VclError::NotImplemented),
        FileDescriptor::Socket { .. } => Err(VclError::NotImplemented),
    }
}

/// Query metadata for an open FileDescriptor.
pub fn vcl_fstat(desc: &FileDescriptor, stat: &mut VclStat) -> VclResult<()> {
    match desc {
        FileDescriptor::Console(_) => {
            stat.st_mode = 0o20666; // S_IFCHR
            stat.st_nlink = 1;
            stat.st_blksize = 1024;
            Ok(())
        }
        FileDescriptor::SpecialDevice(_) | FileDescriptor::CharacterDevice { .. } => {
            stat.st_mode = 0o20666;
            stat.st_nlink = 1;
            stat.st_blksize = 4096;
            Ok(())
        }
        FileDescriptor::VfsFile(handle) => {
            let meta = crate::vfs::fstat(*handle).map_err(vfs_err_to_vcl)?;
            stat.st_ino = meta.ino;
            stat.st_size = meta.size as i64;
            stat.st_mode = meta.mode as u32;
            stat.st_nlink = meta.link_count;
            stat.st_uid = meta.uid;
            stat.st_gid = meta.gid;
            stat.st_blksize = 4096;
            stat.st_blocks = meta.blocks as i64;
            stat.st_ctime = meta.created_at as i64;
            stat.st_mtime = meta.modified_at as i64;
            Ok(())
        }
        FileDescriptor::Pipe { .. } => {
            stat.st_mode = 0o10600;
            stat.st_nlink = 1;
            stat.st_blksize = 512;
            Ok(())
        }
        FileDescriptor::BlockDevice { .. } => Err(VclError::NotImplemented),
        FileDescriptor::Socket { .. } => Err(VclError::NotImplemented),
    }
}

/// Query metadata for a path.
pub fn vcl_stat(path: &str, stat: &mut VclStat) -> VclResult<()> {
    let (cwd_buf, cwd_len, creds) = get_current_cwd_creds();
    let cwd_str = core::str::from_utf8(&cwd_buf[..cwd_len]).unwrap_or("/");

    let meta = crate::vfs::stat(path, cwd_str, &creds).map_err(vfs_err_to_vcl)?;

    stat.st_ino = meta.ino;
    stat.st_size = meta.size as i64;
    stat.st_mode = meta.mode as u32;
    stat.st_nlink = meta.link_count;
    stat.st_uid = meta.uid;
    stat.st_gid = meta.gid;
    stat.st_blksize = 4096;
    stat.st_blocks = meta.blocks as i64;
    stat.st_ctime = meta.created_at as i64;
    stat.st_mtime = meta.modified_at as i64;
    Ok(())
}

/// Create directory via VFS.
pub fn vcl_mkdir(path: &str, mode: u32) -> VclResult<()> {
    let (cwd_buf, cwd_len, creds) = get_current_cwd_creds();
    let cwd_str = core::str::from_utf8(&cwd_buf[..cwd_len]).unwrap_or("/");

    crate::vfs::mkdir(path, mode as u16, cwd_str, &creds).map_err(vfs_err_to_vcl)
}

/// Unlink file via VFS.
pub fn vcl_unlink(path: &str) -> VclResult<()> {
    let (cwd_buf, cwd_len, creds) = get_current_cwd_creds();
    let cwd_str = core::str::from_utf8(&cwd_buf[..cwd_len]).unwrap_or("/");

    crate::vfs::unlink(path, cwd_str, &creds).map_err(vfs_err_to_vcl)
}

/// Rename path.
pub fn vcl_rename(_old: &str, _new: &str) -> VclResult<()> {
    Err(VclError::NotImplemented)
}

/// Get directory entries.
pub fn vcl_getdents64(_desc: &mut FileDescriptor, _buf: &mut [u8]) -> VclResult<usize> {
    Err(VclError::NotImplemented)
}
