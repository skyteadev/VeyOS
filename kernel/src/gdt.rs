//! Global Descriptor Table (GDT) and Task State Segment (TSS) for x86_64 Long Mode.
//!
//! Includes Ring 0 Kernel and Ring 3 User segment descriptors compatible with
//! x86_64 SYSCALL/SYSRET MSR_STAR conventions.

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_COMPAT_CS: u16 = 0x18 | 3; // 0x1B
pub const USER_DS: u16 = 0x20 | 3; // 0x23 (User Data 64-bit)
pub const USER_CS: u16 = 0x28 | 3; // 0x2B (User Code 64-bit)
pub const TSS_SELECTOR: u16 = 0x30;

pub const DOUBLE_FAULT_IST_INDEX: u8 = 1;

/// 64-bit Task State Segment (104 bytes)
#[repr(C, packed)]
pub struct TaskStateSegment {
    pub reserved0: u32,
    pub rsp: [u64; 3], // RSP0 (Ring 0), RSP1, RSP2
    pub reserved1: u64,
    pub ist: [u64; 7], // IST1 through IST7
    pub reserved2: u64,
    pub reserved3: u16,
    pub iomap_base: u16,
}

impl TaskStateSegment {
    pub const fn empty() -> Self {
        TaskStateSegment {
            reserved0: 0,
            rsp: [0; 3],
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            iomap_base: core::mem::size_of::<TaskStateSegment>() as u16,
        }
    }
}

// Dedicated 4 KiB page-aligned IST stack for Double Fault (#DF)
const DOUBLE_FAULT_STACK_SIZE: usize = 4096;

#[repr(C, align(4096))]
struct DoubleFaultStack([u8; DOUBLE_FAULT_STACK_SIZE]);

static mut DOUBLE_FAULT_STACK: DoubleFaultStack = DoubleFaultStack([0; DOUBLE_FAULT_STACK_SIZE]);
pub static mut TSS: TaskStateSegment = TaskStateSegment::empty();

/// Update the Ring 0 kernel stack pointer in TSS RSP0.
///
/// # Safety
/// Caller must ensure `stack_top` points to a valid, page-aligned kernel stack.
pub unsafe fn set_kernel_stack(stack_top: u64) {
    TSS.rsp[0] = stack_top;
}

/// Update the TSS RSP0 belonging to a logical CPU. Logical CPU 0 owns the BSP
/// TSS; AP TSS entries use the same logical index assigned during MADT parsing.
/// The caller disables local interrupts while changing the active stack.
pub unsafe fn set_kernel_stack_for_cpu(cpu_index: usize, stack_top: u64) -> bool {
    if stack_top == 0 || cpu_index >= MAX_AP_DESCRIPTOR_SETS {
        return false;
    }
    if cpu_index == 0 {
        core::ptr::addr_of_mut!(TSS.rsp[0]).write_unaligned(stack_top);
    } else {
        core::ptr::addr_of_mut!(AP_TSS[cpu_index].rsp[0]).write_unaligned(stack_top);
    }
    true
}

pub unsafe fn kernel_stack_for_cpu(cpu_index: usize) -> Option<u64> {
    if cpu_index >= MAX_AP_DESCRIPTOR_SETS {
        return None;
    }
    let value = if cpu_index == 0 {
        core::ptr::addr_of!(TSS.rsp[0]).read_unaligned()
    } else {
        core::ptr::addr_of!(AP_TSS[cpu_index].rsp[0]).read_unaligned()
    };
    Some(value)
}

/// Standard 8-byte Segment Descriptor (Null, Code, Data)
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct SegmentDescriptor(pub u64);

/// 16-byte System Segment Descriptor (TSS in Long Mode)
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct SystemSegmentDescriptor {
    pub low: u64,
    pub high: u64,
}

