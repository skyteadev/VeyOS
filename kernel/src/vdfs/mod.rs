//! VDFS — Vey Disk Filesystem Foundation.
//!
//! A high-reliability, persistent, structured filesystem designed natively for VeyOS.
//! Supports extent-based data storage, persistent bitmap allocation, deterministic metadata
//! structures, hierarchical directory trees, and write-through integrity.

pub mod bitmap;
pub mod dir;
pub mod journal;
pub mod object;
pub mod path;
pub mod superblock;
pub mod tests;

use crate::block::BlockDevice;
pub use crate::vdfs::bitmap::{
    alloc_blocks, free_blocks, read_fs_block, sectors_per_block, write_fs_block, VdfsError,
};
pub use crate::vdfs::dir::{VdfsDirEntry, DIRENTS_PER_BLOCK, VDFS_NAME_MAX};
use crate::vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
pub use crate::vdfs::object::{
    VdfsExtent, VdfsInode, INODES_PER_BLOCK, INODE_FLAG_ENCRYPTED, INODE_FLAG_HIDDEN,
    INODE_FLAG_READONLY, INODE_FLAG_SYSTEM, INODE_TYPE_DIR, INODE_TYPE_FILE, INODE_TYPE_FREE,
    INODE_TYPE_SYMLINK,
};
pub use crate::vdfs::path::{is_valid_component, split_path, PathComponents};
pub use crate::vdfs::superblock::{
    crc32, VdfsSuperblock, VDFS_BLOCK_SIZE, VDFS_FEAT_CHECKSUMS, VDFS_FEAT_EXTENTS,
    VDFS_FEAT_JOURNAL, VDFS_JOURNALED_VERSION, VDFS_MAGIC, VDFS_STATE_CLEAN, VDFS_STATE_DIRTY,
    VDFS_VERSION,
};
use alloc::vec::Vec;

static mut VDFS_MOUNTED: bool = false;
static mut VDFS_TOTAL_BLOCKS: u64 = 0;
static mut VDFS_FREE_BLOCKS: u64 = 0;
static mut VDFS_INODE_COUNT: u32 = 0;
static mut VDFS_FREE_INODES: u32 = 0;

/// Query whether the VDFS filesystem is mounted on the primary block device.
pub fn is_mounted() -> bool {
    unsafe { VDFS_MOUNTED }
}

/// Retrieve filesystem capacity and usage statistics: (total_blocks, free_blocks, total_inodes, free_inodes).
pub fn stats() -> (u64, u64, u32, u32) {
    unsafe {
        (
            VDFS_TOTAL_BLOCKS,
            VDFS_FREE_BLOCKS,
            VDFS_INODE_COUNT,
            VDFS_FREE_INODES,
        )
    }
}

/// Active VDFS Filesystem instance wrapping an underlying BlockDevice.
pub struct Vdfs<'a, D: BlockDevice + ?Sized> {
    pub dev: JournaledDevice<'a, D>,
    pub sb: VdfsSuperblock,
}

impl<'a, D: BlockDevice + ?Sized> Vdfs<'a, D> {
    /// Format a BlockDevice with a clean VDFS filesystem and create the initial VeyOS namespace.
    pub fn format(dev: &'a mut D) -> Result<Self, VdfsError> {
        Self::format_version(dev, VDFS_VERSION)
    }

    /// Explicitly format a new VDFS v2 image with a bounded redo journal.
    /// This never upgrades or reformats an existing image automatically.
    pub fn format_journaled(dev: &'a mut D) -> Result<Self, VdfsError> {
        let spb = sectors_per_block(dev);
        if spb == 0 || dev.block_count() % spb as u64 != 0 {
            return Err(VdfsError::InvalidSuperblock);
        }
        let total = dev.block_count() / spb as u64;
        let mut block = [0u8; VDFS_BLOCK_SIZE];
        for block_no in 0..total {
            read_fs_block(dev, block_no, &mut block)?;
            if block.iter().any(|byte| *byte != 0) {
                return Err(VdfsError::InvalidSuperblock);
            }
        }
        Self::format_version(dev, VDFS_JOURNALED_VERSION)
    }

