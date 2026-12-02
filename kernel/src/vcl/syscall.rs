//! VCL Priority Syscall implementations and core primitives.

use crate::vcl::compat::linux::{LinuxUtsname, AT_FDCWD};
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::fs;
use crate::vcl::io::VclStat;
use crate::vcl::memory::{
    copy_from_user, copy_from_user_slice, copy_str_from_user, copy_to_user, copy_to_user_slice,
    MmapProt, UserPtr, UserSlice,
};
use crate::vcl::process::{get_current_pid, with_current_process_mut};
use crate::vcl::thread::get_current_tid;
use crate::vcl::time::{clock_gettime, nanosleep, ClockId, Timespec};

// -------------------------------------------------------------
// 1. Process Lifecycle Syscalls
// -------------------------------------------------------------

pub fn sys_exit(code: i32) -> VclResult<u64> {
    crate::serial_write(b"[VCL/USER] exit(");
    crate::serial_dec(code as u64);
    crate::serial_write(b")\r\n");

    crate::vcl::scheduler::exit_current(code);
}

pub fn sys_exit_group(code: i32) -> VclResult<u64> {
    sys_exit(code)
}

pub fn sys_getpid() -> VclResult<u64> {
    Ok(get_current_pid().as_u64())
}

pub fn sys_getppid() -> VclResult<u64> {
    with_current_process_mut(|proc| proc.ppid.map(|p| p.as_u64()).unwrap_or(0))
}

pub fn sys_gettid() -> VclResult<u64> {
    Ok(get_current_tid().as_u64())
}

pub fn sys_getuid() -> VclResult<u64> {
    with_current_process_mut(|p| p.credentials.uid as u64)
}

pub fn sys_geteuid() -> VclResult<u64> {
    with_current_process_mut(|p| p.credentials.uid as u64)
}

pub fn sys_getgid() -> VclResult<u64> {
    with_current_process_mut(|p| p.credentials.gid as u64)
}

pub fn sys_getegid() -> VclResult<u64> {
    with_current_process_mut(|p| p.credentials.gid as u64)
}

pub fn sys_yield() -> VclResult<u64> {
    crate::vcl::scheduler::yield_current();
    Ok(0)
}

// Snapshot argv/envp into bounded kernel-owned buffers before any scheduling or
// loading. MAX=16 strings per vector, 255 bytes/string, 2048 aggregate/vector.
struct UserStrings {
    data: alloc::vec::Vec<u8>,
    offsets: [(usize, usize); 16],
    len: usize,
}
impl UserStrings {
    fn read(addr: usize) -> VclResult<Self> {
        let mut result = Self {
            data: alloc::vec::Vec::new(),
            offsets: [(0, 0); 16],
            len: 0,
        };
        if addr == 0 {
            return Ok(result);
        }
        result
            .data
            .try_reserve_exact(2048)
            .map_err(|_| VclError::OutOfMemory)?;
        for i in 0..=16 {
            let slot = addr.checked_add(i * 8).ok_or(VclError::BadAddress)?;
            let raw = copy_from_user(UserPtr::<usize>::new(slot)?)?;
            if raw == 0 {
                return Ok(result);
            }
            if i == 16 {
                return Err(VclError::BufferTooSmall);
            }
            let mut buf = [0; 256];
            let n = copy_str_from_user(UserPtr::new(raw)?, buf.len(), &mut buf)?;
            core::str::from_utf8(&buf[..n]).map_err(|_| VclError::InvalidArgument)?;
            if result.data.len() + n > 2048 {
                return Err(VclError::BufferTooSmall);
            }
            result.offsets[i] = (result.data.len(), n);
            result.data.extend_from_slice(&buf[..n]);
            result.len += 1;
        }
        unreachable!()
    }
    fn refs<'a>(&'a self, out: &mut [&'a str; 16]) {
        for (i, (start, len)) in self.offsets[..self.len].iter().copied().enumerate() {
            out[i] = core::str::from_utf8(&self.data[start..start + len]).unwrap();
        }
    }
}
pub fn sys_spawn(path_ptr: UserPtr<u8>) -> VclResult<u64> {
    sys_spawnve(path_ptr, 0, 0)
}
pub fn sys_spawnve(path_ptr: UserPtr<u8>, argv: usize, envp: usize) -> VclResult<u64> {
    let mut path = [0; 128];
    let n = copy_str_from_user(path_ptr, 128, &mut path)?;
    let path = core::str::from_utf8(&path[..n]).map_err(|_| VclError::InvalidArgument)?;
    let args = UserStrings::read(argv)?;
    let envs = UserStrings::read(envp)?;
    let mut a = [""; 16];
    let mut e = [""; 16];
    args.refs(&mut a);
    envs.refs(&mut e);
    let default = [path];
    crate::vcl::exec::spawn_from_vfs(
        path,
        if argv == 0 { &default } else { &a[..args.len] },
        &e[..envs.len],
    )
    .map(|p| p.0)
}