/// GDT with 64-bit Kernel Code, Kernel Data, User Segments, and 16-byte TSS descriptor
#[repr(C, align(8))]
pub struct Gdt {
    pub null: SegmentDescriptor,        // 0x00: Null
    pub kernel_code: SegmentDescriptor, // 0x08: Kernel Code (64-bit, DPL 0)
    pub kernel_data: SegmentDescriptor, // 0x10: Kernel Data (64-bit, DPL 0)
    pub user_compat: SegmentDescriptor, // 0x18: User 32-bit Compat / SYSRET base (DPL 3)
    pub user_data: SegmentDescriptor,   // 0x20: User Data (64-bit, DPL 3, Selector 0x23)
    pub user_code: SegmentDescriptor,   // 0x28: User Code (64-bit, DPL 3, Selector 0x2B)
    pub tss: SystemSegmentDescriptor,   // 0x30: 16-byte TSS (spans 0x30 and 0x38)
}

pub static mut GDT: Gdt = Gdt {
    null: SegmentDescriptor(0),
    // 0x08: 64-bit Kernel Code (Limit=0xFFFF, Base=0, Access=0x9A, Flags=0xAF)
    kernel_code: SegmentDescriptor(0x00AF_9A00_0000_FFFF),
    // 0x10: 64-bit Kernel Data (Limit=0xFFFF, Base=0, Access=0x92, Flags=0xCF)
    kernel_data: SegmentDescriptor(0x00CF_9200_0000_FFFF),
    // 0x18: User 32-bit Compat (Limit=0xFFFF, Base=0, Access=0xFA, Flags=0xCF)
    user_compat: SegmentDescriptor(0x00CF_FA00_0000_FFFF),
    // 0x20: 64-bit User Data (Limit=0xFFFF, Base=0, Access=0xF2, Flags=0xCF)
    user_data: SegmentDescriptor(0x00CF_F200_0000_FFFF),
    // 0x28: 64-bit User Code (Limit=0xFFFF, Base=0, Access=0xFA, Flags=0xAF)
    user_code: SegmentDescriptor(0x00AF_FA00_0000_FFFF),
    // 0x30: 16-byte TSS (spans 0x30 and 0x38)
    tss: SystemSegmentDescriptor { low: 0, high: 0 },
};

pub const MAX_AP_DESCRIPTOR_SETS: usize = 32;
const fn empty_gdt() -> Gdt {
    Gdt {
        null: SegmentDescriptor(0),
        kernel_code: SegmentDescriptor(0x00AF_9A00_0000_FFFF),
        kernel_data: SegmentDescriptor(0x00CF_9200_0000_FFFF),
        user_compat: SegmentDescriptor(0x00CF_FA00_0000_FFFF),
        user_data: SegmentDescriptor(0x00CF_F200_0000_FFFF),
        user_code: SegmentDescriptor(0x00AF_FA00_0000_FFFF),
        tss: SystemSegmentDescriptor { low: 0, high: 0 },
    }
}

static mut AP_GDTS: [Gdt; MAX_AP_DESCRIPTOR_SETS] = [const { empty_gdt() }; MAX_AP_DESCRIPTOR_SETS];
static mut AP_TSS: [TaskStateSegment; MAX_AP_DESCRIPTOR_SETS] =
    [const { TaskStateSegment::empty() }; MAX_AP_DESCRIPTOR_SETS];

#[repr(C, packed)]
struct GdtDescriptor {
    limit: u16,
    base: u64,
}

// Compile-time structural assertions
const _: () = {
    assert!(core::mem::size_of::<TaskStateSegment>() == 104);
    assert!(core::mem::size_of::<SegmentDescriptor>() == 8);
    assert!(core::mem::size_of::<SystemSegmentDescriptor>() == 16);
    assert!(core::mem::size_of::<Gdt>() == 64);
    assert!(core::mem::size_of::<GdtDescriptor>() == 10);
};

