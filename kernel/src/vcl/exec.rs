//! VCL Usermode execution engine, ELF process loader, and Ring 3 transition.

use crate::gdt::{USER_CS, USER_DS};
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::loader::ElfLoader;
use crate::vcl::memory::address_space::ProcessAddressSpace;
use crate::vcl::memory::stack::{KernelStack, UserStack};
use crate::vcl::memory::UserPtr;
use crate::vcl::process::{get_current_pid, with_process_mut, ProcessId, ProcessState};
use crate::vcl::syscall;
use crate::vcl::thread::CpuContext;

/// Embedded static Linux x86_64 freestanding userland test binary.
pub static HELLO_ELF_BYTES: &[u8] = include_bytes!("../../../userland/hello/hello");

/// Embedded second Linux x86_64 freestanding userland scheduler test binary.
pub static SCHED_TEST_ELF_BYTES: &[u8] = include_bytes!("../../../userland/sched_test/sched-test");

/// Create a process, load an ELF binary into its isolated address space, and enter Ring 3.
pub fn exec_elf(elf_bytes: &[u8], args: &[&str], envs: &[&str]) -> VclResult<()> {
    // Preserve PID 1 and use the scheduler for all execution paths.
    let pid = spawn_process("exec", elf_bytes, args, envs)?;
    loop {
        if crate::vcl::process::with_process(pid, |p| p.state == ProcessState::Zombie)
            .unwrap_or(true)
        {
            break;
        }
        crate::vcl::scheduler::yield_current();
    }
    crate::vcl::process::reap_zombies();
    Ok(())
}

/// Spawn a new scheduler-managed process with its own address space, PCB, and main thread.
pub fn spawn_process(
    name: &str,
    elf_bytes: &[u8],
    args: &[&str],
    envs: &[&str],
) -> VclResult<ProcessId> {
    // 1. Create dedicated address space
    let mut aspace = ProcessAddressSpace::new()?;

    // 2. Load ELF segments
    let elf_loader = ElfLoader;
    let loaded_elf = elf_loader.load_into_address_space(elf_bytes, &mut aspace)?;

    // 3. Allocate and prepare user stack
    let ustack = UserStack::new(&mut aspace)?;
    let user_rsp = ustack.prepare_initial_stack(&loaded_elf, args, envs)?;

    // 4. Allocate kernel stack
    let kstack = KernelStack::new()?;

    // 5. Create CPU context for user mode
    let ctx = CpuContext::for_user(
        loaded_elf.entry_point,
        user_rsp,
        USER_CS as u64,
        USER_DS as u64,
        aspace.cr3().as_u64(),
    );

    // Allocate PCB only after fallible image/stack preparation.
    let pid = crate::vcl::process::create_process(name, Some(get_current_pid()))?;
    // 6. Create thread and bind to process
    let tid = match crate::vcl::thread::create_thread(pid, ctx, Some(kstack), user_rsp) {
        Ok(tid) => tid,
        Err(e) => {
            crate::vcl::process::abort_creation(pid);
            return Err(e);
        }
    };

    let binding = with_process_mut(pid, |proc| {
        proc.add_thread(tid)?;
        proc.abi = image_abi(elf_bytes);
        proc.state = ProcessState::Ready;
        proc.heap_brk = loaded_elf.program_break;
        proc.address_space = Some(aspace);
        Ok(())
    })
    .and_then(|result| result);
    if let Err(e) = binding {
        let _ = crate::vcl::thread::terminate_thread(tid);
        crate::vcl::process::abort_creation(pid);
        return Err(e);
    }

    // 7. Enqueue thread in scheduler
    crate::vcl::scheduler::enqueue(tid);

    crate::serial_write(b"[PROC] pid=");
    crate::serial_dec(pid.as_u64());
    crate::serial_write(b" name=");
    crate::serial_write_str(name);
    crate::serial_write(b" state=ready\r\n");

    Ok(pid)
}

