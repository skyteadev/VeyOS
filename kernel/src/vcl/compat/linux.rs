//! Linux x86_64 ABI Compatibility Adapter.

use crate::vcl::abi::SyscallNumber;
use crate::vcl::error::VclError;

// Standard Linux x86_64 Syscall Numbers
pub const SYS_READ: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_OPEN: u64 = 2;
pub const SYS_CLOSE: u64 = 3;
pub const SYS_STAT: u64 = 4;
pub const SYS_FSTAT: u64 = 5;
pub const SYS_LSEEK: u64 = 8;
pub const SYS_MMAP: u64 = 9;
pub const SYS_MPROTECT: u64 = 10;
pub const SYS_MUNMAP: u64 = 11;
pub const SYS_BRK: u64 = 12;
pub const SYS_SCHED_YIELD: u64 = 24;
pub const SYS_DUP: u64 = 32;
pub const SYS_DUP2: u64 = 33;
pub const SYS_GETPID: u64 = 39;
pub const SYS_SOCKET: u64 = 41;
pub const SYS_CONNECT: u64 = 42;
pub const SYS_ACCEPT: u64 = 43;
pub const SYS_SENDTO: u64 = 44;
pub const SYS_RECVFROM: u64 = 45;
pub const SYS_SHUTDOWN: u64 = 48;
pub const SYS_BIND: u64 = 49;
pub const SYS_LISTEN: u64 = 50;
pub const SYS_CLONE: u64 = 56;
pub const SYS_FORK: u64 = 57;
pub const SYS_EXECVE: u64 = 59;
pub const SYS_EXIT: u64 = 60;
pub const SYS_WAIT4: u64 = 61;
pub const SYS_KILL: u64 = 62;
pub const SYS_UNAME: u64 = 63;
pub const SYS_GETCWD: u64 = 79;
pub const SYS_CHDIR: u64 = 80;
pub const SYS_RENAME: u64 = 82;
pub const SYS_MKDIR: u64 = 83;
pub const SYS_UNLINK: u64 = 87;
pub const SYS_READLINK: u64 = 89;
pub const SYS_GETTIMEOFDAY: u64 = 96;
pub const SYS_GETUID: u64 = 102;
pub const SYS_GETGID: u64 = 104;
pub const SYS_GETEUID: u64 = 107;
pub const SYS_GETEGID: u64 = 108;
pub const SYS_GETPPID: u64 = 110;
pub const SYS_ARCH_PRCTL: u64 = 158;
pub const SYS_GETTID: u64 = 186;
pub const SYS_FUTEX: u64 = 202;
pub const SYS_GETDENTS64: u64 = 217;
pub const SYS_SET_TID_ADDRESS: u64 = 218;
pub const SYS_CLOCK_GETTIME: u64 = 228;
pub const SYS_CLOCK_GETRES: u64 = 229;
pub const SYS_CLOCK_NANOSLEEP: u64 = 230;
pub const SYS_EXIT_GROUP: u64 = 231;
pub const SYS_OPENAT: u64 = 257;
pub const SYS_SET_ROBUST_LIST: u64 = 273;
pub const SYS_DUP3: u64 = 292;
pub const SYS_PRLIMIT64: u64 = 302;
pub const SYS_GETRANDOM: u64 = 318;

pub const AT_FDCWD: i32 = -100;

// Linux Errno Constants (Negative return codes)
pub const EPERM: i64 = 1;
pub const ENOENT: i64 = 2;
pub const ESRCH: i64 = 3;
pub const EINTR: i64 = 4;
pub const EIO: i64 = 5;
pub const ENOEXEC: i64 = 8;
pub const EBADF: i64 = 9;
pub const EAGAIN: i64 = 11;
pub const ENOMEM: i64 = 12;
pub const EACCES: i64 = 13;
pub const EFAULT: i64 = 14;
pub const EBUSY: i64 = 16;
pub const EEXIST: i64 = 17;
pub const ENODEV: i64 = 19;
pub const ENOTDIR: i64 = 20;
pub const EISDIR: i64 = 21;
pub const EINVAL: i64 = 22;
pub const EMFILE: i64 = 24;
pub const ENOSPC: i64 = 28;
pub const EPIPE: i64 = 32;
pub const ENOSYS: i64 = 38;
pub const ENOTEMPTY: i64 = 39;

/// Standard Linux utsname structure (65 bytes per field).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LinuxUtsname {
    pub sysname: [u8; 65],
    pub nodename: [u8; 65],
    pub release: [u8; 65],
    pub version: [u8; 65],
    pub machine: [u8; 65],
    pub domainname: [u8; 65],
}

impl Default for LinuxUtsname {
    fn default() -> Self {
        let mut u = Self {
            sysname: [0; 65],
            nodename: [0; 65],
            release: [0; 65],
            version: [0; 65],
            machine: [0; 65],
            domainname: [0; 65],
        };
        let sys = b"VeyOS";
        u.sysname[..sys.len()].copy_from_slice(sys);
        let node = b"veyos";
        u.nodename[..node.len()].copy_from_slice(node);
        let rel = b"0.1.0-vcl";
        u.release[..rel.len()].copy_from_slice(rel);
        let ver = b"VeyOS 0.1.0 VCL Runtime (x86_64)";
        u.version[..ver.len()].copy_from_slice(ver);
        let mach = b"x86_64";
        u.machine[..mach.len()].copy_from_slice(mach);
        let dom = b"(none)";
        u.domainname[..dom.len()].copy_from_slice(dom);
        u
    }
}

