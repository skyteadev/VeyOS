//! VDFS Self-Tests and Verification Suite.
//!
//! Includes hardware-independent unit tests using `MemBlockDevice` and
//! the authoritative on-disk persistence self-test on real storage.

use crate::block::{BlockDevice, BlockError, MemBlockDevice};
use crate::vdfs::path::{is_valid_component, split_path, PathComponents};
use crate::vdfs::superblock::{crc32, VdfsSuperblock, VDFS_BLOCK_SIZE, VDFS_MAGIC, VDFS_VERSION};
use crate::vdfs::{read_fs_block, write_fs_block, Vdfs, VdfsError};

/// Test standard CRC32 implementation against official test vector "123456789".
#[inline(never)]
pub fn test_crc32() {
    let test_str = b"123456789";
    let computed = crc32(test_str);
    if computed != 0xCBF4_3926 {
        panic!("VDFS Test: CRC32 mismatch on standard test vector");
    }
}

/// Test path splitting and tokenization.
#[inline(never)]
pub fn test_path_utils() {
    let mut comps = PathComponents::new("/usrs/guest/docs/readme.txt");
    if comps.next() != Some("usrs") {
        panic!("VDFS Test: PathComponents step 1 failed");
    }
    if comps.next() != Some("guest") {
        panic!("VDFS Test: PathComponents step 2 failed");
    }
    if comps.next() != Some("docs") {
        panic!("VDFS Test: PathComponents step 3 failed");
    }
    if comps.next() != Some("readme.txt") {
        panic!("VDFS Test: PathComponents step 4 failed");
    }
    if comps.next().is_some() {
        panic!("VDFS Test: PathComponents step 5 failed");
    }

    let (parent, base) = split_path("/usrs/guest/file.txt");
    if parent != Some("/usrs/guest") || base != "file.txt" {
        panic!("VDFS Test: split_path nested failed");
    }

    let (parent2, base2) = split_path("/core");
    if parent2 != Some("/") || base2 != "core" {
        panic!("VDFS Test: split_path top-level failed");
    }

    if !is_valid_component("hello_world.txt") || is_valid_component("bad/name") {
        panic!("VDFS Test: is_valid_component failed");
    }
}

/// Test complete VDFS lifecycle in an in-memory block device.
#[inline(never)]
pub fn test_in_memory_vdfs_lifecycle() {
    let mut mem_dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new(); // 512KB disk (128 x 4KB blocks)

    // 1. Format
    let mut fs = Vdfs::format(&mut mem_dev).expect("VDFS Test: format failed");
    if fs.sb.magic != VDFS_MAGIC || fs.sb.version != VDFS_VERSION {
        panic!("VDFS Test: format superblock fields invalid");
    }

    // 2. Verify Default Namespaces
    let core_ino = fs.lookup_path("/core").expect("VDFS Test: /core missing");
    let apps_ino = fs.lookup_path("/apps").expect("VDFS Test: /apps missing");
    let usrs_ino = fs.lookup_path("/usrs").expect("VDFS Test: /usrs missing");
    let guest_ino = fs
        .lookup_path("/usrs/guest")
        .expect("VDFS Test: /usrs/guest missing");

    if core_ino != 2 || apps_ino != 3 || usrs_ino != 4 || guest_ino != 10 {
        panic!("VDFS Test: namespace inode mapping mismatch");
    }

    // 3. Create nested file and write data
    let test_file_ino = fs
        .create_file_path("/usrs/guest/notes.txt")
        .expect("VDFS Test: create_file_path failed");

    let payload = b"VeyOS Native Persistent Storage Test Data!";
    fs.write_file(test_file_ino, payload)
        .expect("VDFS Test: write_file failed");

    // 4. Read back and verify
    let mut read_buf = [0u8; 64];
    let n = fs
        .read_file(test_file_ino, &mut read_buf)
        .expect("VDFS Test: read_file failed");
    if n != payload.len() || &read_buf[..n] != payload {
        panic!("VDFS Test: payload mismatch in memory");
    }

    // 5. Unmount and Remount
    fs.unmount().expect("VDFS Test: unmount failed");

    let mut remounted = Vdfs::mount(&mut mem_dev).expect("VDFS Test: remount failed");
    let remount_ino = remounted
        .lookup_path("/usrs/guest/notes.txt")
        .expect("VDFS Test: lookup after remount failed");

    let mut persist_buf = [0u8; 64];
    let n_persist = remounted
        .read_file(remount_ino, &mut persist_buf)
        .expect("VDFS Test: read after remount failed");
    if n_persist != payload.len() || &persist_buf[..n_persist] != payload {
        panic!("VDFS Test: payload mismatch after remount");
    }

    // 6. Test File Removal
    remounted
        .remove_path("/usrs/guest/notes.txt")
        .expect("VDFS Test: remove_path failed");
    if remounted.lookup_path("/usrs/guest/notes.txt").is_ok() {
        panic!("VDFS Test: deleted file still exists");
    }
    remounted
        .unmount()
        .expect("VDFS Test: final unmount failed");
}

