# VeyOS Multicore Readiness (M19.2)

## Current execution boundary

M19.0 starts APs and gives each one its AP-local GDT/TSS, IDT and LAPIC. M19.1's `kernel/src/smp/scheduler/` is a separate pinned kernel-worker scheduler. AP workers are admitted only through its private task creation path and are restricted to its static validation workers. The BSP remains the only CPU executing VCL processes and services. This is not a general SMP-safe kernel.

The VCL scheduler in `kernel/src/vcl/scheduler.rs` still owns one global `static mut SCHEDULER` and one ready queue, and is explicitly BSP-only. M19.2-A moved current PID/TID and syscall user-RSP/kernel-stack state into `kernel/src/vcl/cpu_local.rs`; its syscall entry uses `swapgs` to locate the current CPU's state. This does not make the shared VCL scheduler or process address spaces SMP-safe. Consequently no VCL user thread may be enqueued to, migrated to, or resumed on an AP.

## Address-space ownership

`ProcessAddressSpace` owns its PML4 root, page-table frames and user frames in `kernel/src/vcl/memory/address_space.rs`; kernel mappings are borrowed/shared. It has no stable shared lifetime reference, active-CPU mask, mapping generation or page-table mutation lock. The object is not a verified shared address space. `activate()` loads CR3 locally. `invalidate()` performs local INVLPG only when that root is currently loaded locally; an inactive root relies on a later CR3 switch. Drop checks only that this CPU's CR3 differs before freeing frames.

`kernel/src/paging.rs` exposes local INVLPG and CR3 reload helpers. Neither is a remote TLB invalidation protocol. Therefore address-space destruction, mapping permission reduction, and frame reuse are not safe while a remote CPU may have executed that address space. M19.2 does not enable that use.

## M19.1 switch-window correction

`kernel/src/smp/scheduler/mod.rs::dispatch` publishes the next task as current while holding a CPU-local scheduler lock. It now releases the lock without restoring IF, calls the assembly stack switch, and restores the saved interrupt state only after the prior context resumes. This prevents an interrupt from running on the old stack while `current` names the next task. Fresh tasks enable interrupts in their trampoline after entering on their own stack.

## Locking and future requirements

Interrupt disabling protects only local interrupt reentrancy; it does not replace inter-CPU locking. A future user scheduler must use explicit per-CPU current-task state, task ownership/affinity transitions, synchronized run queues, per-CPU syscall/TSS stack state, and an address-space lifetime protocol. TLB invalidation must publish requests, target CPUs that may retain the address space, receive acknowledgements, and only then permit reclaimed-frame reuse. Timeouts must quarantine frames or fail-stop the operation; timeout is never permission to free.

VFS/VDFS, AHCI, process tables, global allocator/page-table mutation, VCL syscall dispatch, graphics, and shared console/serial facilities remain restricted from AP workers unless separately audited and synchronized. No claim of userspace SMP or full-system SMP safety is made.

## M19.2-A per-CPU VCL groundwork

`kernel/src/vcl/cpu_local.rs` owns per-logical-CPU current PID/TID, syscall user-RSP scratch, the per-thread user-RSP destination pointer, and the active kernel entry stack. The global PCB/TCB tables remain shared and continue to use their IRQ-safe table locks; PID/TID allocation remains global and atomic. VCL scheduler entry points reject non-BSP callers. AP userspace dispatch is still prohibited.

The syscall trampoline uses `swapgs` to obtain this CPU's `CpuExecutionState` before touching user RSP or switching to the current task's kernel stack. The user GS base remains in `IA32_KERNEL_GS_BASE` while inside the syscall, and the CPU-local pointer is restored there before returning to user mode. Outside syscall entry the kernel does not use GS for per-CPU access; local state selection uses the validated logical-CPU/APIC mapping. This avoids requiring every interrupt stub to swap GS. `RuntimeState` preserves FXSAVE state, FS base, and user GS across VCL context switches; AVX and FSGSBASE remain disabled.

The root VCL thread carries a non-owning descriptor for the loader-provided bootstrap stack. BIOS currently supplies `[0x01ff0000, 0x02000000)`; UEFI selects and reports a 64 KiB range dynamically below 1 GiB. BootInfo conveys both bounds, kernel startup validates them, and PMM reserves that exact range. Other runnable VCL threads must have an owned `KernelStack`; scheduler selection asserts this instead of silently substituting the bootstrap stack. TSS.RSP0 is updated through a logical-CPU-aware setter and read back/asserted at task publication. The VCL scheduler still runs only on CPU0, so its one global run queue remains intentionally BSP-owned.

This is syscall/context infrastructure, not safe userspace SMP. No active-address-space CPU mask, remote TLB shootdown, acknowledgement protocol, page-frame quarantine, or proof of remote reclamation exists. `ProcessAddressSpace` mapping changes/destruction and VCL-created processes therefore remain BSP-only. VFS/VDFS, AHCI, GPU, and other unaudited services remain unavailable to AP workers.

M19.2-A verification also found and fixed an SMP topology publication race: `CPU_COUNT` had been release-stored before APIC-ID records were filled. A BSP timer could therefore observe a nonzero count but fail logical-CPU resolution. CPU table fields and BSP state are now initialized before the release-store commit marker. Host publication-order coverage and BIOS/UEFI QEMU tests exercise the corrected sequencing.
