#![no_std]
#![no_main]
#![feature(alloc_error_handler)]
#![allow(static_mut_refs)]

extern crate alloc;

pub mod boot_info;
pub mod gdt;
pub mod paging;
pub use paging as vmm;
pub mod adrv;
pub mod agfx;
mod atask;
pub mod block;
pub mod drivers;
pub mod fs;
pub mod graphics;
pub mod heap;
pub mod idt;
mod keyboard;
pub mod pmm;
mod port;
mod shell;
pub mod smp;
pub mod smp_layout;
pub mod terminal;
pub mod vcl;
pub mod vdba;
pub mod vdfs;
pub mod vfs;
pub mod vga;

use boot_info::BootInfo;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};
use vga::{Color, ColorCode, Vga};

static NX_ACTIVE: AtomicBool = AtomicBool::new(false);
static SERIAL_WRITE_LOCK: AtomicBool = AtomicBool::new(false);
const SERIAL_LOG_CAPACITY: usize = 8192;
static mut SERIAL_LOG: [u8; SERIAL_LOG_CAPACITY] = [0; SERIAL_LOG_CAPACITY];
static mut SERIAL_LOG_HEAD: usize = 0;
static mut SERIAL_LOG_LEN: usize = 0;

pub fn nx_active() -> bool {
    NX_ACTIVE.load(Ordering::Acquire)
}

pub fn enable_sse() {
    unsafe {
        let mut cr0: u64;
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
        cr0 &= !(1 << 2); // Clear EM (bit 2)
        cr0 |= 1 << 1; // Set MP (bit 1)
        core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack));

        let mut cr4: u64;
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        cr4 |= (1 << 9) | (1 << 10); // Set OSFXSR (bit 9) and OSXMMEXCPT (bit 10)
        core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));
    }
}

/// Enable EFER.NXE only on CPUs that advertise the architectural feature.
/// BIOS enters long mode without NXE; leaving it clear makes every NX PTE a
/// reserved-bit fault. UEFI may already have enabled it, which is preserved.
pub fn enable_nx_if_supported() -> bool {
    let max = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    if max < 0x8000_0001 {
        return false;
    }
    let features = core::arch::x86_64::__cpuid(0x8000_0001);
    if features.edx & (1 << 20) == 0 {
        return false;
    }
    unsafe {
        let low: u32;
        let high: u32;
        core::arch::asm!("rdmsr", in("ecx") 0xC000_0080u32, out("eax") low, out("edx") high, options(nostack));
        let efer = (((high as u64) << 32) | low as u64) | (1 << 11);
        core::arch::asm!("wrmsr", in("ecx") 0xC000_0080u32, in("eax") efer as u32, in("edx") (efer >> 32) as u32, options(nostack));
    }
    NX_ACTIVE.store(true, Ordering::Release);
    true
}

pub fn serial_init() {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") 0x3F9u16, in("al") 0x00u8, options(nostack, nomem));
        core::arch::asm!("out dx, al", in("dx") 0x3FBu16, in("al") 0x80u8, options(nostack, nomem));
        core::arch::asm!("out dx, al", in("dx") 0x3F8u16, in("al") 0x03u8, options(nostack, nomem));
        core::arch::asm!("out dx, al", in("dx") 0x3F9u16, in("al") 0x00u8, options(nostack, nomem));
        core::arch::asm!("out dx, al", in("dx") 0x3FBu16, in("al") 0x03u8, options(nostack, nomem));
        core::arch::asm!("out dx, al", in("dx") 0x3FAu16, in("al") 0xC7u8, options(nostack, nomem));
        core::arch::asm!("out dx, al", in("dx") 0x3FCu16, in("al") 0x0Bu8, options(nostack, nomem));
    }
}

fn serial_lock() -> u64 {
    let flags: u64;
    unsafe { core::arch::asm!("pushfq", "pop {}", "cli", out(reg) flags, options(nomem)); }
    while SERIAL_WRITE_LOCK.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    flags
}

fn serial_unlock(flags: u64) {
    SERIAL_WRITE_LOCK.store(false, Ordering::Release);
    if flags & 0x200 != 0 { unsafe { core::arch::asm!("sti", options(nomem, nostack)); } }
}

fn serial_putb_unlocked(b: u8) {
    unsafe {
        // Real hardware may have COM1 disabled; serial debug must not block boot.
        for _ in 0..100_000u32 {
            let lsr: u8;
            core::arch::asm!("in al, dx", in("dx") 0x3FDu16, out("al") lsr, options(nostack, nomem));
            if lsr & 0x20 != 0 {
                core::arch::asm!("out dx, al", in("dx") 0x3F8u16, in("al") b, options(nostack, nomem));
                return;
            }
        }
    }
}

