//! VCL Error types and unified Result alias.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VclError {
    InvalidSyscall,
    InvalidPointer,
    BadAddress,
    BadFileDescriptor,
    TooManyOpenFiles,
    ProcessNotFound,
    ThreadNotFound,
    PermissionDenied,
    OutOfMemory,
    InvalidArgument,
    IoError,
    ExecutableFormatError,
    BufferTooSmall,
    Interrupted,
    NotImplemented,
    ResourceBusy,
    AlreadyExists,
    NotFound,
    IsADirectory,
    NotADirectory,
    PipeClosed,
    NoChild,
}

impl VclError {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidSyscall => "invalid syscall number",
            Self::InvalidPointer => "invalid userspace pointer",
            Self::BadAddress => "bad memory address",
            Self::BadFileDescriptor => "bad file descriptor",
            Self::TooManyOpenFiles => "too many open files",
            Self::ProcessNotFound => "process not found",
            Self::ThreadNotFound => "thread not found",
            Self::PermissionDenied => "permission denied",
            Self::OutOfMemory => "out of memory",
            Self::InvalidArgument => "invalid argument",
            Self::IoError => "I/O error",
            Self::ExecutableFormatError => "executable format error",
            Self::BufferTooSmall => "buffer too small",
            Self::Interrupted => "operation interrupted",
            Self::NotImplemented => "syscall/feature not implemented",
            Self::ResourceBusy => "resource busy",
            Self::AlreadyExists => "file or resource already exists",
            Self::NotFound => "no such file or directory",
            Self::IsADirectory => "is a directory",
            Self::NotADirectory => "not a directory",
            Self::PipeClosed => "broken pipe",
            Self::NoChild => "no waitable child",
        }
    }
}

pub type VclResult<T> = Result<T, VclError>;