pub fn sys_clone(_flags: u64, _stack: usize) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_fork() -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_exec(path_ptr: UserPtr<u8>) -> VclResult<u64> {
    sys_execve(path_ptr, 0, 0)
}

pub fn sys_execve(path_ptr: UserPtr<u8>, argv: usize, envp: usize) -> VclResult<u64> {
    let mut path = [0; 128];
    let n = copy_str_from_user(path_ptr, 128, &mut path)?;
    let path = core::str::from_utf8(&path[..n]).map_err(|_| VclError::InvalidArgument)?;
    let args = UserStrings::read(argv)?;
    let envs = UserStrings::read(envp)?;
    let mut a = [""; 16];
    let mut e = [""; 16];
    args.refs(&mut a);
    envs.refs(&mut e);
    let image = crate::vcl::exec::prepare_replace(path, &a[..args.len], &e[..envs.len])?;
    drop(args);
    drop(envs);
    crate::vcl::exec::commit_replace(image)
}

pub fn sys_wait4(
    pid: i32,
    status_ptr: Option<UserPtr<i32>>,
    options: u32,
    rusage: usize,
) -> VclResult<u64> {
    if options & !1 != 0 {
        return Err(VclError::InvalidArgument);
    }
    if pid == 0 || pid < -1 || rusage != 0 {
        return Err(VclError::NotImplemented);
    }
    if let Some(ptr) = status_ptr {
        crate::vcl::memory::validate_user_write_range(ptr.as_usize(), 4)?;
    }
    crate::vcl::process::wait_child(pid, status_ptr.map(|p| p.as_usize()), options & 1 != 0)
}

pub fn sys_waitpid(pid: i32, status_ptr: Option<UserPtr<i32>>, options: u32) -> VclResult<u64> {
    sys_wait4(pid, status_ptr, options, 0)
}

pub fn sys_arch_prctl(code: i32, addr: u64) -> VclResult<u64> {
    const ARCH_SET_GS: i32 = 0x1001;
    const ARCH_SET_FS: i32 = 0x1002;
    const ARCH_GET_FS: i32 = 0x1003;
    const ARCH_GET_GS: i32 = 0x1004;

    match code {
        ARCH_SET_FS => {
            if addr != 0 {
                crate::vcl::memory::address_space::user_range(addr as usize, 0)?;
            }
            unsafe {
                crate::vcl::arch::x86_64::wrmsr(0xC000_0100, addr);
            }
            Ok(0)
        }
        ARCH_SET_GS => {
            if addr != 0 {
                crate::vcl::memory::address_space::user_range(addr as usize, 0)?;
            }
            unsafe {
                crate::vcl::arch::x86_64::wrmsr(0xC000_0102, addr);
            }
            Ok(0)
        }
        ARCH_GET_FS => {
            let val = unsafe { crate::vcl::arch::x86_64::rdmsr(0xC000_0100) };
            let user_ptr = UserPtr::<u64>::new(addr as usize)?;
            copy_to_user(user_ptr, &val)?;
            Ok(0)
        }
        ARCH_GET_GS => {
            let val = unsafe { crate::vcl::arch::x86_64::rdmsr(0xC000_0102) };
            let user_ptr = UserPtr::<u64>::new(addr as usize)?;
            copy_to_user(user_ptr, &val)?;
            Ok(0)
        }
        _ => Err(VclError::InvalidArgument),
    }
}

