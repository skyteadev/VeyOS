//! VFS Inode, Metadata, and Permission Checking Definitions.
//!
//! Provides filesystem-independent metadata and VeyAuth-ready credential validation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfsFileType {
    File,
    Directory,
    Symlink,
    BlockDevice,
    CharDevice,
    Unknown,
}

impl VfsFileType {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Directory => "dir",
            Self::Symlink => "link",
            Self::BlockDevice => "blk",
            Self::CharDevice => "chr",
            Self::Unknown => "unknown",
        }
    }
}

/// Minimal kernel credential representation (compatible with future VeyAuth integration).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credentials {
    pub uid: u32,
    pub gid: u32,
}

impl Credentials {
    pub const ROOT: Self = Self { uid: 0, gid: 0 };
    pub const GUEST: Self = Self {
        uid: 1000,
        gid: 1000,
    };

    pub const fn is_root(&self) -> bool {
        self.uid == 0
    }
}

/// Filesystem-independent object metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfsMetadata {
    pub ino: u64,
    pub file_type: VfsFileType,
    pub size: u64,
    pub blocks: u64,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub link_count: u32,
    pub created_at: u64,
    pub modified_at: u64,
}

impl VfsMetadata {
    pub const fn is_dir(&self) -> bool {
        matches!(self.file_type, VfsFileType::Directory)
    }

    pub const fn is_file(&self) -> bool {
        matches!(self.file_type, VfsFileType::File)
    }

    /// Check if a credential has read permission.
    pub fn can_read(&self, creds: &Credentials) -> bool {
        if creds.is_root() {
            return true;
        }
        if creds.uid == self.uid {
            return (self.mode & 0o400) != 0;
        }
        if creds.gid == self.gid {
            return (self.mode & 0o040) != 0;
        }
        (self.mode & 0o004) != 0
    }

    /// Check if a credential has write permission.
    pub fn can_write(&self, creds: &Credentials) -> bool {
        if creds.is_root() {
            return true;
        }
        if creds.uid == self.uid {
            return (self.mode & 0o200) != 0;
        }
        if creds.gid == self.gid {
            return (self.mode & 0o020) != 0;
        }
        (self.mode & 0o002) != 0
    }

    /// Check if a credential has execute/traverse permission.
    pub fn can_execute(&self, creds: &Credentials) -> bool {
        if creds.is_root() {
            return true;
        }
        if creds.uid == self.uid {
            return (self.mode & 0o100) != 0;
        }
        if creds.gid == self.gid {
            return (self.mode & 0o010) != 0;
        }
        (self.mode & 0o001) != 0
    }
}