    fn format_version(dev: &'a mut D, version: u32) -> Result<Self, VdfsError> {
        let spb = sectors_per_block(dev);
        if spb == 0 {
            return Err(VdfsError::InvalidSuperblock);
        }
        let total_sectors = dev.block_count();
        let total_fs_blocks = total_sectors / spb as u64;

        if total_fs_blocks < 64 || total_fs_blocks > (VDFS_BLOCK_SIZE * 8 * 2) as u64 {
            return Err(VdfsError::DiskTooSmall);
        }

        let free_bitmap_start = 2u64;
        let free_bitmap_blocks = 2u32;
        let inode_table_start = 4u64;
        let inode_table_blocks = 32u32;
        let inode_count = inode_table_blocks * INODES_PER_BLOCK as u32; // 512 inodes
        let journal_start = if version == VDFS_JOURNALED_VERSION {
            36
        } else {
            0
        };
        let journal_blocks = if version == VDFS_JOURNALED_VERSION {
            JOURNAL_BLOCKS
        } else {
            0
        };
        let data_region_start = if version == VDFS_JOURNALED_VERSION {
            journal_start + journal_blocks as u64
        } else {
            36
        };

        // Reserve 46 blocks initially (0..35 system/metadata + 36..45 default directories)
        let initial_used_blocks = data_region_start + 10;
        let free_blocks = total_fs_blocks.saturating_sub(initial_used_blocks);

        // 10 initial inodes used (1: root, 2: core, 3: apps, 4: usrs, 5: data, 6: system, 7: drivers, 8: config, 9: vault, 10: guest)
        let free_inodes = inode_count.saturating_sub(10);

        let mut sb = VdfsSuperblock {
            magic: VDFS_MAGIC,
            version,
            block_size: VDFS_BLOCK_SIZE as u32,
            reserved0: 0,
            total_blocks: total_fs_blocks,
            free_blocks,
            free_bitmap_start,
            free_bitmap_blocks,
            reserved1: 0,
            inode_table_start,
            inode_table_blocks,
            inode_count,
            free_inodes,
            reserved2: 0,
            data_region_start,
            root_inode: 1,
            state: VDFS_STATE_CLEAN,
            mount_count: 1,
            reserved3: 0,
            journal_start,
            journal_blocks,
            feature_flags: VDFS_FEAT_EXTENTS
                | VDFS_FEAT_CHECKSUMS
                | if version == VDFS_JOURNALED_VERSION {
                    VDFS_FEAT_JOURNAL
                } else {
                    0
                },
            fs_uuid: [
                0x56, 0x45, 0x59, 0x4F, 0x53, 0x2D, 0x56, 0x44, 0x46, 0x53, 0x2D, 0x55, 0x55, 0x49,
                0x44, 0x01,
            ],
            checksum: 0,
            reserved: [0; 3964],
        };
        sb.update_checksum();

        // 1. Write Superblock at Block 1
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        unsafe { core::ptr::write_unaligned(block_buf.as_mut_ptr() as *mut VdfsSuperblock, sb) };
        write_fs_block(dev, 1, &block_buf)?;

        // 2. Initialize Free Block Bitmap (Blocks 2..3)
        for b in 0..free_bitmap_blocks {
            block_buf.fill(0);
            if b == 0 {
                // Mark blocks 0..45 as allocated
                for bit in 0..initial_used_blocks as usize {
                    let byte_idx = bit / 8;
                    let bit_idx = bit % 8;
                    block_buf[byte_idx] |= 1 << bit_idx;
                }
            }
            write_fs_block(dev, free_bitmap_start + b as u64, &block_buf)?;
        }

        // 3. Initialize Inode Table (Blocks 4..35)
        for b in 0..inode_table_blocks {
            block_buf.fill(0);
            write_fs_block(dev, inode_table_start + b as u64, &block_buf)?;
        }

        if journal_blocks > 0 {
            block_buf.fill(0);
            for block in journal_start..data_region_start {
                write_fs_block(dev, block, &block_buf)?;
            }
        }
        let journal_config = (version == VDFS_JOURNALED_VERSION).then_some(JournalConfig {
            start: journal_start,
            blocks: journal_blocks,
            total_blocks: total_fs_blocks,
            data_start: data_region_start,
        });
        let journaled_dev = JournaledDevice::new(dev, journal_config)?;
        let mut vdfs = Vdfs {
            dev: journaled_dev,
            sb,
        };

        // 4. Create Root Directory (Inode 1, Data Block 36)
        let root_block = data_region_start as u32;
        let mut root_inode = VdfsInode::empty();
        root_inode.ino = 1;
        root_inode.file_type = INODE_TYPE_DIR;
        root_inode.permissions = 0o755;
        root_inode.size_bytes = VDFS_BLOCK_SIZE as u64;
        root_inode.blocks_allocated = 1;
        root_inode.link_count = 2;
        root_inode.direct_extents[0] = VdfsExtent {
            block_start: root_block,
            block_count: 1,
        };
        root_inode.update_checksum();
        vdfs.write_inode(&root_inode)?;

        // Initialize root directory entries: "." and ".."
        block_buf.fill(0);
        let dirent_ptr = block_buf.as_mut_ptr() as *mut VdfsDirEntry;
        unsafe {
            if let Some(dot) = VdfsDirEntry::new(1, INODE_TYPE_DIR as u8, b".") {
                core::ptr::write_unaligned(dirent_ptr.add(0), dot);
            }
            if let Some(dotdot) = VdfsDirEntry::new(1, INODE_TYPE_DIR as u8, b"..") {
                core::ptr::write_unaligned(dirent_ptr.add(1), dotdot);
            }
        }
        write_fs_block(&mut vdfs.dev, root_block as u64, &block_buf)?;

        // 5. Create Default VeyOS Hierarchical Namespace
        // Namespaces: core, apps, usrs, data, system, drivers, config, vault
        let default_dirs: [&str; 8] = [
            "core", "apps", "usrs", "data", "system", "drivers", "config", "vault",
        ];

        for (idx, name) in default_dirs.iter().enumerate() {
            let ino = (idx + 2) as u32;
            let block = (data_region_start + 1 + idx as u64) as u32;

            let mut dir_inode = VdfsInode::empty();
            dir_inode.ino = ino;
            dir_inode.file_type = INODE_TYPE_DIR;
            dir_inode.permissions = 0o755;
            dir_inode.size_bytes = VDFS_BLOCK_SIZE as u64;
            dir_inode.blocks_allocated = 1;
            dir_inode.link_count = 2;
            dir_inode.direct_extents[0] = VdfsExtent {
                block_start: block,
                block_count: 1,
            };
            dir_inode.update_checksum();
            vdfs.write_inode(&dir_inode)?;

            // Initialize "." and ".."
            block_buf.fill(0);
            unsafe {
                if let Some(dot) = VdfsDirEntry::new(ino, INODE_TYPE_DIR as u8, b".") {
                    core::ptr::write_unaligned(dirent_ptr.add(0), dot);
                }
                if let Some(dotdot) = VdfsDirEntry::new(1, INODE_TYPE_DIR as u8, b"..") {
                    core::ptr::write_unaligned(dirent_ptr.add(1), dotdot);
                }
            }
            write_fs_block(&mut vdfs.dev, block as u64, &block_buf)?;

            // Add to root directory
            vdfs.add_dir_entry(1, ino, INODE_TYPE_DIR as u8, name.as_bytes())?;
        }

        // 6. Create default guest home under /usrs/guest (Inode 10, Data Block 45)
        let guest_ino = 10u32;
        let guest_block = (data_region_start + 9) as u32;
        let usrs_ino = 4u32; // Inode for "usrs"

        let mut guest_inode = VdfsInode::empty();
        guest_inode.ino = guest_ino;
        guest_inode.file_type = INODE_TYPE_DIR;
        guest_inode.permissions = 0o700;
        guest_inode.size_bytes = VDFS_BLOCK_SIZE as u64;
        guest_inode.blocks_allocated = 1;
        guest_inode.link_count = 2;
        guest_inode.direct_extents[0] = VdfsExtent {
            block_start: guest_block,
            block_count: 1,
        };
        guest_inode.update_checksum();
        vdfs.write_inode(&guest_inode)?;

        block_buf.fill(0);
        unsafe {
            if let Some(dot) = VdfsDirEntry::new(guest_ino, INODE_TYPE_DIR as u8, b".") {
                core::ptr::write_unaligned(dirent_ptr.add(0), dot);
            }
            if let Some(dotdot) = VdfsDirEntry::new(usrs_ino, INODE_TYPE_DIR as u8, b"..") {
                core::ptr::write_unaligned(dirent_ptr.add(1), dotdot);
            }
        }
        write_fs_block(&mut vdfs.dev, guest_block as u64, &block_buf)?;
        vdfs.add_dir_entry(usrs_ino, guest_ino, INODE_TYPE_DIR as u8, b"guest")?;

        vdfs.sync()?;
        Ok(vdfs)
    }