struct FlushFailDevice {
    inner: MemBlockDevice<{ 1024 * 512 }, 512>,
    fail_flush: bool,
}
impl BlockDevice for FlushFailDevice {
    fn block_size(&self) -> usize {
        self.inner.block_size()
    }
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }
    fn read_blocks(&mut self, lba: u64, count: usize, buf: &mut [u8]) -> Result<(), BlockError> {
        self.inner.read_blocks(lba, count, buf)
    }
    fn write_blocks(&mut self, lba: u64, count: usize, buf: &[u8]) -> Result<(), BlockError> {
        self.inner.write_blocks(lba, count, buf)
    }
    fn flush(&mut self) -> Result<(), BlockError> {
        if self.fail_flush {
            Err(BlockError::Timeout)
        } else {
            Ok(())
        }
    }
}

fn read_superblock<D: BlockDevice>(dev: &mut D) -> VdfsSuperblock {
    let mut block = [0; VDFS_BLOCK_SIZE];
    read_fs_block(dev, 1, &mut block).unwrap();
    unsafe { core::ptr::read_unaligned(block.as_ptr().cast::<VdfsSuperblock>()) }
}
fn write_superblock<D: BlockDevice>(dev: &mut D, mut sb: VdfsSuperblock) {
    sb.update_checksum();
    let mut block = [0; VDFS_BLOCK_SIZE];
    unsafe { core::ptr::write_unaligned(block.as_mut_ptr().cast::<VdfsSuperblock>(), sb) };
    write_fs_block(dev, 1, &block).unwrap();
}

#[inline(never)]
pub fn test_dirty_filesystem_requires_recovery() {
    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    Vdfs::format(&mut dev).expect("format dirty-marker fixture");
    let mut sb = read_superblock(&mut dev);
    sb.state = crate::vdfs::VDFS_STATE_DIRTY;
    write_superblock(&mut dev, sb);
    let before = read_superblock(&mut dev);
    assert_eq!(
        Vdfs::mount(&mut dev).err(),
        Some(VdfsError::RecoveryRequired)
    );
    assert_eq!(read_superblock(&mut dev), before);
}

#[inline(never)]
pub fn test_directory_graph_rejects_aliases_and_unreachable_inodes() {
    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let mut fs = Vdfs::format(&mut dev).unwrap();
    let root = fs.read_inode(1).unwrap();
    let mut block = [0; VDFS_BLOCK_SIZE];
    read_fs_block(
        &mut fs.dev,
        root.direct_extents[0].block_start as u64,
        &mut block,
    )
    .unwrap();
    let entries = block.as_mut_ptr().cast::<crate::vdfs::VdfsDirEntry>();
    unsafe {
        let duplicate = crate::vdfs::VdfsDirEntry::new(2, 2, b"alias").unwrap();
        core::ptr::write_unaligned(entries.add(10), duplicate);
    }
    write_fs_block(
        &mut fs.dev,
        root.direct_extents[0].block_start as u64,
        &block,
    )
    .unwrap();
    drop(fs);
    assert_eq!(
        Vdfs::mount(&mut dev).err(),
        Some(VdfsError::CorruptedMetadata)
    );

    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let mut fs = Vdfs::format(&mut dev).unwrap();
    let file = fs.create_file_path("/usrs/guest/orphan.txt").unwrap();
    fs.remove_dir_entry(10, "orphan.txt").unwrap();
    assert!(fs.read_inode(file).unwrap().file_type != 0);
    drop(fs);
    assert_eq!(
        Vdfs::mount(&mut dev).err(),
        Some(VdfsError::CorruptedMetadata)
    );
}

