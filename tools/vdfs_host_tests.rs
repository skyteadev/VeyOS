//! Host-side harness for the actual VDFS modules and disposable block devices.
extern crate alloc;

#[path = "../kernel/src/block.rs"]
mod block;
#[path = "../kernel/src/vdfs/mod.rs"]
mod vdfs;

mod vdba {
    pub mod timer {
        pub fn now_ms() -> u64 {
            1
        }
    }
}

fn serial_write(_: &[u8]) {}
fn serial_dec(_: u64) {}

#[derive(Clone)]
struct VecDisk {
    bytes: alloc::vec::Vec<u8>,
}

impl VecDisk {
    fn new() -> Self {
        Self {
            bytes: alloc::vec![0; 128 * vdfs::VDFS_BLOCK_SIZE],
        }
    }
}

impl block::BlockDevice for VecDisk {
    fn block_size(&self) -> usize {
        512
    }
    fn block_count(&self) -> u64 {
        (self.bytes.len() / 512) as u64
    }
    fn read_blocks(
        &mut self,
        lba: u64,
        count: usize,
        out: &mut [u8],
    ) -> Result<(), block::BlockError> {
        let start = usize::try_from(lba)
            .ok()
            .and_then(|lba| lba.checked_mul(512))
            .ok_or(block::BlockError::InvalidLba)?;
        let size = count
            .checked_mul(512)
            .ok_or(block::BlockError::OutOfBounds)?;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= self.bytes.len())
            .ok_or(block::BlockError::OutOfBounds)?;
        if out.len() < size {
            return Err(block::BlockError::BufferTooSmall);
        }
        out[..size].copy_from_slice(&self.bytes[start..end]);
        Ok(())
    }
    fn write_blocks(
        &mut self,
        lba: u64,
        count: usize,
        data: &[u8],
    ) -> Result<(), block::BlockError> {
        let start = usize::try_from(lba)
            .ok()
            .and_then(|lba| lba.checked_mul(512))
            .ok_or(block::BlockError::InvalidLba)?;
        let size = count
            .checked_mul(512)
            .ok_or(block::BlockError::OutOfBounds)?;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= self.bytes.len())
            .ok_or(block::BlockError::OutOfBounds)?;
        if data.len() < size {
            return Err(block::BlockError::BufferTooSmall);
        }
        self.bytes[start..end].copy_from_slice(&data[..size]);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), block::BlockError> {
        Ok(())
    }
}

#[derive(Clone)]
struct DurableDisk {
    cache: alloc::vec::Vec<u8>,
    durable: alloc::vec::Vec<u8>,
    pending: alloc::vec::Vec<(usize, alloc::vec::Vec<u8>)>,
    op: usize,
    fail_at: Option<usize>,
    tear_at: Option<usize>,
}

impl DurableDisk {
    fn new(blocks: usize) -> Self {
        Self { cache: alloc::vec![0; blocks * 4096], durable: alloc::vec![0; blocks * 4096],
               pending: alloc::vec::Vec::new(), op: 0, fail_at: None, tear_at: None }
    }
    fn reset_after_crash(&mut self) {
        self.cache.copy_from_slice(&self.durable);
        self.pending.clear(); self.op = 0; self.fail_at = None; self.tear_at = None;
    }
    fn persist_to_disposable_image_and_reopen(&self) -> Self {
        use std::io::Write;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "veyos-m18-{}-{id}.img", std::process::id()
        ));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(&path).expect("create unique disposable image");
        file.write_all(&self.durable).expect("persist durable image bytes");
        file.sync_all().expect("flush host disposable image");
        drop(file);
        let bytes = std::fs::read(&path).expect("reopen durable image");
        std::fs::remove_file(&path).expect("remove only this temporary test image");
        Self { cache: bytes.clone(), durable: bytes, pending: alloc::vec::Vec::new(),
               op: 0, fail_at: None, tear_at: None }
    }
    fn next_op(&mut self) -> Result<bool, block::BlockError> {
        self.op += 1;
        if self.fail_at == Some(self.op) {
            return Err(block::BlockError::IoError);
        }
        Ok(self.tear_at == Some(self.op))
    }
}