    /// Mount an existing VDFS filesystem from a BlockDevice.
    pub fn mount(dev: &'a mut D) -> Result<Self, VdfsError> {
        let spb = sectors_per_block(dev);
        if spb == 0 {
            return Err(VdfsError::InvalidSuperblock);
        }
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        read_fs_block(dev, 1, &mut block_buf)?;

        let mut sb =
            unsafe { core::ptr::read_unaligned(block_buf.as_ptr() as *const VdfsSuperblock) };

        if !sb.validate_for_device(dev.block_count() / spb as u64) {
            return Err(VdfsError::InvalidSuperblock);
        }
        let mut journal_config = None;
        let mut recovered_sequence = 0;
        if sb.version == VDFS_JOURNALED_VERSION {
            let config = JournalConfig {
                start: sb.journal_start,
                blocks: sb.journal_blocks,
                total_blocks: sb.total_blocks,
                data_start: sb.data_region_start,
            };
            recovered_sequence = JournaledDevice::recover(dev, config)?;
            // Replay may have replaced the superblock after a committed update.
            read_fs_block(dev, 1, &mut block_buf)?;
            sb = unsafe { core::ptr::read_unaligned(block_buf.as_ptr() as *const VdfsSuperblock) };
            if !sb.validate_for_device(dev.block_count() / spb as u64)
                || sb.version != VDFS_JOURNALED_VERSION
            {
                return Err(VdfsError::InvalidSuperblock);
            }
            journal_config = Some(config);
        } else if sb.state != VDFS_STATE_CLEAN {
            // Legacy v1 has no replay protocol and remains untouched on a dirty mount.
            return Err(VdfsError::RecoveryRequired);
        }

        let mut journaled_dev = JournaledDevice::new(dev, journal_config)?;
        if journal_config.is_some() {
            journaled_dev.set_sequence(recovered_sequence.saturating_add(1));
            journaled_dev.begin()?;
        }
        let mut vdfs = Vdfs {
            dev: journaled_dev,
            sb,
        };
        // Corrupt images are rejected before even the mount counter/dirty marker is written.
        vdfs.validate_metadata()?;
        vdfs.sb.mount_count = vdfs
            .sb
            .mount_count
            .checked_add(1)
            .ok_or(VdfsError::CorruptedMetadata)?;
        vdfs.sb.state = VDFS_STATE_DIRTY;
        vdfs.sync_superblock()?;
        vdfs.dev.flush()?;
        unsafe {
            VDFS_MOUNTED = true;
            VDFS_TOTAL_BLOCKS = vdfs.sb.total_blocks;
            VDFS_FREE_BLOCKS = vdfs.sb.free_blocks;
            VDFS_INODE_COUNT = vdfs.sb.inode_count;
            VDFS_FREE_INODES = vdfs.sb.free_inodes;
        }

        Ok(vdfs)
    }

    /// Unmount the filesystem cleanly.
    pub fn unmount(&mut self) -> Result<(), VdfsError> {
        self.sync()?;
        self.sb.state = VDFS_STATE_CLEAN;
        self.sync_superblock()?;
        self.dev.flush()?;
        unsafe {
            VDFS_MOUNTED = false;
        }
        Ok(())
    }

    /// Synchronize superblock and pending metadata to storage.
    pub fn sync(&mut self) -> Result<(), VdfsError> {
        self.sync_superblock()?;
        self.dev.flush()?;
        Ok(())
    }

    pub const fn is_journaled(&self) -> bool {
        self.dev.is_journaled()
    }

    pub fn abort_transaction(&mut self) {
        self.dev.abort();
    }

    /// Validate all V1 allocation metadata before exposing a mounted filesystem.
    fn validate_metadata(&mut self) -> Result<(), VdfsError> {
        let total = usize::try_from(self.sb.total_blocks).map_err(|_| VdfsError::OutOfBounds)?;
        let mut bitmap = Vec::new();
        bitmap
            .try_reserve_exact(self.sb.free_bitmap_blocks as usize * VDFS_BLOCK_SIZE)
            .map_err(|_| VdfsError::NoMemory)?;
        bitmap.resize(self.sb.free_bitmap_blocks as usize * VDFS_BLOCK_SIZE, 0);

        let mut free_count = 0u64;
        for idx in 0..self.sb.free_bitmap_blocks as usize {
            let mut block = [0u8; VDFS_BLOCK_SIZE];
            let block_no = self
                .sb
                .free_bitmap_start
                .checked_add(idx as u64)
                .ok_or(VdfsError::CorruptedMetadata)?;
            read_fs_block(&mut self.dev, block_no, &mut block)?;
            bitmap[idx * VDFS_BLOCK_SIZE..(idx + 1) * VDFS_BLOCK_SIZE].copy_from_slice(&block);
        }

        for block_no in 0..total {
            let bit = bitmap[block_no / 8] & (1 << (block_no % 8)) != 0;
            if block_no < self.sb.data_region_start as usize {
                if !bit {
                    return Err(VdfsError::CorruptedMetadata);
                }
            } else if !bit {
                free_count = free_count
                    .checked_add(1)
                    .ok_or(VdfsError::CorruptedMetadata)?;
            }
        }
        if free_count != self.sb.free_blocks {
            return Err(VdfsError::CorruptedMetadata);
        }

        let mut used = Vec::new();
        used.try_reserve_exact(total)
            .map_err(|_| VdfsError::NoMemory)?;
        used.resize(total, false);
        let mut inode_types = Vec::new();
        inode_types
            .try_reserve_exact(self.sb.inode_count as usize + 1)
            .map_err(|_| VdfsError::NoMemory)?;
        inode_types.resize(self.sb.inode_count as usize + 1, INODE_TYPE_FREE);

        let mut free_inodes = 0u32;
        for table_idx in 0..self.sb.inode_table_blocks as u64 {
            let block_no = self
                .sb
                .inode_table_start
                .checked_add(table_idx)
                .ok_or(VdfsError::CorruptedMetadata)?;
            let mut block = [0u8; VDFS_BLOCK_SIZE];
            read_fs_block(&mut self.dev, block_no, &mut block)?;
            for slot in 0..INODES_PER_BLOCK {
                let ino = (table_idx as usize)
                    .checked_mul(INODES_PER_BLOCK)
                    .and_then(|v| v.checked_add(slot + 1))
                    .ok_or(VdfsError::CorruptedMetadata)?;
                if ino > self.sb.inode_count as usize {
                    break;
                }
                let inode = unsafe {
                    core::ptr::read_unaligned(block.as_ptr().cast::<VdfsInode>().add(slot))
                };
                if inode.file_type == INODE_TYPE_FREE {
                    if inode.ino != 0 && inode.ino as usize != ino {
                        return Err(VdfsError::CorruptedMetadata);
                    }
                    free_inodes = free_inodes
                        .checked_add(1)
                        .ok_or(VdfsError::CorruptedMetadata)?;
                    continue;
                }
                if inode.ino as usize != ino
                    || !inode.validate()
                    || !matches!(inode.file_type, INODE_TYPE_FILE | INODE_TYPE_DIR)
                    || inode.indirect_block != 0
                {
                    return Err(VdfsError::CorruptedMetadata);
                }
                inode_types[ino] = inode.file_type;

                let mut blocks = 0u64;
                let mut saw_empty = false;
                for extent in inode.direct_extents {
                    if extent.block_count == 0 {
                        saw_empty = true;
                        if extent.block_start != 0 {
                            return Err(VdfsError::CorruptedMetadata);
                        }
                        continue;
                    }
                    if saw_empty {
                        return Err(VdfsError::CorruptedMetadata);
                    }
                    let start = extent.block_start as usize;
                    let count = extent.block_count as usize;
                    let end = start.checked_add(count).ok_or(VdfsError::OutOfBounds)?;
                    if start < self.sb.data_region_start as usize || end > total {
                        return Err(VdfsError::OutOfBounds);
                    }
                    blocks = blocks
                        .checked_add(count as u64)
                        .ok_or(VdfsError::CorruptedMetadata)?;
                    for block_no in start..end {
                        let allocated = bitmap[block_no / 8] & (1 << (block_no % 8)) != 0;
                        if !allocated || used[block_no] {
                            return Err(VdfsError::CorruptedMetadata);
                        }
                        used[block_no] = true;
                    }
                }
                if blocks != inode.blocks_allocated
                    || inode.size_bytes
                        > blocks
                            .checked_mul(VDFS_BLOCK_SIZE as u64)
                            .ok_or(VdfsError::OutOfBounds)?
                {
                    return Err(VdfsError::CorruptedMetadata);
                }
            }
        }
        if free_inodes != self.sb.free_inodes
            || inode_types[self.sb.root_inode as usize] != INODE_TYPE_DIR
        {
            return Err(VdfsError::CorruptedMetadata);
        }
        for block_no in self.sb.data_region_start as usize..total {
            let allocated = bitmap[block_no / 8] & (1 << (block_no % 8)) != 0;
            if allocated != used[block_no] {
                return Err(VdfsError::CorruptedMetadata);
            }
        }

        // Validate directory records and references before lookup code uses their lengths/IDs.
        for ino in 1..=self.sb.inode_count {
            if inode_types[ino as usize] != INODE_TYPE_DIR {
                continue;
            }
            let inode = self.read_inode(ino)?;
            for extent in inode.direct_extents {
                for offset in 0..extent.block_count as u64 {
                    let block_no = (extent.block_start as u64)
                        .checked_add(offset)
                        .ok_or(VdfsError::OutOfBounds)?;
                    let mut block = [0u8; VDFS_BLOCK_SIZE];
                    read_fs_block(&mut self.dev, block_no, &mut block)?;
                    for slot in 0..DIRENTS_PER_BLOCK {
                        let entry = unsafe {
                            core::ptr::read_unaligned(
                                block.as_ptr().cast::<VdfsDirEntry>().add(slot),
                            )
                        };
                        if entry.ino == 0 {
                            continue;
                        }
                        let target = entry.ino as usize;
                        let name = entry.name_bytes();
                        if target >= inode_types.len()
                            || inode_types[target] == INODE_TYPE_FREE
                            || entry.name_len == 0
                            || entry.name_len as usize > VDFS_NAME_MAX
                            || inode_types[target] as u8 != entry.entry_type
                            || name.contains(&0)
                            || name.contains(&b'/')
                        {
                            return Err(VdfsError::CorruptedMetadata);
                        }
                    }
                }
            }
        }
        self.validate_directory_graph(&inode_types)
    }

