//! VFS File Handles, Open Flags, and File Handle Table.
//!
//! Provides kernel-level file descriptor abstraction with seek, read, and write cursor tracking.

use crate::vfs::error::VfsError;

pub type FileHandle = u64;

pub const MAX_OPEN_FILES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFlags(pub u32);

impl OpenFlags {
    pub const READ: Self = Self(1 << 0);
    pub const WRITE: Self = Self(1 << 1);
    pub const RDWR: Self = Self((1 << 0) | (1 << 1));
    pub const CREATE: Self = Self(1 << 2);
    pub const TRUNCATE: Self = Self(1 << 3);
    pub const APPEND: Self = Self(1 << 4);

    pub const fn can_read(&self) -> bool {
        (self.0 & Self::READ.0) != 0
    }

    pub const fn can_write(&self) -> bool {
        (self.0 & Self::WRITE.0) != 0
    }

    pub const fn must_create(&self) -> bool {
        (self.0 & Self::CREATE.0) != 0
    }

    pub const fn must_truncate(&self) -> bool {
        (self.0 & Self::TRUNCATE.0) != 0
    }

    pub const fn is_append(&self) -> bool {
        (self.0 & Self::APPEND.0) != 0
    }
}

impl core::ops::BitOr for OpenFlags {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for OpenFlags {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekWhence {
    Start(u64),
    Current(i64),
    End(i64),
}

/// Representation of an open file in the kernel VFS.
#[derive(Debug, Clone, Copy)]
pub struct VfsFile {
    pub mount_id: u32,
    pub ino: u64,
    pub offset: u64,
    pub flags: OpenFlags,
    pub in_use: bool,
    pub references: u32,
}

impl VfsFile {
    pub const fn empty() -> Self {
        Self {
            mount_id: 0,
            ino: 0,
            offset: 0,
            flags: OpenFlags(0),
            in_use: false,
            references: 0,
        }
    }
}

/// Kernel File Handle Table.
pub struct FileHandleTable {
    entries: [VfsFile; MAX_OPEN_FILES],
}

impl FileHandleTable {
    pub const fn new() -> Self {
        Self {
            entries: [VfsFile::empty(); MAX_OPEN_FILES],
        }
    }

    /// Allocate a new file descriptor slot.
    pub fn allocate(
        &mut self,
        mount_id: u32,
        ino: u64,
        flags: OpenFlags,
        initial_offset: u64,
    ) -> Result<FileHandle, VfsError> {
        for (idx, file) in self.entries.iter_mut().enumerate() {
            if !file.in_use {
                file.mount_id = mount_id;
                file.ino = ino;
                file.offset = initial_offset;
                file.flags = flags;
                file.in_use = true;
                file.references = 1;
                return Ok((idx + 1) as FileHandle);
            }
        }
        Err(VfsError::TooManyOpenFiles)
    }

    /// Get a mutable reference to an open file.
    pub fn get_mut(&mut self, handle: FileHandle) -> Result<&mut VfsFile, VfsError> {
        if handle == 0 || handle > MAX_OPEN_FILES as u64 {
            return Err(VfsError::InvalidHandle);
        }
        let file = &mut self.entries[(handle - 1) as usize];
        if !file.in_use {
            return Err(VfsError::InvalidHandle);
        }
        Ok(file)
    }

    /// Get an immutable reference to an open file.
    pub fn get(&self, handle: FileHandle) -> Result<&VfsFile, VfsError> {
        if handle == 0 || handle > MAX_OPEN_FILES as u64 {
            return Err(VfsError::InvalidHandle);
        }
        let file = &self.entries[(handle - 1) as usize];
        if !file.in_use {
            return Err(VfsError::InvalidHandle);
        }
        Ok(file)
    }

    pub fn retain(&mut self, handle: FileHandle) -> Result<(), VfsError> {
        let file = self.get_mut(handle)?;
        file.references = file
            .references
            .checked_add(1)
            .ok_or(VfsError::TooManyOpenFiles)?;
        Ok(())
    }

    /// Close and free an open file handle.
    pub fn free(&mut self, handle: FileHandle) -> Result<(), VfsError> {
        let file = self.get_mut(handle)?;
        file.references -= 1;
        if file.references != 0 {
            return Ok(());
        }
        file.in_use = false;
        file.ino = 0;
        file.offset = 0;
        Ok(())
    }
}

impl Default for FileHandleTable {
    fn default() -> Self {
        Self::new()
    }
}
