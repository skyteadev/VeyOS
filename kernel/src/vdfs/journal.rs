//! VDFS v2 bounded redo journal.
//!
//! The journal stores whole 4 KiB after-images. Records and payloads are
//! flushed before a checksummed commit block; home locations are changed only
//! after that commit flush. A checkpoint is written to alternating copies
//! after home blocks are flushed. Replaying after-images is idempotent.
//!
//! This module assumes `BlockDevice::flush` orders all earlier writes and
//! reports durable completion. It does not assume 4 KiB writes are atomic:
//! torn committed records are rejected by checksums, while a valid commit
//! remains available until the home blocks and checkpoint are durable.

use alloc::vec::Vec;

use crate::block::{BlockDevice, BlockError};
use crate::vdfs::superblock::{crc32, VDFS_BLOCK_SIZE};

pub const JOURNAL_VERSION: u32 = 1;
pub const JOURNAL_BLOCKS: u32 = 64;
pub const JOURNAL_MAX_RECORDS: usize = (JOURNAL_BLOCKS as usize - 4) / 2;

const HEADER_MAGIC: &[u8; 4] = b"VJH2";
const RECORD_MAGIC: &[u8; 4] = b"VJR2";
const COMMIT_MAGIC: &[u8; 4] = b"VJC2";
const CHECKPOINT_MAGIC: &[u8; 4] = b"VJP2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalConfig {
    pub start: u64,
    pub blocks: u32,
    pub total_blocks: u64,
    pub data_start: u64,
}

impl JournalConfig {
    pub fn validate(self) -> Result<(), BlockError> {
        let end = self
            .start
            .checked_add(self.blocks as u64)
            .ok_or(BlockError::OutOfBounds)?;
        if self.blocks < 8
            || self.blocks > JOURNAL_BLOCKS
            || end > self.total_blocks
            || self.data_start < end
            || self.data_start >= self.total_blocks
        {
            return Err(BlockError::OutOfBounds);
        }
        Ok(())
    }

    pub const fn max_records(self) -> usize {
        (self.blocks as usize - 4) / 2
    }
}

#[derive(Clone)]
struct Update {
    block: u64,
    bytes: [u8; VDFS_BLOCK_SIZE],
}

/// Block-device adapter that stages writes and commits them through a redo log.
/// A transaction is opened by the filesystem after recovery and committed by
/// `flush`; dropping the adapter with pending changes discards volatile state.
pub struct JournaledDevice<'a, D: BlockDevice + ?Sized> {
    pub inner: &'a mut D,
    config: Option<JournalConfig>,
    pending: Vec<Update>,
    active: bool,
    poisoned: bool,
    sequence: u64,
    sectors_per_fs_block: usize,
    #[cfg(feature = "m18-vdfs-journal-test")]
    abort_after_durable_commit: bool,
}

impl<'a, D: BlockDevice + ?Sized> JournaledDevice<'a, D> {
    pub fn new(inner: &'a mut D, config: Option<JournalConfig>) -> Result<Self, BlockError> {
        let sector_size = inner.block_size();
        if sector_size == 0 || VDFS_BLOCK_SIZE % sector_size != 0 {
            return Err(BlockError::Unsupported);
        }
        if let Some(cfg) = config {
            cfg.validate()?;
        }
        Ok(Self {
            inner,
            config,
            pending: Vec::new(),
            active: false,
            poisoned: false,
            sequence: 1,
            sectors_per_fs_block: VDFS_BLOCK_SIZE / sector_size,
            #[cfg(feature = "m18-vdfs-journal-test")]
            abort_after_durable_commit: false,
        })
    }