/// Spawn a process from an executable file located in the VFS.
pub fn spawn_from_vfs(path: &str, args: &[&str], envs: &[&str]) -> VclResult<ProcessId> {
    let elf_buf = read_image(path)?;
    spawn_process(path, &elf_buf, args, envs)
}
fn image_abi(bytes: &[u8]) -> crate::vcl::abi::AbiTarget {
    if bytes.get(7) == Some(&0xfe) {
        crate::vcl::abi::AbiTarget::Native
    } else {
        crate::vcl::abi::AbiTarget::Linux
    }
}
fn read_image(path: &str) -> VclResult<alloc::vec::Vec<u8>> {
    let mut desc = crate::vcl::fs::vcl_open(path, crate::vcl::fs::O_RDONLY)?;
    let read = (|| {
        let mut data = alloc::vec::Vec::new();
        data.try_reserve_exact(65536)
            .map_err(|_| VclError::OutOfMemory)?;
        data.resize(65536, 0);
        let mut len = 0;
        while len < data.len() {
            let n = crate::vcl::fs::vcl_read(&mut desc, &mut data[len..])?;
            if n == 0 {
                break;
            }
            len += n;
        }
        // Do not accept a silently truncated image.
        if len == 65536 && crate::vcl::fs::vcl_read(&mut desc, &mut [0; 1])? != 0 {
            return Err(VclError::ExecutableFormatError);
        }
        data.truncate(len);
        if len == 0 {
            return Err(VclError::ExecutableFormatError);
        }
        Ok(data)
    })();
    desc.release();
    read
}

/// Transactional exec of the single-threaded process. Prepare everything before
/// commit; retain PID, parent, credentials, cwd and FD table. A successful exec
/// abandons this syscall continuation and resets CPU/TLS state through IRETQ.
pub(crate) struct PreparedExec {
    space: ProcessAddressSpace,
    ctx: CpuContext,
    abi: crate::vcl::abi::AbiTarget,
    brk: u64,
    name: [u8; 32],
    name_len: usize,
}
pub(crate) fn prepare_replace(path: &str, args: &[&str], envs: &[&str]) -> VclResult<PreparedExec> {
    if get_current_pid() == ProcessId(1) {
        return Err(VclError::PermissionDenied);
    }
    let single = crate::vcl::process::with_process(get_current_pid(), |p| {
        p.threads.iter().flatten().count() == 1 && p.address_space.is_some()
    })?;
    if !single {
        return Err(VclError::NotImplemented);
    }
    let bytes = read_image(path)?;
    let mut space = ProcessAddressSpace::new()?;
    let loaded = ElfLoader.load_into_address_space(&bytes, &mut space)?;
    let stack = UserStack::new(&mut space)?;
    let rsp = stack.prepare_initial_stack(&loaded, args, envs)?;
    let ctx = CpuContext::for_user(
        loaded.entry_point,
        rsp,
        USER_CS as u64,
        USER_DS as u64,
        space.cr3().as_u64(),
    );
    let abi = image_abi(&bytes);
    let mut name = [0; 32];
    let name_len = path.len().min(name.len());
    name[..name_len].copy_from_slice(&path.as_bytes()[..name_len]);
    Ok(PreparedExec {
        space,
        ctx,
        abi,
        brk: loaded.program_break,
        name,
        name_len,
    })
}
/// The caller must release argv/env snapshots before abandoning its stack.
pub(crate) fn commit_replace(image: PreparedExec) -> VclResult<u64> {
    let PreparedExec {
        space,
        ctx,
        abi,
        brk,
        name,
        name_len,
    } = image;
    let lock = crate::heap::IrqSpinlock::new();
    let flags = lock.lock();
    let tid = crate::vcl::thread::get_current_tid();
    let valid = crate::vcl::thread::with_thread(tid, |t| {
        t.pid == get_current_pid() && t.kernel_stack.is_some()
    })
    .unwrap_or(false);
    if !valid {
        lock.unlock(flags);
        return Err(VclError::InvalidArgument);
    }
    let old = with_process_mut(get_current_pid(), |p| {
        p.abi = abi;
        p.heap_brk = brk;
        p.name = name;
        p.name_len = name_len;
        p.address_space.replace(space)
    })
    .expect("exec current process exists");
    unsafe {
        crate::paging::write_cr3(crate::paging::PhysAddr(ctx.cr3));
    }
    drop(old); // CR3 has left the retired root; no live userspace pointers remain.
    crate::vcl::thread::with_thread_mut(tid, |t| {
        t.context = ctx;
        t.user_stack_top = ctx.rsp;
        t.syscall_user_rsp = ctx.rsp;
        t.runtime = crate::vcl::arch::x86_64::runtime::RuntimeState::new();
        unsafe {
            t.runtime.restore_for_context(true);
        }
    })
    .unwrap();
    let mut discarded = CpuContext::empty();
    lock.unlock(0);
    unsafe {
        crate::vcl::arch::x86_64::switch_context(&mut discarded, &ctx);
    }
    panic!("exec continuation resumed")
}

