//! VDFS Directory Entry Structures and Operations.
//!
//! Compliant with VeyOS directory and namespace architecture.

use crate::vdfs::superblock::VDFS_BLOCK_SIZE;

pub const VDFS_NAME_MAX: usize = 54;

/// VDFS On-Disk Directory Entry (Exactly 64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VdfsDirEntry {
    pub ino: u32,
    pub entry_type: u8,
    pub name_len: u8,
    pub name: [u8; VDFS_NAME_MAX],
    pub reserved: [u8; 4], // Pad to exactly 64 bytes
}

pub const DIRENTS_PER_BLOCK: usize = VDFS_BLOCK_SIZE / core::mem::size_of::<VdfsDirEntry>();

// Compile-time structural size assertions
const _: () = {
    assert!(core::mem::size_of::<VdfsDirEntry>() == 64);
    assert!(DIRENTS_PER_BLOCK == 64);
};

impl VdfsDirEntry {
    /// Create an empty directory entry.
    pub const fn empty() -> Self {
        Self {
            ino: 0,
            entry_type: 0,
            name_len: 0,
            name: [0; VDFS_NAME_MAX],
            reserved: [0; 4],
        }
    }

    /// Create a new directory entry.
    pub fn new(ino: u32, entry_type: u8, name: &[u8]) -> Option<Self> {
        if name.is_empty() || name.len() > VDFS_NAME_MAX {
            return None;
        }
        let mut entry = Self::empty();
        entry.ino = ino;
        entry.entry_type = entry_type;
        entry.name_len = name.len() as u8;
        entry.name[..name.len()].copy_from_slice(name);
        Some(entry)
    }

    /// Return slice of active filename bytes.
    pub fn name_bytes(&self) -> &[u8] {
        let len = (self.name_len as usize).min(VDFS_NAME_MAX);
        &self.name[..len]
    }

    /// Return filename as UTF-8 string slice if valid.
    pub fn name_str(&self) -> Result<&str, core::str::Utf8Error> {
        core::str::from_utf8(self.name_bytes())
    }

    /// Check if this directory entry slot is unused.
    pub fn is_free(&self) -> bool {
        self.ino == 0
    }
}
