//! Windows / NT-style ABI Compatibility Foundation.

use crate::vcl::abi::{SyscallArgs, SyscallNumber};
use crate::vcl::error::{VclError, VclResult};

/// Strongly typed Win32 / NT Handle abstraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Handle(pub u64);

impl Handle {
    pub const INVALID: Self = Self(!0);
    pub const CURRENT_PROCESS: Self = Self(!0 - 1);
    pub const CURRENT_THREAD: Self = Self(!0 - 2);

    pub const fn new(val: u64) -> Self {
        Self(val)
    }

    pub const fn is_valid(self) -> bool {
        self.0 != Self::INVALID.0 && self.0 != 0
    }
}

// Windows NTSTATUS status codes
pub const STATUS_SUCCESS: u32 = 0x0000_0000;
pub const STATUS_UNSUCCESSFUL: u32 = 0xC000_0001;
pub const STATUS_NOT_IMPLEMENTED: u32 = 0xC000_0002;
pub const STATUS_INVALID_INFO_CLASS: u32 = 0xC000_0003;
pub const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
pub const STATUS_INVALID_HANDLE: u32 = 0xC000_0008;
pub const STATUS_INVALID_PARAMETER: u32 = 0xC000_000D;
pub const STATUS_NO_MEMORY: u32 = 0xC000_0017;
pub const STATUS_ACCESS_DENIED: u32 = 0xC000_0022;
pub const STATUS_BUFFER_TOO_SMALL: u32 = 0xC000_0023;
pub const STATUS_OBJECT_NAME_NOT_FOUND: u32 = 0xC000_0034;
pub const STATUS_OBJECT_NAME_COLLISION: u32 = 0xC000_0035;

/// NT-style Object Category models for future Win32/NT subsystem expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NtObjectType {
    Process,
    Thread,
    File,
    Section,
    Event,
    Mutant,
    Semaphore,
    Timer,
}

/// Convert VCL error into Windows NTSTATUS code.
pub fn vcl_error_to_ntstatus(err: VclError) -> u32 {
    match err {
        VclError::InvalidSyscall | VclError::NotImplemented => STATUS_NOT_IMPLEMENTED,
        VclError::InvalidPointer | VclError::BadAddress => STATUS_ACCESS_VIOLATION,
        VclError::BadFileDescriptor => STATUS_INVALID_HANDLE,
        VclError::TooManyOpenFiles => STATUS_NO_MEMORY,
        VclError::ProcessNotFound | VclError::ThreadNotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        VclError::PermissionDenied => STATUS_ACCESS_DENIED,
        VclError::OutOfMemory => STATUS_NO_MEMORY,
        VclError::InvalidArgument => STATUS_INVALID_PARAMETER,
        VclError::IoError => STATUS_UNSUCCESSFUL,
        VclError::ExecutableFormatError => STATUS_INVALID_PARAMETER,
        VclError::BufferTooSmall => STATUS_BUFFER_TOO_SMALL,
        VclError::Interrupted => STATUS_UNSUCCESSFUL,
        VclError::ResourceBusy => STATUS_ACCESS_DENIED,
        VclError::AlreadyExists => STATUS_OBJECT_NAME_COLLISION,
        VclError::NotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        VclError::IsADirectory | VclError::NotADirectory => STATUS_INVALID_PARAMETER,
        VclError::PipeClosed | VclError::NoChild => STATUS_UNSUCCESSFUL,
    }
}

// -------------------------------------------------------------
// Guest OS Compatibility Traits (Windows Preparation)
// -------------------------------------------------------------

pub trait GuestExecutable {
    fn name(&self) -> &'static str;
    fn entry_point(&self) -> u64;
}

pub trait GuestAbi {
    fn target_name(&self) -> &'static str;
    fn map_syscall(&self, raw_num: u64) -> SyscallNumber;
}

pub trait GuestProcess {
    fn handle(&self) -> Handle;
    fn terminate(&mut self, exit_code: u32) -> VclResult<()>;
}

pub trait GuestSyscallDispatcher {
    fn dispatch(&self, raw_nr: u64, args: SyscallArgs) -> VclResult<u64>;
}

pub struct WindowsAbi;
impl GuestAbi for WindowsAbi {
    fn target_name(&self) -> &'static str {
        "Windows x64 NT"
    }

    fn map_syscall(&self, raw_num: u64) -> SyscallNumber {
        SyscallNumber::Unknown(raw_num)
    }
}

pub struct WindowsPeExecutable {
    pub entry_point: u64,
}
impl GuestExecutable for WindowsPeExecutable {
    fn name(&self) -> &'static str {
        "PE32+ Executable"
    }
    fn entry_point(&self) -> u64 {
        self.entry_point
    }
}

pub struct WindowsSyscallDispatcher;
impl GuestSyscallDispatcher for WindowsSyscallDispatcher {
    fn dispatch(&self, raw_nr: u64, args: SyscallArgs) -> VclResult<u64> {
        let _ = (raw_nr, args);
        Err(VclError::NotImplemented)
    }
}
