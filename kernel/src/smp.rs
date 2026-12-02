//! ACPI-discovered xAPIC bootstrap with isolated pinned kernel-worker scheduling.
//!
//! APs only enter the separate kernel-worker scheduler. VCL process scheduling
//! and services not audited for SMP remain owned by the BSP.

pub mod scheduler;

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

pub const MAX_CPUS: usize = crate::vdba::acpi::madt::MAX_LOCAL_APICS;
pub const AP_TRAMPOLINE_PHYS: usize = 0x8000;
pub const AP_CONFIG_PHYS: usize = 0x9000;
const AP_STACK_PAGES: usize = 3;
const AP_STARTUP_VECTOR: u8 = (AP_TRAMPOLINE_PHYS >> 12) as u8;
const AP_ACK_TIMEOUT_NS: u64 = 3_000_000_000;

pub const STATE_EMPTY: u8 = 0;
pub const STATE_DISCOVERED: u8 = 1;
pub const STATE_PREPARED: u8 = 2;
pub const STATE_STARTUP_SENT: u8 = 3;
pub const STATE_INITIALIZING: u8 = 4;
pub const STATE_ONLINE: u8 = 5;
pub const STATE_PARKED: u8 = 6;
pub const STATE_TIMED_OUT: u8 = 7;
pub const STATE_FAILED: u8 = 8;
pub const STATE_DISABLED: u8 = 9;
pub const STATE_SCHEDULING: u8 = 10;

#[repr(C, align(64))]
pub struct CpuLocal {
    logical_id: AtomicU32,
    apic_id: AtomicU32,
    state: AtomicU8,
    stack_base: AtomicU64,
    stack_top: AtomicU64,
}

impl CpuLocal {
    const fn empty() -> Self {
        Self {
            logical_id: AtomicU32::new(u32::MAX),
            apic_id: AtomicU32::new(u32::MAX),
            state: AtomicU8::new(STATE_EMPTY),
            stack_base: AtomicU64::new(0),
            stack_top: AtomicU64::new(0),
        }
    }
}

static CPU_LOCALS: [CpuLocal; MAX_CPUS] = [const { CpuLocal::empty() }; MAX_CPUS];
static INITIALIZED: AtomicU8 = AtomicU8::new(0);
static CPU_COUNT: AtomicU32 = AtomicU32::new(0);
static ACPI_RECORD_COUNT: AtomicU32 = AtomicU32::new(0);
static ENABLED_RECORD_COUNT: AtomicU32 = AtomicU32::new(0);
static DISABLED_RECORD_COUNT: AtomicU32 = AtomicU32::new(0);
static BSP_APIC_ID: AtomicU32 = AtomicU32::new(u32::MAX);
static LAPIC_PHYS: AtomicU64 = AtomicU64::new(0);
static ENABLED_FEATURES: AtomicU64 = AtomicU64::new(0);

const AP_TRAMPOLINE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ap_trampoline.bin"));