pub fn sys_set_tid_address(tid_ptr: UserPtr<i32>) -> VclResult<u64> {
    let tid = get_current_tid().as_u32() as i32;
    copy_to_user(tid_ptr, &tid)?;
    Ok(tid as u64)
}

pub fn sys_futex(_uaddr: UserPtr<i32>, _op: i32, _val: u32, _timeout: usize) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_set_robust_list(_head: usize, _len: usize) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_prlimit64(
    _pid: i32,
    _resource: i32,
    _new_limit: usize,
    _old_limit: usize,
) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_readlink(_path: UserPtr<u8>, _buf: UserPtr<u8>, _bufsiz: usize) -> VclResult<u64> {
    Err(VclError::InvalidArgument)
}

// -------------------------------------------------------------
// 2. File / File Descriptor Syscalls
// -------------------------------------------------------------

pub fn sys_open(path_ptr: UserPtr<u8>, flags: u32, _mode: u32) -> VclResult<u64> {
    let mut path_buf = [0u8; 128];
    let len = copy_str_from_user(path_ptr, 128, &mut path_buf)?;
    let path_str = core::str::from_utf8(&path_buf[..len]).map_err(|_| VclError::InvalidArgument)?;

    let desc = fs::vcl_open(path_str, flags)?;
    let result = with_current_process_mut(|proc| proc.fd_table.alloc_fd(desc)).and_then(|r| r);
    if result.is_err() {
        if let crate::vcl::io::FileDescriptor::VfsFile(handle) = desc {
            let _ = crate::vfs::close(handle);
        }
    }
    result.map(|fd| fd as u64)
}

pub fn sys_openat(dirfd: i32, path_ptr: UserPtr<u8>, flags: u32, mode: u32) -> VclResult<u64> {
    if dirfd != AT_FDCWD {
        return Err(VclError::BadFileDescriptor);
    }
    sys_open(path_ptr, flags, mode)
}

pub fn sys_read(fd: i32, buf_ptr: UserPtr<u8>, count: usize) -> VclResult<u64> {
    let mut desc = with_current_process_mut(|proc| proc.fd_table.get(fd).copied())??;
    if count == 0 {
        return Ok(0);
    }

    let mut kbuf = [0u8; 4096];
    let to_read = count.min(kbuf.len());

    crate::vcl::memory::validate_user_write_range(buf_ptr.as_usize(), to_read)?;
    let bytes_read = fs::vcl_read(&mut desc, &mut kbuf[..to_read])?;
    with_current_process_mut(|proc| {
        if let Ok(slot) = proc.fd_table.get_mut(fd) {
            *slot = desc;
        }
    })?;

    if bytes_read > 0 {
        let uslice = UserSlice::new(buf_ptr.as_usize(), bytes_read)?;
        copy_to_user_slice(uslice, &kbuf[..bytes_read])?;
    }

    Ok(bytes_read as u64)
}

pub fn sys_write(fd: i32, buf_ptr: UserPtr<u8>, count: usize) -> VclResult<u64> {
    let mut desc = with_current_process_mut(|proc| proc.fd_table.get(fd).copied())??;
    if count == 0 {
        return Ok(0);
    }

    let mut kbuf = [0u8; 4096];
    let to_write = count.min(kbuf.len());
    let uslice = UserSlice::new(buf_ptr.as_usize(), to_write)?;
    copy_from_user_slice(uslice, &mut kbuf[..to_write])?;

    if fd == 1 || fd == 2 {
        crate::serial_write(b"[VCL/USER] write() syscall reached\r\n");
    }

    let bytes_written = fs::vcl_write(&mut desc, &kbuf[..to_write])?;
    with_current_process_mut(|proc| {
        if let Ok(slot) = proc.fd_table.get_mut(fd) {
            *slot = desc;
        }
    })?;

    Ok(bytes_written as u64)
}

pub fn sys_close(fd: i32) -> VclResult<u64> {
    with_current_process_mut(|proc| proc.fd_table.close(fd))??;
    Ok(0)
}