impl block::BlockDevice for DurableDisk {
    fn block_size(&self) -> usize { 512 }
    fn block_count(&self) -> u64 { (self.cache.len() / 512) as u64 }
    fn read_blocks(&mut self, lba: u64, count: usize, out: &mut [u8]) -> Result<(), block::BlockError> {
        let start = usize::try_from(lba).map_err(|_| block::BlockError::InvalidLba)? * 512;
        let bytes = count.checked_mul(512).ok_or(block::BlockError::OutOfBounds)?;
        if out.len() < bytes || start + bytes > self.cache.len() { return Err(block::BlockError::OutOfBounds); }
        let _ = self.next_op()?;
        out[..bytes].copy_from_slice(&self.cache[start..start + bytes]); Ok(())
    }
    fn write_blocks(&mut self, lba: u64, count: usize, data: &[u8]) -> Result<(), block::BlockError> {
        let torn = self.next_op()?;
        let start = usize::try_from(lba).map_err(|_| block::BlockError::InvalidLba)? * 512;
        let bytes = count.checked_mul(512).ok_or(block::BlockError::OutOfBounds)?;
        if data.len() < bytes || start + bytes > self.cache.len() { return Err(block::BlockError::OutOfBounds); }
        let take = if torn { bytes / 2 } else { bytes };
        self.cache[start..start + take].copy_from_slice(&data[..take]);
        self.pending.push((start, data[..take].to_vec()));
        if torn {
            // Persist half a request immediately to model an interrupted/torn
            // DMA write, then report failure. This is intentionally harsher
            // than the whole-operation interface's ordinary failure model.
            self.durable[start..start + take].copy_from_slice(&data[..take]);
            return Err(block::BlockError::IoError);
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), block::BlockError> {
        let _ = self.next_op()?;
        // Deliberately reorder distinct block writes and coalesce repeated
        // writes to the same block to the final image, as a writeback cache
        // may. A successful flush is a barrier for the whole set.
        let mut seen = alloc::vec::Vec::new();
        for (start, bytes) in self.pending.iter().rev() {
            if seen.contains(start) { continue; }
            seen.push(*start);
            self.durable[*start..*start + bytes.len()].copy_from_slice(bytes);
        }
        self.pending.clear(); Ok(())
    }
}

#[test]
fn existing_vdfs_unit_regressions() {
    vdfs::tests::run_unit_tests();
}

#[test]
fn vdfs_sync_propagates_write_and_flush_failures() {
    use block::fault_injection::{FaultInjectDevice, FaultOperation, FaultPlan};
    use vdfs::{Vdfs, VdfsError};

    let mut disk = VecDisk::new();
    Vdfs::format(&mut disk).unwrap().unmount().unwrap();
    let mut injected = FaultInjectDevice::new(&mut disk, FaultPlan::none());
    let mut fs = Vdfs::mount(&mut injected).unwrap();
    fs.dev.inner.arm(FaultPlan::fail_on_nth(
        1,
        FaultOperation::Read,
        block::BlockError::DeviceFault,
    ));
    assert_eq!(
        fs.read_inode(1),
        Err(VdfsError::IoError(block::BlockError::DeviceFault))
    );
    fs.dev.inner.arm(FaultPlan::fail_on_nth(
        1,
        FaultOperation::Write,
        block::BlockError::IoError,
    ));
    assert_eq!(
        fs.sync(),
        Err(VdfsError::IoError(block::BlockError::IoError))
    );
    fs.dev.inner.arm(FaultPlan::fail_on_nth(
        2,
        FaultOperation::Flush,
        block::BlockError::Timeout,
    ));
    assert_eq!(
        fs.sync(),
        Err(VdfsError::IoError(block::BlockError::Timeout))
    );
}

#[test]
fn file_data_write_failure_propagates_and_unclean_image_is_rejected() {
    use block::fault_injection::{FaultInjectDevice, FaultOperation, FaultPlan};
    use vdfs::{Vdfs, VdfsError, VDFS_BLOCK_SIZE};

    let mut disk = VecDisk::new();
    let mut setup = Vdfs::format(&mut disk).unwrap();
    let ino = setup.create_file(10, "fault.bin").unwrap();
    setup.truncate_file(ino, VDFS_BLOCK_SIZE as u64).unwrap();
    setup.unmount().unwrap();

    {
        let mut injected = FaultInjectDevice::new(&mut disk, FaultPlan::none());
        let mut fs = Vdfs::mount(&mut injected).unwrap();
        fs.dev.inner.arm(FaultPlan::fail_on_nth(
            3,
            FaultOperation::Write,
            block::BlockError::IoError,
        ));
        assert_eq!(
            fs.write_file_offset(ino, 0, b"faulted data"),
            Err(VdfsError::IoError(block::BlockError::IoError))
        );
        assert_eq!(
            fs.dev.inner.trace().last().unwrap().result,
            Err(block::BlockError::IoError)
        );
    }
    assert_eq!(
        Vdfs::mount(&mut disk).err(),
        Some(VdfsError::RecoveryRequired)
    );
}

#[derive(Clone, Copy, Debug)]
enum CrashOperation {
    Create,
    Overwrite,
    Append,
    Truncate,
    DirectoryCreate,
    Delete,
}

fn crash_fixture(operation: CrashOperation) -> VecDisk {
    let mut disk = VecDisk::new();
    let mut fs = vdfs::Vdfs::format(&mut disk).unwrap();
    if !matches!(operation, CrashOperation::Create | CrashOperation::DirectoryCreate) {
        let ino = fs.create_file(10, "cut.bin").unwrap();
        fs.write_file(ino, b"original-content").unwrap();
    }
    fs.unmount().unwrap();
    disk
}

fn run_crash_operation<D: block::BlockDevice + ?Sized>(
    fs: &mut vdfs::Vdfs<'_, D>,
    operation: CrashOperation,
) -> Result<(), vdfs::VdfsError> {
    match operation {
        CrashOperation::Create => fs.create_file(10, "new.bin").map(|_| ()),
        CrashOperation::Overwrite => {
            let ino = fs.lookup(10, "cut.bin")?;
            fs.write_file_offset(ino, 2, b"UPDATE").map(|_| ())
        }
        CrashOperation::Append => {
            let ino = fs.lookup(10, "cut.bin")?;
            fs.write_file_offset(ino, 16, b"-append").map(|_| ())
        }
        CrashOperation::Truncate => {
            let ino = fs.lookup(10, "cut.bin")?;
            fs.truncate_file(ino, 3)
        }
        CrashOperation::DirectoryCreate => fs.mkdir(10, "cutdir").map(|_| ()),
        CrashOperation::Delete => fs.remove_path("/usrs/guest/cut.bin"),
    }
}

#[test]
fn crash_boundaries_leave_filesystem_rejected_not_silently_repaired() {
    use block::fault_injection::{FaultInjectDevice, FaultPlan};
    use vdfs::{Vdfs, VdfsError};

    for operation in [
        CrashOperation::Create,
        CrashOperation::Overwrite,
        CrashOperation::Append,
        CrashOperation::Truncate,
        CrashOperation::DirectoryCreate,
        CrashOperation::Delete,
    ] {
        let baseline = crash_fixture(operation);
        let mut dry_disk = baseline.clone();
        let mut dry_device = FaultInjectDevice::new(&mut dry_disk, FaultPlan::none());
        let mut dry_fs = Vdfs::mount(&mut dry_device).unwrap();
        dry_fs.dev.inner.arm(FaultPlan::none());
        run_crash_operation(&mut dry_fs, operation).unwrap();
        let operation_count = dry_fs.dev.inner.operation_count();
        assert!(operation_count >= 3, "{operation:?}: {operation_count}");
        assert!(dry_fs.dev.inner.trace().any(|event| {
            event.operation == block::fault_injection::FaultOperation::Write
        }));
        drop(dry_fs);
        drop(dry_device);

        let mut safe_rejections = 0u64;
        for cut_after in 0..=operation_count {
            let mut disk = baseline.clone();
            {
                let mut device = FaultInjectDevice::new(&mut disk, FaultPlan::none());
                let mut fs = Vdfs::mount(&mut device).unwrap();
                fs.dev.inner.arm(FaultPlan::crash_after(cut_after));
                let _ = run_crash_operation(&mut fs, operation);
            }
            assert_eq!(
                Vdfs::mount(&mut disk).err(),
                Some(VdfsError::RecoveryRequired),
                "{operation:?}: cut after {cut_after} storage operations"
            );
            safe_rejections += 1;
        }
        println!(
            "[M17_CRASH] operation={operation:?} boundaries={} safe_rejections={safe_rejections}",
            operation_count + 1
        );
    }
}

#[test]
fn unmount_crash_boundaries_preserve_flush_before_clean_ordering() {
    use block::fault_injection::{FaultInjectDevice, FaultPlan};
    use vdfs::{Vdfs, VdfsError};

    let mut baseline = VecDisk::new();
    Vdfs::format(&mut baseline).unwrap().unmount().unwrap();
    let mut dry_disk = baseline.clone();
    let mut dry_device = FaultInjectDevice::new(&mut dry_disk, FaultPlan::none());
    let mut dry_fs = Vdfs::mount(&mut dry_device).unwrap();
    dry_fs.dev.inner.arm(FaultPlan::none());
    dry_fs.unmount().unwrap();
    let operation_count = dry_fs.dev.inner.operation_count();
    assert_eq!(operation_count, 4); // superblock+flush, clean marker+flush
    drop(dry_fs);
    drop(dry_device);

    let mut rejected = 0;
    let mut clean_mounts = 0;
    for cut_after in 0..=operation_count {
        let mut disk = baseline.clone();
        let result = {
            let mut device = FaultInjectDevice::new(&mut disk, FaultPlan::none());
            let mut fs = Vdfs::mount(&mut device).unwrap();
            fs.dev.inner.arm(FaultPlan::crash_after(cut_after));
            fs.unmount()
        };
        if cut_after < operation_count {
            assert!(result.is_err(), "cut point {cut_after} should surface I/O failure");
        } else {
            assert_eq!(result, Ok(()));
        }
        match Vdfs::mount(&mut disk) {
            Err(VdfsError::RecoveryRequired) => rejected += 1,
            Ok(mut recovered) => {
                // The only incomplete unmount accepted here is after its data
                // flush completed and the clean marker write reached this
                // whole-block memory device; it must still pass full validation.
                assert!(cut_after >= 3, "unexpected clean mount at cut {cut_after}");
                clean_mounts += 1;
                recovered.unmount().unwrap();
            }
            Err(error) => panic!("unsafe or unexpected mount result at {cut_after}: {error:?}"),
        }
    }
    assert_eq!(rejected, 3);
    assert_eq!(clean_mounts, 2);
    println!(
        "[M17_FLUSH_CUT] operation=Unmount boundaries={} rejected={} validated_clean={}",
        operation_count + 1,
        rejected,
        clean_mounts
    );
}

#[test]
fn deterministic_random_offsets_roundtrip_through_remount() {
    use vdfs::Vdfs;

    let mut disk = VecDisk::new();
    let mut fs = Vdfs::format(&mut disk).unwrap();
    let ino = fs.create_file(10, "random.bin").unwrap();
    let mut expected = alloc::vec![0u8; 16 * 1024];
    let mut seed = 0x17_5eed_u64;
    for _ in 0..96 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let offset = (seed as usize) % (expected.len() - 128);
        let length = ((seed >> 20) as usize % 128) + 1;
        let byte = seed.rotate_left(19) as u8;
        let data = alloc::vec![byte; length];
        assert_eq!(
            fs.write_file_offset(ino, offset as u64, &data).unwrap(),
            length
        );
        expected[offset..offset + length].copy_from_slice(&data);
    }
    fs.sync().unwrap();
    fs.unmount().unwrap();
    let mut fs = Vdfs::mount(&mut disk).unwrap();
    let mut actual = alloc::vec![0u8; expected.len()];
    let read = fs.read_file_offset(ino, 0, &mut actual).unwrap();
    assert_eq!(read, expected.iter().rposition(|b| *b != 0).unwrap() + 1);
    assert_eq!(&actual[..read], &expected[..read]);
}

