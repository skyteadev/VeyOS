//! Comprehensive VFS Test Suite.
//!
//! Tests path canonicalization, file handles, seeking, truncation, directory iteration,
//! permissions, error safety, and memory-backed VFS lifecycle operations.

use crate::block::MemBlockDevice;
use crate::vdfs::Vdfs;
use crate::vfs::dir::VfsDirEntry;
use crate::vfs::error::VfsError;
use crate::vfs::file::{FileHandleTable, OpenFlags};
use crate::vfs::inode::{Credentials, VfsFileType, VfsMetadata};
use crate::vfs::mount::{FileSystem, VdfsFileSystem};
use crate::vfs::path::{is_valid_component, normalize_path, split_path, MAX_PATH};

pub fn test_path_normalization() {
    let mut buf = [0u8; MAX_PATH];

    // 1. Root and standard paths
    assert_eq!(normalize_path("/", "/", &mut buf).unwrap(), "/");
    assert_eq!(normalize_path("/core", "/", &mut buf).unwrap(), "/core");
    assert_eq!(
        normalize_path("/usrs/guest/file.txt", "/", &mut buf).unwrap(),
        "/usrs/guest/file.txt"
    );

    // 2. Relative paths with CWD
    assert_eq!(
        normalize_path("notes.txt", "/usrs/guest", &mut buf).unwrap(),
        "/usrs/guest/notes.txt"
    );
    assert_eq!(
        normalize_path("sub/test", "/data", &mut buf).unwrap(),
        "/data/sub/test"
    );

    // 3. Dot (.) and DotDot (..) resolution
    assert_eq!(
        normalize_path("/usrs/guest/../guest/file.txt", "/", &mut buf).unwrap(),
        "/usrs/guest/file.txt"
    );
    assert_eq!(
        normalize_path("/core/../apps/../system", "/", &mut buf).unwrap(),
        "/system"
    );

    // 4. Root containment: cannot escape /
    assert_eq!(normalize_path("/..", "/", &mut buf).unwrap(), "/");
    assert_eq!(
        normalize_path("/../../../core", "/", &mut buf).unwrap(),
        "/core"
    );
    assert_eq!(
        normalize_path("../../..", "/usrs/guest", &mut buf).unwrap(),
        "/"
    );

    // 5. Multiple slashes
    assert_eq!(
        normalize_path("///core///boot///", "/", &mut buf).unwrap(),
        "/core/boot"
    );

    // 6. Tilde (~) expansion
    assert_eq!(normalize_path("~", "/", &mut buf).unwrap(), "/usrs/guest");
    assert_eq!(
        normalize_path("~/docs/plan.md", "/", &mut buf).unwrap(),
        "/usrs/guest/docs/plan.md"
    );

    // 7. Split path
    let (p1, b1) = split_path("/usrs/guest/file.txt");
    assert_eq!(p1, Some("/usrs/guest"));
    assert_eq!(b1, "file.txt");

    let (p2, b2) = split_path("/core");
    assert_eq!(p2, Some("/"));
    assert_eq!(b2, "core");

    assert!(is_valid_component("valid_file.rs"));
    assert!(!is_valid_component("."));
    assert!(!is_valid_component(".."));
    assert!(!is_valid_component("invalid/name"));
}

pub fn test_permissions() {
    let cred_root = Credentials::ROOT;
    let cred_guest = Credentials::GUEST;
    let cred_other = Credentials {
        uid: 2000,
        gid: 2000,
    };

    let meta = VfsMetadata {
        ino: 100,
        file_type: VfsFileType::File,
        size: 1024,
        blocks: 1,
        mode: 0o750, // rwxr-x---
        uid: 1000,
        gid: 1000,
        link_count: 1,
        created_at: 0,
        modified_at: 0,
    };

    // Root can do everything
    assert!(meta.can_read(&cred_root));
    assert!(meta.can_write(&cred_root));
    assert!(meta.can_execute(&cred_root));

    // Owner (guest 1000) has rwx
    assert!(meta.can_read(&cred_guest));
    assert!(meta.can_write(&cred_guest));
    assert!(meta.can_execute(&cred_guest));

    // Other (2000) has no permissions (0)
    assert!(!meta.can_read(&cred_other));
    assert!(!meta.can_write(&cred_other));
    assert!(!meta.can_execute(&cred_other));
}

