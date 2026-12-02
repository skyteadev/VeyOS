//! Interrupt Descriptor Table (IDT) and Hardware Interrupt Handlers for VDBA.

use crate::gdt::{DOUBLE_FAULT_IST_INDEX, KERNEL_CS};
use crate::port::inb;
use crate::vdba::interrupts::lapic;
use core::sync::atomic::{AtomicU64, Ordering};

pub const IDT_ENTRIES: usize = 256;

/// 64-bit IDT Entry Descriptor (16 bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct IdtEntry {
    pub offset_low: u16,  // Handler address bits [15:0]
    pub selector: u16,    // Kernel Code Segment selector (0x08)
    pub ist: u8,          // IST index (0 = normal stack, 1 = IST1 dedicated stack)
    pub type_attr: u8,    // Type & attributes (0x8E = Present, Ring 0, 64-bit Interrupt Gate)
    pub offset_mid: u16,  // Handler address bits [31:16]
    pub offset_high: u32, // Handler address bits [63:32]
    pub reserved: u32,    // Must be 0
}

impl IdtEntry {
    pub const fn empty() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            reserved: 0,
        }
    }

    pub fn set_handler(&mut self, handler: unsafe extern "C" fn(), ist_index: u8) {
        let addr = handler as usize as u64;
        self.offset_low = addr as u16;
        self.offset_mid = (addr >> 16) as u16;
        self.offset_high = (addr >> 32) as u32;
        self.selector = KERNEL_CS;
        self.ist = ist_index & 0x07;
        self.type_attr = 0x8E; // Present, Ring 0, 64-bit Interrupt Gate
        self.reserved = 0;
    }
}

/// 10-byte IDTR register descriptor for `lidt` instruction in 64-bit mode.
#[repr(C, packed)]
struct IdtDescriptor {
    limit: u16,
    base: u64,
}

/// Saved General-Purpose Registers structure (120 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Registers {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
}

/// CPU-pushed hardware interrupt frame and exception metadata (56 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ExceptionFrame {
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

static mut IDT: [IdtEntry; IDT_ENTRIES] = [IdtEntry::empty(); IDT_ENTRIES];
pub static TIMER_TICK_COUNT: AtomicU64 = AtomicU64::new(0);

/// Initialize the 256-entry IDT, install exception/IRQ handlers, and load IDTR.
pub fn init_idt() {
    unsafe {
        // 1. Install all 32 CPU Exception Handlers (0x00 .. 0x1F)
        IDT[0].set_handler(isr_00_de, 0);
        IDT[1].set_handler(isr_01_db, 0);
        IDT[2].set_handler(isr_02_nmi, 0);
        IDT[3].set_handler(isr_03_bp, 0);
        IDT[4].set_handler(isr_04_of, 0);
        IDT[5].set_handler(isr_05_br, 0);
        IDT[6].set_handler(isr_06_ud, 0);
        IDT[7].set_handler(isr_07_nm, 0);
        // Vector 8: Double Fault — Uses dedicated IST1 stack
        IDT[8].set_handler(isr_08_df, DOUBLE_FAULT_IST_INDEX);
        IDT[9].set_handler(isr_09_cso, 0);
        IDT[10].set_handler(isr_10_ts, 0);
        IDT[11].set_handler(isr_11_np, 0);
        IDT[12].set_handler(isr_12_ss, 0);
        IDT[13].set_handler(isr_13_gp, 0);
        IDT[14].set_handler(isr_14_pf, 0);
        IDT[15].set_handler(isr_15_res, 0);
        IDT[16].set_handler(isr_16_mf, 0);
        IDT[17].set_handler(isr_17_ac, 0);
        IDT[18].set_handler(isr_18_mc, 0);
        IDT[19].set_handler(isr_19_xm, 0);
        IDT[20].set_handler(isr_20_ve, 0);
        IDT[21].set_handler(isr_21_cp, 0);

        for entry in IDT[22..32].iter_mut() {
            entry.set_handler(isr_22_31_res, 0);
        }

        // 2. Install Fallback Handlers for all vectors 0x20..=0xFE
        for entry in IDT[32..255].iter_mut() {
            entry.set_handler(isr_generic_fallback, 0);
        }

        // 3. Install Dedicated Hardware Interrupt Handlers
        IDT[0x20].set_handler(isr_timer, 0); // GSI / IRQ0: Timer
        IDT[0x21].set_handler(isr_keyboard, 0); // GSI / IRQ1: Keyboard
        IDT[0x2C].set_handler(isr_mouse, 0); // GSI / IRQ12: Mouse
        IDT[0x40].set_handler(isr_lapic_timer, 0); // Vector 0x40: LAPIC Periodic Timer
        IDT[0x41].set_handler(isr_virtio_gpu, 0); // MSI-X: VirtIO-GPU control queue
        IDT[0x42].set_handler(isr_kernel_task_timer, 0); // M19.1 isolated kernel-task timer
        IDT[0x43].set_handler(isr_reschedule_ipi, 0); // M19.1 pinned-CPU reschedule IPI
        IDT[0xFF].set_handler(isr_spurious, 0); // Vector 0xFF: Spurious Interrupt

        load_idt();
    }
}