#[test]
fn m18_journal_replays_only_durable_commits_across_all_boundaries() {
    use block::BlockDevice;
    use vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
    let config = JournalConfig { start: 2, blocks: JOURNAL_BLOCKS, total_blocks: 128, data_start: 66 };
    let target = 100u64;
    let new_value = [0x6du8; vdfs::VDFS_BLOCK_SIZE];

    for cut in 1..=10 {
        let mut disk = DurableDisk::new(128);
        {
            let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
            journal.begin().unwrap();
            let lba = target * 8;
            journal.write_blocks(lba, 8, &new_value).unwrap();
            journal.inner.fail_at = Some(cut);
            assert!(journal.commit().is_err(), "fault boundary {cut}");
        }
        disk.reset_after_crash();
        let recovered = JournaledDevice::recover(&mut disk, config);
        let target_bytes = &disk.durable[target as usize * 4096..(target as usize + 1) * 4096];
        match recovered {
            Ok(0) => assert!(target_bytes.iter().all(|byte| *byte == 0), "uncommitted cut {cut}"),
            Ok(1) => assert_eq!(target_bytes, &new_value, "committed cut {cut}"),
            other => panic!("unexpected recovery at cut {cut}: {other:?}"),
        }
    }
}

#[test]
fn m18_recovery_is_repeatable_and_survives_interrupted_replay() {
    use block::BlockDevice;
    use vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
    let config = JournalConfig { start: 2, blocks: JOURNAL_BLOCKS, total_blocks: 128, data_start: 66 };
    let target = 100u64;
    let data = [0xA7u8; vdfs::VDFS_BLOCK_SIZE];
    let mut disk = DurableDisk::new(128);
    {
        let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
        journal.begin().unwrap();
        journal.write_blocks(target * 8, 8, &data).unwrap();
        journal.inner.fail_at = Some(7); // fail the first home write after durable commit
        assert!(journal.commit().is_err());
    }
    disk.reset_after_crash();
    disk = disk.persist_to_disposable_image_and_reopen();
    disk.fail_at = Some(7); // recovery reads six blocks, then home write
    assert!(JournaledDevice::recover(&mut disk, config).is_err());
    disk.reset_after_crash();
    disk = disk.persist_to_disposable_image_and_reopen();
    disk.tear_at = Some(9); // recovery checkpoint write after durable home replay
    assert!(JournaledDevice::recover(&mut disk, config).is_err());
    disk.reset_after_crash();
    disk = disk.persist_to_disposable_image_and_reopen();
    assert_eq!(JournaledDevice::recover(&mut disk, config), Ok(1));
    assert_eq!(JournaledDevice::recover(&mut disk, config), Ok(1));
    assert_eq!(&disk.durable[target as usize * 4096..(target as usize + 1) * 4096], &data);
}