/// Initialize GDT with 64-bit Code, Data, User Segments, and TSS with IST1 for Double Fault
pub fn init() {
    unsafe {
        // Set Double Fault stack pointer in TSS IST1 (points to top of stack)
        let df_stack_top =
            (core::ptr::addr_of!(DOUBLE_FAULT_STACK) as u64) + DOUBLE_FAULT_STACK_SIZE as u64;
        TSS.ist[0] = df_stack_top;

        // Build 16-byte TSS descriptor in GDT
        let tss_base = core::ptr::addr_of!(TSS) as u64;
        let tss_limit = (core::mem::size_of::<TaskStateSegment>() - 1) as u64;

        let low = (tss_limit & 0xFFFF)
            | ((tss_base & 0xFFFF) << 16)
            | (((tss_base >> 16) & 0xFF) << 32)
            | (0x89u64 << 40) // Present=1, DPL=0, System=0, Type=9 (64-bit TSS available)
            | (((tss_limit >> 16) & 0x0F) << 48)
            | (((tss_base >> 24) & 0xFF) << 56);
        let high = (tss_base >> 32) & 0xFFFF_FFFF;

        GDT.tss = SystemSegmentDescriptor { low, high };

        let gdt_desc = GdtDescriptor {
            limit: (core::mem::size_of::<Gdt>() - 1) as u16,
            base: core::ptr::addr_of!(GDT) as u64,
        };

        // Load GDTR, reload data segments, far-return reload CS, and load TR
        core::arch::asm!(
            "lgdt [{0}]",
            // Reload data segments
            "mov ax, {1:x}",
            "mov ds, ax",
            "mov es, ax",
            "mov fs, ax",
            "mov gs, ax",
            "mov ss, ax",
            // Far return to reload CS
            "push {2:r}",
            "lea {3:r}, [rip + 2f]",
            "push {3:r}",
            "retfq",
            "2:",
            // Load TSS into Task Register
            "ltr {4:x}",
            in(reg) &gdt_desc,
            in(reg) KERNEL_DS,
            in(reg) KERNEL_CS as u64,
            out(reg) _,
            in(reg) TSS_SELECTOR,
            options(nostack)
        );
    }
}

/// Install an independent GDT/TSS pair for a parked application processor.
/// APs are not given scheduler or userspace work in M19.0, but exceptions have
/// a valid per-CPU double-fault stack and descriptor state.
pub unsafe fn prepare_ap(cpu_index: usize, kernel_stack_top: u64, ist_stack_top: u64) -> bool {
    if cpu_index >= MAX_AP_DESCRIPTOR_SETS || kernel_stack_top == 0 || ist_stack_top == 0 {
        return false;
    }
    let tss = unsafe { &mut AP_TSS[cpu_index] };
    let gdt = unsafe { &mut AP_GDTS[cpu_index] };
    tss.rsp[0] = kernel_stack_top;
    tss.ist[0] = ist_stack_top;
    tss.iomap_base = core::mem::size_of::<TaskStateSegment>() as u16;

    let tss_base = core::ptr::addr_of!(*tss) as u64;
    let tss_limit = (core::mem::size_of::<TaskStateSegment>() - 1) as u64;
    gdt.tss = SystemSegmentDescriptor {
        low: (tss_limit & 0xFFFF)
            | ((tss_base & 0xFFFF) << 16)
            | (((tss_base >> 16) & 0xFF) << 32)
            | (0x89u64 << 40)
            | (((tss_limit >> 16) & 0x0F) << 48)
            | (((tss_base >> 24) & 0xFF) << 56),
        high: (tss_base >> 32) & 0xFFFF_FFFF,
    };
    true
}

/// Load a descriptor table prepared by the BSP for the current AP.
pub unsafe fn load_ap(cpu_index: usize) -> bool {
    if cpu_index >= MAX_AP_DESCRIPTOR_SETS {
        return false;
    }
    let tss = unsafe { &mut AP_TSS[cpu_index] };
    let gdt = unsafe { &mut AP_GDTS[cpu_index] };
    if tss.rsp[0] == 0 || tss.ist[0] == 0 {
        return false;
    }
    let desc = GdtDescriptor {
        limit: (core::mem::size_of::<Gdt>() - 1) as u16,
        base: core::ptr::addr_of!(*gdt) as u64,
    };
    unsafe {
        core::arch::asm!(
            "lgdt [{desc}]",
            "mov ax, {data:x}",
            "mov ds, ax",
            "mov es, ax",
            "mov fs, ax",
            "mov gs, ax",
            "mov ss, ax",
            "push {code}",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            "ltr {tss:x}",
            desc = in(reg) &desc,
            data = in(reg) KERNEL_DS,
            code = in(reg) KERNEL_CS as u64,
            tss = in(reg) TSS_SELECTOR,
            out("rax") _,
            options(preserves_flags)
        );
    }
    true
}