/// Discover ACPI CPUs and start each supported application processor.
/// Must run on the BSP after VMM, PMM, GDT, IDT and VDBA/LAPIC initialization.
pub fn initialize() {
    if INITIALIZED
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        crate::serial_write(b"[SMP] initialization already attempted; retaining current state\r\n");
        return;
    }

    let force_single = crate::vfs::bootfs::smp_scheduler_forced_off();
    scheduler::set_scheduling_disabled(force_single);
    crate::serial_write(if force_single {
        b"[SMP-SCHED] forced single-CPU mode via fw_cfg\r\n"
    } else {
        b"[SMP-SCHED] pinned AP kernel-worker mode enabled\r\n"
    });

    let bsp_apic = crate::vdba::interrupts::lapic_get_id() as u32;
    BSP_APIC_ID.store(bsp_apic, Ordering::Release);
    crate::serial_write(b"[SMP] BSP APIC ID=");
    crate::serial_dec(bsp_apic as u64);
    crate::serial_write(b"\r\n");

    if !apic_supported() {
        crate::serial_write(b"[SMP] Local APIC capability unavailable; BSP-only mode\r\n");
        publish_bsp_only(bsp_apic);
        INITIALIZED.store(2, Ordering::Release);
        return;
    }

    let madt = crate::vdba::acpi::get_system_info().and_then(|info| info.madt);
    let Some(madt) = madt else {
        crate::serial_write(b"[SMP] MADT unavailable; retaining BSP-only mode\r\n");
        publish_bsp_only(bsp_apic);
        ACPI_RECORD_COUNT.store(1, Ordering::Release);
        ENABLED_RECORD_COUNT.store(1, Ordering::Release);
        INITIALIZED.store(2, Ordering::Release);
        return;
    };
    if madt.local_apic_address == 0
        || madt.local_apic_address > 0xFFFF_F000
        || madt.local_apic_address & 0xFFF != 0
    {
        crate::serial_write(
            b"[SMP:WARN] MADT LAPIC address outside validated identity map; BSP-only mode\r\n",
        );
        publish_bsp_only(bsp_apic);
        INITIALIZED.store(2, Ordering::Release);
        return;
    }
    LAPIC_PHYS.store(madt.local_apic_address, Ordering::Release);

    let mut ids = [u32::MAX; MAX_CPUS];
    ids[0] = bsp_apic;
    let mut count = 1usize;
    let mut enabled_records = 0usize;
    for cpu in madt.local_apics[..madt.local_apic_count].iter().flatten() {
        if !cpu.enabled {
            continue;
        }
        enabled_records += 1;
        if cpu.apic_id == bsp_apic || ids[..count].contains(&cpu.apic_id) {
            continue;
        }
        if count == MAX_CPUS {
            crate::serial_write(
                b"[SMP:WARN] CPU limit reached; extra MADT processors left disabled\r\n",
            );
            break;
        }
        ids[count] = cpu.apic_id;
        count += 1;
    }
    ACPI_RECORD_COUNT.store(madt.local_apic_count as u32, Ordering::Release);
    ENABLED_RECORD_COUNT.store(enabled_records as u32, Ordering::Release);
    DISABLED_RECORD_COUNT.store(
        madt.local_apic_count.saturating_sub(enabled_records) as u32,
        Ordering::Release,
    );
    for (index, apic_id) in ids[..count].iter().copied().enumerate() {
        let cpu = &CPU_LOCALS[index];
        cpu.logical_id.store(index as u32, Ordering::Relaxed);
        cpu.apic_id.store(apic_id, Ordering::Relaxed);
        cpu.state.store(STATE_DISCOVERED, Ordering::Release);
    }
    CPU_LOCALS[0].state.store(STATE_ONLINE, Ordering::Release);
    // CPU_COUNT is the topology publication/commit marker. A concurrent timer
    // interrupt may resolve its APIC ID as soon as it observes a nonzero count,
    // so publish only after all entries and the BSP state are initialized.
    CPU_COUNT.store(count as u32, Ordering::Release);
    crate::serial_write(b"[SMP] enabled ACPI CPUs=");
    crate::serial_dec(enabled_records as u64);
    crate::serial_write(b"; BSP plus targeted APs=");
    crate::serial_dec(count as u64);
    crate::serial_write(b"\r\n");

    if count == 1 {
        CPU_LOCALS[0].state.store(STATE_ONLINE, Ordering::Release);
        INITIALIZED.store(2, Ordering::Release);
        return;
    }
    if !crate::smp_layout::valid_trampoline_region(
        AP_TRAMPOLINE_PHYS as u64,
        AP_TRAMPOLINE.len(),
        AP_CONFIG_PHYS as u64,
    ) {
        crate::serial_write(b"[SMP:ERR] AP trampoline size invalid; BSP-only boot retained\r\n");
        disable_aps(1, count);
        INITIALIZED.store(2, Ordering::Release);
        return;
    }

    unsafe {
        core::ptr::copy_nonoverlapping(
            AP_TRAMPOLINE.as_ptr(),
            AP_TRAMPOLINE_PHYS as *mut u8,
            AP_TRAMPOLINE.len(),
        );
    }
    let cr3 = crate::paging::active_pml4_phys().as_u64();
    let efer = read_msr(0xC000_0080);
    ENABLED_FEATURES.store(efer, Ordering::Release);

    for index in 1..count {
        let apic_id = ids[index];
        // xAPIC ICR destination field is eight bits; do not truncate an x2APIC ID.
        if apic_id > u8::MAX as u32 {
            CPU_LOCALS[index]
                .state
                .store(STATE_DISABLED, Ordering::Release);
            log_cpu(
                index,
                apic_id,
                b"disabled: x2APIC ID unsupported by xAPIC startup",
            );
            continue;
        }
        let Some(stack) = crate::pmm::alloc_pages(AP_STACK_PAGES) else {
            CPU_LOCALS[index]
                .state
                .store(STATE_FAILED, Ordering::Release);
            log_cpu(index, apic_id, b"failed: AP stack allocation");
            continue;
        };
        let stack_base = stack.as_u64();
        let stack_top = stack_base + (AP_STACK_PAGES * crate::pmm::PAGE_SIZE) as u64;
        unsafe {
            core::ptr::write_bytes(
                stack_base as *mut u8,
                0,
                AP_STACK_PAGES * crate::pmm::PAGE_SIZE,
            );
        }
        CPU_LOCALS[index]
            .stack_base
            .store(stack_base, Ordering::Relaxed);
        CPU_LOCALS[index]
            .stack_top
            .store(stack_top, Ordering::Relaxed);
        let ist_stack_top = stack_base + crate::pmm::PAGE_SIZE as u64;
        if !unsafe { crate::gdt::prepare_ap(index, stack_top, ist_stack_top) } {
            CPU_LOCALS[index]
                .state
                .store(STATE_FAILED, Ordering::Release);
            log_cpu(index, apic_id, b"failed: AP GDT/TSS preparation");
            continue;
        }
        write_ap_config(
            cr3,
            stack_top,
            index as u32,
            apic_id,
            ap_entry as *const () as usize as u64,
            crate::nx_active(),
        );
        CPU_LOCALS[index]
            .state
            .store(STATE_PREPARED, Ordering::Release);
        CPU_LOCALS[index]
            .state
            .store(STATE_STARTUP_SENT, Ordering::Release);
        crate::serial_write(b"[SMP] INIT/SIPI CPU");
        crate::serial_dec(index as u64);
        crate::serial_write(b" APIC=");
        crate::serial_dec(apic_id as u64);
        crate::serial_write(b"\r\n");
        if !crate::vdba::interrupts::lapic::start_ap(apic_id as u8, AP_STARTUP_VECTOR) {
            CPU_LOCALS[index]
                .state
                .store(STATE_FAILED, Ordering::Release);
            log_cpu(index, apic_id, b"failed: LAPIC ICR delivery timeout");
            continue;
        }
        if wait_for_ap(index) {
            let state = CPU_LOCALS[index].state.load(Ordering::Acquire);
            log_cpu(
                index,
                apic_id,
                if state == STATE_PARKED {
                    b"parked and acknowledged"
                } else {
                    b"scheduler initialized and acknowledged"
                },
            );
        } else {
            CPU_LOCALS[index]
                .state
                .store(STATE_TIMED_OUT, Ordering::Release);
            // Intentionally retain the stack: a late AP could still be using it.
            log_cpu(
                index,
                apic_id,
                b"timeout: stack retained for late AP safety",
            );
        }
    }
    INITIALIZED.store(2, Ordering::Release);
}