#[test]
fn m18_torn_commit_and_corrupt_payload_are_rejected() {
    use block::BlockDevice;
    use vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
    let config = JournalConfig { start: 2, blocks: JOURNAL_BLOCKS, total_blocks: 128, data_start: 66 };
    let data = [0xC3u8; vdfs::VDFS_BLOCK_SIZE];
    for torn_at in [2usize, 5usize] {
        let mut disk = DurableDisk::new(128);
        {
            let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
            journal.begin().unwrap();
            journal.write_blocks(100 * 8, 8, &data).unwrap();
            journal.inner.tear_at = Some(torn_at);
            assert!(journal.commit().is_err());
        }
        disk.reset_after_crash();
        let recovery = JournaledDevice::recover(&mut disk, config);
        if torn_at == 2 {
            assert_eq!(recovery, Ok(0)); // record/data never reached commit
        } else {
            assert!(recovery.is_err()); // duplicated commit checksum exposes tear
        }
    }

    let mut disk = DurableDisk::new(128);
    {
        let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
        journal.begin().unwrap();
        journal.write_blocks(100 * 8, 8, &data).unwrap();
        journal.inner.fail_at = Some(7);
        assert!(journal.commit().is_err());
    }
    disk.reset_after_crash();
    disk.durable[(config.start as usize + 2) * 4096] ^= 0x80; // payload corruption
    disk.cache.copy_from_slice(&disk.durable);
    assert!(JournaledDevice::recover(&mut disk, config).is_err());
}

