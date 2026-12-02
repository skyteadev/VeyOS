//! VDFS Persistent Allocation Bitmap Management.
//!
//! Tracks allocated and free data blocks persistently on storage.

use crate::block::{BlockDevice, BlockError};
use crate::vdfs::object::VdfsExtent;
use crate::vdfs::superblock::{VdfsSuperblock, VDFS_BLOCK_SIZE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VdfsError {
    InvalidSuperblock,
    DiskTooSmall,
    IoError(BlockError),
    NoFreeSpace,
    NoFreeInodes,
    FileNotFound,
    FileAlreadyExists,
    NotADirectory,
    NotAFile,
    NameTooLong,
    DirectoryFull,
    InvalidInode,
    NoMemory,
    BufferTooSmall,
    OutOfBounds,
    DirectoryNotEmpty,
    CorruptedMetadata,
    /// The clean-shutdown marker was not present; v1 has no replay protocol.
    RecoveryRequired,
}

impl From<BlockError> for VdfsError {
    fn from(e: BlockError) -> Self {
        match e {
            BlockError::NoSpace => VdfsError::NoFreeSpace,
            BlockError::NoMemory => VdfsError::NoMemory,
            other => VdfsError::IoError(other),
        }
    }
}

#[inline]
pub fn sectors_per_block<D: BlockDevice + ?Sized>(dev: &D) -> usize {
    let size = dev.block_size();
    if size == 0 || VDFS_BLOCK_SIZE % size != 0 {
        return 0;
    }
    VDFS_BLOCK_SIZE / size
}

fn checked_device_range<D: BlockDevice + ?Sized>(
    dev: &D,
    block_no: u64,
) -> Result<usize, VdfsError> {
    let spb = sectors_per_block(dev);
    if spb == 0 {
        return Err(VdfsError::InvalidSuperblock);
    }
    let end = block_no
        .checked_add(1)
        .and_then(|v| v.checked_mul(spb as u64))
        .ok_or(VdfsError::OutOfBounds)?;
    if end > dev.block_count() {
        return Err(VdfsError::OutOfBounds);
    }
    Ok(spb)
}

pub fn read_fs_block<D: BlockDevice + ?Sized>(
    dev: &mut D,
    block_no: u64,
    buf: &mut [u8; VDFS_BLOCK_SIZE],
) -> Result<(), VdfsError> {
    let spb = checked_device_range(dev, block_no)?;
    let lba = block_no
        .checked_mul(spb as u64)
        .ok_or(BlockError::InvalidLba)?;
    dev.read_blocks(lba, spb, buf)?;
    Ok(())
}

pub fn write_fs_block<D: BlockDevice + ?Sized>(
    dev: &mut D,
    block_no: u64,
    buf: &[u8; VDFS_BLOCK_SIZE],
) -> Result<(), VdfsError> {
    let spb = checked_device_range(dev, block_no)?;
    let lba = block_no
        .checked_mul(spb as u64)
        .ok_or(BlockError::InvalidLba)?;
    dev.write_blocks(lba, spb, buf)?;
    Ok(())
}

/// Allocate a contiguous run of `count` blocks from the on-disk allocation bitmap.
pub fn alloc_blocks<D: BlockDevice + ?Sized>(
    dev: &mut D,
    sb: &mut VdfsSuperblock,
    count: usize,
) -> Result<VdfsExtent, VdfsError> {
    if count == 0 || count > u32::MAX as usize || (count as u64) > sb.free_blocks {
        return Err(VdfsError::NoFreeSpace);
    }

    let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
    let total_blocks = usize::try_from(sb.total_blocks).map_err(|_| VdfsError::OutOfBounds)?;
    let spb = sectors_per_block(dev);
    if spb == 0 {
        return Err(VdfsError::InvalidSuperblock);
    }

    if total_blocks as u64 > dev.block_count() / spb as u64 {
        return Err(VdfsError::OutOfBounds);
    }

    for b_idx in 0..sb.free_bitmap_blocks as usize {
        let bitmap_block_no = sb
            .free_bitmap_start
            .checked_add(b_idx as u64)
            .ok_or(VdfsError::OutOfBounds)?;
        read_fs_block(dev, bitmap_block_no, &mut block_buf)?;

        let bits_in_block = VDFS_BLOCK_SIZE * 8;
        let block_base_bit = b_idx * bits_in_block;

        let mut run_start_bit = None;
        let mut run_len = 0;

        for bit in 0..bits_in_block {
            let global_block_no = block_base_bit + bit;
            if global_block_no >= total_blocks {
                break;
            }
            if global_block_no < sb.data_region_start as usize {
                continue;
            }

            let byte_idx = bit / 8;
            let bit_idx = bit % 8;
            let is_used = (block_buf[byte_idx] & (1 << bit_idx)) != 0;

            if !is_used {
                if run_start_bit.is_none() {
                    run_start_bit = Some(bit);
                    run_len = 1;
                } else {
                    run_len += 1;
                }

                if run_len == count {
                    let start_bit = run_start_bit.unwrap();
                    let start_block = block_base_bit + start_bit;

                    // Mark bits as used
                    for i in 0..count {
                        let curr_bit = start_bit + i;
                        block_buf[curr_bit / 8] |= 1 << (curr_bit % 8);
                    }
                    write_fs_block(dev, bitmap_block_no, &block_buf)?;

                    sb.free_blocks = sb
                        .free_blocks
                        .checked_sub(count as u64)
                        .ok_or(VdfsError::CorruptedMetadata)?;
                    return Ok(VdfsExtent {
                        block_start: start_block as u32,
                        block_count: count as u32,
                    });
                }
            } else {
                run_start_bit = None;
                run_len = 0;
            }
        }
    }

    Err(VdfsError::NoFreeSpace)
}

/// Free a previously allocated extent of blocks in the on-disk allocation bitmap.
pub fn free_blocks<D: BlockDevice + ?Sized>(
    dev: &mut D,
    sb: &mut VdfsSuperblock,
    extent: VdfsExtent,
) -> Result<(), VdfsError> {
    if extent.block_count == 0 {
        return Ok(());
    }

    let start_block = extent.block_start as usize;
    let count = extent.block_count as usize;
    let total_blocks = usize::try_from(sb.total_blocks).map_err(|_| VdfsError::OutOfBounds)?;

    if start_block < sb.data_region_start as usize
        || start_block
            .checked_add(count)
            .is_none_or(|end| end > total_blocks)
    {
        return Err(VdfsError::OutOfBounds);
    }
    if sb
        .free_blocks
        .checked_add(count as u64)
        .is_none_or(|free| free > sb.total_blocks)
    {
        return Err(VdfsError::CorruptedMetadata);
    }

    let mut block_buf = [0u8; VDFS_BLOCK_SIZE];
    let bits_in_block = VDFS_BLOCK_SIZE * 8;

    let mut to_free = 0u64;
    // Preflight the whole extent so a duplicate free cannot partially mutate the bitmap.
    for i in 0..count {
        let global_block = start_block + i;
        let b_idx = global_block / bits_in_block;
        if b_idx >= sb.free_bitmap_blocks as usize {
            return Err(VdfsError::OutOfBounds);
        }
        let bit = global_block % bits_in_block;
        let bitmap_block_no = sb
            .free_bitmap_start
            .checked_add(b_idx as u64)
            .ok_or(VdfsError::OutOfBounds)?;
        read_fs_block(dev, bitmap_block_no, &mut block_buf)?;
        if block_buf[bit / 8] & (1 << (bit % 8)) == 0 {
            return Err(VdfsError::CorruptedMetadata);
        }
    }

    for i in 0..count {
        let global_block = start_block + i;
        let b_idx = global_block / bits_in_block;
        let bit = global_block % bits_in_block;

        if b_idx >= sb.free_bitmap_blocks as usize {
            return Err(VdfsError::OutOfBounds);
        }

        let bitmap_block_no = sb.free_bitmap_start + b_idx as u64;
        read_fs_block(dev, bitmap_block_no, &mut block_buf)?;

        let byte_idx = bit / 8;
        let bit_idx = bit % 8;
        block_buf[byte_idx] &= !(1 << bit_idx);

        write_fs_block(dev, bitmap_block_no, &block_buf)?;
        to_free = to_free.checked_add(1).ok_or(VdfsError::OutOfBounds)?;
    }

    sb.free_blocks = sb
        .free_blocks
        .checked_add(to_free)
        .filter(|v| *v <= sb.total_blocks)
        .ok_or(VdfsError::CorruptedMetadata)?;
    Ok(())
}