    /// Verify that the directory namespace is a rooted tree with one parent
    /// per inode. VDFS v1 has no hard-link operation, so aliases and orphaned
    /// allocated inodes indicate interrupted or malformed metadata.
    fn validate_directory_graph(&mut self, inode_types: &[u16]) -> Result<(), VdfsError> {
        let root = self.sb.root_inode as usize;
        if inode_types.get(root) != Some(&INODE_TYPE_DIR) {
            return Err(VdfsError::CorruptedMetadata);
        }
        let mut reached_dirs = Vec::new();
        reached_dirs
            .try_reserve_exact(inode_types.len())
            .map_err(|_| VdfsError::NoMemory)?;
        reached_dirs.resize(inode_types.len(), false);
        let mut seen_files = Vec::new();
        seen_files
            .try_reserve_exact(inode_types.len())
            .map_err(|_| VdfsError::NoMemory)?;
        seen_files.resize(inode_types.len(), false);
        let mut parents = Vec::new();
        parents
            .try_reserve_exact(inode_types.len())
            .map_err(|_| VdfsError::NoMemory)?;
        parents.resize(inode_types.len(), 0u32);
        let mut pending = Vec::new();
        pending.try_reserve(1).map_err(|_| VdfsError::NoMemory)?;
        reached_dirs[root] = true;
        parents[root] = self.sb.root_inode;
        pending.push(self.sb.root_inode);

        while let Some(dir_ino) = pending.pop() {
            let dir_index = dir_ino as usize;
            let expected_parent = parents[dir_index];
            let mut dot_count = 0usize;
            let mut dotdot_count = 0usize;
            let mut names: Vec<(u8, [u8; VDFS_NAME_MAX])> = Vec::new();
            let mut failure = None;
            self.for_each_entry(dir_ino, |entry| {
                if failure.is_some() {
                    return;
                }
                let len = entry.name_len as usize;
                if names.iter().any(|(seen_len, seen_name)| {
                    *seen_len as usize == len && seen_name[..len] == entry.name[..len]
                }) {
                    failure = Some(VdfsError::CorruptedMetadata);
                    return;
                }
                if names.try_reserve(1).is_err() {
                    failure = Some(VdfsError::NoMemory);
                    return;
                }
                names.push((entry.name_len, entry.name));
                let name = &entry.name[..len];
                if name == b"." {
                    dot_count += 1;
                    if entry.ino != dir_ino || entry.entry_type != INODE_TYPE_DIR as u8 {
                        failure = Some(VdfsError::CorruptedMetadata);
                    }
                } else if name == b".." {
                    dotdot_count += 1;
                    if entry.ino != expected_parent || entry.entry_type != INODE_TYPE_DIR as u8 {
                        failure = Some(VdfsError::CorruptedMetadata);
                    }
                } else {
                    let target = entry.ino as usize;
                    match inode_types.get(target).copied() {
                        Some(INODE_TYPE_DIR) => {
                            if reached_dirs[target] {
                                failure = Some(VdfsError::CorruptedMetadata);
                                return;
                            }
                            if pending.try_reserve(1).is_err() {
                                failure = Some(VdfsError::NoMemory);
                                return;
                            }
                            reached_dirs[target] = true;
                            parents[target] = dir_ino;
                            pending.push(entry.ino);
                        }
                        Some(INODE_TYPE_FILE) => {
                            if seen_files[target] {
                                failure = Some(VdfsError::CorruptedMetadata);
                            }
                            seen_files[target] = true;
                        }
                        _ => failure = Some(VdfsError::CorruptedMetadata),
                    }
                }
            })?;
            if let Some(error) = failure {
                return Err(error);
            }
            if dot_count != 1 || dotdot_count != 1 {
                return Err(VdfsError::CorruptedMetadata);
            }
        }

        for ino in 1..inode_types.len() {
            match inode_types[ino] {
                INODE_TYPE_FREE => {}
                INODE_TYPE_DIR if reached_dirs[ino] => {}
                INODE_TYPE_FILE if seen_files[ino] => {}
                _ => return Err(VdfsError::CorruptedMetadata),
            }
        }
        Ok(())
    }

    /// Write updated superblock to Block 1 with recomputed checksum.
    fn sync_superblock(&mut self) -> Result<(), VdfsError> {
        self.sb.update_checksum();
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        unsafe {
            core::ptr::write_unaligned(block_buf.as_mut_ptr() as *mut VdfsSuperblock, self.sb);
        }
        write_fs_block(&mut self.dev, 1, &block_buf)
    }

    /// Allocate a contiguous extent of `count` free data blocks from bitmap.
    pub fn alloc_blocks(&mut self, count: usize) -> Result<VdfsExtent, VdfsError> {
        let extent = alloc_blocks(&mut self.dev, &mut self.sb, count)?;
        self.sync_superblock()?;
        unsafe {
            VDFS_FREE_BLOCKS = self.sb.free_blocks;
        }
        Ok(extent)
    }

