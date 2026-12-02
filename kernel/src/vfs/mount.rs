//! VFS Mount Subsystem and FileSystem Trait Abstraction.
//!
//! Decouples high-level VFS semantics from low-level storage engines (VDFS, RAMFS, etc.).

use crate::block::BlockDevice;
use crate::vdfs::object::{INODE_TYPE_DIR, INODE_TYPE_FILE, INODE_TYPE_SYMLINK};
use crate::vdfs::Vdfs;
use crate::vfs::dir::VfsDirEntry;
use crate::vfs::error::VfsError;
use crate::vfs::inode::{VfsFileType, VfsMetadata};

pub const MAX_MOUNTS: usize = 8;

/// Filesystem statistics descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfsStatFs {
    pub total_blocks: u64,
    pub free_blocks: u64,
    pub block_size: u32,
    pub total_inodes: u32,
    pub free_inodes: u32,
}

/// Abstract FileSystem trait defining operations all concrete filesystems must implement.
pub trait FileSystem {
    fn name(&self) -> &'static str;
    fn root_inode(&self) -> u64;
    fn lookup(&mut self, parent_ino: u64, name: &str) -> Result<u64, VfsError>;
    fn stat(&mut self, ino: u64) -> Result<VfsMetadata, VfsError>;
    fn create_file(
        &mut self,
        parent_ino: u64,
        name: &str,
        mode: u16,
        owner: u32,
        group: u32,
    ) -> Result<u64, VfsError>;
    fn mkdir(
        &mut self,
        parent_ino: u64,
        name: &str,
        mode: u16,
        owner: u32,
        group: u32,
    ) -> Result<u64, VfsError>;
    fn rmdir(&mut self, parent_ino: u64, name: &str) -> Result<(), VfsError>;
    fn unlink(&mut self, parent_ino: u64, name: &str) -> Result<(), VfsError>;
    fn read_file(&mut self, ino: u64, offset: u64, buf: &mut [u8]) -> Result<usize, VfsError>;
    fn write_file(&mut self, ino: u64, offset: u64, data: &[u8]) -> Result<usize, VfsError>;
    fn truncate_file(&mut self, ino: u64, new_size: u64) -> Result<(), VfsError>;
    fn read_dir(
        &mut self,
        dir_ino: u64,
        index: usize,
        out_entry: &mut VfsDirEntry,
    ) -> Result<bool, VfsError>;
    fn chmod(&mut self, ino: u64, mode: u16) -> Result<(), VfsError>;
    fn chown(&mut self, ino: u64, owner: u32, group: u32) -> Result<(), VfsError>;
    fn sync(&mut self) -> Result<(), VfsError>;
    fn statfs(&mut self) -> Result<VfsStatFs, VfsError>;
}

/// VDFS Adapter implementing the FileSystem trait over a generic BlockDevice.
pub struct VdfsFileSystem<'a, D: BlockDevice + ?Sized> {
    pub inner: Vdfs<'a, D>,
}

impl<'a, D: BlockDevice + ?Sized> VdfsFileSystem<'a, D> {
    pub fn new(inner: Vdfs<'a, D>) -> Self {
        Self { inner }
    }
}