    pub fn recover(inner: &'a mut D, config: JournalConfig) -> Result<u64, BlockError> {
        config.validate()?;
        let spb = VDFS_BLOCK_SIZE / inner.block_size();
        if spb == 0 || inner.block_size() * spb != VDFS_BLOCK_SIZE {
            return Err(BlockError::Unsupported);
        }
        let mut dev = Self::new(inner, Some(config))?;
        let (checkpoint, checkpoint_ambiguous) = dev.checkpoint_state()?;
        let commit_block = config.start + config.blocks as u64 - 3;
        let mut commit = [0u8; VDFS_BLOCK_SIZE];
        dev.read_block(commit_block, &mut commit)?;
        if commit.iter().all(|byte| *byte == 0) {
            if checkpoint_ambiguous {
                return Err(BlockError::DeviceFault);
            }
            dev.sequence = checkpoint.saturating_add(1);
            return Ok(checkpoint);
        }

        let mut header = [0u8; VDFS_BLOCK_SIZE];
        dev.read_block(config.start, &mut header)?;
        let header_sequence = decode_header(&header).map(|h| h.0);
        let decoded = decode_commit(&commit);
        let Some((txid, count, header_crc, records_crc)) = decoded else {
            // A torn old commit is safe to ignore only when a valid checkpoint
            // proves its transaction had already reached home storage.
            if header_sequence.is_some_and(|seq| seq <= checkpoint) {
                dev.sequence = checkpoint.saturating_add(1);
                return Ok(checkpoint);
            }
            return Err(BlockError::DeviceFault);
        };
        if txid <= checkpoint {
            dev.sequence = checkpoint.saturating_add(1);
            return Ok(checkpoint);
        }
        let Some((header_txid, header_count, stored_header_crc, stored_records_crc)) =
            decode_header(&header)
        else {
            return Err(BlockError::DeviceFault);
        };
        if txid != checkpoint.saturating_add(1)
            || header_txid != txid
            || count == 0
            || count as usize > config.max_records()
            || header_count != count
            || stored_header_crc != header_crc
            || stored_records_crc != records_crc
        {
            return Err(BlockError::DeviceFault);
        }

        crate::serial_write(b"[VDFS-JOURNAL] replay committed tx=");
        crate::serial_dec(txid);
        crate::serial_write(b"\r\n");

        let mut updates = Vec::new();
        updates
            .try_reserve_exact(count as usize)
            .map_err(|_| BlockError::NoMemory)?;
        let mut aggregate = Vec::new();
        aggregate
            .try_reserve_exact(count as usize * 20)
            .map_err(|_| BlockError::NoMemory)?;
        let mut targets = Vec::new();
        targets
            .try_reserve_exact(count as usize)
            .map_err(|_| BlockError::NoMemory)?;

        for index in 0..count as usize {
            let desc_block = config.start + 1 + (index as u64 * 2);
            let payload_block = desc_block + 1;
            let mut descriptor = [0u8; VDFS_BLOCK_SIZE];
            let mut payload = [0u8; VDFS_BLOCK_SIZE];
            dev.read_block(desc_block, &mut descriptor)?;
            dev.read_block(payload_block, &mut payload)?;
            let Some((record_txid, record_index, target, payload_crc)) = decode_record(&descriptor)
            else {
                return Err(BlockError::DeviceFault);
            };
            let journal_end = config.start + config.blocks as u64;
            if record_txid != txid
                || record_index != index as u32
                || target >= config.total_blocks
                || (target >= config.start && target < journal_end)
                || !(target == 1 || (2..36).contains(&target) || target >= config.data_start)
                || crc32(&payload) != payload_crc
                || targets.contains(&target)
            {
                return Err(BlockError::DeviceFault);
            }
            targets.push(target);
            aggregate.extend_from_slice(&target.to_le_bytes());
            aggregate.extend_from_slice(&payload_crc.to_le_bytes());
            updates.push(Update {
                block: target,
                bytes: payload,
            });
        }
        if crc32(&aggregate) != records_crc {
            return Err(BlockError::DeviceFault);
        }

        for update in &updates {
            dev.write_block(update.block, &update.bytes)?;
        }
        dev.inner.flush()?;
        dev.write_checkpoint(txid)?;
        dev.inner.flush()?;
        crate::serial_write(b"[VDFS-JOURNAL] replay complete\r\n");
        dev.sequence = txid.saturating_add(1);
        Ok(txid)
    }

    pub fn begin(&mut self) -> Result<(), BlockError> {
        if self.active || !self.pending.is_empty() {
            return Err(BlockError::DeviceFault);
        }
        self.active = self.config.is_some();
        self.poisoned = false;
        Ok(())
    }

    pub fn set_sequence(&mut self, next: u64) {
        self.sequence = next.max(1);
    }

    pub fn abort(&mut self) {
        self.pending.clear();
        self.active = false;
        self.poisoned = false;
    }

    pub const fn is_journaled(&self) -> bool {
        self.config.is_some()
    }