pub fn serial_putb(b: u8) {
    let flags = serial_lock();
    serial_log_byte(b);
    serial_putb_unlocked(b);
    serial_unlock(flags);
}

pub fn serial_write(s: &[u8]) {
    let flags = serial_lock();
    for &b in s {
        if b == b'\n' {
            serial_log_byte(b'\r');
            serial_putb_unlocked(b'\r');
        }
        serial_log_byte(b);
        serial_putb_unlocked(b);
    }
    serial_unlock(flags);
}

fn serial_log_byte(byte: u8) {
    unsafe {
        SERIAL_LOG[SERIAL_LOG_HEAD] = byte;
        SERIAL_LOG_HEAD = (SERIAL_LOG_HEAD + 1) % SERIAL_LOG_CAPACITY;
        SERIAL_LOG_LEN = (SERIAL_LOG_LEN + 1).min(SERIAL_LOG_CAPACITY);
    }
}

/// Copy the newest serial/kernel log bytes in chronological order.
pub fn serial_log_snapshot(out: &mut [u8]) -> usize {
    let flags = serial_lock();
    let len = unsafe { SERIAL_LOG_LEN.min(out.len()) };
    let start = unsafe { (SERIAL_LOG_HEAD + SERIAL_LOG_CAPACITY - len) % SERIAL_LOG_CAPACITY };
    for (i, dst) in out[..len].iter_mut().enumerate() {
        *dst = unsafe { SERIAL_LOG[(start + i) % SERIAL_LOG_CAPACITY] };
    }
    serial_unlock(flags);
    len
}

pub fn serial_write_str(s: &str) {
    serial_write(s.as_bytes());
}