/// Map Linux x86_64 syscall number to unified VCL SyscallNumber.
pub fn map_linux_syscall(num: u64) -> SyscallNumber {
    match num {
        SYS_READ => SyscallNumber::Read,
        SYS_WRITE => SyscallNumber::Write,
        SYS_OPEN => SyscallNumber::Open,
        SYS_CLOSE => SyscallNumber::Close,
        SYS_STAT => SyscallNumber::Stat,
        SYS_FSTAT => SyscallNumber::Fstat,
        SYS_LSEEK => SyscallNumber::Seek,
        SYS_MMAP => SyscallNumber::Mmap,
        SYS_MPROTECT => SyscallNumber::Mprotect,
        SYS_MUNMAP => SyscallNumber::Munmap,
        SYS_BRK => SyscallNumber::Brk,
        SYS_SCHED_YIELD => SyscallNumber::Yield,
        22 => SyscallNumber::Pipe,
        0x56455901 => SyscallNumber::Spawn,
        SYS_DUP => SyscallNumber::Dup,
        SYS_DUP2 => SyscallNumber::Dup2,
        SYS_GETPID => SyscallNumber::GetPid,
        SYS_SOCKET => SyscallNumber::Socket,
        SYS_CONNECT => SyscallNumber::Connect,
        SYS_ACCEPT => SyscallNumber::Accept,
        SYS_SENDTO => SyscallNumber::Send,
        SYS_RECVFROM => SyscallNumber::Recv,
        SYS_SHUTDOWN => SyscallNumber::Shutdown,
        SYS_BIND => SyscallNumber::Bind,
        SYS_LISTEN => SyscallNumber::Listen,
        SYS_CLONE => SyscallNumber::Clone,
        SYS_FORK => SyscallNumber::Fork,
        SYS_EXECVE => SyscallNumber::Exec,
        SYS_EXIT => SyscallNumber::Exit,
        SYS_WAIT4 => SyscallNumber::Wait,
        SYS_KILL => SyscallNumber::Kill,
        SYS_UNAME => SyscallNumber::Uname,
        SYS_GETCWD => SyscallNumber::GetCwd,
        SYS_CHDIR => SyscallNumber::Chdir,
        SYS_RENAME => SyscallNumber::Rename,
        SYS_MKDIR => SyscallNumber::Mkdir,
        SYS_UNLINK => SyscallNumber::Unlink,
        SYS_READLINK => SyscallNumber::Readlink,
        SYS_GETTIMEOFDAY => SyscallNumber::GetTimeOfDay,
        SYS_GETUID => SyscallNumber::GetUid,
        SYS_GETGID => SyscallNumber::GetGid,
        SYS_GETEUID => SyscallNumber::GetEuid,
        SYS_GETEGID => SyscallNumber::GetEgid,
        SYS_GETPPID => SyscallNumber::GetPpid,
        SYS_ARCH_PRCTL => SyscallNumber::ArchPrctl,
        SYS_GETTID => SyscallNumber::GetTid,
        SYS_FUTEX => SyscallNumber::Futex,
        SYS_GETDENTS64 => SyscallNumber::GetDents64,
        SYS_SET_TID_ADDRESS => SyscallNumber::SetTidAddress,
        SYS_CLOCK_GETTIME => SyscallNumber::ClockGetTime,
        SYS_CLOCK_GETRES => SyscallNumber::ClockGetRes,
        74 | 75 => SyscallNumber::Sync,
        35 => SyscallNumber::Nanosleep,
        SYS_CLOCK_NANOSLEEP => SyscallNumber::Unknown(num),
        SYS_EXIT_GROUP => SyscallNumber::ExitGroup,
        SYS_OPENAT => SyscallNumber::OpenAt,
        SYS_SET_ROBUST_LIST => SyscallNumber::SetRobustList,
        SYS_DUP3 => SyscallNumber::Dup3,
        SYS_PRLIMIT64 => SyscallNumber::Prlimit64,
        SYS_GETRANDOM => SyscallNumber::GetRandom,
        other => SyscallNumber::Unknown(other),
    }
}

/// Convert internal VclError to standard Linux negative errno value.
pub fn vcl_error_to_linux_errno(err: VclError) -> i64 {
    match err {
        VclError::NotFound => -ENOENT,
        VclError::BadFileDescriptor => -EBADF,
        VclError::InvalidArgument => -EINVAL,
        VclError::BadAddress => -EFAULT,
        VclError::InvalidPointer => -EFAULT,
        VclError::OutOfMemory => -ENOMEM,
        VclError::PermissionDenied => -EACCES,
        VclError::AlreadyExists => -EEXIST,
        VclError::TooManyOpenFiles => -EMFILE,
        VclError::BufferTooSmall => -EINVAL,
        VclError::IoError => -EIO,
        VclError::ExecutableFormatError => -ENOEXEC,
        VclError::Interrupted => -EINTR,
        VclError::NotImplemented | VclError::InvalidSyscall => -ENOSYS,
        VclError::ProcessNotFound | VclError::ThreadNotFound => -ESRCH,
        VclError::ResourceBusy => -EBUSY,
        VclError::IsADirectory => -EISDIR,
        VclError::NotADirectory => -ENOTDIR,
        VclError::PipeClosed => -EPIPE,
        VclError::NoChild => -10,
    }
}