/// Load the already constructed shared IDT on the current CPU.
pub fn load_idt() {
    unsafe {
        let idt_desc = IdtDescriptor {
            limit: (core::mem::size_of::<[IdtEntry; IDT_ENTRIES]>() - 1) as u16,
            base: core::ptr::addr_of!(IDT) as u64,
        };
        core::arch::asm!("lidt [{}]", in(reg) &idt_desc, options(readonly, nostack));
    }
}

// -----------------------------------------------------------------------------
// Exception Dispatch & Naked ASM Wrappers
// -----------------------------------------------------------------------------

#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn exception_common_entry() {
    core::arch::naked_asm!(
        // Push general-purpose registers
        "push rax",
        "push rcx",
        "push rdx",
        "push rbx",
        "push rbp",
        "push rsi",
        "push rdi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        // Reload data segments with kernel selector
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        // Read CR2 (Page Fault address) into 3rd param (RDX)
        "mov rdx, cr2",
        // 1st param (RDI): pointer to Registers struct (at RSP)
        "mov rdi, rsp",
        // 2nd param (RSI): pointer to ExceptionFrame struct (at RSP + 120)
        "lea rsi, [rsp + 120]",
        // Align stack to 16 bytes before calling dispatch
        "mov rbx, rsp",
        "and rsp, -16",
        "pushfq",
        "and qword ptr [rsp], -262145", // clear AC before entering Rust
        "popfq",
        "cld",
        "call {dispatch}",
        // Restore stack and registers if exception handler returns
        "mov rsp, rbx",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdi",
        "pop rsi",
        "pop rbp",
        "pop rbx",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "add rsp, 16", // Pop vector and error_code
        "iretq",
        dispatch = sym exception_dispatch_rust,
    );
}

macro_rules! isr_no_err {
    ($name:ident, $vec:expr) => {
        #[unsafe(naked)]
        #[no_mangle]
        unsafe extern "C" fn $name() {
            core::arch::naked_asm!(
                "push 0",         // Dummy error code
                "push {v}",       // Vector
                "jmp {common}",
                v = const $vec,
                common = sym exception_common_entry,
            );
        }
    };
}

macro_rules! isr_err {
    ($name:ident, $vec:expr) => {
        #[unsafe(naked)]
        #[no_mangle]
        unsafe extern "C" fn $name() {
            core::arch::naked_asm!(
                "push {v}",       // Vector (CPU already pushed error code)
                "jmp {common}",
                v = const $vec,
                common = sym exception_common_entry,
            );
        }
    };
}

isr_no_err!(isr_00_de, 0);
isr_no_err!(isr_01_db, 1);
isr_no_err!(isr_02_nmi, 2);
isr_no_err!(isr_03_bp, 3);
isr_no_err!(isr_04_of, 4);
isr_no_err!(isr_05_br, 5);
isr_no_err!(isr_06_ud, 6);
isr_no_err!(isr_07_nm, 7);
isr_err!(isr_08_df, 8); // Double Fault (has error code, uses IST1)
isr_no_err!(isr_09_cso, 9);
isr_err!(isr_10_ts, 10);
isr_err!(isr_11_np, 11);
isr_err!(isr_12_ss, 12);
isr_err!(isr_13_gp, 13);
isr_err!(isr_14_pf, 14);
isr_no_err!(isr_15_res, 15);
isr_no_err!(isr_16_mf, 16);
isr_err!(isr_17_ac, 17);
isr_no_err!(isr_18_mc, 18);
isr_no_err!(isr_19_xm, 19);
isr_no_err!(isr_20_ve, 20);
isr_err!(isr_21_cp, 21);
isr_no_err!(isr_22_31_res, 22);