    #[cfg(feature = "m18-vdfs-journal-test")]
    pub fn abort_after_durable_commit_for_test(&mut self) {
        self.abort_after_durable_commit = true;
    }

    pub fn commit(&mut self) -> Result<(), BlockError> {
        let Some(config) = self.config else {
            self.inner.flush()?;
            self.pending.clear();
            return Ok(());
        };
        if self.poisoned {
            self.abort();
            return Err(BlockError::DeviceFault);
        }
        if self.pending.is_empty() {
            self.inner.flush()?;
            return Ok(());
        }
        if self.pending.len() > config.max_records() {
            return Err(BlockError::NoSpace);
        }
        let sequence = self.sequence;
        let next_sequence = sequence.checked_add(1).ok_or(BlockError::DeviceFault)?;
        let mut aggregate = Vec::new();
        aggregate
            .try_reserve_exact(self.pending.len() * 12)
            .map_err(|_| BlockError::NoMemory)?;
        for index in 0..self.pending.len() {
            let target = self.pending[index].block;
            let payload = self.pending[index].bytes;
            let payload_crc = crc32(&payload);
            aggregate.extend_from_slice(&target.to_le_bytes());
            aggregate.extend_from_slice(&payload_crc.to_le_bytes());
            let mut record = [0u8; VDFS_BLOCK_SIZE];
            record[..4].copy_from_slice(RECORD_MAGIC);
            put_u32(&mut record, 4, JOURNAL_VERSION);
            put_u64(&mut record, 8, sequence);
            put_u32(&mut record, 16, index as u32);
            put_u64(&mut record, 20, target);
            put_u32(&mut record, 28, payload_crc);
            let record_crc = crc32(&record[..32]);
            put_u32(&mut record, 32, record_crc);
            let record_block = config.start + 1 + index as u64 * 2;
            self.write_block(record_block, &record)?;
            self.write_block(record_block + 1, &payload)?;
        }

        let records_crc = crc32(&aggregate);
        let mut header = [0u8; VDFS_BLOCK_SIZE];
        header[..4].copy_from_slice(HEADER_MAGIC);
        put_u32(&mut header, 4, JOURNAL_VERSION);
        put_u64(&mut header, 8, sequence);
        put_u32(&mut header, 16, self.pending.len() as u32);
        put_u32(&mut header, 20, records_crc);
        let header_crc = crc32(&header[..24]);
        put_u32(&mut header, 24, header_crc);
        self.write_block(config.start, &header)?;
        self.inner.flush()?; // Journal records/header durable before commit.

        let mut commit = [0u8; VDFS_BLOCK_SIZE];
        commit[..4].copy_from_slice(COMMIT_MAGIC);
        put_u32(&mut commit, 4, JOURNAL_VERSION);
        put_u64(&mut commit, 8, sequence);
        put_u32(&mut commit, 16, self.pending.len() as u32);
        put_u32(&mut commit, 20, header_crc);
        put_u32(&mut commit, 24, records_crc);
        let commit_crc = crc32(&commit[..28]);
        put_u32(&mut commit, 28, commit_crc);
        let tail = VDFS_BLOCK_SIZE - 36;
        commit[tail..tail + 4].copy_from_slice(COMMIT_MAGIC);
        put_u32(&mut commit, tail + 4, JOURNAL_VERSION);
        put_u64(&mut commit, tail + 8, sequence);
        put_u32(&mut commit, tail + 16, self.pending.len() as u32);
        put_u32(&mut commit, tail + 20, header_crc);
        put_u32(&mut commit, tail + 24, records_crc);
        put_u32(&mut commit, tail + 28, commit_crc);
        let tail_crc = crc32(&commit[tail..tail + 32]);
        put_u32(&mut commit, tail + 32, tail_crc);
        let commit_block = config.start + config.blocks as u64 - 3;
        self.write_block(commit_block, &commit)?;
        self.inner.flush()?; // Successful commit boundary.

        #[cfg(feature = "m18-vdfs-journal-test")]
        if self.abort_after_durable_commit {
            self.abort_after_durable_commit = false;
            crate::serial_write(b"[M18] injected stop after durable commit before home writes\r\n");
            return Err(BlockError::PowerLoss);
        }

        for index in 0..self.pending.len() {
            let target = self.pending[index].block;
            let payload = self.pending[index].bytes;
            self.write_block(target, &payload)?;
        }
        self.inner.flush()?; // Home locations durable before checkpoint.
        self.write_checkpoint(sequence)?;
        self.inner.flush()?;
        self.sequence = next_sequence;
        self.pending.clear();
        Ok(())
    }

