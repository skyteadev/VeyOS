//! VDFS Superblock Definition, Checksums, and Geometry Validation.
//!
//! Compliant with VeyOS-native persistent storage specification.

pub const VDFS_BLOCK_SIZE: usize = 4096;
pub const VDFS_MAGIC: u32 = 0x53464456; // "VDFS"
pub const VDFS_VERSION: u32 = 1;
pub const VDFS_JOURNALED_VERSION: u32 = 2;

pub const VDFS_STATE_CLEAN: u32 = 1;
pub const VDFS_STATE_DIRTY: u32 = 2;

// Feature Flags
pub const VDFS_FEAT_EXTENTS: u32 = 1 << 0;
pub const VDFS_FEAT_CHECKSUMS: u32 = 1 << 1;
pub const VDFS_FEAT_JOURNAL: u32 = 1 << 2;

/// Standard IEEE 802.3 CRC32 Implementation (deterministic, allocation-free).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// VDFS On-Disk Superblock (Exactly 4096 bytes / 1 block).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VdfsSuperblock {
    pub magic: u32,
    pub version: u32,
    pub block_size: u32,
    pub reserved0: u32,
    pub total_blocks: u64,
    pub free_blocks: u64,
    pub free_bitmap_start: u64,
    pub free_bitmap_blocks: u32,
    pub reserved1: u32,
    pub inode_table_start: u64,
    pub inode_table_blocks: u32,
    pub inode_count: u32,
    pub free_inodes: u32,
    pub reserved2: u32,
    pub data_region_start: u64,
    pub root_inode: u32,
    pub state: u32,
    pub mount_count: u32,
    pub reserved3: u32,
    pub journal_start: u64,
    pub journal_blocks: u32,
    pub feature_flags: u32,
    pub fs_uuid: [u8; 16],
    pub checksum: u32,
    pub reserved: [u8; 3964], // Pad to exactly 4096 bytes
}

// Compile-time structural assertion
const _: () = {
    assert!(core::mem::size_of::<VdfsSuperblock>() == 4096);
};

impl VdfsSuperblock {
    /// Compute the checksum of this superblock header (excluding the checksum field itself).
    pub fn compute_checksum(&self) -> u32 {
        let raw = unsafe {
            core::slice::from_raw_parts(
                self as *const Self as *const u8,
                core::mem::size_of::<Self>(),
            )
        };
        // Checksum covers bytes 0..128 (all metadata before checksum field at byte 128..132)
        crc32(&raw[..128])
    }

    /// Update internal checksum field in place.
    pub fn update_checksum(&mut self) {
        self.checksum = self.compute_checksum();
    }

    /// Validate magic, version, block size, geometry, and checksum.
    pub fn validate(&self) -> bool {
        if self.magic != VDFS_MAGIC {
            return false;
        }
        if self.version != VDFS_VERSION && self.version != VDFS_JOURNALED_VERSION {
            return false;
        }
        if self.block_size as usize != VDFS_BLOCK_SIZE {
            return false;
        }
        if self.total_blocks < 64 {
            return false;
        }
        if self.root_inode == 0 || self.root_inode > self.inode_count {
            return false;
        }
        if self.data_region_start >= self.total_blocks {
            return false;
        }
        if self.free_blocks > self.total_blocks {
            return false;
        }
        if self.checksum != self.compute_checksum() {
            return false;
        }
        true
    }

    /// Validate the on-disk geometry against the actual device capacity.
    /// VDFS v1 uses fixed-size blocks and has no indirect extent support.
    pub fn validate_for_device(&self, device_blocks: u64) -> bool {
        if !self.validate() || self.total_blocks > device_blocks {
            return false;
        }
        let bitmap_start = self.free_bitmap_start;
        let Some(bitmap_end) = bitmap_start.checked_add(self.free_bitmap_blocks as u64) else {
            return false;
        };
        let inode_start = self.inode_table_start;
        let Some(inode_end) = inode_start.checked_add(self.inode_table_blocks as u64) else {
            return false;
        };
        let bitmap_capacity =
            (self.free_bitmap_blocks as u64).checked_mul((VDFS_BLOCK_SIZE * 8) as u64);
        if bitmap_start < 2
            || self.free_bitmap_blocks != 2
            || self.free_bitmap_blocks == 0
            || bitmap_end > self.total_blocks
            || inode_start < 2
            || self.inode_table_blocks == 0
            || self.inode_table_blocks != 32
            || inode_end > self.total_blocks
            || (bitmap_start < inode_end && inode_start < bitmap_end)
            || self.data_region_start < bitmap_end.max(inode_end)
            || self.data_region_start >= self.total_blocks
            || bitmap_capacity.is_none_or(|capacity| capacity < self.total_blocks)
            || self.inode_count == 0
            || self.inode_count != 512
            || (self.inode_count as u64)
                > (self.inode_table_blocks as u64) * (VDFS_BLOCK_SIZE / 256) as u64
            || self.free_inodes > self.inode_count
            || self.free_blocks > self.total_blocks - self.data_region_start
            || self.state != VDFS_STATE_CLEAN && self.state != VDFS_STATE_DIRTY
            || self.feature_flags & !(VDFS_FEAT_EXTENTS | VDFS_FEAT_CHECKSUMS | VDFS_FEAT_JOURNAL)
                != 0
            || self.feature_flags & VDFS_FEAT_EXTENTS == 0
            || (self.version == VDFS_VERSION
                && (self.journal_blocks != 0
                    || self.journal_start != 0
                    || self.feature_flags & VDFS_FEAT_JOURNAL != 0))
            || (self.version == VDFS_JOURNALED_VERSION
                && (self.journal_blocks < 8
                    || self.journal_blocks > super::journal::JOURNAL_BLOCKS
                    || self.journal_start < bitmap_end.max(inode_end)
                    || self.journal_start.checked_add(self.journal_blocks as u64)
                        != Some(self.data_region_start)
                    || self.feature_flags & VDFS_FEAT_JOURNAL == 0))
        {
            return false;
        }
        true
    }
}