fn publish_bsp_only(apic_id: u32) {
    if ACPI_RECORD_COUNT.load(Ordering::Acquire) == 0 {
        ACPI_RECORD_COUNT.store(1, Ordering::Release);
        ENABLED_RECORD_COUNT.store(1, Ordering::Release);
    }
    CPU_LOCALS[0].logical_id.store(0, Ordering::Relaxed);
    CPU_LOCALS[0].apic_id.store(apic_id, Ordering::Relaxed);
    CPU_LOCALS[0].state.store(STATE_ONLINE, Ordering::Release);
    CPU_COUNT.store(1, Ordering::Release);
}

fn disable_aps(first: usize, end: usize) {
    for index in first..end {
        CPU_LOCALS[index]
            .state
            .store(STATE_DISABLED, Ordering::Release);
    }
}

fn apic_supported() -> bool {
    let cpuid = core::arch::x86_64::__cpuid(1);
    if cpuid.edx & (1 << 9) == 0 {
        return false;
    }
    let base = read_msr(0x1B);
    (base & (1 << 11)) != 0 && (base & (1 << 10)) == 0
}

fn read_msr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nostack));
    }
    ((high as u64) << 32) | low as u64
}

fn write_ap_config(cr3: u64, stack: u64, logical: u32, apic: u32, entry: u64, nx: bool) {
    let config = AP_CONFIG_PHYS as *mut u64;
    unsafe {
        core::ptr::write_volatile(config.add(0), cr3);
        core::ptr::write_volatile(config.add(1), stack);
        core::ptr::write_volatile(config.add(2), logical as u64);
        core::ptr::write_volatile(config.add(3), apic as u64);
        core::ptr::write_volatile(config.add(4), entry);
        core::ptr::write_volatile(config.add(5), 0);
        core::ptr::write_volatile(config.add(6), nx as u64);
    }
    core::sync::atomic::fence(Ordering::SeqCst);
}