    fn checkpoint_state(&mut self) -> Result<(u64, bool), BlockError> {
        let Some(config) = self.config else {
            return Ok((0, false));
        };
        let mut valid = [None, None];
        let mut nonzero_invalid = false;
        for slot in 0..2 {
            let mut block = [0u8; VDFS_BLOCK_SIZE];
            self.read_block(config.start + config.blocks as u64 - 2 + slot, &mut block)?;
            if block.iter().all(|byte| *byte == 0) {
                continue;
            }
            valid[slot as usize] = decode_checkpoint(&block);
            nonzero_invalid |= valid[slot as usize].is_none();
        }
        let best = match (valid[0], valid[1]) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        Ok((best.unwrap_or(0), nonzero_invalid))
    }

    fn write_checkpoint(&mut self, sequence: u64) -> Result<(), BlockError> {
        let Some(config) = self.config else {
            return Ok(());
        };
        let slot = sequence & 1;
        let mut block = [0u8; VDFS_BLOCK_SIZE];
        block[..4].copy_from_slice(CHECKPOINT_MAGIC);
        put_u32(&mut block, 4, JOURNAL_VERSION);
        put_u64(&mut block, 8, sequence);
        put_u64(&mut block, 16, sequence);
        let checksum = crc32(&block[..24]);
        put_u32(&mut block, 24, checksum);
        self.write_block(config.start + config.blocks as u64 - 2 + slot, &block)
    }

    fn read_block(
        &mut self,
        block: u64,
        out: &mut [u8; VDFS_BLOCK_SIZE],
    ) -> Result<(), BlockError> {
        let lba = block
            .checked_mul(self.sectors_per_fs_block as u64)
            .ok_or(BlockError::InvalidLba)?;
        self.inner.read_blocks(lba, self.sectors_per_fs_block, out)
    }

    fn write_block(&mut self, block: u64, bytes: &[u8; VDFS_BLOCK_SIZE]) -> Result<(), BlockError> {
        let lba = block
            .checked_mul(self.sectors_per_fs_block as u64)
            .ok_or(BlockError::InvalidLba)?;
        self.inner
            .write_blocks(lba, self.sectors_per_fs_block, bytes)
    }
}

impl<D: BlockDevice + ?Sized> BlockDevice for JournaledDevice<'_, D> {
    fn block_size(&self) -> usize {
        self.inner.block_size()
    }
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read_blocks(&mut self, lba: u64, count: usize, buffer: &mut [u8]) -> Result<(), BlockError> {
        self.inner.read_blocks(lba, count, buffer)?;
        if !self.active || count == 0 || lba % self.sectors_per_fs_block as u64 != 0 {
            return Ok(());
        }
        let Some(request_bytes) = count.checked_mul(self.block_size()) else {
            return Err(BlockError::OutOfBounds);
        };
        for update in &self.pending {
            let update_lba = update
                .block
                .checked_mul(self.sectors_per_fs_block as u64)
                .ok_or(BlockError::InvalidLba)?;
            let update_end = update_lba
                .checked_add(self.sectors_per_fs_block as u64)
                .ok_or(BlockError::OutOfBounds)?;
            let request_end = lba
                .checked_add(count as u64)
                .ok_or(BlockError::OutOfBounds)?;
            if update_lba >= lba && update_end <= request_end {
                let byte_offset = ((update_lba - lba) as usize)
                    .checked_mul(self.block_size())
                    .ok_or(BlockError::OutOfBounds)?;
                if byte_offset + VDFS_BLOCK_SIZE <= request_bytes && buffer.len() >= request_bytes {
                    buffer[byte_offset..byte_offset + VDFS_BLOCK_SIZE]
                        .copy_from_slice(&update.bytes);
                }
            }
        }
        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, count: usize, buffer: &[u8]) -> Result<(), BlockError> {
        if !self.active {
            return self.inner.write_blocks(lba, count, buffer);
        }
        if count != self.sectors_per_fs_block || count == 0 || lba % count as u64 != 0 {
            self.poisoned = true;
            return Err(BlockError::Unsupported);
        }
        if buffer.len() < VDFS_BLOCK_SIZE {
            self.poisoned = true;
            return Err(BlockError::BufferTooSmall);
        }
        let block = lba / count as u64;
        let config = self.config.ok_or(BlockError::Unsupported)?;
        let journal_end = config.start + config.blocks as u64;
        if block >= config.total_blocks {
            self.poisoned = true;
            return Err(BlockError::OutOfBounds);
        }
        if block >= config.start && block < journal_end {
            self.poisoned = true;
            return Err(BlockError::DeviceFault);
        }
        if !(block == 1 || (2..36).contains(&block) || block >= config.data_start) {
            self.poisoned = true;
            return Err(BlockError::OutOfBounds);
        }
        if let Some(existing) = self.pending.iter_mut().find(|entry| entry.block == block) {
            existing.bytes.copy_from_slice(&buffer[..VDFS_BLOCK_SIZE]);
            return Ok(());
        }
        if self.pending.len() >= config.max_records() {
            self.poisoned = true;
            return Err(BlockError::NoSpace);
        }
        if self.pending.try_reserve(1).is_err() {
            self.poisoned = true;
            return Err(BlockError::NoMemory);
        }
        let mut bytes = [0u8; VDFS_BLOCK_SIZE];
        bytes.copy_from_slice(&buffer[..VDFS_BLOCK_SIZE]);
        self.pending.push(Update { block, bytes });
        Ok(())
    }

    fn flush(&mut self) -> Result<(), BlockError> {
        if self.active {
            self.commit()
        } else {
            self.inner.flush()
        }
    }
}