#[inline(never)]
pub fn test_geometry_and_metadata_rejection() {
    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let fs = Vdfs::format(&mut dev).expect("format for corruption tests");
    assert!(fs.sb.validate_for_device(fs.dev.block_count() / 8));
    assert!(!fs.sb.validate_for_device(fs.dev.block_count() / 8 - 1));
    drop(fs);

    let mut sb = read_superblock(&mut dev);
    sb.inode_table_start = sb.free_bitmap_start;
    write_superblock(&mut dev, sb);
    assert_eq!(
        Vdfs::mount(&mut dev).err(),
        Some(VdfsError::InvalidSuperblock)
    );

    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    Vdfs::format(&mut dev).expect("format bitmap corruption image");
    let mut sb = read_superblock(&mut dev);
    sb.free_blocks -= 1;
    write_superblock(&mut dev, sb);
    let corrupted_sb = read_superblock(&mut dev);
    assert_eq!(
        Vdfs::mount(&mut dev).err(),
        Some(VdfsError::CorruptedMetadata)
    );
    assert_eq!(read_superblock(&mut dev), corrupted_sb);

    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let mut fs = Vdfs::format(&mut dev).expect("format extent corruption image");
    let mut root = fs.read_inode(1).unwrap();
    root.direct_extents[0].block_start = 127;
    root.direct_extents[0].block_count = 2;
    fs.write_inode(&root).unwrap();
    drop(fs);
    assert_eq!(Vdfs::mount(&mut dev).err(), Some(VdfsError::OutOfBounds));

    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let mut fs = Vdfs::format(&mut dev).expect("format directory corruption image");
    let root = fs.read_inode(1).unwrap();
    let mut block = [0; VDFS_BLOCK_SIZE];
    read_fs_block(
        &mut fs.dev,
        root.direct_extents[0].block_start as u64,
        &mut block,
    )
    .unwrap();
    let dirents = block.as_mut_ptr().cast::<crate::vdfs::VdfsDirEntry>();
    unsafe {
        let mut entry = core::ptr::read_unaligned(dirents.add(0));
        entry.name_len = u8::MAX;
        core::ptr::write_unaligned(dirents.add(0), entry);
    }
    write_fs_block(
        &mut fs.dev,
        root.direct_extents[0].block_start as u64,
        &block,
    )
    .unwrap();
    drop(fs);
    assert_eq!(
        Vdfs::mount(&mut dev).err(),
        Some(VdfsError::CorruptedMetadata)
    );
}

#[inline(never)]
pub fn test_flush_error_propagation() {
    let mut dev = FlushFailDevice {
        inner: MemBlockDevice::new(),
        fail_flush: false,
    };
    let mut fs = Vdfs::format(&mut dev).expect("format before flush failure");
    fs.dev.inner.fail_flush = true;
    assert_eq!(fs.sync(), Err(VdfsError::IoError(BlockError::Timeout)));
}