#[test]
fn m18_journal_has_a_bounded_transaction_size() {
    use block::BlockDevice;
    use vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
    let config = JournalConfig { start: 2, blocks: JOURNAL_BLOCKS, total_blocks: 256, data_start: 66 };
    let mut disk = DurableDisk::new(256);
    let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
    journal.begin().unwrap();
    let data = [0x19u8; vdfs::VDFS_BLOCK_SIZE];
    for block_no in 100..100 + config.max_records() as u64 {
        journal.write_blocks(block_no * 8, 8, &data).unwrap();
    }
    assert_eq!(journal.write_blocks((100 + config.max_records() as u64) * 8, 8, &data),
               Err(block::BlockError::NoSpace));
}

#[test]
fn m18_v2_formatter_refuses_nonblank_legacy_or_unknown_media_without_writes() {
    let mut disk = VecDisk::new();
    disk.bytes[512] = 0x56;
    let before = disk.bytes.clone();
    assert_eq!(
        vdfs::Vdfs::format_journaled(&mut disk).err(),
        Some(vdfs::VdfsError::InvalidSuperblock)
    );
    assert_eq!(disk.bytes, before, "refusal must not modify any bytes");

    let mut odd_capacity = VecDisk::new();
    odd_capacity.bytes.resize(odd_capacity.bytes.len() + 512, 0);
    let before = odd_capacity.bytes.clone();
    assert_eq!(
        vdfs::Vdfs::format_journaled(&mut odd_capacity).err(),
        Some(vdfs::VdfsError::InvalidSuperblock)
    );
    assert_eq!(odd_capacity.bytes, before, "partial trailing sector must be refused");
}