fn decode_header(block: &[u8; VDFS_BLOCK_SIZE]) -> Option<(u64, u32, u32, u32)> {
    if &block[..4] != HEADER_MAGIC
        || get_u32(block, 4) != JOURNAL_VERSION
        || get_u32(block, 24) != crc32(&block[..24])
    {
        return None;
    }
    Some((
        get_u64(block, 8),
        get_u32(block, 16),
        get_u32(block, 24),
        get_u32(block, 20),
    ))
}

fn decode_record(block: &[u8; VDFS_BLOCK_SIZE]) -> Option<(u64, u32, u64, u32)> {
    if &block[..4] != RECORD_MAGIC
        || get_u32(block, 4) != JOURNAL_VERSION
        || get_u32(block, 32) != crc32(&block[..32])
    {
        return None;
    }
    Some((
        get_u64(block, 8),
        get_u32(block, 16),
        get_u64(block, 20),
        get_u32(block, 28),
    ))
}

fn decode_commit(block: &[u8; VDFS_BLOCK_SIZE]) -> Option<(u64, u32, u32, u32)> {
    if &block[..4] != COMMIT_MAGIC
        || get_u32(block, 4) != JOURNAL_VERSION
        || get_u32(block, 28) != crc32(&block[..28])
    {
        return None;
    }
    let tail = VDFS_BLOCK_SIZE - 36;
    if &block[tail..tail + 4] != COMMIT_MAGIC
        || get_u32(block, tail + 4) != JOURNAL_VERSION
        || get_u64(block, tail + 8) != get_u64(block, 8)
        || get_u32(block, tail + 16) != get_u32(block, 16)
        || get_u32(block, tail + 20) != get_u32(block, 20)
        || get_u32(block, tail + 24) != get_u32(block, 24)
        || get_u32(block, tail + 28) != get_u32(block, 28)
        || get_u32(block, tail + 32) != crc32(&block[tail..tail + 32])
    {
        return None;
    }
    Some((
        get_u64(block, 8),
        get_u32(block, 16),
        get_u32(block, 20),
        get_u32(block, 24),
    ))
}

fn decode_checkpoint(block: &[u8; VDFS_BLOCK_SIZE]) -> Option<u64> {
    if &block[..4] != CHECKPOINT_MAGIC
        || get_u32(block, 4) != JOURNAL_VERSION
        || get_u64(block, 8) != get_u64(block, 16)
        || get_u32(block, 24) != crc32(&block[..24])
    {
        return None;
    }
    Some(get_u64(block, 16))
}

fn put_u32(block: &mut [u8], at: usize, value: u32) {
    block[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_u64(block: &mut [u8], at: usize, value: u64) {
    block[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn get_u32(block: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(block[at..at + 4].try_into().unwrap())
}
fn get_u64(block: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(block[at..at + 8].try_into().unwrap())
}