/// Generate a minimal real 64-bit ELF test binary in memory.
pub fn create_test_elf_binary() -> [u8; 256] {
    let mut elf = [0u8; 256];

    // ELF Header (64 bytes)
    elf[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    elf[7] = 0; // ELFOSABI_NONE
    elf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    elf[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // EM_X86_64
    elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    elf[24..32].copy_from_slice(&0x0000_0000_0040_0078u64.to_le_bytes()); // Entry Point = 0x400078
    elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff = 64
    elf[40..48].copy_from_slice(&0u64.to_le_bytes()); // e_shoff = 0
    elf[48..52].copy_from_slice(&0u32.to_le_bytes()); // e_flags
    elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize = 64
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize = 56
    elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum = 1
    elf[58..60].copy_from_slice(&0u16.to_le_bytes()); // e_shentsize
    elf[60..62].copy_from_slice(&0u16.to_le_bytes()); // e_shnum
    elf[62..64].copy_from_slice(&0u16.to_le_bytes()); // e_shstrndx

    // Program Header (56 bytes at offset 64)
    elf[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    elf[68..72].copy_from_slice(&(1 | 2 | 4u32).to_le_bytes()); // PF_X | PF_W | PF_R = 7
    elf[72..80].copy_from_slice(&0u64.to_le_bytes()); // p_offset = 0
    elf[80..88].copy_from_slice(&0x0000_0000_0040_0000u64.to_le_bytes()); // p_vaddr = 0x400000
    elf[88..96].copy_from_slice(&0x0000_0000_0040_0000u64.to_le_bytes()); // p_paddr = 0x400000
    elf[96..104].copy_from_slice(&256u64.to_le_bytes()); // p_filesz = 256
    elf[104..112].copy_from_slice(&256u64.to_le_bytes()); // p_memsz = 256
    elf[112..120].copy_from_slice(&4096u64.to_le_bytes()); // p_align = 4096

    // Code payload at offset 120 (0x78) -> Virtual Address 0x400078
    // mov eax, 1 (5 bytes: b8 01 00 00 00)
    elf[120..125].copy_from_slice(&[0xb8, 0x01, 0x00, 0x00, 0x00]);
    // mov edi, 1 (5 bytes: bf 01 00 00 00)
    elf[125..130].copy_from_slice(&[0xbf, 0x01, 0x00, 0x00, 0x00]);
    // mov rsi, 0x4000B0 (10 bytes: 48 be b0 00 40 00 00 00 00 00)
    elf[130..140].copy_from_slice(&[0x48, 0xbe, 0xb0, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00]);
    // mov edx, 18 (5 bytes: ba 12 00 00 00)
    elf[140..145].copy_from_slice(&[0xba, 0x12, 0x00, 0x00, 0x00]);
    // syscall (2 bytes: 0f 05)
    elf[145..147].copy_from_slice(&[0x0f, 0x05]);

    // mov eax, 60 (5 bytes: b8 3c 00 00 00)
    elf[147..152].copy_from_slice(&[0xb8, 0x3c, 0x00, 0x00, 0x00]);
    // xor edi, edi (2 bytes: 31 ff)
    elf[152..154].copy_from_slice(&[0x31, 0xff]);
    // syscall (2 bytes: 0f 05)
    elf[154..156].copy_from_slice(&[0x0f, 0x05]);
    // hlt (1 byte: f4)
    elf[156] = 0xf4;

    // String data at offset 176 (0xB0) -> Virtual Address 0x4000B0: "VCL usermode test\n"
    let msg = b"VCL usermode test\n";
    elf[176..176 + msg.len()].copy_from_slice(msg);

    elf
}

/// Install /bin/hello and /bin/sched-test binaries into VFS.
pub fn install_userland_binaries() {
    let creds = crate::vfs::Credentials::ROOT;
    let _ = crate::vfs::mkdir("/bin", 0o755, "/", &creds);

    // Install /bin/hello
    if let Ok(handle) = crate::vfs::open(
        "/bin/hello",
        crate::vfs::OpenFlags::CREATE
            | crate::vfs::OpenFlags::WRITE
            | crate::vfs::OpenFlags::TRUNCATE,
        0o755,
        "/",
        &creds,
    ) {
        let _ = crate::vfs::write(handle, HELLO_ELF_BYTES);
        let _ = crate::vfs::close(handle);
        crate::serial_write(b"[VCL] Installed /bin/hello into VFS\r\n");
    }

    // Install /bin/sched-test
    if let Ok(handle) = crate::vfs::open(
        "/bin/sched-test",
        crate::vfs::OpenFlags::CREATE
            | crate::vfs::OpenFlags::WRITE
            | crate::vfs::OpenFlags::TRUNCATE,
        0o755,
        "/",
        &creds,
    ) {
        let _ = crate::vfs::write(handle, SCHED_TEST_ELF_BYTES);
        let _ = crate::vfs::close(handle);
        crate::serial_write(b"[VCL] Installed /bin/sched-test into VFS\r\n");
    }
}

/// Run usermode Ring 3 tests, spawn test processes, and verify negative conditions.
pub fn run_usermode_test() {
    assert_eq!(crate::vcl::process::get_current_pid().as_u64(), 1);
    assert_eq!(crate::vcl::thread::get_current_tid().as_u64(), 1);
    crate::vcl::process::reap_zombies();
    let free_before = crate::pmm::free_pages_count();
    // Parsing an invalid image must roll back resources without creating a PCB.
    assert!(spawn_process("invalid", b"invalid", &[], &[]).is_err());
    assert_eq!(crate::pmm::free_pages_count(), free_before);
    // Trusted embedded binaries run exclusively in child processes.
    // Spawn /bin/hello and /bin/sched-test as scheduler-managed Ring 3 processes
    crate::serial_write(b"[VCL] Spawning scheduler-managed process (/bin/hello)...\r\n");
    let hello_args = ["/bin/hello"];
    let hello_envs = ["PATH=/bin", "USER=root"];
    let pid_hello = match spawn_process("hello", HELLO_ELF_BYTES, &hello_args, &hello_envs) {
        Ok(pid) => pid,
        Err(e) => {
            crate::serial_write(b"[VCL] Failed to spawn /bin/hello\r\n");
            panic!("VCL Phase 3 Test: spawn_process failed for hello: {:?}", e);
        }
    };

    crate::serial_write(b"[VCL] Spawning scheduler-managed process (/bin/sched-test)...\r\n");
    let sched_args = ["/bin/sched-test"];
    let pid_sched =
        match spawn_process("sched-test", SCHED_TEST_ELF_BYTES, &sched_args, &hello_envs) {
            Ok(pid) => pid,
            Err(e) => {
                crate::serial_write(b"[VCL] Failed to spawn /bin/sched-test\r\n");
                panic!(
                    "VCL Phase 3 Test: spawn_process failed for sched-test: {:?}",
                    e
                );
            }
        };

    // Schedule the spawned user processes until both have finished executing
    crate::serial_write(b"[VCL] Yielding to scheduler-managed user processes...\r\n");
    let mut wait_count = 0;
    while wait_count < 100 {
        let h_done = crate::vcl::process::with_process(pid_hello, |p| {
            p.state == ProcessState::Terminated || p.state == ProcessState::Zombie
        })
        .unwrap_or(true);
        let s_done = crate::vcl::process::with_process(pid_sched, |p| {
            p.state == ProcessState::Terminated || p.state == ProcessState::Zombie
        })
        .unwrap_or(true);

        if h_done && s_done {
            break;
        }
        crate::vcl::scheduler::yield_current();
        wait_count += 1;
    }

    for pid in [pid_hello, pid_sched] {
        assert!(pid.as_u64() > 1);
        assert!(
            crate::vcl::process::with_process(pid, |p| p.state == ProcessState::Zombie
                && p.exit_code == 0)
            .unwrap_or(false),
            "embedded child did not exit successfully"
        );
    }
    assert_eq!(crate::vcl::process::get_current_pid().as_u64(), 1);
    crate::vcl::process::reap_zombies();
    assert_eq!(crate::pmm::free_pages_count(), free_before);
    crate::serial_write(b"[TEST] child-exit/root-preservation/reclaim PASS\r\n");

    // -------------------------------------------------------------
    // Negative Error Condition Self-Tests
    // -------------------------------------------------------------
    crate::serial_write(b"[VCL] Running negative syscall argument tests...\r\n");

    // 1. Invalid file descriptor -> EBADF
    let bad_fd_res = syscall::sys_read(
        99,
        unsafe { UserPtr::from_raw_unchecked(0x0000_0000_0001_0000) },
        16,
    );
    if bad_fd_res != Err(VclError::BadFileDescriptor) {
        panic!("VCL Negative Test Failed: invalid FD did not return BadFileDescriptor");
    }

    // 2. Invalid buffer pointer -> EFAULT
    if UserPtr::<u8>::new(0x0000_0000_0000_0000).is_ok() {
        panic!("VCL Negative Test Failed: NULL pointer accepted");
    }

    // 3. mmap with 0 length -> EINVAL
    let bad_mmap_res = syscall::sys_mmap(0, 0, 3, 0x22, -1, 0);
    if bad_mmap_res != Err(VclError::InvalidArgument) {
        panic!("VCL Negative Test Failed: zero length mmap did not return InvalidArgument");
    }

    crate::serial_write(b"[VCL] Negative tests passed!\r\n");
    crate::serial_write(b"[VCL] Usermode integration test finished cleanly\r\n");
}