#[test]
fn m18_journal_sequence_exhaustion_fails_before_writing() {
    use block::BlockDevice;
    use vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
    let config = JournalConfig {
        start: 2,
        blocks: JOURNAL_BLOCKS,
        total_blocks: 128,
        data_start: 66,
    };
    let mut disk = DurableDisk::new(128);
    let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
    journal.begin().unwrap();
    journal.set_sequence(u64::MAX);
    journal.write_blocks(100 * 8, 8, &[0x33; vdfs::VDFS_BLOCK_SIZE]).unwrap();
    assert_eq!(journal.commit(), Err(block::BlockError::DeviceFault));
    drop(journal);
    assert!(disk.cache.iter().all(|byte| *byte == 0));
}

#[test]
fn m18_journal_host_microbenchmark() {
    use block::BlockDevice;
    use std::time::Instant;
    use vdfs::journal::{JournalConfig, JournaledDevice, JOURNAL_BLOCKS};
    fn summarize(samples: &mut [u128]) -> (u128, u128, u128) {
        samples.sort_unstable();
        let mean = samples.iter().sum::<u128>() / samples.len() as u128;
        let p50 = samples[samples.len() / 2];
        let p95 = samples[(samples.len() * 95 / 100).min(samples.len() - 1)];
        (mean, p50, p95)
    }

    const SAMPLES: usize = 40;
    let config = JournalConfig { start: 2, blocks: JOURNAL_BLOCKS, total_blocks: 512, data_start: 66 };
    let payload = [0x5au8; vdfs::VDFS_BLOCK_SIZE];
    let mut disk = DurableDisk::new(512);
    let mut journal = JournaledDevice::new(&mut disk, Some(config)).unwrap();
    let mut journal_us = alloc::vec::Vec::with_capacity(SAMPLES);
    journal.begin().unwrap();
    for _ in 0..SAMPLES {
        journal.write_blocks(100 * 8, 8, &payload).unwrap();
        let start = Instant::now();
        journal.flush().unwrap();
        journal_us.push(start.elapsed().as_nanos());
    }
    let mut direct_us = alloc::vec::Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let start = Instant::now();
        journal.inner.write_blocks(100 * 8, 8, &payload).unwrap();
        journal.inner.flush().unwrap();
        direct_us.push(start.elapsed().as_nanos());
    }
    let (jm, j50, j95) = summarize(&mut journal_us);
    let (dm, d50, d95) = summarize(&mut direct_us);
    std::println!("[M18_BENCH] environment=host-DurableDisk samples={SAMPLES} journal_commit_mean_ns={jm} p50_ns={j50} p95_ns={j95} direct_write_flush_mean_ns={dm} p50_ns={d50} p95_ns={d95}");
}