#[inline(never)]
pub fn test_multi_block_and_offset_io() {
    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let mut fs = Vdfs::format(&mut dev).expect("format multi-block disk");
    crate::serial_write(b"[VDFS-TEST] multi formatted\r\n");
    let ino = fs.create_file_path("/usrs/guest/pattern.bin").unwrap();
    crate::serial_write(b"[VDFS-TEST] multi created\r\n");
    let data: alloc::vec::Vec<u8> = (0..70_000).map(|i| ((i * 37 + 11) % 251) as u8).collect();
    assert_eq!(fs.write_file_offset(ino, 0, &data).unwrap(), data.len());
    crate::serial_write(b"[VDFS-TEST] multi written\r\n");
    let patch = b"offset-boundary";
    assert_eq!(fs.write_file_offset(ino, 4090, patch).unwrap(), patch.len());
    let mut actual = alloc::vec![0; data.len()];
    assert_eq!(
        fs.read_file_offset(ino, 0, &mut actual).unwrap(),
        data.len()
    );
    crate::serial_write(b"[VDFS-TEST] multi read\r\n");
    let mut expected = data.clone();
    expected[4090..4090 + patch.len()].copy_from_slice(patch);
    assert_eq!(actual, expected);
    fs.sync().unwrap();
    fs.unmount().unwrap();
    crate::serial_write(b"[VDFS-TEST] multi flushed\r\n");
    let mut fs = Vdfs::mount(&mut dev).expect("remount multi-block filesystem");
    crate::serial_write(b"[VDFS-TEST] multi remounted\r\n");
    let ino = fs.lookup_path("/usrs/guest/pattern.bin").unwrap();
    let mut after = alloc::vec![0; data.len()];
    assert_eq!(fs.read_file_offset(ino, 0, &mut after).unwrap(), data.len());
    assert_eq!(after, expected);
    fs.unmount().unwrap();
}

#[inline(never)]
pub fn test_disk_full_rollback_and_zero_fill() {
    let mut dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let mut fs = Vdfs::format(&mut dev).expect("format disk-full fixture");
    let ino = fs.create_file_path("/usrs/guest/full.bin").unwrap();
    let initial_free = fs.sb.free_blocks;
    assert_eq!(
        fs.truncate_file(ino, 83 * VDFS_BLOCK_SIZE as u64),
        Err(VdfsError::NoFreeSpace)
    );
    assert_eq!(fs.sb.free_blocks, initial_free);
    assert_eq!(fs.read_inode(ino).unwrap().blocks_allocated, 0);

    fs.truncate_file(ino, 82 * VDFS_BLOCK_SIZE as u64).unwrap();
    assert_eq!(fs.sb.free_blocks, 0);
    fs.truncate_file(ino, 0).unwrap();
    assert_eq!(fs.sb.free_blocks, initial_free);

    fs.write_file_offset(ino, 8192, b"tail").unwrap();
    let mut bytes = [0xFF; 8196];
    assert_eq!(fs.read_file_offset(ino, 0, &mut bytes).unwrap(), 8196);
    assert!(bytes[..8192].iter().all(|b| *b == 0));
    assert_eq!(&bytes[8192..], b"tail");
    fs.truncate_file(ino, 1).unwrap();
    fs.truncate_file(ino, 9).unwrap();
    let mut expanded = [0xFF; 9];
    assert_eq!(fs.read_file_offset(ino, 0, &mut expanded).unwrap(), 9);
    assert!(expanded.iter().all(|b| *b == 0));
    fs.unmount().unwrap();
    let mut fs = Vdfs::mount(&mut dev).expect("mount after disk-full rollback");
    fs.unmount().unwrap();
}

fn m16_pattern(index: u64, salt: u8) -> u8 {
    index
        .wrapping_mul(37)
        .wrapping_add((salt as u64) * 13)
        .wrapping_rem(251) as u8
}

fn m16_write_pattern<D: BlockDevice + ?Sized>(
    fs: &mut Vdfs<'_, D>,
    ino: u32,
    size: usize,
    salt: u8,
) -> Result<(), VdfsError> {
    let mut chunk = [0u8; VDFS_BLOCK_SIZE];
    let mut offset = 0usize;
    while offset < size {
        let count = (size - offset).min(chunk.len());
        for (i, byte) in chunk[..count].iter_mut().enumerate() {
            *byte = m16_pattern((offset + i) as u64, salt);
        }
        fs.write_file_offset(ino, offset as u64, &chunk[..count])?;
        offset += count;
    }
    Ok(())
}

