//! VCL Cross-Platform Syscall ABI and representation.

/// Target guest Operating System ABI for compatibility dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiTarget {
    Native,
    Linux,
    Windows,
    Posix,
}

impl AbiTarget {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Native => "Native VeyOS",
            Self::Linux => "Linux x86_64",
            Self::Windows => "Windows x64 / NT",
            Self::Posix => "POSIX generic",
        }
    }
}

/// Unified, OS-agnostic syscall identifier enum for VeyOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyscallNumber {
    // Process lifecycle
    Exit,
    ExitGroup,
    GetPid,
    GetPpid,
    GetTid,
    GetUid,
    GetEuid,
    GetGid,
    GetEgid,
    ArchPrctl,
    Futex,
    SetTidAddress,
    SetRobustList,
    Prlimit64,
    Fork,
    Clone,
    Exec,
    Wait,
    WaitPid,
    Yield,
    Kill,
    Spawn,

    // File / I/O
    Read,
    Write,
    Open,
    OpenAt,
    Close,
    Sync,
    Seek,
    Dup,
    Dup2,
    Dup3,
    Pipe,
    Fstat,
    Readlink,

    // Filesystem / Directory
    Stat,
    Unlink,
    Rename,
    Mkdir,
    Chdir,
    GetCwd,
    Uname,
    GetDents64,

    // Memory management
    Mmap,
    Munmap,
    Brk,
    Mprotect,

    // Time
    ClockGetTime,
    ClockGetRes,
    Nanosleep,
    GetTimeOfDay,

    // Random
    GetRandom,

    // Network Sockets
    Socket,
    Bind,
    Listen,
    Accept,
    Connect,
    Send,
    Recv,
    Shutdown,

    // Extended / Future
    Unknown(u64),
}

/// Standardized register arguments passed to a syscall (up to 6 parameters).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyscallArgs {
    pub args: [u64; 6],
}

impl SyscallArgs {
    pub const fn new(a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64) -> Self {
        Self {
            args: [a0, a1, a2, a3, a4, a5],
        }
    }

    #[inline]
    pub fn arg0(&self) -> u64 {
        self.args[0]
    }

    #[inline]
    pub fn arg1(&self) -> u64 {
        self.args[1]
    }

    #[inline]
    pub fn arg2(&self) -> u64 {
        self.args[2]
    }

    #[inline]
    pub fn arg3(&self) -> u64 {
        self.args[3]
    }

    #[inline]
    pub fn arg4(&self) -> u64 {
        self.args[4]
    }

    #[inline]
    pub fn arg5(&self) -> u64 {
        self.args[5]
    }
}