pub fn test_file_handle_table() {
    let mut table = FileHandleTable::new();

    let h1 = table
        .allocate(1, 10, OpenFlags::READ, 0)
        .expect("allocate h1");
    let h2 = table
        .allocate(1, 11, OpenFlags::WRITE, 100)
        .expect("allocate h2");

    assert_eq!(h1, 1);
    assert_eq!(h2, 2);

    {
        let f1 = table.get(h1).expect("get h1");
        assert_eq!(f1.ino, 10);
        assert_eq!(f1.offset, 0);
    }
    {
        let f2 = table.get_mut(h2).expect("get_mut h2");
        assert_eq!(f2.ino, 11);
        assert_eq!(f2.offset, 100);
        f2.offset += 50;
    }
    {
        let f2 = table.get(h2).expect("get h2 after update");
        assert_eq!(f2.offset, 150);
    }

    table.free(h1).expect("free h1");
    assert!(table.get(h1).is_err());

    // Slot 1 reused
    let h3 = table
        .allocate(1, 12, OpenFlags::RDWR, 0)
        .expect("allocate h3");
    assert_eq!(h3, 1);
}

pub fn test_vfs_mem_lifecycle() {
    let mut mem_dev = MemBlockDevice::<{ 1024 * 512 }, 512>::new();
    let vdfs = Vdfs::format(&mut mem_dev).expect("VDFS format");
    let mut fs = VdfsFileSystem::new(vdfs);

    // 1. Check Root Directory Inode
    assert_eq!(fs.root_inode(), 1);
    let root_meta = fs.stat(1).expect("stat root");
    assert!(root_meta.is_dir());

    // 2. Lookup standard namespaces
    let usrs_ino = fs.lookup(1, "usrs").expect("lookup usrs");
    assert_eq!(usrs_ino, 4);

    let guest_ino = fs.lookup(usrs_ino, "guest").expect("lookup guest");
    assert_eq!(guest_ino, 10);

    // 3. Create nested file and directory
    let docs_ino = fs
        .mkdir(guest_ino, "docs", 0o755, 1000, 1000)
        .expect("mkdir docs");
    assert!(docs_ino > 10);

    let readme_ino = fs
        .create_file(docs_ino, "readme.txt", 0o644, 1000, 1000)
        .expect("create readme.txt");
    assert!(readme_ino > docs_ino);

    // 4. Write data with offset and seek
    let text1 = b"VeyOS Virtual Filesystem Abstraction.\n";
    let n1 = fs.write_file(readme_ino, 0, text1).expect("write 1");
    assert_eq!(n1, text1.len());

    let text2 = b"Persistent Storage Layer.\n";
    let n2 = fs
        .write_file(readme_ino, text1.len() as u64, text2)
        .expect("write 2");
    assert_eq!(n2, text2.len());

    // 5. Read back data
    let mut read_buf = [0u8; 128];
    let total_len = text1.len() + text2.len();
    let r_len = fs
        .read_file(readme_ino, 0, &mut read_buf)
        .expect("read file");
    assert_eq!(r_len, total_len);
    assert_eq!(&read_buf[..text1.len()], text1);
    assert_eq!(&read_buf[text1.len()..total_len], text2);

    // 6. Test Truncation
    fs.truncate_file(readme_ino, text1.len() as u64)
        .expect("truncate");
    let meta_trunc = fs.stat(readme_ino).expect("stat after truncate");
    assert_eq!(meta_trunc.size, text1.len() as u64);

    // 7. Test Directory Iteration
    let mut dir_entry = VfsDirEntry::empty();
    let mut entries_found = 0usize;
    let mut idx = 0;
    while fs.read_dir(docs_ino, idx, &mut dir_entry).unwrap_or(false) {
        let name = dir_entry.name_str().expect("valid utf8");
        if name == "." || name == ".." || name == "readme.txt" {
            entries_found += 1;
        }
        idx += 1;
    }
    assert_eq!(entries_found, 3); // ., .., readme.txt

    // 8. Test Non-Empty rmdir (must fail)
    let rmdir_res = fs.rmdir(guest_ino, "docs");
    assert_eq!(rmdir_res, Err(VfsError::DirectoryNotEmpty));

    // 9. Unlink file and rmdir
    fs.unlink(docs_ino, "readme.txt").expect("unlink readme");
    assert!(fs.lookup(docs_ino, "readme.txt").is_err());

    fs.rmdir(guest_ino, "docs").expect("rmdir docs");
    assert!(fs.lookup(guest_ino, "docs").is_err());
}

/// Execute all VFS unit tests.
pub fn run_all() {
    crate::serial_write(b"[VFS] Running Virtual Filesystem self-tests...\r\n");
    crate::vdfs::tests::run_unit_tests();
    test_path_normalization();
    test_permissions();
    test_file_handle_table();
    test_vfs_mem_lifecycle();
    crate::serial_write(b"[VFS] All self-tests passed successfully (4/4)!\r\n");
}