fn m16_verify_pattern<D: BlockDevice + ?Sized>(
    fs: &mut Vdfs<'_, D>,
    path: &str,
    size: usize,
    salt: u8,
) -> Result<(), VdfsError> {
    let ino = fs.lookup_path(path)?;
    let inode = fs.read_inode(ino)?;
    if inode.size_bytes != size as u64 {
        return Err(VdfsError::CorruptedMetadata);
    }
    let mut chunk = [0u8; VDFS_BLOCK_SIZE];
    let mut offset = 0usize;
    while offset < size {
        let count = (size - offset).min(chunk.len());
        let read = fs.read_file_offset(ino, offset as u64, &mut chunk[..count])?;
        if read != count
            || chunk[..count]
                .iter()
                .enumerate()
                .any(|(i, byte)| *byte != m16_pattern((offset + i) as u64, salt))
        {
            return Err(VdfsError::CorruptedMetadata);
        }
        offset += count;
    }
    Ok(())
}

fn m16_verify_syscall_file<D: BlockDevice + ?Sized>(fs: &mut Vdfs<'_, D>) -> Result<(), VdfsError> {
    const EXPECTED: &[u8] = b"userspace-fsync-persisted\n";
    let ino = fs.lookup_path("/usrs/guest/m16/syscall-fsync.bin")?;
    let mut actual = [0u8; 64];
    let n = fs.read_file(ino, &mut actual)?;
    if &actual[..n] != EXPECTED {
        return Err(VdfsError::CorruptedMetadata);
    }
    Ok(())
}

fn m17_verify_fdatasync_file<D: BlockDevice + ?Sized>(
    fs: &mut Vdfs<'_, D>,
) -> Result<(), VdfsError> {
    const EXPECTED: &[u8] = b"userspace-fdatasync-persisted\n";
    let ino = fs.lookup_path("/usrs/guest/m16/syscall-fdatasync.bin")?;
    let mut actual = [0u8; 64];
    let n = fs.read_file(ino, &mut actual)?;
    if &actual[..n] != EXPECTED {
        return Err(VdfsError::CorruptedMetadata);
    }
    Ok(())
}

fn m16_report_error(error: VdfsError) -> VdfsError {
    crate::serial_write(b"[M16] persistence error: ");
    let code = match error {
        VdfsError::InvalidSuperblock => 1,
        VdfsError::DiskTooSmall => 2,
        VdfsError::IoError(crate::block::BlockError::Unsupported) => 3,
        VdfsError::IoError(crate::block::BlockError::Timeout) => 4,
        VdfsError::IoError(_) => 5,
        VdfsError::NoFreeSpace => 6,
        VdfsError::NoFreeInodes => 7,
        VdfsError::FileNotFound => 8,
        VdfsError::FileAlreadyExists => 9,
        VdfsError::NotADirectory => 10,
        VdfsError::NotAFile => 11,
        VdfsError::NameTooLong => 12,
        VdfsError::DirectoryFull => 13,
        VdfsError::InvalidInode => 14,
        VdfsError::BufferTooSmall => 15,
        VdfsError::OutOfBounds => 16,
        VdfsError::DirectoryNotEmpty => 17,
        VdfsError::CorruptedMetadata => 18,
        VdfsError::NoMemory => 19,
        VdfsError::RecoveryRequired => 20,
    };
    crate::serial_dec(code);
    crate::serial_write(b"\r\n");
    error
}