pub fn serial_hex64(val: u64) {
    serial_write(b"0x");
    for shift in [
        60u32, 56, 52, 48, 44, 40, 36, 32, 28, 24, 20, 16, 12, 8, 4, 0,
    ] {
        let nibble = ((val >> shift) & 0xF) as u8;
        serial_putb(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
    }
}

pub fn serial_hex32(val: u32) {
    serial_write(b"0x");
    for shift in [28u32, 24, 20, 16, 12, 8, 4, 0] {
        let nibble = ((val >> shift) & 0xF) as u8;
        serial_putb(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
    }
}

pub fn serial_hex16(val: u16) {
    serial_write(b"0x");
    for shift in [12u32, 8, 4, 0] {
        let nibble = ((val >> shift) & 0xF) as u8;
        serial_putb(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
    }
}

pub fn serial_hex8(val: u8) {
    for shift in [4u32, 0] {
        let nibble = (val >> shift) & 0xF;
        serial_putb(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
    }
}

pub fn serial_dec(mut val: u64) {
    if val == 0 {
        serial_putb(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = 0;
    while val > 0 && i < buf.len() {
        buf[i] = b'0' + (val % 10) as u8;
        val /= 10;
        i += 1;
    }
    for idx in (0..i).rev() {
        serial_putb(buf[idx]);
    }
}

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    serial_init();
    serial_write(b"[KERN] _start reached\r\n");
    if boot_info.kernel_stack_base % 4096 != 0
        || boot_info.kernel_stack_top % 4096 != 0
        || boot_info.kernel_stack_base < 0x0020_0000
        || boot_info.kernel_stack_top <= boot_info.kernel_stack_base
        || boot_info.kernel_stack_top - boot_info.kernel_stack_base != 16 * 4096
        || boot_info.kernel_stack_top > 1 << 30
    {
        serial_write(b"[BOOT:ERR] invalid bootstrap stack handoff; halting\r\n");
        loop {
            unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack)) };
        }
    }
    vdba::acpi::set_rsdp_hint(boot_info.rsdp_address);

    let fb_base = boot_info.framebuffer.base;
    serial_write(b"[KERN] fb_base=0x");
    serial_hex64(fb_base);
    serial_write(b"\r\n");

    let fb_width = boot_info.framebuffer.width;
    let fb_height = boot_info.framebuffer.height;
    serial_write(b"[KERN] fb_wh=");
    serial_hex64(fb_width as u64);
    serial_putb(b'x');
    serial_hex64(fb_height as u64);
    serial_write(b"\r\n");

    let mut screen = Vga::new(&boot_info.framebuffer);
    screen.clear();

    screen.set_color(ColorCode::new(Color::Cyan, Color::Black));
    screen.write_string("\n");
    screen.write_string("  _   __           ____  _____\n");
    screen.write_string(" | | / /__  __  __/ __ \\/ ___/\n");
    screen.write_string(" | |/ / _ \\/ / / / / / /\\__ \\ \n");
    screen.write_string(" |___/\\___/\\__, /\\____/____/  \n");
    screen.write_string("          /____/              \n\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  VeyOS v0.1.0 - ");
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("A Rust-powered Operating System\n");

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  -----------------------------------------------\n\n");

    print_status(&mut screen, "VGA Driver", "Initialized", true);
    print_status(&mut screen, "Long Mode", "Active (64-bit)", true);

    gdt::init();
    print_status(
        &mut screen,
        "GDT / 64-bit TSS",
        "Loaded (IST1 DF Stack)",
        true,
    );

    idt::init();
    print_status(&mut screen, "IDT", "Loaded (256 entries)", true);
    print_status(&mut screen, "PIC", "Remapped (0x20/0x28)", true);

    enable_sse();
    print_status(&mut screen, "SSE", "Enabled (AVX disabled)", true);
    let nx_enabled = enable_nx_if_supported();
    serial_write(if nx_enabled {
        b"[CPU] EFER.NXE enabled\r\n"
    } else {
        b"[CPU] NX unavailable; NX mappings must be skipped\r\n"
    });

    // Safety: memory_map is written by bootloader and valid for memory_map_count entries.
    unsafe {
        pmm::init(
            boot_info.memory_map,
            boot_info.memory_map_count as usize,
            &boot_info.boot_driver,
            boot_info.kernel_stack_base,
            boot_info.kernel_stack_top,
        );
    }
    print_status(&mut screen, "PMM", "Ready", true);

    vmm::init(&boot_info.framebuffer);
    print_status(
        &mut screen,
        "VMM (4-Level Paging)",
        "Active (PML4 -> PT)",
        vmm::is_initialized(),
    );

    heap::init();
    graphics::run_selftests();
    vga::run_console_selftests();
    let framebuffer_active = screen.activate_framebuffer(&boot_info.framebuffer);
    let virtio_display = graphics::virtio::initialize().ok();
    let virtio_active = virtio_display
        .map(|display| screen.activate_virtio(display))
        .unwrap_or(false);
    print_status(
        &mut screen,
        "Heap",
        if heap::is_initialized() {
            "4MB ready"
        } else {
            "FAILED"
        },
        heap::is_initialized(),
    );
    if virtio_active {
        print_status(
            &mut screen,
            "Graphics Console",
            "VirtIO-GPU 2D active",
            true,
        );
    } else if framebuffer_active {
        print_status(
            &mut screen,
            "Graphics Console",
            "Software renderer active",
            true,
        );
    }

    fs::init(&boot_info.boot_driver);
    print_status(
        &mut screen,
        "Filesystem",
        "ramfs ready",
        fs::is_initialized(),
    );

    agfx::init(&boot_info.framebuffer, screen.framebuffer_mapped_base());

    let driver_status = drivers::init();
    serial_write(b"[KERN] pci_devices=");
    serial_hex64(driver_status.pci_devices as u64);
    serial_write(b"\r\n");
    if let Some(xhci) = driver_status.xhci {
        serial_write(b"[KERN] xhci=");
        serial_hex64(xhci.mmio_base);
        serial_write(b"\r\n");
        print_status(&mut screen, "PCI", "Scanned", true);
        print_status(
            &mut screen,
            "USB",
            if let Some(info) = driver_status.xhci_info {
                if info.basic_started {
                    "xHCI running"
                } else {
                    "xHCI MMIO ready"
                }
            } else {
                "xHCI PCI only"
            },
            xhci.mmio_base != 0,
        );
    } else {
        serial_write(b"[KERN] xhci=none\r\n");
        print_status(&mut screen, "PCI", "Scanned", true);
        print_status(&mut screen, "USB", "No xHCI", false);
    }

    if driver_status.sata_ready {
        print_status(&mut screen, "Storage", "AHCI SATA ready", true);
        print_status(
            &mut screen,
            "VDFS Filesystem",
            if vdfs::is_mounted() {
                "Mounted on SATA0 (4KB Blocks)"
            } else {
                "Not mounted"
            },
            vdfs::is_mounted(),
        );
    } else if driver_status.ahci.is_some() {
        print_status(&mut screen, "Storage", "AHCI (No SATA drive)", false);
    } else {
        print_status(&mut screen, "Storage", "No SATA controller", false);
    }

    vfs::init();
    vfs::run_selftests();
    print_status(
        &mut screen,
        "VFS Layer",
        "Active (POSIX/VeyOS Handles)",
        vfs::is_initialized(),
    );

    vdba::init();
    print_status(
        &mut screen,
        "VDBA Subsystem",
        "Active (Device/Driver API)",
        vdba::is_initialized(),
    );

    vcl::init(boot_info.kernel_stack_top);
    match graphics::virtio::enable_irq_mode() {
        Ok(()) => serial_write(b"[G31] control-queue completion=MSI-X\r\n"),
        Err(reason) => {
            serial_write(b"[G31] MSI-X unavailable; bounded polling: ");
            serial_write(reason.as_bytes());
            serial_write(b"\r\n");
        }
    }
    print_status(
        &mut screen,
        "VCL Subsystem",
        "Active (Cross-Platform ABI)",
        vcl::is_initialized(),
    );

    let keyboard_ready = keyboard::init();
    serial_write(b"[KERN] ps2_keyboard=");
    if keyboard_ready {
        serial_write(b"ready\r\n");
    } else {
        serial_write(b"missing\r\n");
    }

    // VDBA owns the initialized controller and its event ring. Do not reset it
    // by starting the separate legacy diagnostic xHCI implementation here.
    let usb_keyboard_ready = vdba::usb_keyboard_available();
    serial_write(b"[KERN] usb_keyboard=");
    if usb_keyboard_ready {
        serial_write(b"ready\r\n");
    } else {
        serial_write(b"missing\r\n");
    }

    print_status(
        &mut screen,
        "Keyboard",
        if keyboard_ready {
            "PS/2/i8042 ready"
        } else {
            "No PS/2/i8042"
        },
        keyboard_ready,
    );

    // APs are initialized only after shared kernel services are ready. They do
    // not enter the scheduler and remain parked with interrupts disabled.
    smp::initialize();
    print_status(
        &mut screen,
        "USB Keyboard",
        if usb_keyboard_ready {
            "ready"
        } else {
            "manual kbd"
        },
        usb_keyboard_ready,
    );

    screen.write_string("\n");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string("  >> All systems go!\n");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string("  >> Welcome to VeyOS.\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  >> Type 'help' for available commands.\n\n");

    // Enable interrupts to allow LAPIC timer preemption and PS/2 keyboard IRQs
    unsafe {
        core::arch::asm!("sti", options(nostack, preserves_flags));
    }
    graphics::flush_pending();

    shell::run(&mut screen);
}

fn print_status(screen: &mut Vga, label: &str, value: &str, ok: bool) {
    screen.write_string("  ");
    if ok {
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("[ OK ] ");
    } else {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("[ -- ] ");
    }
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(label);
    screen.write_string(": ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string(value);
    screen.write_string("\n");
}

pub fn panic_exception(msg: &str) -> ! {
    serial_write(b"\r\n!! CPU EXCEPTION: ");
    serial_write_str(msg);
    serial_write(b" !!\r\nSystem halted.\r\n");

    let mut screen = Vga::current();
    screen.set_color(ColorCode::new(Color::White, Color::Red));
    screen.write_string("\n !! CPU EXCEPTION: ");
    screen.write_string(msg);
    screen.write_string(" !! \n");
    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    screen.write_string("\n  System halted. Please reboot.\n");
    loop {
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

#[alloc_error_handler]
fn alloc_error(_layout: core::alloc::Layout) -> ! {
    serial_write(b"\r\n!! OUT OF MEMORY !!\r\n");
    let mut screen = Vga::current();
    screen.set_color(ColorCode::new(Color::White, Color::Red));
    screen.write_string("\n !! OUT OF MEMORY !!\n");
    loop {
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial_write(b"\r\n============================================================\r\n");
    serial_write(b"!! KERNEL PANIC !!\r\n");
    if let Some(location) = info.location() {
        serial_write(b"Location: ");
        serial_write_str(location.file());
        serial_write(b":");
        serial_dec(location.line() as u64);
        serial_write(b"\r\n");
    }
    if let Some(msg) = info.message().as_str() {
        serial_write(b"Message : ");
        serial_write_str(msg);
        serial_write(b"\r\n");
    }
    serial_write(b"============================================================\r\n");

    let mut screen = Vga::current();
    screen.set_color(ColorCode::new(Color::Red, Color::Black));
    screen.write_string("\n\n  !! KERNEL PANIC !!\n  ");

    if let Some(location) = info.location() {
        screen.write_string("at ");
        screen.write_string(location.file());
        screen.write_string("\n");
    }

    if let Some(msg) = info.message().as_str() {
        screen.write_string("  ");
        screen.write_string(msg);
        screen.write_string("\n");
    }

    loop {
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack));
        }
    }
}
