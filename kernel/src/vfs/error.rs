//! VFS Error Types and Result Definition.
//!
//! Provides unified error handling across all filesystem implementations in VeyOS.

use crate::block::BlockError;
use crate::vdfs::bitmap::VdfsError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfsError {
    NotFound,
    AlreadyExists,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    PermissionDenied,
    InvalidHandle,
    InvalidPath,
    NoSpace,
    IoError,
    ReadOnly,
    BadSeek,
    TooManyOpenFiles,
    NameTooLong,
    Corrupted,
    NotMounted,
    Busy,
    InvalidArg,
}

pub type VfsResult<T> = Result<T, VfsError>;

impl From<VdfsError> for VfsError {
    fn from(err: VdfsError) -> Self {
        match err {
            VdfsError::InvalidSuperblock => VfsError::Corrupted,
            VdfsError::DiskTooSmall => VfsError::NoSpace,
            VdfsError::IoError(_) => VfsError::IoError,
            VdfsError::NoFreeSpace => VfsError::NoSpace,
            VdfsError::NoFreeInodes => VfsError::NoSpace,
            VdfsError::FileNotFound => VfsError::NotFound,
            VdfsError::FileAlreadyExists => VfsError::AlreadyExists,
            VdfsError::NotADirectory => VfsError::NotADirectory,
            VdfsError::NotAFile => VfsError::IsADirectory,
            VdfsError::NameTooLong => VfsError::NameTooLong,
            VdfsError::DirectoryFull => VfsError::NoSpace,
            VdfsError::InvalidInode => VfsError::NotFound,
            VdfsError::BufferTooSmall => VfsError::InvalidArg,
            VdfsError::OutOfBounds => VfsError::BadSeek,
            VdfsError::DirectoryNotEmpty => VfsError::DirectoryNotEmpty,
            VdfsError::CorruptedMetadata => VfsError::Corrupted,
            VdfsError::RecoveryRequired => VfsError::Corrupted,
            VdfsError::NoMemory => VfsError::NoSpace,
        }
    }
}

impl From<BlockError> for VfsError {
    fn from(err: BlockError) -> Self {
        match err {
            BlockError::ReadOnly => VfsError::ReadOnly,
            BlockError::OutOfBounds | BlockError::InvalidLba => VfsError::BadSeek,
            _ => VfsError::IoError,
        }
    }
}
