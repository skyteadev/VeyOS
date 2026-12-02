//! VCL Unified Syscall Dispatcher.

use crate::vcl::abi::{AbiTarget, SyscallArgs, SyscallNumber};
use crate::vcl::compat::linux::map_linux_syscall;
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::memory::UserPtr;
use crate::vcl::syscall;

/// Dispatch an incoming syscall from any guest ABI target into the unified VCL subsystem.
pub fn dispatch_syscall(target: AbiTarget, raw_number: u64, args: SyscallArgs) -> VclResult<u64> {
    let syscall_num = match target {
        AbiTarget::Linux => map_linux_syscall(raw_number),
        AbiTarget::Native => crate::vcl::compat::native::map_native_syscall(raw_number),
        AbiTarget::Posix => return Err(VclError::NotImplemented),
        AbiTarget::Windows => return Err(VclError::NotImplemented),
    };

    // Unsupported semantics are rejected before constructing pointer arguments.
    if matches!(
        syscall_num,
        SyscallNumber::Clone
            | SyscallNumber::Fork
            | SyscallNumber::Futex
            | SyscallNumber::SetTidAddress
            | SyscallNumber::SetRobustList
            | SyscallNumber::Prlimit64
            | SyscallNumber::Socket
            | SyscallNumber::Bind
            | SyscallNumber::Listen
            | SyscallNumber::Accept
            | SyscallNumber::Connect
            | SyscallNumber::Send
            | SyscallNumber::Recv
            | SyscallNumber::Shutdown
            | SyscallNumber::Readlink
            | SyscallNumber::GetTimeOfDay
    ) {
        return Err(VclError::NotImplemented);
    }
    match syscall_num {
        SyscallNumber::Exit => syscall::sys_exit(args.arg0() as i32),
        SyscallNumber::ExitGroup => syscall::sys_exit_group(args.arg0() as i32),
        SyscallNumber::GetPid => syscall::sys_getpid(),
        SyscallNumber::GetPpid => syscall::sys_getppid(),
        SyscallNumber::GetTid => syscall::sys_gettid(),
        SyscallNumber::GetUid => syscall::sys_getuid(),
        SyscallNumber::GetEuid => syscall::sys_geteuid(),
        SyscallNumber::GetGid => syscall::sys_getgid(),
        SyscallNumber::GetEgid => syscall::sys_getegid(),
        SyscallNumber::ArchPrctl => syscall::sys_arch_prctl(args.arg0() as i32, args.arg1()),
        SyscallNumber::SetTidAddress => {
            let tid_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_set_tid_address(tid_ptr)
        }
        SyscallNumber::Futex => {
            let uaddr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_futex(
                uaddr,
                args.arg1() as i32,
                args.arg2() as u32,
                args.arg3() as usize,
            )
        }
        SyscallNumber::SetRobustList => {
            syscall::sys_set_robust_list(args.arg0() as usize, args.arg1() as usize)
        }
        SyscallNumber::Prlimit64 => syscall::sys_prlimit64(
            args.arg0() as i32,
            args.arg1() as i32,
            args.arg2() as usize,
            args.arg3() as usize,
        ),
        SyscallNumber::Yield => syscall::sys_yield(),
        SyscallNumber::Spawn => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_spawnve(path_ptr, args.arg1() as usize, args.arg2() as usize)
        }
        SyscallNumber::Clone => syscall::sys_clone(args.arg0(), args.arg1() as usize),
        SyscallNumber::Fork => syscall::sys_fork(),
        SyscallNumber::Exec => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_execve(path_ptr, args.arg1() as usize, args.arg2() as usize)
        }
        SyscallNumber::Wait | SyscallNumber::WaitPid => {
            let status_ptr = if args.arg1() != 0 {
                Some(UserPtr::new(args.arg1() as usize)?)
            } else {
                None
            };
            syscall::sys_wait4(
                args.arg0() as i32,
                status_ptr,
                args.arg2() as u32,
                args.arg3() as usize,
            )
        }

        // File / I/O
        SyscallNumber::Open => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_open(path_ptr, args.arg1() as u32, args.arg2() as u32)
        }
        SyscallNumber::OpenAt => {
            let path_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_openat(
                args.arg0() as i32,
                path_ptr,
                args.arg2() as u32,
                args.arg3() as u32,
            )
        }
        SyscallNumber::Read => {
            if args.arg2() == 0 {
                crate::vcl::process::with_current_process_mut(|p| {
                    p.fd_table.get(args.arg0() as i32).map(|_| ())
                })??;
                return Ok(0);
            }
            let buf_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_read(args.arg0() as i32, buf_ptr, args.arg2() as usize)
        }
        SyscallNumber::Write => {
            if args.arg2() == 0 {
                crate::vcl::process::with_current_process_mut(|p| {
                    p.fd_table.get(args.arg0() as i32).map(|_| ())
                })??;
                return Ok(0);
            }
            let buf_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_write(args.arg0() as i32, buf_ptr, args.arg2() as usize)
        }
        SyscallNumber::Close => syscall::sys_close(args.arg0() as i32),
        SyscallNumber::Sync => syscall::sys_sync(args.arg0() as i32),
        SyscallNumber::Seek => {
            syscall::sys_seek(args.arg0() as i32, args.arg1() as i64, args.arg2() as u32)
        }
        SyscallNumber::Dup => syscall::sys_dup(args.arg0() as i32),
        SyscallNumber::Dup2 => syscall::sys_dup2(args.arg0() as i32, args.arg1() as i32),
        SyscallNumber::Dup3 => {
            syscall::sys_dup3(args.arg0() as i32, args.arg1() as i32, args.arg2() as u32)
        }
        SyscallNumber::Fstat if target == AbiTarget::Linux => {
            syscall::sys_fstat_linux(args.arg0() as i32, UserPtr::new(args.arg1() as usize)?)
        }
        SyscallNumber::Fstat => {
            let stat_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_fstat(args.arg0() as i32, stat_ptr)
        }
        SyscallNumber::Readlink => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            let buf_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_readlink(path_ptr, buf_ptr, args.arg2() as usize)
        }

        // Directory & Filesystem
        SyscallNumber::Stat if target == AbiTarget::Linux => syscall::sys_stat_linux(
            UserPtr::new(args.arg0() as usize)?,
            UserPtr::new(args.arg1() as usize)?,
        ),
        SyscallNumber::Stat => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            let stat_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_stat(path_ptr, stat_ptr)
        }
        SyscallNumber::Uname => {
            let buf_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_uname(buf_ptr)
        }
        SyscallNumber::Mkdir => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_mkdir(path_ptr, args.arg1() as u32)
        }
        SyscallNumber::Unlink => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_unlink(path_ptr)
        }
        SyscallNumber::Rename => {
            let old_ptr = UserPtr::new(args.arg0() as usize)?;
            let new_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_rename(old_ptr, new_ptr)
        }
        SyscallNumber::Chdir => {
            let path_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_chdir(path_ptr)
        }
        SyscallNumber::GetCwd => {
            let buf_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_getcwd(buf_ptr, args.arg1() as usize)
        }
        SyscallNumber::GetDents64 => {
            let dirp_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_getdents64(args.arg0() as i32, dirp_ptr, args.arg2() as usize)
        }

        // Memory
        SyscallNumber::Brk => syscall::sys_brk(args.arg0() as usize),
        SyscallNumber::Mmap => syscall::sys_mmap(
            args.arg0() as usize,
            args.arg1() as usize,
            args.arg2() as u32,
            args.arg3() as u32,
            args.arg4() as i32,
            args.arg5(),
        ),
        SyscallNumber::Munmap => syscall::sys_munmap(args.arg0() as usize, args.arg1() as usize),
        SyscallNumber::Mprotect => syscall::sys_mprotect(
            args.arg0() as usize,
            args.arg1() as usize,
            args.arg2() as u32,
        ),

        // Time
        SyscallNumber::ClockGetTime => {
            let tp_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_clock_gettime(args.arg0(), tp_ptr)
        }
        SyscallNumber::ClockGetRes => {
            let res_ptr = if args.arg1() != 0 {
                Some(UserPtr::new(args.arg1() as usize)?)
            } else {
                None
            };
            syscall::sys_clock_getres(args.arg0(), res_ptr)
        }
        SyscallNumber::GetTimeOfDay => {
            let tv_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_gettimeofday(tv_ptr, args.arg1() as usize)
        }
        SyscallNumber::Nanosleep => {
            let req_ptr = UserPtr::new(args.arg0() as usize)?;
            let rem_ptr = if args.arg1() != 0 {
                Some(UserPtr::new(args.arg1() as usize)?)
            } else {
                None
            };
            syscall::sys_nanosleep(req_ptr, rem_ptr)
        }

        // Random
        SyscallNumber::GetRandom => {
            let buf_ptr = UserPtr::new(args.arg0() as usize)?;
            syscall::sys_getrandom(buf_ptr, args.arg1() as usize, args.arg2() as u32)
        }

        // Network Sockets
        SyscallNumber::Socket => {
            syscall::sys_socket(args.arg0() as i32, args.arg1() as i32, args.arg2() as i32)
        }
        SyscallNumber::Bind => {
            let addr_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_bind(args.arg0() as i32, addr_ptr, args.arg2() as u32)
        }
        SyscallNumber::Listen => syscall::sys_listen(args.arg0() as i32, args.arg1() as i32),
        SyscallNumber::Accept => {
            let addr_ptr = if args.arg1() != 0 {
                Some(UserPtr::new(args.arg1() as usize)?)
            } else {
                None
            };
            let addrlen_ptr = if args.arg2() != 0 {
                Some(UserPtr::new(args.arg2() as usize)?)
            } else {
                None
            };
            syscall::sys_accept(args.arg0() as i32, addr_ptr, addrlen_ptr)
        }
        SyscallNumber::Connect => {
            let addr_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_connect(args.arg0() as i32, addr_ptr, args.arg2() as u32)
        }
        SyscallNumber::Send => {
            let buf_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_send(
                args.arg0() as i32,
                buf_ptr,
                args.arg2() as usize,
                args.arg3() as i32,
            )
        }
        SyscallNumber::Recv => {
            let buf_ptr = UserPtr::new(args.arg1() as usize)?;
            syscall::sys_recv(
                args.arg0() as i32,
                buf_ptr,
                args.arg2() as usize,
                args.arg3() as i32,
            )
        }
        SyscallNumber::Shutdown => syscall::sys_shutdown(args.arg0() as i32, args.arg1() as i32),

        SyscallNumber::Pipe => syscall::sys_pipe(UserPtr::new(args.arg0() as usize)?),
        SyscallNumber::Kill | SyscallNumber::Unknown(_) => Err(VclError::NotImplemented),
    }
}