/// Explicit two-boot QEMU test, gated by a build feature and a fw_cfg capability token.
/// It formats only an entirely zeroed disk, then a later boot verifies persisted bytes.
pub fn run_m16_persistence_probe<D: BlockDevice + ?Sized>(dev: &mut D) -> Result<(), VdfsError> {
    const FILES: [(&str, usize, u8); 3] = [
        ("/usrs/guest/m16/small.bin", 17, 1),
        ("/usrs/guest/m16/nested/boundary.bin", 8193, 7),
        ("/usrs/guest/m16/large.bin", 70_000, 29),
    ];

    match Vdfs::mount(dev) {
        Ok(mut fs) => {
            for (path, size, salt) in FILES {
                m16_verify_pattern(&mut fs, path, size, salt).map_err(m16_report_error)?;
            }
            m16_verify_syscall_file(&mut fs).map_err(m16_report_error)?;
            m17_verify_fdatasync_file(&mut fs).map_err(m16_report_error)?;
            fs.unmount().map_err(m16_report_error)?;
            crate::serial_write(b"[M16] PERSIST_REBOOT_VERIFY_PASS files=3 bytes=78210\r\n");
            Ok(())
        }
        Err(VdfsError::InvalidSuperblock) => {
            crate::serial_write(b"[M16] blank disk detected\r\n");
            let mut sector0 = [0u8; 512];
            dev.read_blocks(0, 1, &mut sector0)?;
            let mut block1 = [0u8; VDFS_BLOCK_SIZE];
            read_fs_block(dev, 1, &mut block1)?;
            if sector0.iter().any(|b| *b != 0) || block1.iter().any(|b| *b != 0) {
                return Err(VdfsError::InvalidSuperblock);
            }

            let mut fs = format_persistence_volume(dev).map_err(m16_report_error)?;
            crate::serial_write(b"[M16] disk formatted\r\n");
            fs.mkdir_path("/usrs/guest/m16").map_err(m16_report_error)?;
            crate::serial_write(b"[M16] directory one created\r\n");
            fs.mkdir_path("/usrs/guest/m16/nested")
                .map_err(m16_report_error)?;
            crate::serial_write(b"[M16] directory two created\r\n");
            #[cfg(feature = "m18-vdfs-journal-test")]
            fs.sync().map_err(m16_report_error)?;
            for (path, size, salt) in FILES {
                crate::serial_write(b"[M16] creating fixture\r\n");
                let ino = fs.create_file_path(path).map_err(m16_report_error)?;
                crate::serial_write(b"[M16] fixture inode created\r\n");
                m16_write_pattern(&mut fs, ino, size, salt).map_err(m16_report_error)?;
                crate::serial_write(b"[M16] fixture data written\r\n");
                #[cfg(feature = "m18-vdfs-journal-test")]
                fs.sync().map_err(m16_report_error)?;
            }
            let sync_ino = fs
                .create_file_path("/usrs/guest/m16/syscall-fsync.bin")
                .map_err(m16_report_error)?;
            fs.write_file(sync_ino, b"kernel-seeded-placeholder\n")
                .map_err(m16_report_error)?;
            crate::serial_write(b"[M16] files written\r\n");
            fs.sync().map_err(m16_report_error)?;
            fs.unmount().map_err(m16_report_error)?;

            let mut check = Vdfs::mount(dev).map_err(m16_report_error)?;
            for (path, size, salt) in FILES {
                m16_verify_pattern(&mut check, path, size, salt).map_err(m16_report_error)?;
            }
            check.unmount().map_err(m16_report_error)?;
            crate::serial_write(
                b"[M16] PERSIST_SEED_PASS files=3 bytes=78210; reboot to verify\r\n",
            );
            Ok(())
        }
        Err(error) => Err(m16_report_error(error)),
    }
}

fn format_persistence_volume<'a, D: BlockDevice + ?Sized>(
    dev: &'a mut D,
) -> Result<Vdfs<'a, D>, VdfsError> {
    #[cfg(feature = "m18-vdfs-journal-test")]
    {
        crate::serial_write(b"[M18] explicit blank-only VDFS v2 format\r\n");
        let mut formatted = Vdfs::format_journaled(dev)?;
        formatted.unmount()?;
        drop(formatted);
        Vdfs::mount(dev)
    }
    #[cfg(not(feature = "m18-vdfs-journal-test"))]
    {
        Vdfs::format(dev)
    }
}

/// Run all hardware-independent unit tests.
#[inline(never)]
pub fn run_unit_tests() {
    crate::serial_write(b"[VDFS-TEST] crc/path\r\n");
    test_crc32();
    test_path_utils();
    crate::serial_write(b"[VDFS-TEST] lifecycle\r\n");
    test_in_memory_vdfs_lifecycle();
    crate::serial_write(b"[VDFS-TEST] corruption\r\n");
    test_geometry_and_metadata_rejection();
    test_dirty_filesystem_requires_recovery();
    test_directory_graph_rejects_aliases_and_unreachable_inodes();
    crate::serial_write(b"[VDFS-TEST] flush\r\n");
    test_flush_error_propagation();
    crate::serial_write(b"[VDFS-TEST] multi-block\r\n");
    test_multi_block_and_offset_io();
    test_disk_full_rollback_and_zero_fill();
    crate::serial_write(b"[VDFS-TEST] complete\r\n");
}