fn wait_for_ap(index: usize) -> bool {
    let frequency = crate::vdba::timer::tsc_frequency_hz();
    let start = crate::vdba::timer::tsc::read_tsc();
    let timeout_ticks = ((frequency as u128 * AP_ACK_TIMEOUT_NS as u128) / 1_000_000_000) as u64;
    let max_iterations = if frequency == 0 {
        5_000_000
    } else {
        50_000_000
    };
    for iteration in 0..max_iterations {
        match CPU_LOCALS[index].state.load(Ordering::Acquire) {
            STATE_PARKED => return true,
            STATE_SCHEDULING => return true,
            STATE_FAILED | STATE_DISABLED => return false,
            _ => {
                if iteration & 0x3ff == 0 {
                    if frequency != 0
                        && crate::vdba::timer::tsc::read_tsc().wrapping_sub(start) >= timeout_ticks
                    {
                        return false;
                    }
                }
                core::hint::spin_loop();
            }
        }
    }
    false
}

fn log_cpu(index: usize, apic_id: u32, status: &[u8]) {
    crate::serial_write(b"[SMP] CPU");
    crate::serial_dec(index as u64);
    crate::serial_write(b" APIC=");
    crate::serial_dec(apic_id as u64);
    crate::serial_write(b" ");
    crate::serial_write(status);
    crate::serial_write(b"\r\n");
}

extern "C" fn ap_entry(logical_id: u32, expected_apic_id: u32) -> ! {
    crate::serial_write(b"[SMP:AP] Rust long-mode entry logical=");
    crate::serial_dec(logical_id as u64);
    crate::serial_write(b" expected-APIC=");
    crate::serial_dec(expected_apic_id as u64);
    crate::serial_write(b"\r\n");
    let index = logical_id as usize;
    if index == 0 || index >= CPU_COUNT.load(Ordering::Acquire) as usize || index >= MAX_CPUS {
        park_forever();
    }
    let cpu = &CPU_LOCALS[index];
    if cpu.apic_id.load(Ordering::Acquire) != expected_apic_id
        || cpu
            .state
            .compare_exchange(
                STATE_STARTUP_SENT,
                STATE_INITIALIZING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
    {
        log_cpu(
            index,
            expected_apic_id,
            b"failed: identity/state validation",
        );
        cpu.state.store(STATE_FAILED, Ordering::Release);
        park_forever();
    }

    let actual_apic = read_local_apic_id(LAPIC_PHYS.load(Ordering::Acquire));
    if actual_apic != expected_apic_id {
        log_cpu(index, actual_apic, b"failed: APIC identity mismatch");
        cpu.state.store(STATE_FAILED, Ordering::Release);
        park_forever();
    }
    let stack_top = cpu.stack_top.load(Ordering::Acquire);
    if stack_top == 0 || !unsafe { crate::gdt::load_ap(index) } {
        log_cpu(index, expected_apic_id, b"failed: per-CPU GDT/TSS load");
        cpu.state.store(STATE_FAILED, Ordering::Release);
        park_forever();
    }

    // APs arrive with interrupts masked. Each installs local architectural
    // state before entering the isolated worker scheduler or the parked fallback.
    crate::vdba::interrupts::idt::load_idt();
    let lapic = LAPIC_PHYS.load(Ordering::Acquire);
    if !unsafe { crate::vdba::interrupts::lapic::init_ap_local(lapic) } {
        log_cpu(
            index,
            expected_apic_id,
            b"failed: local APIC initialization",
        );
        cpu.state.store(STATE_FAILED, Ordering::Release);
        park_forever();
    }
    initialize_local_cpu_features();
    crate::vcl::cpu_local::initialize_cpu(index);
    unsafe {
        crate::vcl::arch::x86_64::runtime::init_cpu_entry_state();
    }
    cpu.state.store(STATE_ONLINE, Ordering::Release);
    crate::serial_write(b"[SMP:AP] long-mode entry, local GDT/TSS/IDT/LAPIC ready\r\n");
    if scheduler::scheduling_disabled() {
        crate::serial_write(b"[SMP:AP] scheduler disabled; parked with interrupts masked\r\n");
        cpu.state.store(STATE_PARKED, Ordering::Release);
        park_forever();
    }
    scheduler::start_ap_cpu(index)
}

fn read_local_apic_id(base: u64) -> u32 {
    if base == 0 || base > 0xFFFF_F000 {
        return u32::MAX;
    }
    unsafe { core::ptr::read_volatile((base as *const u32).add(0x20 / 4)) >> 24 }
}

fn initialize_local_cpu_features() {
    unsafe {
        let mut cr0: u64;
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
        cr0 &= !(1 << 2); // EM=0
        cr0 |= 1 << 1; // MP=1
        core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack));

        let mut cr4: u64;
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        cr4 |= (1 << 9) | (1 << 10); // OSFXSR and OSXMMEXCPT; no OSXSAVE/AVX.
        core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));
        let mxcsr = 0x1F80u32;
        core::arch::asm!("fninit", "ldmxcsr [{}]", in(reg) &mxcsr, options(nostack));
    }
}