fn exception_name(vector: u64) -> &'static str {
    match vector {
        0 => "DIVIDE BY ZERO (#DE)",
        1 => "DEBUG (#DB)",
        2 => "NON-MASKABLE INTERRUPT (#NMI)",
        3 => "BREAKPOINT (#BP)",
        4 => "OVERFLOW (#OF)",
        5 => "BOUND RANGE EXCEEDED (#BR)",
        6 => "INVALID OPCODE (#UD)",
        7 => "DEVICE NOT AVAILABLE (#NM)",
        8 => "DOUBLE FAULT (#DF) [IST1 Stack Active]",
        9 => "COPROCESSOR SEGMENT OVERRUN",
        10 => "INVALID TSS (#TS)",
        11 => "SEGMENT NOT PRESENT (#NP)",
        12 => "STACK-SEGMENT FAULT (#SS)",
        13 => "GENERAL PROTECTION FAULT (#GP)",
        14 => "PAGE FAULT (#PF)",
        16 => "x87 FLOATING-POINT EXCEPTION (#MF)",
        17 => "ALIGNMENT CHECK (#AC)",
        18 => "MACHINE CHECK (#MC)",
        19 => "SIMD FLOATING-POINT EXCEPTION (#XM)",
        20 => "VIRTUALIZATION EXCEPTION (#VE)",
        21 => "CONTROL PROTECTION EXCEPTION (#CP)",
        _ => "RESERVED / UNKNOWN EXCEPTION",
    }
}

/// Dispatches CPU exception dump to COM1 Serial, then halts safely.
#[no_mangle]
pub extern "C" fn exception_dispatch_rust(regs: &Registers, frame: &ExceptionFrame, cr2: u64) -> ! {
    if frame.cs & 3 == 3
        && matches!(
            frame.vector,
            0 | 1 | 3 | 4 | 5 | 6 | 7 | 10 | 11 | 12 | 13 | 14 | 16 | 17 | 19
        )
    {
        crate::vcl::memory::tests::LAST_FAULT_ERROR
            .store(frame.error_code, core::sync::atomic::Ordering::Relaxed);
        crate::serial_write(b"[USER FAULT] pid=");
        crate::serial_dec(crate::vcl::process::get_current_pid().as_u64());
        crate::serial_write(b" vector=");
        crate::serial_dec(frame.vector);
        crate::serial_write(b" error=");
        crate::serial_hex64(frame.error_code);
        if frame.vector == 14 {
            crate::serial_write(b" cr2=");
            crate::serial_hex64(cr2);
        } else {
            crate::serial_write(b" rip=");
            crate::serial_hex64(frame.rip);
        }
        crate::serial_write(b"\r\n");
        let signal = match frame.vector {
            0 | 16 | 19 => 8,
            6 => 4,
            1 | 3 => 5,
            17 => 7,
            _ => 11,
        };
        let _ = crate::vcl::process::with_current_process_mut(|p| p.exit_signal = signal);
        crate::vcl::scheduler::exit_current(128 + frame.vector as i32);
    }
    crate::serial_write(b"\r\n============================================================\r\n");
    crate::serial_write(b"[CPU EXCEPTION] ");
    crate::serial_write_str(exception_name(frame.vector));
    crate::serial_write(b" (Vector ");
    crate::serial_dec(frame.vector);
    crate::serial_write(b")\r\n");
    crate::serial_write(b"============================================================\r\n");

    crate::serial_write(b"Error Code : ");
    crate::serial_hex64(frame.error_code);
    crate::serial_write(b"\r\nRIP        : ");
    crate::serial_hex64(frame.rip);
    crate::serial_write(b"  CS    : ");
    crate::serial_hex16(frame.cs as u16);
    crate::serial_write(b"\r\nRFLAGS     : ");
    crate::serial_hex64(frame.rflags);
    crate::serial_write(b"  SS    : ");
    crate::serial_hex16(frame.ss as u16);
    crate::serial_write(b"\r\nFault RSP  : ");
    crate::serial_hex64(frame.rsp);
    if frame.vector == 14 {
        crate::serial_write(b"  CR2   : ");
        crate::serial_hex64(cr2);
    }
    crate::serial_write(b"\r\n\r\nRegisters:\r\n");
    crate::serial_write(b"RAX: ");
    crate::serial_hex64(regs.rax);
    crate::serial_write(b"  RBX: ");
    crate::serial_hex64(regs.rbx);
    crate::serial_write(b"  RCX: ");
    crate::serial_hex64(regs.rcx);
    crate::serial_write(b"\r\nRDX: ");
    crate::serial_hex64(regs.rdx);
    crate::serial_write(b"  RSI: ");
    crate::serial_hex64(regs.rsi);
    crate::serial_write(b"  RDI: ");
    crate::serial_hex64(regs.rdi);
    crate::serial_write(b"\r\nRBP: ");
    crate::serial_hex64(regs.rbp);
    crate::serial_write(b"  R8 : ");
    crate::serial_hex64(regs.r8);
    crate::serial_write(b"  R9 : ");
    crate::serial_hex64(regs.r9);
    crate::serial_write(b"\r\nR10: ");
    crate::serial_hex64(regs.r10);
    crate::serial_write(b"  R11: ");
    crate::serial_hex64(regs.r11);
    crate::serial_write(b"  R12: ");
    crate::serial_hex64(regs.r12);
    crate::serial_write(b"\r\nR13: ");
    crate::serial_hex64(regs.r13);
    crate::serial_write(b"  R14: ");
    crate::serial_hex64(regs.r14);
    crate::serial_write(b"  R15: ");
    crate::serial_hex64(regs.r15);
    crate::serial_write(b"\r\n============================================================\r\n");
    crate::serial_write(b"SYSTEM HALTED.\r\n");

    loop {
        unsafe {
            core::arch::asm!("cli; hlt");
        }
    }
}