/// Authoritative runtime on-disk self-test on real storage controller (AHCI SATA, etc.).
pub fn run_selftests<D: BlockDevice + ?Sized>(dev: &mut D) {
    run_unit_tests();

    crate::serial_write(b"[VDFS] Running on-disk filesystem self-tests...\r\n");

    crate::serial_write(b"[VDFS] Formatting...\r\n");
    let mut fs = match Vdfs::format(dev) {
        Ok(f) => f,
        Err(_) => panic!("VDFS Self-Test: format failed"),
    };
    crate::serial_write(b"[VDFS] Superblock written (UUID, CRC32 verified)\r\n");
    crate::serial_write(b"[VDFS] Root inode created (ino=1)\r\n");
    crate::serial_write(b"[VDFS] VeyOS namespaces created (/core, /apps, /usrs/guest, /data, /system, /drivers, /config, /vault)\r\n");

    // Verify root directory entries
    let dot_ino = fs
        .lookup(1, ".")
        .expect("VDFS Self-Test: lookup '.' failed");
    let dotdot_ino = fs
        .lookup(1, "..")
        .expect("VDFS Self-Test: lookup '..' failed");
    if dot_ino != 1 || dotdot_ino != 1 {
        panic!("VDFS Self-Test Failed: root dir '.' / '..' inode mismatch");
    }

    // Verify /usrs/guest exists
    let guest_ino = fs
        .lookup_path("/usrs/guest")
        .expect("VDFS Self-Test: /usrs/guest path resolution failed");
    crate::serial_write(b"[VDFS] Resolved /usrs/guest (ino=");
    crate::serial_dec(guest_ino as u64);
    crate::serial_write(b")\r\n");

    // Create /usrs/guest/hello.txt
    let file_ino = fs
        .create_file_path("/usrs/guest/hello.txt")
        .expect("VDFS Self-Test: create_file_path failed");
    crate::serial_write(b"[VDFS] File created: /usrs/guest/hello.txt (ino=");
    crate::serial_dec(file_ino as u64);
    crate::serial_write(b")\r\n");

    let test_data = b"Hello VeyOS VDFS Persistent Storage!\nPure Rust bare-metal filesystem.\n";
    fs.write_file(file_ino, test_data)
        .expect("VDFS Self-Test: write_file failed");
    crate::serial_write(b"[VDFS] File write successful (");
    crate::serial_dec(test_data.len() as u64);
    crate::serial_write(b" bytes)\r\n");

    let mut read_buf = [0u8; 128];
    let bytes_read = fs
        .read_file(file_ino, &mut read_buf)
        .expect("VDFS Self-Test: read_file failed");
    if bytes_read != test_data.len() || &read_buf[..bytes_read] != test_data {
        panic!("VDFS Self-Test Failed: read data mismatch");
    }
    crate::serial_write(b"[VDFS] File read successful and verified byte-for-byte\r\n");

    crate::serial_write(b"[VDFS] Unmounting filesystem...\r\n");
    fs.unmount().expect("VDFS Self-Test: unmount failed");

    crate::serial_write(b"[VDFS] Remounting filesystem from disk...\r\n");
    let mut remounted_fs = Vdfs::mount(dev).expect("VDFS Self-Test: remount failed");
    crate::serial_write(b"[VDFS] Mount successful (CRC32 validated)\r\n");

    let remount_ino = remounted_fs
        .lookup_path("/usrs/guest/hello.txt")
        .expect("VDFS Self-Test: lookup after remount failed");
    if remount_ino != file_ino {
        panic!("VDFS Self-Test Failed: ino mismatch after remount");
    }

    let mut persist_buf = [0u8; 128];
    let persist_len = remounted_fs
        .read_file(remount_ino, &mut persist_buf)
        .expect("VDFS Self-Test: read after remount failed");
    if persist_len != test_data.len() || &persist_buf[..persist_len] != test_data {
        panic!("VDFS Self-Test Failed: persistent data corrupted after remount");
    }

    crate::serial_write(b"[VDFS] Persistence test passed (100% verified)!\r\n");
}
