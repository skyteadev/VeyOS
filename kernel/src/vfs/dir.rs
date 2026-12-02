//! VFS Directory Handles, Directory Entries, and Directory Handle Table.
//!
//! Provides directory stream cursor tracking and entry iteration.

use crate::vfs::error::VfsError;
use crate::vfs::inode::VfsFileType;

pub type DirHandle = u64;

pub const MAX_OPEN_DIRS: usize = 32;

/// Filesystem-independent directory entry representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsDirEntry {
    pub ino: u64,
    pub file_type: VfsFileType,
    pub name_len: usize,
    pub name: [u8; 64],
}

impl VfsDirEntry {
    pub const fn empty() -> Self {
        Self {
            ino: 0,
            file_type: VfsFileType::Unknown,
            name_len: 0,
            name: [0; 64],
        }
    }

    pub fn new(ino: u64, file_type: VfsFileType, name_bytes: &[u8]) -> Option<Self> {
        if name_bytes.is_empty() || name_bytes.len() > 64 {
            return None;
        }
        let mut entry = Self::empty();
        entry.ino = ino;
        entry.file_type = file_type;
        entry.name_len = name_bytes.len();
        entry.name[..name_bytes.len()].copy_from_slice(name_bytes);
        Some(entry)
    }

    pub fn name_bytes(&self) -> &[u8] {
        let len = self.name_len.min(64);
        &self.name[..len]
    }

    pub fn name_str(&self) -> Result<&str, core::str::Utf8Error> {
        core::str::from_utf8(self.name_bytes())
    }
}

/// Representation of an open directory stream.
#[derive(Debug, Clone, Copy)]
pub struct VfsDir {
    pub mount_id: u32,
    pub ino: u64,
    pub cursor: usize,
    pub in_use: bool,
}

impl VfsDir {
    pub const fn empty() -> Self {
        Self {
            mount_id: 0,
            ino: 0,
            cursor: 0,
            in_use: false,
        }
    }
}

/// Kernel Directory Handle Table.
pub struct DirHandleTable {
    entries: [VfsDir; MAX_OPEN_DIRS],
}

impl DirHandleTable {
    pub const fn new() -> Self {
        Self {
            entries: [VfsDir::empty(); MAX_OPEN_DIRS],
        }
    }

    /// Allocate a new directory handle slot.
    pub fn allocate(&mut self, mount_id: u32, ino: u64) -> Result<DirHandle, VfsError> {
        for (idx, dir) in self.entries.iter_mut().enumerate() {
            if !dir.in_use {
                dir.mount_id = mount_id;
                dir.ino = ino;
                dir.cursor = 0;
                dir.in_use = true;
                return Ok((idx + 1) as DirHandle);
            }
        }
        Err(VfsError::TooManyOpenFiles)
    }

    /// Get a mutable reference to an open directory stream.
    pub fn get_mut(&mut self, handle: DirHandle) -> Result<&mut VfsDir, VfsError> {
        if handle == 0 || handle > MAX_OPEN_DIRS as u64 {
            return Err(VfsError::InvalidHandle);
        }
        let dir = &mut self.entries[(handle - 1) as usize];
        if !dir.in_use {
            return Err(VfsError::InvalidHandle);
        }
        Ok(dir)
    }

    /// Close and free an open directory handle.
    pub fn free(&mut self, handle: DirHandle) -> Result<(), VfsError> {
        let dir = self.get_mut(handle)?;
        dir.in_use = false;
        dir.ino = 0;
        dir.cursor = 0;
        Ok(())
    }
}

impl Default for DirHandleTable {
    fn default() -> Self {
        Self::new()
    }
}