// -----------------------------------------------------------------------------
// Hardware Interrupt Handlers
// -----------------------------------------------------------------------------

/// Vector 0x20: Legacy Timer (PIT / GSI 2)
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_timer() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi",
        "push r8",  "push r9",  "push r10", "push r11",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov rbx, rsp",
        "and rsp, -16",
        "call {inner}",
        "mov rsp, rbx",
        "pop r11",  "pop r10",  "pop r9",   "pop r8",
        "pop rdi",  "pop rsi",
        "pop rdx",  "pop rcx",  "pop rbx",  "pop rax",
        "iretq",
        inner = sym isr_timer_inner,
    );
}

unsafe extern "C" fn isr_timer_inner() {
    TIMER_TICK_COUNT.fetch_add(1, Ordering::Relaxed);
    lapic::send_eoi();
}

/// Vector 0x21: Keyboard (PS/2 / GSI 1)
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_keyboard() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi",
        "push r8",  "push r9",  "push r10", "push r11",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov rbx, rsp",
        "and rsp, -16",
        "pushfq",
        "and qword ptr [rsp], -262145", // clear AC before entering Rust
        "popfq",
        "cld",
        "call {f}",
        "mov rsp, rbx",
        "pop r11",  "pop r10",  "pop r9",   "pop r8",
        "pop rdi",  "pop rsi",
        "pop rdx",  "pop rcx",  "pop rbx",  "pop rax",
        "iretq",
        f = sym isr_keyboard_inner,
    );
}

unsafe extern "C" fn isr_keyboard_inner() {
    // Ignore stale IRQs and bytes belonging to the auxiliary (mouse) port.
    if inb(0x64) & 0x21 == 0x01 {
        let scancode = inb(0x60);
        if crate::vdba::ps2::is_keyboard_available() {
            crate::vdba::ps2::push_raw_scancode(scancode);
        } else {
            crate::keyboard::handle_scancode(scancode);
        }
    }
    lapic::send_eoi();
}

/// Vector 0x2C: Mouse (PS/2 Aux / GSI 12)
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_mouse() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi",
        "push r8",  "push r9",  "push r10", "push r11",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov rbx, rsp",
        "and rsp, -16",
        "pushfq",
        "and qword ptr [rsp], -262145", // clear AC before entering Rust
        "popfq",
        "cld",
        "call {f}",
        "mov rsp, rbx",
        "pop r11",  "pop r10",  "pop r9",   "pop r8",
        "pop rdi",  "pop rsi",
        "pop rdx",  "pop rcx",  "pop rbx",  "pop rax",
        "iretq",
        f = sym isr_mouse_inner,
    );
}

unsafe extern "C" fn isr_mouse_inner() {
    let byte = inb(0x60);
    crate::vdba::ps2::handle_packet_byte(byte);
    lapic::send_eoi();
}

/// Vector 0x40: Dedicated LAPIC Periodic Timer
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_lapic_timer() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi", "push rbp",
        "push r8",  "push r9",  "push r10", "push r11",
        "push r12", "push r13", "push r14", "push r15",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov rdi, rsp",
        "pushfq",
        "and qword ptr [rsp], -262145", // clear AC before entering Rust
        "popfq",
        "cld",
        "call {f}",
        "pop r15",  "pop r14",  "pop r13",  "pop r12",
        "pop r11",  "pop r10",  "pop r9",   "pop r8",
        "pop rbp",
        "pop rdi",  "pop rsi",
        "pop rdx",  "pop rcx",  "pop rbx",  "pop rax",
        "iretq",
        f = sym isr_lapic_timer_inner,
    );
}