pub fn sys_sync(fd: i32) -> VclResult<u64> {
    let desc = with_current_process_mut(|proc| proc.fd_table.get(fd).copied())??;
    fs::vcl_sync(&desc)?;
    Ok(0)
}

pub fn sys_seek(fd: i32, offset: i64, whence: u32) -> VclResult<u64> {
    let mut desc = with_current_process_mut(|proc| proc.fd_table.get(fd).copied())??;
    let new_offset = fs::vcl_seek(&mut desc, offset, whence)?;
    with_current_process_mut(|proc| {
        if let Ok(slot) = proc.fd_table.get_mut(fd) {
            *slot = desc;
        }
    })?;
    Ok(new_offset)
}

pub fn sys_pipe(ptr: UserPtr<[i32; 2]>) -> VclResult<u64> {
    use crate::vcl::io::FileDescriptor as F;
    crate::vcl::memory::validate_user_write_range(ptr.as_usize(), 8)?;
    let id = crate::vcl::ipc::pipe::create()?;
    let read = F::Pipe { id, write: false };
    let write = F::Pipe { id, write: true };
    let fds = with_current_process_mut(|p| {
        let first = match p.fd_table.alloc_fd(read) {
            Ok(fd) => fd,
            Err(e) => {
                read.release();
                write.release();
                return Err(e);
            }
        };
        match p.fd_table.alloc_fd(write) {
            Ok(second) => Ok([first, second]),
            Err(e) => {
                p.fd_table.close(first).unwrap();
                write.release();
                Err(e)
            }
        }
    })??;
    if let Err(e) = copy_to_user(ptr, &fds) {
        with_current_process_mut(|p| {
            for fd in fds {
                let _ = p.fd_table.close(fd);
            }
        })?;
        return Err(e);
    }
    Ok(0)
}

pub fn sys_dup(oldfd: i32) -> VclResult<u64> {
    let newfd = with_current_process_mut(|proc| proc.fd_table.dup(oldfd))??;
    Ok(newfd as u64)
}

pub fn sys_dup2(oldfd: i32, newfd: i32) -> VclResult<u64> {
    let result_fd = with_current_process_mut(|proc| proc.fd_table.dup2(oldfd, newfd))??;
    Ok(result_fd as u64)
}

pub fn sys_dup3(oldfd: i32, newfd: i32, flags: u32) -> VclResult<u64> {
    let result_fd = with_current_process_mut(|proc| proc.fd_table.dup3(oldfd, newfd, flags))??;
    Ok(result_fd as u64)
}