fn park_forever() -> ! {
    loop {
        unsafe {
            core::arch::asm!("cli", "hlt", options(nomem, nostack));
        }
    }
}

pub fn cpu_count() -> usize {
    CPU_COUNT.load(Ordering::Acquire) as usize
}

pub fn cpu_state(index: usize) -> Option<(u32, u32, u8)> {
    if index >= cpu_count() || index >= MAX_CPUS {
        return None;
    }
    let cpu = &CPU_LOCALS[index];
    Some((
        cpu.logical_id.load(Ordering::Acquire),
        cpu.apic_id.load(Ordering::Acquire),
        cpu.state.load(Ordering::Acquire),
    ))
}

pub fn online_count() -> usize {
    (0..cpu_count())
        .filter(|&index| {
            matches!(
                CPU_LOCALS[index].state.load(Ordering::Acquire),
                STATE_ONLINE | STATE_PARKED | STATE_SCHEDULING
            )
        })
        .count()
}

pub fn acpi_record_count() -> usize {
    ACPI_RECORD_COUNT.load(Ordering::Acquire) as usize
}

pub fn enabled_record_count() -> usize {
    ENABLED_RECORD_COUNT.load(Ordering::Acquire) as usize
}

pub fn disabled_record_count() -> usize {
    DISABLED_RECORD_COUNT.load(Ordering::Acquire) as usize
}

pub fn scheduler_cpu_count() -> usize {
    scheduler::scheduler_cpu_count()
}

pub fn publish_scheduler_state(index: usize, state: u8) {
    if let Some(cpu) = CPU_LOCALS.get(index) {
        cpu.state.store(state, Ordering::Release);
    }
}

/// Resolve the executing CPU to the validated ACPI logical-CPU table. The
/// kernel currently enables xAPIC IDs only and rejects unsupported x2APIC IDs.
pub fn current_logical_id() -> Option<usize> {
    let apic_id = core::arch::x86_64::__cpuid(1).ebx >> 24;
    (0..cpu_count()).find(|&index| CPU_LOCALS[index].apic_id.load(Ordering::Acquire) == apic_id)
}

pub fn apic_id(index: usize) -> Option<u32> {
    if index >= cpu_count() {
        return None;
    }
    Some(CPU_LOCALS[index].apic_id.load(Ordering::Acquire))
}

pub fn lapic_physical_address() -> Option<u64> {
    let address = LAPIC_PHYS.load(Ordering::Acquire);
    (address != 0).then_some(address)
}

pub fn bsp_apic_id() -> u32 {
    BSP_APIC_ID.load(Ordering::Acquire)
}

pub fn enabled_efer() -> u64 {
    ENABLED_FEATURES.load(Ordering::Acquire)
}

pub fn state_name(state: u8) -> &'static str {
    match state {
        STATE_DISCOVERED => "DISCOVERED",
        STATE_PREPARED => "PREPARED",
        STATE_STARTUP_SENT => "STARTUP_SENT",
        STATE_INITIALIZING => "INITIALIZING",
        STATE_ONLINE => "ONLINE",
        STATE_PARKED => "PARKED",
        STATE_TIMED_OUT => "TIMED_OUT",
        STATE_FAILED => "FAILED",
        STATE_DISABLED => "DISABLED",
        STATE_SCHEDULING => "SCHEDULING",
        _ => "EMPTY",
    }
}