impl<'a, D: BlockDevice + ?Sized> FileSystem for VdfsFileSystem<'a, D> {
    fn name(&self) -> &'static str {
        "vdfs"
    }

    fn root_inode(&self) -> u64 {
        self.inner.sb.root_inode as u64
    }

    fn lookup(&mut self, parent_ino: u64, name: &str) -> Result<u64, VfsError> {
        let ino = self.inner.lookup(parent_ino as u32, name)?;
        Ok(ino as u64)
    }

    fn stat(&mut self, ino: u64) -> Result<VfsMetadata, VfsError> {
        let inode = self.inner.read_inode(ino as u32)?;
        let file_type = match inode.file_type {
            INODE_TYPE_FILE => VfsFileType::File,
            INODE_TYPE_DIR => VfsFileType::Directory,
            INODE_TYPE_SYMLINK => VfsFileType::Symlink,
            _ => VfsFileType::Unknown,
        };

        Ok(VfsMetadata {
            ino: inode.ino as u64,
            file_type,
            size: inode.size_bytes,
            blocks: inode.blocks_allocated,
            mode: inode.permissions,
            uid: inode.owner_id,
            gid: inode.group_id,
            link_count: inode.link_count,
            created_at: inode.created_at,
            modified_at: inode.modified_at,
        })
    }

    fn create_file(
        &mut self,
        parent_ino: u64,
        name: &str,
        mode: u16,
        owner: u32,
        group: u32,
    ) -> Result<u64, VfsError> {
        let ino = self.inner.create_file(parent_ino as u32, name)?;
        let _ = self.inner.chmod(ino, mode);
        let _ = self.inner.chown(ino, owner, group);
        Ok(ino as u64)
    }

    fn mkdir(
        &mut self,
        parent_ino: u64,
        name: &str,
        mode: u16,
        owner: u32,
        group: u32,
    ) -> Result<u64, VfsError> {
        let ino = self.inner.mkdir(parent_ino as u32, name)?;
        let _ = self.inner.chmod(ino, mode);
        let _ = self.inner.chown(ino, owner, group);
        Ok(ino as u64)
    }

    fn rmdir(&mut self, parent_ino: u64, name: &str) -> Result<(), VfsError> {
        let target_ino = self.inner.lookup(parent_ino as u32, name)?;
        let inode = self.inner.read_inode(target_ino)?;
        if inode.file_type != INODE_TYPE_DIR {
            return Err(VfsError::NotADirectory);
        }
        if !self.inner.is_dir_empty(target_ino)? {
            return Err(VfsError::DirectoryNotEmpty);
        }
        self.inner.remove_dir_entry(parent_ino as u32, name)?;
        self.inner.free_inode(target_ino)?;
        Ok(())
    }

    fn unlink(&mut self, parent_ino: u64, name: &str) -> Result<(), VfsError> {
        let target_ino = self.inner.lookup(parent_ino as u32, name)?;
        let inode = self.inner.read_inode(target_ino)?;
        if inode.file_type == INODE_TYPE_DIR {
            return Err(VfsError::IsADirectory);
        }
        self.inner.remove_dir_entry(parent_ino as u32, name)?;
        self.inner.free_inode(target_ino)?;
        Ok(())
    }

    fn read_file(&mut self, ino: u64, offset: u64, buf: &mut [u8]) -> Result<usize, VfsError> {
        let n = self.inner.read_file_offset(ino as u32, offset, buf)?;
        Ok(n)
    }

    fn write_file(&mut self, ino: u64, offset: u64, data: &[u8]) -> Result<usize, VfsError> {
        let n = self.inner.write_file_offset(ino as u32, offset, data)?;
        Ok(n)
    }

    fn truncate_file(&mut self, ino: u64, new_size: u64) -> Result<(), VfsError> {
        self.inner.truncate_file(ino as u32, new_size)?;
        Ok(())
    }

    fn read_dir(
        &mut self,
        dir_ino: u64,
        index: usize,
        out_entry: &mut VfsDirEntry,
    ) -> Result<bool, VfsError> {
        if let Some(entry) = self.inner.read_dir_entry(dir_ino as u32, index)? {
            let ftype = match entry.entry_type as u16 {
                INODE_TYPE_DIR => VfsFileType::Directory,
                INODE_TYPE_FILE => VfsFileType::File,
                INODE_TYPE_SYMLINK => VfsFileType::Symlink,
                _ => VfsFileType::Unknown,
            };
            *out_entry = VfsDirEntry::new(entry.ino as u64, ftype, entry.name_bytes())
                .ok_or(VfsError::NameTooLong)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn chmod(&mut self, ino: u64, mode: u16) -> Result<(), VfsError> {
        self.inner.chmod(ino as u32, mode)?;
        Ok(())
    }

    fn chown(&mut self, ino: u64, owner: u32, group: u32) -> Result<(), VfsError> {
        self.inner.chown(ino as u32, owner, group)?;
        Ok(())
    }

    fn sync(&mut self) -> Result<(), VfsError> {
        self.inner.sync()?;
        Ok(())
    }

    fn statfs(&mut self) -> Result<VfsStatFs, VfsError> {
        Ok(VfsStatFs {
            total_blocks: self.inner.sb.total_blocks,
            free_blocks: self.inner.sb.free_blocks,
            block_size: self.inner.sb.block_size,
            total_inodes: self.inner.sb.inode_count,
            free_inodes: self.inner.sb.free_inodes,
        })
    }
}

/// Metadata description for an active mount point.
#[derive(Debug, Clone, Copy)]
pub struct MountInfo {
    pub mount_id: u32,
    pub path_len: usize,
    pub path: [u8; 64],
    pub fs_name: &'static str,
    pub in_use: bool,
}

impl MountInfo {
    pub const fn empty() -> Self {
        Self {
            mount_id: 0,
            path_len: 0,
            path: [0; 64],
            fs_name: "",
            in_use: false,
        }
    }

    pub fn path_str(&self) -> &str {
        let len = self.path_len.min(64);
        core::str::from_utf8(&self.path[..len]).unwrap_or("/")
    }
}
