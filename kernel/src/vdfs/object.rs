//! VDFS Object / Inode Metadata Structures.
//!
//! Compliant with VeyOS object security model and VeyAuth extensibility.

use crate::vdfs::superblock::{crc32, VDFS_BLOCK_SIZE};

pub const INODE_TYPE_FREE: u16 = 0;
pub const INODE_TYPE_FILE: u16 = 1;
pub const INODE_TYPE_DIR: u16 = 2;
pub const INODE_TYPE_SYMLINK: u16 = 3;

pub const INODE_FLAG_READONLY: u32 = 1 << 0;
pub const INODE_FLAG_SYSTEM: u32 = 1 << 1;
pub const INODE_FLAG_HIDDEN: u32 = 1 << 2;
pub const INODE_FLAG_ENCRYPTED: u32 = 1 << 3;

/// Contiguous Block Extent Descriptor (8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct VdfsExtent {
    pub block_start: u32,
    pub block_count: u32,
}

/// VDFS Object / Inode Metadata Structure (Exactly 256 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VdfsInode {
    pub ino: u32,
    pub file_type: u16,
    pub permissions: u16,
    pub owner_id: u32,
    pub group_id: u32,
    pub size_bytes: u64,
    pub blocks_allocated: u64,
    pub link_count: u32,
    pub flags: u32,
    pub created_at: u64,
    pub modified_at: u64,
    pub direct_extents: [VdfsExtent; 8], // 8 * 8 = 64 bytes
    pub indirect_block: u64,
    pub checksum: u32,
    pub reserved: [u8; 124], // Pad to exactly 256 bytes
}

pub const INODES_PER_BLOCK: usize = VDFS_BLOCK_SIZE / core::mem::size_of::<VdfsInode>();

// Compile-time structural size assertions
const _: () = {
    assert!(core::mem::size_of::<VdfsExtent>() == 8);
    assert!(core::mem::size_of::<VdfsInode>() == 256);
    assert!(INODES_PER_BLOCK == 16);
};

impl VdfsInode {
    /// Create an empty (free) inode.
    pub const fn empty() -> Self {
        Self {
            ino: 0,
            file_type: INODE_TYPE_FREE,
            permissions: 0,
            owner_id: 0,
            group_id: 0,
            size_bytes: 0,
            blocks_allocated: 0,
            link_count: 0,
            created_at: 0,
            modified_at: 0,
            flags: 0,
            direct_extents: [VdfsExtent {
                block_start: 0,
                block_count: 0,
            }; 8],
            indirect_block: 0,
            checksum: 0,
            reserved: [0; 124],
        }
    }

    /// Return the total number of blocks allocated in direct extents.
    pub fn total_extent_blocks(&self) -> usize {
        let mut total = 0usize;
        for extent in &self.direct_extents {
            total += extent.block_count as usize;
        }
        total
    }

    /// Map a logical file block index (0..) to a physical filesystem block number.
    pub fn map_logical_block(&self, mut logical_block: usize) -> Option<u64> {
        for extent in &self.direct_extents {
            let count = extent.block_count as usize;
            if count == 0 {
                continue;
            }
            if logical_block < count {
                return (extent.block_start as u64).checked_add(logical_block as u64);
            }
            logical_block -= count;
        }
        None
    }

    /// Compute checksum over inode metadata.
    pub fn compute_checksum(&self) -> u32 {
        let raw = unsafe {
            core::slice::from_raw_parts(
                self as *const Self as *const u8,
                core::mem::size_of::<Self>(),
            )
        };
        // Checksum covers bytes 0..128 (excluding checksum field at 128..132 and reserved)
        crc32(&raw[..128])
    }

    /// Update internal checksum.
    pub fn update_checksum(&mut self) {
        self.checksum = self.compute_checksum();
    }

    /// Validate inode checksum.
    pub fn validate(&self) -> bool {
        if self.file_type == INODE_TYPE_FREE {
            return true;
        }
        self.checksum == self.compute_checksum()
    }
}