    /// Free a previously allocated extent of data blocks.
    pub fn free_blocks(&mut self, extent: VdfsExtent) -> Result<(), VdfsError> {
        free_blocks(&mut self.dev, &mut self.sb, extent)?;
        self.sync_superblock()?;
        unsafe {
            VDFS_FREE_BLOCKS = self.sb.free_blocks;
        }
        Ok(())
    }

    /// Read an inode from the on-disk inode table.
    pub fn read_inode(&mut self, ino: u32) -> Result<VdfsInode, VdfsError> {
        if ino == 0 || ino > self.sb.inode_count {
            return Err(VdfsError::InvalidInode);
        }

        let inode_idx = (ino - 1) as usize;
        let block_offset = inode_idx / INODES_PER_BLOCK;
        let entry_offset = inode_idx % INODES_PER_BLOCK;

        let block_no = self.sb.inode_table_start + block_offset as u64;
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

        let inode_ptr = block_buf.as_ptr() as *const VdfsInode;
        let inode = unsafe { core::ptr::read_unaligned(inode_ptr.add(entry_offset)) };
        Ok(inode)
    }

    /// Write an inode back to the on-disk inode table with updated checksum.
    pub fn write_inode(&mut self, inode: &VdfsInode) -> Result<(), VdfsError> {
        if inode.ino == 0 || inode.ino > self.sb.inode_count {
            return Err(VdfsError::InvalidInode);
        }

        let mut in_mem_inode = *inode;
        in_mem_inode.update_checksum();

        let inode_idx = (inode.ino - 1) as usize;
        let block_offset = inode_idx / INODES_PER_BLOCK;
        let entry_offset = inode_idx % INODES_PER_BLOCK;

        let block_no = self.sb.inode_table_start + block_offset as u64;
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

        let inode_ptr = block_buf.as_mut_ptr() as *mut VdfsInode;
        unsafe {
            core::ptr::write_unaligned(inode_ptr.add(entry_offset), in_mem_inode);
        }
        write_fs_block(&mut self.dev, block_no, &block_buf)?;
        Ok(())
    }

    /// Allocate a new inode in the inode table.
    pub fn alloc_inode(
        &mut self,
        file_type: u16,
        permissions: u16,
        owner_id: u32,
    ) -> Result<VdfsInode, VdfsError> {
        if self.sb.free_inodes == 0 {
            return Err(VdfsError::NoFreeInodes);
        }

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        for b in 0..self.sb.inode_table_blocks {
            let block_no = self.sb.inode_table_start + b as u64;
            read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

            let inode_ptr = block_buf.as_mut_ptr() as *mut VdfsInode;
            for i in 0..INODES_PER_BLOCK {
                let curr_inode = unsafe { core::ptr::read_unaligned(inode_ptr.add(i)) };
                if curr_inode.file_type == INODE_TYPE_FREE {
                    let new_ino = (b as usize * INODES_PER_BLOCK + i + 1) as u32;
                    let mut new_inode = VdfsInode::empty();
                    new_inode.ino = new_ino;
                    new_inode.file_type = file_type;
                    new_inode.permissions = permissions;
                    new_inode.owner_id = owner_id;
                    new_inode.link_count = 1;
                    new_inode.update_checksum();

                    unsafe {
                        core::ptr::write_unaligned(inode_ptr.add(i), new_inode);
                    }
                    write_fs_block(&mut self.dev, block_no, &block_buf)?;

                    self.sb.free_inodes = self
                        .sb
                        .free_inodes
                        .checked_sub(1)
                        .ok_or(VdfsError::CorruptedMetadata)?;
                    self.sync_superblock()?;
                    unsafe {
                        VDFS_FREE_INODES = self.sb.free_inodes;
                    }

                    return Ok(new_inode);
                }
            }
        }

        Err(VdfsError::NoFreeInodes)
    }

    /// Free an inode and return its number to the free pool.
    pub fn free_inode(&mut self, ino: u32) -> Result<(), VdfsError> {
        if ino <= 1 || ino > self.sb.inode_count {
            return Err(VdfsError::InvalidInode);
        }

        let mut inode = self.read_inode(ino)?;
        // Release any allocated data extents
        for extent in &inode.direct_extents {
            if extent.block_count > 0 {
                self.free_blocks(*extent)?;
            }
        }

        inode.file_type = INODE_TYPE_FREE;
        inode.size_bytes = 0;
        inode.blocks_allocated = 0;
        inode.direct_extents = [VdfsExtent::default(); 8];
        self.write_inode(&inode)?;

        self.sb.free_inodes = self
            .sb
            .free_inodes
            .checked_add(1)
            .filter(|free| *free <= self.sb.inode_count)
            .ok_or(VdfsError::CorruptedMetadata)?;
        self.sync_superblock()?;
        unsafe {
            VDFS_FREE_INODES = self.sb.free_inodes;
        }

        Ok(())
    }

    /// Lookup a direct child name in a directory inode, returning the child's inode number.
    pub fn lookup(&mut self, dir_ino: u32, name: &str) -> Result<u32, VdfsError> {
        let dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.file_type != INODE_TYPE_DIR {
            return Err(VdfsError::NotADirectory);
        }

        let name_bytes = name.as_bytes();
        if name_bytes.len() > VDFS_NAME_MAX {
            return Err(VdfsError::NameTooLong);
        }

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        for extent in &dir_inode.direct_extents {
            if extent.block_count == 0 {
                continue;
            }
            for b in 0..extent.block_count {
                let block_no = extent.block_start as u64 + b as u64;
                read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

                let dirent_ptr = block_buf.as_ptr() as *const VdfsDirEntry;
                for i in 0..DIRENTS_PER_BLOCK {
                    let entry = unsafe { core::ptr::read_unaligned(dirent_ptr.add(i)) };
                    if entry.ino != 0
                        && (entry.name_len == 0 || entry.name_len as usize > VDFS_NAME_MAX)
                    {
                        return Err(VdfsError::CorruptedMetadata);
                    }
                    if entry.ino != 0
                        && entry.name_len as usize == name_bytes.len()
                        && &entry.name[..entry.name_len as usize] == name_bytes
                    {
                        return Ok(entry.ino);
                    }
                }
            }
        }

        Err(VdfsError::FileNotFound)
    }

    /// Resolve an absolute or relative hierarchical path (e.g. `/usrs/guest/file.txt`) to an inode number.
    pub fn lookup_path(&mut self, path: &str) -> Result<u32, VdfsError> {
        let clean = path.trim();
        if clean.is_empty() || clean == "/" {
            return Ok(self.sb.root_inode);
        }

        let mut curr_ino = self.sb.root_inode;
        for component in PathComponents::new(clean) {
            curr_ino = self.lookup(curr_ino, component)?;
        }

        Ok(curr_ino)
    }