/// Dedicated MSI-X vector for the VirtIO-GPU control queue.
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_virtio_gpu() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi", "push rbp",
        "push r8",  "push r9",  "push r10", "push r11",
        "push r12", "push r13", "push r14", "push r15",
        "push rax", "mov ax, ds", "push rax", "mov ax, es", "push rax",
        "mov ax, 0x10", "mov ds, ax", "mov es, ax",
        "mov rbx, rsp", "and rsp, -16",
        "pushfq", "and qword ptr [rsp], -262145", "popfq", "cld",
        "call {dispatch}",
        "mov rsp, rbx",
        "pop rax", "mov es, ax", "pop rax", "mov ds, ax", "pop rax",
        "pop r15", "pop r14", "pop r13", "pop r12",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rbp", "pop rdi", "pop rsi", "pop rdx",
        "pop rcx", "pop rbx", "pop rax", "iretq",
        dispatch = sym crate::graphics::virtio::dispatch_gpu_interrupt,
    );
}

/// Private M19.1 timer. Its Rust path touches only the isolated kernel-worker
/// scheduler and never enters the BSP VCL scheduler from an AP.
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_kernel_task_timer() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi", "push rbp",
        "push r8", "push r9", "push r10", "push r11",
        "push r12", "push r13", "push r14", "push r15",
        "mov ax, 0x10", "mov ds, ax", "mov es, ax",
        "mov rbx, rsp", "and rsp, -16",
        "pushfq", "and qword ptr [rsp], -262145", "popfq", "cld",
        "call {handler}",
        "mov rsp, rbx",
        "pop r15", "pop r14", "pop r13", "pop r12",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rbp", "pop rdi", "pop rsi", "pop rdx",
        "pop rcx", "pop rbx", "pop rax", "iretq",
        handler = sym isr_kernel_task_timer_inner,
    );
}

/// Dedicated fixed-delivery reschedule IPI used only to wake or preempt a CPU
/// running the M19.1 pinned kernel-task scheduler.
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_reschedule_ipi() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi", "push rbp",
        "push r8", "push r9", "push r10", "push r11",
        "push r12", "push r13", "push r14", "push r15",
        "mov ax, 0x10", "mov ds, ax", "mov es, ax",
        "mov rbx, rsp", "and rsp, -16",
        "pushfq", "and qword ptr [rsp], -262145", "popfq", "cld",
        "call {handler}",
        "mov rsp, rbx",
        "pop r15", "pop r14", "pop r13", "pop r12",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rbp", "pop rdi", "pop rsi", "pop rdx",
        "pop rcx", "pop rbx", "pop rax", "iretq",
        handler = sym isr_reschedule_ipi_inner,
    );
}

unsafe extern "C" fn isr_kernel_task_timer_inner() {
    crate::smp::scheduler::on_timer_interrupt();
}

unsafe extern "C" fn isr_reschedule_ipi_inner() {
    crate::smp::scheduler::on_reschedule_ipi();
}

unsafe extern "C" fn isr_lapic_timer_inner(frame: *mut crate::vcl::thread::InterruptFrame) {
    TIMER_TICK_COUNT.fetch_add(1, Ordering::Relaxed);
    lapic::send_eoi();
    if !frame.is_null() {
        crate::vdba::timer::tick::on_tick_frame(&mut *frame);
    }
}

/// Vector 0xFF: Spurious Interrupt (Requires NO EOI per Intel SDM)
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_spurious() {
    core::arch::naked_asm!("iretq");
}

/// Fallback ISR for unassigned hardware vectors (sends EOI and returns)
#[unsafe(naked)]
#[no_mangle]
unsafe extern "C" fn isr_generic_fallback() {
    core::arch::naked_asm!(
        "push rax", "push rbx", "push rcx", "push rdx",
        "push rsi", "push rdi",
        "push r8",  "push r9",  "push r10", "push r11",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov rbx, rsp",
        "and rsp, -16",
        "call {inner}",
        "mov rsp, rbx",
        "pop r11",  "pop r10",  "pop r9",   "pop r8",
        "pop rdi",  "pop rsi",
        "pop rdx",  "pop rcx",  "pop rbx",  "pop rax",
        "iretq",
        inner = sym isr_generic_fallback_inner,
    );
}

unsafe extern "C" fn isr_generic_fallback_inner() {
    lapic::send_eoi();
}