/// Linux x86_64 stat is 144 bytes; the Native VclStat is a separate 88-byte wire ABI.
fn copy_linux_stat(ptr: UserPtr<u8>, stat: &VclStat) -> VclResult<u64> {
    let mut wire = [0u8; 144];
    for (offset, value) in [
        (0, stat.st_dev),
        (8, stat.st_ino),
        (16, stat.st_nlink as u64),
        (40, stat.st_rdev),
        (48, stat.st_size as u64),
        (56, stat.st_blksize as u64),
        (64, stat.st_blocks as u64),
        (72, stat.st_atime as u64),
        (88, stat.st_mtime as u64),
        (104, stat.st_ctime as u64),
    ] {
        wire[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [(24, stat.st_mode), (28, stat.st_uid), (32, stat.st_gid)] {
        wire[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    copy_to_user_slice(UserSlice::new(ptr.as_usize(), wire.len())?, &wire)?;
    Ok(0)
}
pub fn sys_fstat_linux(fd: i32, ptr: UserPtr<u8>) -> VclResult<u64> {
    let desc = with_current_process_mut(|p| p.fd_table.get(fd).copied())??;
    let mut stat = VclStat::default();
    fs::vcl_fstat(&desc, &mut stat)?;
    copy_linux_stat(ptr, &stat)
}
pub fn sys_stat_linux(path: UserPtr<u8>, ptr: UserPtr<u8>) -> VclResult<u64> {
    let mut buf = [0; 128];
    let len = copy_str_from_user(path, buf.len(), &mut buf)?;
    let path = core::str::from_utf8(&buf[..len]).map_err(|_| VclError::InvalidArgument)?;
    let mut stat = VclStat::default();
    fs::vcl_stat(path, &mut stat)?;
    copy_linux_stat(ptr, &stat)
}

pub fn sys_fstat(fd: i32, stat_ptr: UserPtr<VclStat>) -> VclResult<u64> {
    let desc = with_current_process_mut(|proc| proc.fd_table.get(fd).copied())??;
    let mut stat = VclStat::default();
    fs::vcl_fstat(&desc, &mut stat)?;
    copy_to_user(stat_ptr, &stat)?;
    Ok(0)
}

pub fn sys_getdents64(fd: i32, dirp_ptr: UserPtr<u8>, count: usize) -> VclResult<u64> {
    if count == 0 {
        return Ok(0);
    }
    let mut kbuf = [0u8; 2048];
    let to_read = count.min(kbuf.len());

    let mut desc = with_current_process_mut(|proc| proc.fd_table.get(fd).copied())??;
    let bytes_read = fs::vcl_getdents64(&mut desc, &mut kbuf[..to_read])?;
    with_current_process_mut(|proc| {
        if let Ok(slot) = proc.fd_table.get_mut(fd) {
            *slot = desc;
        }
    })?;

    if bytes_read > 0 {
        let uslice = UserSlice::new(dirp_ptr.as_usize(), bytes_read)?;
        copy_to_user_slice(uslice, &kbuf[..bytes_read])?;
    }
    Ok(bytes_read as u64)
}

// -------------------------------------------------------------
// 3. Directory & Filesystem Syscalls
// -------------------------------------------------------------

pub fn sys_stat(path_ptr: UserPtr<u8>, stat_ptr: UserPtr<VclStat>) -> VclResult<u64> {
    let mut path_buf = [0u8; 128];
    let len = copy_str_from_user(path_ptr, 128, &mut path_buf)?;
    let path_str = core::str::from_utf8(&path_buf[..len]).map_err(|_| VclError::InvalidArgument)?;

    let mut stat = VclStat::default();
    fs::vcl_stat(path_str, &mut stat)?;
    copy_to_user(stat_ptr, &stat)?;
    Ok(0)
}

pub fn sys_mkdir(path_ptr: UserPtr<u8>, mode: u32) -> VclResult<u64> {
    let mut path_buf = [0u8; 128];
    let len = copy_str_from_user(path_ptr, 128, &mut path_buf)?;
    let path_str = core::str::from_utf8(&path_buf[..len]).map_err(|_| VclError::InvalidArgument)?;

    fs::vcl_mkdir(path_str, mode)?;
    Ok(0)
}

pub fn sys_unlink(path_ptr: UserPtr<u8>) -> VclResult<u64> {
    let mut path_buf = [0u8; 128];
    let len = copy_str_from_user(path_ptr, 128, &mut path_buf)?;
    let path_str = core::str::from_utf8(&path_buf[..len]).map_err(|_| VclError::InvalidArgument)?;

    fs::vcl_unlink(path_str)?;
    Ok(0)
}

pub fn sys_rename(old_ptr: UserPtr<u8>, new_ptr: UserPtr<u8>) -> VclResult<u64> {
    let mut old_buf = [0u8; 128];
    let old_len = copy_str_from_user(old_ptr, 128, &mut old_buf)?;
    let mut new_buf = [0u8; 128];
    let new_len = copy_str_from_user(new_ptr, 128, &mut new_buf)?;

    let old_str =
        core::str::from_utf8(&old_buf[..old_len]).map_err(|_| VclError::InvalidArgument)?;
    let new_str =
        core::str::from_utf8(&new_buf[..new_len]).map_err(|_| VclError::InvalidArgument)?;

    fs::vcl_rename(old_str, new_str)?;
    Ok(0)
}

pub fn sys_chdir(path_ptr: UserPtr<u8>) -> VclResult<u64> {
    let mut input = [0; 128];
    let n = copy_str_from_user(path_ptr, input.len(), &mut input)?;
    let path = core::str::from_utf8(&input[..n]).map_err(|_| VclError::InvalidArgument)?;
    let (cwd, len, creds) = with_current_process_mut(|p| (p.cwd, p.cwd_len, p.credentials))?;
    let cwd = core::str::from_utf8(&cwd[..len]).map_err(|_| VclError::InvalidArgument)?;
    let mut buf = [0; crate::vfs::MAX_PATH];
    let canonical =
        crate::vfs::normalize_path(path, cwd, &mut buf).map_err(|_| VclError::InvalidArgument)?;
    if canonical.len() > 128 {
        return Err(VclError::BufferTooSmall);
    }
    if canonical != "/" {
        let mut stat = VclStat::default();
        fs::vcl_stat(canonical, &mut stat)?;
        if stat.st_mode & 0o170000 != 0o040000 {
            return Err(VclError::NotADirectory);
        }
        let execute = if creds.uid == stat.st_uid {
            0o100
        } else if creds.gid == stat.st_gid {
            0o010
        } else {
            0o001
        };
        if !creds.is_root() && stat.st_mode & execute == 0 {
            return Err(VclError::PermissionDenied);
        }
    }
    with_current_process_mut(|p| {
        p.cwd[..canonical.len()].copy_from_slice(canonical.as_bytes());
        p.cwd_len = canonical.len();
    })?;
    Ok(0)
}

pub fn sys_getcwd(buf_ptr: UserPtr<u8>, size: usize) -> VclResult<u64> {
    if size == 0 {
        return Err(VclError::InvalidArgument);
    }
    let mut kbuf = [0u8; 128];
    let len = with_current_process_mut(|proc| {
        let len = proc.cwd_len;
        kbuf[..len].copy_from_slice(&proc.cwd[..len]);
        len
    })?;
    if size <= len {
        return Err(VclError::BufferTooSmall);
    }
    copy_to_user_slice(
        UserSlice::new(buf_ptr.as_usize(), len + 1)?,
        &kbuf[..len + 1],
    )?;
    Ok(buf_ptr.as_usize() as u64)
}

pub fn sys_uname(buf_ptr: UserPtr<LinuxUtsname>) -> VclResult<u64> {
    let uts = LinuxUtsname::default();
    copy_to_user(buf_ptr, &uts)?;
    Ok(0)
}

// -------------------------------------------------------------
// 4. Memory Management Syscalls
// -------------------------------------------------------------

pub fn sys_brk(new_brk: usize) -> VclResult<u64> {
    with_current_process_mut(|proc| {
        if let Some(ref mut aspace) = proc.address_space {
            let res = aspace.brk(new_brk)?;
            proc.heap_brk = res as u64;
            Ok(res as u64)
        } else {
            return Err(VclError::BadAddress);
        }
    })?
}

pub fn sys_mmap(
    addr: usize,
    length: usize,
    prot: u32,
    flags: u32,
    fd: i32,
    offset: u64,
) -> VclResult<u64> {
    if length == 0 || flags & !0x32 != 0 || flags & 0x22 != 0x22 || fd != -1 || offset != 0 {
        return Err(VclError::InvalidArgument);
    }
    with_current_process_mut(|proc| {
        if let Some(ref mut aspace) = proc.address_space {
            let res = aspace.mmap_anonymous(addr, length, MmapProt(prot))?;
            Ok(res as u64)
        } else {
            return Err(VclError::BadAddress);
        }
    })?
}

pub fn sys_munmap(addr: usize, length: usize) -> VclResult<u64> {
    if length == 0 || addr == 0 {
        return Err(VclError::InvalidArgument);
    }
    with_current_process_mut(|proc| {
        if let Some(ref mut aspace) = proc.address_space {
            aspace.munmap(addr, length)?;
        } else {
            return Err(VclError::BadAddress);
        }
        Ok(0)
    })?
}

pub fn sys_mprotect(addr: usize, len: usize, prot: u32) -> VclResult<u64> {
    if len == 0 || addr == 0 {
        return Err(VclError::InvalidArgument);
    }
    with_current_process_mut(|proc| {
        if let Some(ref mut aspace) = proc.address_space {
            aspace.mprotect(addr, len, MmapProt(prot))?;
        } else {
            return Err(VclError::BadAddress);
        }
        Ok(0)
    })?
}

// -------------------------------------------------------------
// 5. Time Syscalls
// -------------------------------------------------------------

pub fn sys_clock_gettime(clock_id_raw: u64, tp_ptr: UserPtr<Timespec>) -> VclResult<u64> {
    let clock_id = ClockId::from_raw(clock_id_raw)?;
    let ts = clock_gettime(clock_id)?;
    copy_to_user(tp_ptr, &ts)?;
    Ok(0)
}

pub fn sys_clock_getres(clock_id_raw: u64, res_ptr: Option<UserPtr<Timespec>>) -> VclResult<u64> {
    if ClockId::from_raw(clock_id_raw)? != ClockId::Monotonic {
        return Err(VclError::NotImplemented);
    }
    if let Some(ptr) = res_ptr {
        let ts = Timespec {
            tv_sec: 0,
            tv_nsec: 1000, // 1 microsecond resolution
        };
        copy_to_user(ptr, &ts)?;
    }
    Ok(0)
}

pub fn sys_gettimeofday(_tv_ptr: UserPtr<Timespec>, _tz_ptr: usize) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_nanosleep(
    req_ptr: UserPtr<Timespec>,
    rem_ptr: Option<UserPtr<Timespec>>,
) -> VclResult<u64> {
    let req = copy_from_user(req_ptr)?;
    if let Some(rem) = rem_ptr {
        crate::vcl::memory::validate_user_write_range(
            rem.as_usize(),
            core::mem::size_of::<Timespec>(),
        )?;
    }
    let mut rem_ts = Timespec::default();
    nanosleep(
        &req,
        if rem_ptr.is_some() {
            Some(&mut rem_ts)
        } else {
            None
        },
    )?;
    if let Some(rem) = rem_ptr {
        copy_to_user(rem, &rem_ts)?;
    }
    Ok(0)
}

// -------------------------------------------------------------
// 6. Random Syscall
// -------------------------------------------------------------

pub fn sys_getrandom(buf_ptr: UserPtr<u8>, buflen: usize, _flags: u32) -> VclResult<u64> {
    if buflen == 0 {
        return Ok(0);
    }
    let limit = buflen.min(1024);
    let mut kbuf = [0u8; 1024];

    for chunk in kbuf[..limit].as_chunks_mut::<8>().0 {
        let r = crate::vcl::memory::stack::get_random_u64();
        chunk.copy_from_slice(&r.to_le_bytes());
    }
    let rem = limit % 8;
    if rem > 0 {
        let r = crate::vcl::memory::stack::get_random_u64();
        let chunks_len = (limit / 8) * 8;
        kbuf[chunks_len..limit].copy_from_slice(&r.to_le_bytes()[..rem]);
    }

    let uslice = UserSlice::new(buf_ptr.as_usize(), limit)?;
    copy_to_user_slice(uslice, &kbuf[..limit])?;
    Ok(limit as u64)
}

// -------------------------------------------------------------
// 7. Network Sockets Foundation Syscalls (VDBA Network Integration)
// -------------------------------------------------------------

pub fn sys_socket(_domain: i32, _socket_type: i32, _protocol: i32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_bind(_fd: i32, _addr_ptr: UserPtr<u8>, _addrlen: u32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_listen(_fd: i32, _backlog: i32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_accept(
    _fd: i32,
    _addr_ptr: Option<UserPtr<u8>>,
    _addrlen_ptr: Option<UserPtr<u32>>,
) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_connect(_fd: i32, _addr_ptr: UserPtr<u8>, _addrlen: u32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_send(_fd: i32, _buf_ptr: UserPtr<u8>, _len: usize, _flags: i32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_recv(_fd: i32, _buf_ptr: UserPtr<u8>, _len: usize, _flags: i32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}

pub fn sys_shutdown(_fd: i32, _how: i32) -> VclResult<u64> {
    Err(VclError::NotImplemented)
}