    /// Resolve parent directory inode and target basename from a path.
    pub fn resolve_parent_and_base<'b>(
        &mut self,
        path: &'b str,
    ) -> Result<(u32, &'b str), VdfsError> {
        let (parent_opt, base) = split_path(path);
        if base.is_empty() {
            return Err(VdfsError::FileNotFound);
        }
        let parent_ino = match parent_opt {
            Some(p) => self.lookup_path(p)?,
            None => self.sb.root_inode,
        };
        Ok((parent_ino, base))
    }

    /// Add a directory entry to a directory inode.
    pub fn add_dir_entry(
        &mut self,
        dir_ino: u32,
        target_ino: u32,
        entry_type: u8,
        name_bytes: &[u8],
    ) -> Result<(), VdfsError> {
        let dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.file_type != INODE_TYPE_DIR {
            return Err(VdfsError::NotADirectory);
        }

        if name_bytes.is_empty() || name_bytes.len() > VDFS_NAME_MAX {
            return Err(VdfsError::NameTooLong);
        }

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        for extent in &dir_inode.direct_extents {
            if extent.block_count == 0 {
                continue;
            }
            for b in 0..extent.block_count {
                let block_no = extent.block_start as u64 + b as u64;
                read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

                let dirent_ptr = block_buf.as_mut_ptr() as *mut VdfsDirEntry;
                for i in 0..DIRENTS_PER_BLOCK {
                    let entry = unsafe { core::ptr::read_unaligned(dirent_ptr.add(i)) };
                    if entry.ino == 0 {
                        if let Some(new_entry) =
                            VdfsDirEntry::new(target_ino, entry_type, name_bytes)
                        {
                            unsafe {
                                core::ptr::write_unaligned(dirent_ptr.add(i), new_entry);
                            }
                            write_fs_block(&mut self.dev, block_no, &block_buf)?;
                            return Ok(());
                        }
                    }
                }
            }
        }

        Err(VdfsError::DirectoryFull)
    }

    /// Remove a directory entry from a directory inode by name, returning the removed inode.
    pub fn remove_dir_entry(&mut self, dir_ino: u32, name: &str) -> Result<u32, VdfsError> {
        let dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.file_type != INODE_TYPE_DIR {
            return Err(VdfsError::NotADirectory);
        }

        let name_bytes = name.as_bytes();
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];

        for extent in &dir_inode.direct_extents {
            if extent.block_count == 0 {
                continue;
            }
            for b in 0..extent.block_count {
                let block_no = extent.block_start as u64 + b as u64;
                read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

                let dirent_ptr = block_buf.as_mut_ptr() as *mut VdfsDirEntry;
                for i in 0..DIRENTS_PER_BLOCK {
                    let entry = unsafe { core::ptr::read_unaligned(dirent_ptr.add(i)) };
                    if entry.ino != 0
                        && (entry.name_len == 0 || entry.name_len as usize > VDFS_NAME_MAX)
                    {
                        return Err(VdfsError::CorruptedMetadata);
                    }
                    if entry.ino != 0
                        && entry.name_len as usize == name_bytes.len()
                        && &entry.name[..entry.name_len as usize] == name_bytes
                    {
                        let removed_ino = entry.ino;
                        unsafe {
                            core::ptr::write_unaligned(dirent_ptr.add(i), VdfsDirEntry::empty());
                        }
                        write_fs_block(&mut self.dev, block_no, &block_buf)?;
                        return Ok(removed_ino);
                    }
                }
            }
        }

        Err(VdfsError::FileNotFound)
    }

    /// Create a new file under a directory.
    pub fn create_file(&mut self, dir_ino: u32, name: &str) -> Result<u32, VdfsError> {
        match self.lookup(dir_ino, name) {
            Ok(_) => return Err(VdfsError::FileAlreadyExists),
            Err(VdfsError::FileNotFound) => {}
            Err(error) => return Err(error),
        }
        if !is_valid_component(name) {
            return Err(VdfsError::NameTooLong);
        }

        let new_inode = self.alloc_inode(INODE_TYPE_FILE, 0o644, 0)?;
        if let Err(error) = self.add_dir_entry(
            dir_ino,
            new_inode.ino,
            INODE_TYPE_FILE as u8,
            name.as_bytes(),
        ) {
            let _ = self.free_inode(new_inode.ino);
            return Err(error);
        }
        Ok(new_inode.ino)
    }

    /// Create a new file given a full or relative path.
    pub fn create_file_path(&mut self, path: &str) -> Result<u32, VdfsError> {
        let (parent_ino, base) = self.resolve_parent_and_base(path)?;
        self.create_file(parent_ino, base)
    }

    /// Create a new directory under a parent directory.
    pub fn mkdir(&mut self, parent_ino: u32, name: &str) -> Result<u32, VdfsError> {
        if self.lookup(parent_ino, name).is_ok() {
            return Err(VdfsError::FileAlreadyExists);
        }
        if !is_valid_component(name) {
            return Err(VdfsError::NameTooLong);
        }

        let extent = self.alloc_blocks(1)?;
        let mut new_dir_inode = match self.alloc_inode(INODE_TYPE_DIR, 0o755, 0) {
            Ok(inode) => inode,
            Err(error) => {
                let _ = self.free_blocks(extent);
                return Err(error);
            }
        };

        new_dir_inode.direct_extents[0] = extent;
        new_dir_inode.blocks_allocated = 1;
        new_dir_inode.size_bytes = VDFS_BLOCK_SIZE as u64;
        new_dir_inode.link_count = 2;
        self.write_inode(&new_dir_inode)?;

        // Initialize "." and ".."
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        let dirent_ptr = block_buf.as_mut_ptr() as *mut VdfsDirEntry;
        unsafe {
            if let Some(dot) = VdfsDirEntry::new(new_dir_inode.ino, INODE_TYPE_DIR as u8, b".") {
                core::ptr::write_unaligned(dirent_ptr.add(0), dot);
            }
            if let Some(dotdot) = VdfsDirEntry::new(parent_ino, INODE_TYPE_DIR as u8, b"..") {
                core::ptr::write_unaligned(dirent_ptr.add(1), dotdot);
            }
        }
        write_fs_block(&mut self.dev, extent.block_start as u64, &block_buf)?;

        if let Err(error) = self.add_dir_entry(
            parent_ino,
            new_dir_inode.ino,
            INODE_TYPE_DIR as u8,
            name.as_bytes(),
        ) {
            let _ = self.free_inode(new_dir_inode.ino);
            return Err(error);
        }
        Ok(new_dir_inode.ino)
    }

    /// Create a directory given a full path.
    pub fn mkdir_path(&mut self, path: &str) -> Result<u32, VdfsError> {
        let (parent_ino, base) = self.resolve_parent_and_base(path)?;
        self.mkdir(parent_ino, base)
    }

    /// Check if a directory is empty (contains only `.` and `..`).
    pub fn is_dir_empty(&mut self, dir_ino: u32) -> Result<bool, VdfsError> {
        let mut count = 0;
        self.for_each_entry(dir_ino, |entry| {
            let name = entry.name_bytes();
            if name != b"." && name != b".." {
                count += 1;
            }
        })?;
        Ok(count == 0)
    }

    /// Remove a file or empty directory given its path.
    pub fn remove_path(&mut self, path: &str) -> Result<(), VdfsError> {
        let (parent_ino, base) = self.resolve_parent_and_base(path)?;
        let target_ino = self.lookup(parent_ino, base)?;

        let target_inode = self.read_inode(target_ino)?;
        if target_inode.file_type == INODE_TYPE_DIR && !self.is_dir_empty(target_ino)? {
            return Err(VdfsError::DirectoryNotEmpty);
        }

        self.remove_dir_entry(parent_ino, base)?;
        self.free_inode(target_ino)?;
        Ok(())
    }

    /// Ensure the file has at least `needed_blocks` allocated across its direct extents.
    fn ensure_file_capacity(
        &mut self,
        inode: &mut VdfsInode,
        needed_blocks: usize,
    ) -> Result<(), VdfsError> {
        let curr_blocks = inode.total_extent_blocks();
        if needed_blocks <= curr_blocks {
            return Ok(());
        }
        // V1 has eight direct extents; this implementation allocates each in runs ≤64 blocks.
        if needed_blocks > 8 * 64 {
            return Err(VdfsError::OutOfBounds);
        }

        let mut to_alloc = needed_blocks - curr_blocks;
        let mut newly_allocated = [VdfsExtent::default(); 8];
        let mut allocated_count = 0usize;
        let rollback = |this: &mut Self, extents: &[VdfsExtent; 8], count: usize| {
            for extent in extents[..count].iter().rev() {
                let _ = this.free_blocks(*extent);
            }
        };
        while to_alloc > 0 {
            let chunk = to_alloc.min(64);
            let extent = match self.alloc_blocks(chunk) {
                Ok(extent) => extent,
                Err(error) => {
                    rollback(self, &newly_allocated, allocated_count);
                    return Err(error);
                }
            };

            let zero_buf = [0u8; VDFS_BLOCK_SIZE];
            for b in 0..extent.block_count {
                if let Err(error) = write_fs_block(
                    &mut self.dev,
                    extent.block_start as u64 + b as u64,
                    &zero_buf,
                ) {
                    let _ = self.free_blocks(extent);
                    rollback(self, &newly_allocated, allocated_count);
                    return Err(error);
                }
            }

            newly_allocated[allocated_count] = extent;
            allocated_count += 1;

            let adjacent = inode
                .direct_extents
                .iter()
                .enumerate()
                .filter(|(_, ext)| ext.block_count != 0)
                .last()
                .and_then(|(idx, ext)| {
                    (ext.block_start.checked_add(ext.block_count) == Some(extent.block_start))
                        .then_some(idx)
                });
            let slot_idx = adjacent.or_else(|| {
                inode
                    .direct_extents
                    .iter()
                    .position(|ext| ext.block_count == 0)
            });
            let Some(slot_idx) = slot_idx else {
                let _ = self.free_blocks(extent);
                rollback(self, &newly_allocated, allocated_count - 1);
                return Err(VdfsError::NoFreeSpace);
            };
            let updated_extent = if adjacent.is_some() {
                match inode.direct_extents[slot_idx]
                    .block_count
                    .checked_add(extent.block_count)
                {
                    Some(count) => VdfsExtent {
                        block_start: inode.direct_extents[slot_idx].block_start,
                        block_count: count,
                    },
                    None => {
                        let _ = self.free_blocks(extent);
                        rollback(self, &newly_allocated, allocated_count - 1);
                        return Err(VdfsError::OutOfBounds);
                    }
                }
            } else {
                extent
            };
            inode.direct_extents[slot_idx] = updated_extent;
            inode.blocks_allocated = match inode
                .blocks_allocated
                .checked_add(extent.block_count as u64)
            {
                Some(blocks) => blocks,
                None => {
                    rollback(self, &newly_allocated, allocated_count);
                    return Err(VdfsError::OutOfBounds);
                }
            };
            to_alloc -= extent.block_count as usize;
        }

        Ok(())
    }

    fn zero_inode_range(
        &mut self,
        inode: &VdfsInode,
        start: u64,
        end: u64,
    ) -> Result<(), VdfsError> {
        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        let mut pos = start;
        while pos < end {
            let logical = usize::try_from(pos / VDFS_BLOCK_SIZE as u64)
                .map_err(|_| VdfsError::OutOfBounds)?;
            let in_block = (pos % VDFS_BLOCK_SIZE as u64) as usize;
            let count = usize::try_from((end - pos).min((VDFS_BLOCK_SIZE - in_block) as u64))
                .map_err(|_| VdfsError::OutOfBounds)?;
            let physical = inode
                .map_logical_block(logical)
                .ok_or(VdfsError::OutOfBounds)?;
            read_fs_block(&mut self.dev, physical, &mut block_buf)?;
            block_buf[in_block..in_block + count].fill(0);
            write_fs_block(&mut self.dev, physical, &block_buf)?;
            pos = pos
                .checked_add(count as u64)
                .ok_or(VdfsError::OutOfBounds)?;
        }
        Ok(())
    }

    /// Truncate or expand a file to `new_size` bytes.
    pub fn truncate_file(&mut self, ino: u32, new_size: u64) -> Result<(), VdfsError> {
        let mut inode = self.read_inode(ino)?;
        if inode.file_type != INODE_TYPE_FILE {
            return Err(VdfsError::NotAFile);
        }

        let needed_blocks = if new_size == 0 {
            0
        } else {
            new_size.div_ceil(VDFS_BLOCK_SIZE as u64) as usize
        };

        let curr_blocks = inode.total_extent_blocks();
        if needed_blocks > curr_blocks {
            self.ensure_file_capacity(&mut inode, needed_blocks)?;
        } else if needed_blocks < curr_blocks {
            let mut blocks_to_keep = needed_blocks;
            for extent in inode.direct_extents.iter_mut() {
                let count = extent.block_count as usize;
                if count == 0 {
                    continue;
                }
                if blocks_to_keep >= count {
                    blocks_to_keep -= count;
                } else if blocks_to_keep > 0 {
                    let keep_count = blocks_to_keep as u32;
                    let free_count = extent.block_count - keep_count;
                    let free_start = extent.block_start + keep_count;
                    self.free_blocks(VdfsExtent {
                        block_start: free_start,
                        block_count: free_count,
                    })?;
                    extent.block_count = keep_count;
                    blocks_to_keep = 0;
                } else {
                    let free_ext = *extent;
                    *extent = VdfsExtent::default();
                    self.free_blocks(free_ext)?;
                }
            }
            inode.blocks_allocated = needed_blocks as u64;
        }

        if new_size > inode.size_bytes {
            self.zero_inode_range(&inode, inode.size_bytes, new_size)?;
        }

        inode.size_bytes = new_size;
        inode.modified_at = crate::vdba::timer::now_ms();
        self.write_inode(&inode)?;
        Ok(())
    }

    /// Write data to a file starting at a specific byte offset.
    pub fn write_file_offset(
        &mut self,
        ino: u32,
        offset: u64,
        data: &[u8],
    ) -> Result<usize, VdfsError> {
        if data.is_empty() {
            return Ok(0);
        }

        let mut inode = self.read_inode(ino)?;
        if inode.file_type != INODE_TYPE_FILE {
            return Err(VdfsError::NotAFile);
        }

        let end_offset = offset
            .checked_add(data.len() as u64)
            .ok_or(VdfsError::OutOfBounds)?;
        let needed_blocks = if end_offset == 0 {
            0
        } else {
            end_offset.div_ceil(VDFS_BLOCK_SIZE as u64) as usize
        };

        self.ensure_file_capacity(&mut inode, needed_blocks)?;

        if offset > inode.size_bytes {
            self.zero_inode_range(&inode, inode.size_bytes, offset)?;
        }

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        let mut bytes_written = 0usize;
        let mut curr_offset = offset;

        while bytes_written < data.len() {
            let logical_blk = (curr_offset / VDFS_BLOCK_SIZE as u64) as usize;
            let offset_in_blk = (curr_offset % VDFS_BLOCK_SIZE as u64) as usize;
            let chunk_len = (data.len() - bytes_written).min(VDFS_BLOCK_SIZE - offset_in_blk);

            let phys_block = inode
                .map_logical_block(logical_blk)
                .ok_or(VdfsError::NoFreeSpace)?;

            if chunk_len < VDFS_BLOCK_SIZE {
                read_fs_block(&mut self.dev, phys_block, &mut block_buf)?;
            } else {
                block_buf.fill(0);
            }

            block_buf[offset_in_blk..offset_in_blk + chunk_len]
                .copy_from_slice(&data[bytes_written..bytes_written + chunk_len]);
            write_fs_block(&mut self.dev, phys_block, &block_buf)?;

            bytes_written += chunk_len;
            curr_offset += chunk_len as u64;
        }

        if end_offset > inode.size_bytes {
            inode.size_bytes = end_offset;
        }
        inode.modified_at = crate::vdba::timer::now_ms();
        self.write_inode(&inode)?;

        Ok(bytes_written)
    }

    /// Write contiguous data to a file starting from offset 0 (replacing contents).
    pub fn write_file(&mut self, ino: u32, data: &[u8]) -> Result<(), VdfsError> {
        self.truncate_file(ino, 0)?;
        if !data.is_empty() {
            self.write_file_offset(ino, 0, data)?;
        }
        Ok(())
    }

    /// Read data from a file into a buffer starting from offset 0.
    pub fn read_file(&mut self, ino: u32, buf: &mut [u8]) -> Result<usize, VdfsError> {
        self.read_file_offset(ino, 0, buf)
    }

    /// Read data from a file starting at a specific byte offset.
    pub fn read_file_offset(
        &mut self,
        ino: u32,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, VdfsError> {
        let inode = self.read_inode(ino)?;
        if inode.file_type != INODE_TYPE_FILE {
            return Err(VdfsError::NotAFile);
        }

        let file_size = inode.size_bytes;
        if offset >= file_size || buf.is_empty() {
            return Ok(0);
        }

        let available = (file_size - offset) as usize;
        let to_read = available.min(buf.len());

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        let mut bytes_read = 0usize;
        let mut curr_offset = offset;

        while bytes_read < to_read {
            let logical_blk = (curr_offset / VDFS_BLOCK_SIZE as u64) as usize;
            let offset_in_blk = (curr_offset % VDFS_BLOCK_SIZE as u64) as usize;
            let chunk_len = (to_read - bytes_read).min(VDFS_BLOCK_SIZE - offset_in_blk);

            let phys_block = inode
                .map_logical_block(logical_blk)
                .ok_or(VdfsError::OutOfBounds)?;

            read_fs_block(&mut self.dev, phys_block, &mut block_buf)?;

            buf[bytes_read..bytes_read + chunk_len]
                .copy_from_slice(&block_buf[offset_in_blk..offset_in_blk + chunk_len]);

            bytes_read += chunk_len;
            curr_offset += chunk_len as u64;
        }

        Ok(bytes_read)
    }

    /// Read the `index`-th active directory entry from directory `dir_ino`.
    pub fn read_dir_entry(
        &mut self,
        dir_ino: u32,
        target_index: usize,
    ) -> Result<Option<VdfsDirEntry>, VdfsError> {
        let dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.file_type != INODE_TYPE_DIR {
            return Err(VdfsError::NotADirectory);
        }

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        let mut curr_index = 0usize;

        for extent in &dir_inode.direct_extents {
            if extent.block_count == 0 {
                continue;
            }
            for b in 0..extent.block_count {
                let block_no = extent.block_start as u64 + b as u64;
                read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

                let dirent_ptr = block_buf.as_ptr() as *const VdfsDirEntry;
                for i in 0..DIRENTS_PER_BLOCK {
                    let entry = unsafe { core::ptr::read_unaligned(dirent_ptr.add(i)) };
                    if entry.ino != 0 {
                        if curr_index == target_index {
                            return Ok(Some(entry));
                        }
                        curr_index += 1;
                    }
                }
            }
        }

        Ok(None)
    }

    /// Change inode permissions mode bits.
    pub fn chmod(&mut self, ino: u32, mode: u16) -> Result<(), VdfsError> {
        let mut inode = self.read_inode(ino)?;
        inode.permissions = mode;
        inode.modified_at = crate::vdba::timer::now_ms();
        self.write_inode(&inode)
    }

    /// Change inode owner and group IDs.
    pub fn chown(&mut self, ino: u32, owner: u32, group: u32) -> Result<(), VdfsError> {
        let mut inode = self.read_inode(ino)?;
        inode.owner_id = owner;
        inode.group_id = group;
        inode.modified_at = crate::vdba::timer::now_ms();
        self.write_inode(&inode)
    }

    /// Iterate over directory entries in a directory inode.
    pub fn for_each_entry<F>(&mut self, dir_ino: u32, mut f: F) -> Result<(), VdfsError>
    where
        F: FnMut(&VdfsDirEntry),
    {
        let dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.file_type != INODE_TYPE_DIR {
            return Err(VdfsError::NotADirectory);
        }

        let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
        for extent in &dir_inode.direct_extents {
            if extent.block_count == 0 {
                continue;
            }
            for b in 0..extent.block_count {
                let block_no = extent.block_start as u64 + b as u64;
                read_fs_block(&mut self.dev, block_no, &mut block_buf)?;

                let dirent_ptr = block_buf.as_ptr() as *const VdfsDirEntry;
                for i in 0..DIRENTS_PER_BLOCK {
                    let entry = unsafe { core::ptr::read_unaligned(dirent_ptr.add(i)) };
                    if entry.ino != 0 {
                        f(&entry);
                    }
                }
            }
        }

        Ok(())
    }

    /// Iterate over directory entries given a path.
    pub fn for_each_path_entry<F>(&mut self, path: &str, f: F) -> Result<(), VdfsError>
    where
        F: FnMut(&VdfsDirEntry),
    {
        let dir_ino = self.lookup_path(path)?;
        self.for_each_entry(dir_ino, f)
    }
}

/// Run runtime on-disk self-tests and persistence verification.
pub fn run_selftests<D: BlockDevice + ?Sized>(dev: &mut D) {
    tests::run_selftests(dev);
}