#[test]
fn m18_v2_vdfs_image_recovers_committed_namespace_and_file_data() {
    use vdfs::Vdfs;
    let mut disk = DurableDisk::new(128);
    let mut formatted = Vdfs::format_journaled(&mut disk).expect("format blank journaled disk");
    assert_eq!(formatted.sb.version, vdfs::VDFS_JOURNALED_VERSION);
    formatted.unmount().unwrap();
    drop(formatted);
    let legacy = disk.durable.clone();

    let mut fs = Vdfs::mount(&mut disk).unwrap();
    let inode = fs.create_file_path("/usrs/guest/m18-committed.bin").unwrap();
    let bytes: alloc::vec::Vec<u8> = (0..4096).map(|i| ((i * 29 + 17) % 251) as u8).collect();
    assert_eq!(fs.write_file_offset(inode, 0, &bytes).unwrap(), bytes.len());
    fs.dev.commit().unwrap();
    drop(fs); // Simulate abrupt loss of volatile kernel state; no clean unmount.
    disk.reset_after_crash();

    let mut recovered = Vdfs::mount(&mut disk).expect("committed V2 transaction replays");
    let found = recovered.lookup_path("/usrs/guest/m18-committed.bin").unwrap();
    let mut actual = alloc::vec![0u8; bytes.len()];
    assert_eq!(recovered.read_file_offset(found, 0, &mut actual).unwrap(), bytes.len());
    assert_eq!(actual, bytes);
    recovered.unmount().unwrap();

    // V1 formatting stays byte-for-byte v1 and does not claim a journal.
    let mut v1 = VecDisk::new();
    let fs = Vdfs::format(&mut v1).unwrap();
    assert_eq!(fs.sb.version, vdfs::VDFS_VERSION);
    assert_eq!(fs.sb.journal_blocks, 0);
    assert_eq!(fs.sb.feature_flags & vdfs::VDFS_FEAT_JOURNAL, 0);
    assert!(!legacy.is_empty());
}

#[test]
fn m18_vdfs_create_operation_crash_matrix_uses_durable_image_state() {
    use vdfs::{Vdfs, VdfsError};
    let mut seed = DurableDisk::new(128);
    let mut formatted = Vdfs::format_journaled(&mut seed).unwrap();
    formatted.unmount().unwrap();
    drop(formatted);
    seed.reset_after_crash();

    for cut in 1..=16 {
        let mut disk = seed.clone();
        let mut fs = Vdfs::mount(&mut disk).expect("mount baseline v2 image");
        let inode = fs.create_file_path("/usrs/guest/cut-created").unwrap();
        assert!(inode > 0);
        fs.dev.inner.op = 0; // Count only transaction storage operations.
        fs.dev.inner.fail_at = Some(cut);
        let outcome = fs.dev.commit();
        assert!(outcome.is_err(), "expected failure at operation {cut}");
        drop(fs);
        disk.reset_after_crash(); // Discard volatile cache; retain only durable bytes.
        disk = disk.persist_to_disposable_image_and_reopen();

        let mut recovered = Vdfs::mount(&mut disk).expect("recovery must yield consistent V2 image");
        let path_result = recovered.lookup_path("/usrs/guest/cut-created");
        if cut <= 10 {
            assert_eq!(path_result, Err(VdfsError::FileNotFound), "uncommitted cut {cut}");
        } else {
            assert!(path_result.is_ok(), "durably committed cut {cut} must replay");
        }
        recovered.unmount().unwrap();
    }
}
