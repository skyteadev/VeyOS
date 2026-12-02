#![no_std]
#![no_main]
#![allow(unused_unsafe)]

use r_efi::efi;
use r_efi::efi::{Handle, PhysicalAddress, Status};
use r_efi::system;
mod boot_alloc;

// Raw UEFI constants (MemoryType / AllocateType are plain u32 in r-efi 4.x)
const MEM_LOADER_DATA: u32 = 2;
const ALLOC_ADDRESS: u32 = 2;
const ALLOC_MAX_ADDRESS: u32 = 1;
use r_efi::protocols::{file, graphics_output, loaded_image, simple_file_system};

#[repr(C)]
struct Elf64Ehdr {
    e_ident: [u8; 16],
    e_type: u16,
    e_machine: u16,
    e_version: u32,
    e_entry: u64,
    e_phoff: u64,
    e_shoff: u64,
    e_flags: u32,
    e_ehsize: u16,
    e_phentsize: u16,
    e_phnum: u16,
    e_shentsize: u16,
    e_shnum: u16,
    e_shstrndx: u16,
}

#[repr(C)]
struct Elf64Phdr {
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_paddr: u64,
    p_filesz: u64,
    p_memsz: u64,
    p_align: u64,
}

const PT_LOAD: u32 = 1;
const ELF_MAGIC: u32 = 0x464C457F;

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct E820Entry {
    pub base: u64,
    pub length: u64,
    pub entry_type: u32,
    pub acpi_attrs: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FramebufferInfo {
    pub base: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixel_format: u32,
    pub size_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BootDriverInfo {
    pub base: u64,
    pub length: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BootInfo {
    pub memory_map: *const E820Entry,
    pub memory_map_count: u64,
    pub framebuffer: FramebufferInfo,
    pub boot_driver: BootDriverInfo,
    pub rsdp_address: u64,
    pub kernel_stack_base: u64,
    pub kernel_stack_top: u64,
}

const BOOT_ADRV_MAX: usize = 4096;

const E820_LIMIT: u16 = 512;
const BOOTSTRAP_IDENTITY_LIMIT: u64 = 1 << 30;
const BOOTSTRAP_IDENTITY_MIN: u64 = 0x0020_0000;
const KERN_STACK_PAGES: usize = 16;
const PAGE_TABLE_PAGES: usize = 6;
const BOOT_INFO_MAP_ENTRIES_OFFSET: usize = core::mem::size_of::<BootInfo>();
const BOOT_INFO_MAP_PAGES: usize =
    (BOOT_INFO_MAP_ENTRIES_OFFSET + E820_LIMIT as usize * 24 + 4095) / 4096;
const _: () = assert!(BOOT_INFO_MAP_PAGES == 4);
const _: () = assert!(core::mem::size_of::<BootInfo>() == 88);

unsafe fn allocate_identity_pages(
    st: *mut efi::SystemTable,
    bs: &efi::BootServices,
    label: &str,
    pages: usize,
) -> u64 {
    let Some(bytes) = boot_alloc::page_bytes(pages) else {
        die(
            st,
            "invalid page allocation size",
            Status::INVALID_PARAMETER,
        );
    };
    let mut max_address = BOOTSTRAP_IDENTITY_LIMIT - 1;
    serial_write(b"[UEFI:ALLOC] type=AllocateMaxAddress memory=EfiLoaderData(2) max=");
    serial_hex64(max_address);
    serial_write(b" pages=");
    serial_hex64(pages as u64);
    serial_write(b" bytes=");
    serial_hex64(bytes);
    serial_write(b" purpose=");
    serial_write(label.as_bytes());
    serial_write(b"\r\n");

    let status =
        unsafe { (bs.allocate_pages)(ALLOC_MAX_ADDRESS, MEM_LOADER_DATA, pages, &mut max_address) };
    if status.is_error() {
        serial_write(b"[UEFI:ALLOC] failed status=");
        serial_hex64(status.as_usize() as u64);
        serial_write(b" returned_address=");
        serial_hex64(max_address);
        serial_write(b"\r\n");
        die(st, label, status);
    }
    if !boot_alloc::valid_identity_range(
        max_address,
        pages,
        BOOTSTRAP_IDENTITY_MIN,
        BOOTSTRAP_IDENTITY_LIMIT,
    ) {
        die(
            st,
            "firmware returned pages outside identity-map window",
            Status::LOAD_ERROR,
        );
    }
    serial_write(b"[UEFI:ALLOC] success base=");
    serial_hex64(max_address);
    serial_write(b" end=");
    serial_hex64(max_address + bytes);
    serial_write(b"\r\n");
    max_address
}

// EFI_FILE_INFO GUID: {09576E92-6D3F-11D2-8E39-00A0C969723B}
#[repr(C, align(4))]
struct RawGuid([u8; 16]);

const FILE_INFO_GUID: RawGuid = RawGuid([
    0x92, 0x6E, 0x57, 0x09, 0x3F, 0x6D, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
]);

#[repr(C)]
struct EfiFileInfo {
    _size: u64,
    file_size: u64,
    _physical_size: u64,
    _create: [u8; 16],
    _access: [u8; 16],
    _modify: [u8; 16],
    _attribute: u64,
}

fn console_write(st: *mut efi::SystemTable, s: &str) {
    if st.is_null() {
        return;
    }

    let con_out = unsafe { (*st).con_out };
    if con_out.is_null() {
        return;
    }

    let mut buf = [0u16; 160];
    let mut i = 0usize;
    for b in s.bytes() {
        if i + 1 >= buf.len() {
            break;
        }
        buf[i] = b as u16;
        i += 1;
    }
    buf[i] = 0;

    unsafe {
        ((*con_out).output_string)(con_out, buf.as_mut_ptr() as *mut efi::Char16);
    }
}

fn console_hex64(st: *mut efi::SystemTable, val: u64) {
    let con_out = unsafe { (*st).con_out };
    if con_out.is_null() {
        return;
    }

    let mut buf = [0u16; 19];
    buf[0] = b'0' as u16;
    buf[1] = b'x' as u16;
    for i in 0..16usize {
        let shift = 60 - (i as u32 * 4);
        let nibble = ((val >> shift) & 0xF) as u8;
        buf[i + 2] = if nibble < 10 {
            (b'0' + nibble) as u16
        } else {
            (b'a' + nibble - 10) as u16
        };
    }
    buf[18] = 0;

    unsafe {
        ((*con_out).output_string)(con_out, buf.as_mut_ptr() as *mut efi::Char16);
    }
}

fn log(st: *mut efi::SystemTable, s: &str) {
    console_write(st, s);
    serial_write(s.as_bytes());
}

fn log_hex64(st: *mut efi::SystemTable, val: u64) {
    console_hex64(st, val);
    serial_hex64(val);
}

fn die(st: *mut efi::SystemTable, msg: &str, status: Status) -> ! {
    log(st, "\r\n[UEFI:ERR] ");
    log(st, msg);
    log(st, " status=");
    log_hex64(st, status.as_usize() as u64);
    log(st, "\r\nSystem halted before ExitBootServices.\r\n");

    loop {
        unsafe {
            core::arch::asm!("hlt");
        }
    }
}

unsafe fn dump_firmware_memory_map(bs: &efi::BootServices) {
    let mut needed = 0usize;
    let mut key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_version = 0u32;
    let first = unsafe {
        (bs.get_memory_map)(
            &mut needed,
            core::ptr::null_mut(),
            &mut key,
            &mut desc_size,
            &mut desc_version,
        )
    };
    if first != Status::BUFFER_TOO_SMALL
        || needed == 0
        || desc_size < core::mem::size_of::<efi::MemoryDescriptor>()
    {
        serial_write(b"[UEFI:MAP] initial memory-map query invalid\r\n");
        return;
    }
    let mut capacity = match needed.checked_add(desc_size.saturating_mul(16)) {
        Some(v) => v,
        None => {
            serial_write(b"[UEFI:MAP] map size overflow\r\n");
            return;
        }
    };
    let mut buffer: *mut core::ffi::c_void = core::ptr::null_mut();
    let alloc = unsafe { (bs.allocate_pool)(MEM_LOADER_DATA, capacity, &mut buffer) };
    if alloc.is_error() {
        serial_write(b"[UEFI:MAP] diagnostic buffer allocation failed status=");
        serial_hex64(alloc.as_usize() as u64);
        serial_write(b"\r\n");
        return;
    }
    for _ in 0..3 {
        let mut used = capacity;
        let status = unsafe {
            (bs.get_memory_map)(
                &mut used,
                buffer as *mut efi::MemoryDescriptor,
                &mut key,
                &mut desc_size,
                &mut desc_version,
            )
        };
        if status == Status::BUFFER_TOO_SMALL {
            unsafe { (bs.free_pool)(buffer) };
            capacity = match used.checked_add(desc_size.saturating_mul(16)) {
                Some(v) => v,
                None => return,
            };
            let alloc = unsafe { (bs.allocate_pool)(MEM_LOADER_DATA, capacity, &mut buffer) };
            if alloc.is_error() {
                serial_write(b"[UEFI:MAP] diagnostic buffer growth failed\r\n");
                return;
            }
            continue;
        }
        if status.is_error() || desc_size == 0 || used % desc_size != 0 {
            serial_write(b"[UEFI:MAP] GetMemoryMap failed/invalid status=");
            serial_hex64(status.as_usize() as u64);
            serial_write(b"\r\n");
            break;
        }
        let count = used / desc_size;
        serial_write(b"[UEFI:MAP] descriptor_size=");
        serial_hex64(desc_size as u64);
        serial_write(b" count=");
        serial_hex64(count as u64);
        serial_write(b" version=");
        serial_hex64(desc_version as u64);
        serial_write(b"\r\n");
        for index in 0..count {
            let descriptor = unsafe {
                &*((buffer as usize + index * desc_size) as *const efi::MemoryDescriptor)
            };
            serial_write(b"[UEFI:MAP] type=");
            serial_hex64(descriptor.r#type as u64);
            serial_write(b" start=");
            serial_hex64(descriptor.physical_start);
            serial_write(b" pages=");
            serial_hex64(descriptor.number_of_pages);
            serial_write(b" attr=");
            serial_hex64(descriptor.attribute);
            serial_write(b"\r\n");
        }
        break;
    }
    unsafe { (bs.free_pool)(buffer) };
}

fn init_console(st: *mut efi::SystemTable) {
    if st.is_null() {
        return;
    }

    let con_out = unsafe { (*st).con_out };
    if con_out.is_null() {
        return;
    }

    unsafe {
        ((*con_out).clear_screen)(con_out);
        ((*con_out).enable_cursor)(con_out, false.into());
    }
}

fn serial_write(s: &[u8]) {
    for &b in s {
        unsafe {
            // Real PCs often have COM1 disabled. Never let serial debug block boot.
            for _ in 0..100_000u32 {
                let lsr: u8;
                core::arch::asm!(
                    "in al, dx",
                    in("dx") 0x3FDu16,
                    out("al") lsr,
                    options(nostack, nomem)
                );
                if lsr & 0x20 != 0 {
                    core::arch::asm!(
                        "out dx, al",
                        in("dx") 0x3F8u16,
                        in("al") b,
                        options(nostack, nomem)
                    );
                    break;
                }
            }
        }
    }
}

fn serial_hex64(val: u64) {
    for shift in [
        60u32, 56, 52, 48, 44, 40, 36, 32, 28, 24, 20, 16, 12, 8, 4, 0,
    ] {
        let nibble = ((val >> shift) & 0xF) as u8;
        let c = if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        };
        serial_write(&[c]);
    }
}

unsafe fn emit_movabs_rax(buf: *mut u8, off: &mut usize, val: u64) {
    *buf.add(*off) = 0x48;
    *buf.add(*off + 1) = 0xB8;
    core::ptr::write_unaligned(buf.add(*off + 2) as *mut u64, val);
    *off += 10;
}

unsafe fn emit_movabs_rdi(buf: *mut u8, off: &mut usize, val: u64) {
    *buf.add(*off) = 0x48;
    *buf.add(*off + 1) = 0xBF; // movabs rdi, imm64
    core::ptr::write_unaligned(buf.add(*off + 2) as *mut u64, val);
    *off += 10;
}

unsafe fn install_jump_trampoline(
    trampoline: u64,
    pml4: u64,
    stack_top: u64,
    entry: u64,
    boot_info_addr: u64,
) {
    let p = trampoline as *mut u8;
    core::ptr::write_bytes(p, 0x90, 4096);

    let mut o = 0usize;

    // cli
    *p.add(o) = 0xFA;
    o += 1;

    // movabs rax, PML4; mov cr3, rax
    emit_movabs_rax(p, &mut o, pml4);
    *p.add(o) = 0x0F;
    *p.add(o + 1) = 0x22;
    *p.add(o + 2) = 0xD8;
    o += 3;

    // movabs rax, KERN_STACK; mov rsp, rax
    emit_movabs_rax(p, &mut o, stack_top - 8);
    *p.add(o) = 0x48;
    *p.add(o + 1) = 0x89;
    *p.add(o + 2) = 0xC4;
    o += 3;

    // movabs rdi, boot_info_addr (System V AMD64 ABI: arg 1 = &'static BootInfo)
    emit_movabs_rdi(p, &mut o, boot_info_addr);

    // xor rbp, rbp
    *p.add(o) = 0x48;
    *p.add(o + 1) = 0x31;
    *p.add(o + 2) = 0xED;
    o += 3;

    // movabs rax, entry; jmp rax
    emit_movabs_rax(p, &mut o, entry);
    *p.add(o) = 0xFF;
    *p.add(o + 1) = 0xE0;
}

fn supported_gop_info(info: &graphics_output::ModeInformation) -> bool {
    let w = info.horizontal_resolution as usize;
    let h = info.vertical_resolution as usize;
    let stride = info.pixels_per_scan_line as usize;
    if w < 320 || h < 200 || w > 16_384 || h > 16_384 || stride < w {
        return false;
    }
    if info.pixel_format != graphics_output::PIXEL_RED_GREEN_BLUE_RESERVED_8_BIT_PER_COLOR
        && info.pixel_format != graphics_output::PIXEL_BLUE_GREEN_RED_RESERVED_8_BIT_PER_COLOR
    {
        return false;
    }
    stride
        .checked_mul(h)
        .and_then(|p| p.checked_mul(4))
        .map(|bytes| bytes <= 64 * 1024 * 1024)
        .unwrap_or(false)
}

unsafe fn select_gop_mode(
    st: *mut efi::SystemTable,
    bs: &efi::BootServices,
    gop: *mut graphics_output::Protocol,
) -> Option<FramebufferInfo> {
    if gop.is_null() || unsafe { (*gop).mode.is_null() } {
        return None;
    }
    let max_mode = unsafe { (*(*gop).mode).max_mode }.min(4096);
    let mut selected = None;
    let mut best_area = 0u64;
    for index in 0..max_mode {
        let mut info_size = 0usize;
        let mut info = core::ptr::null_mut();
        let status = unsafe { ((*gop).query_mode)(gop, index, &mut info_size, &mut info) };
        if status.is_error() || info.is_null() {
            continue;
        }
        let mode_info = unsafe { *info };
        if !unsafe { supported_gop_info(&mode_info) } {
            unsafe { (bs.free_pool)(info.cast()) };
            continue;
        }
        let area = mode_info.horizontal_resolution as u64 * mode_info.vertical_resolution as u64;
        let is_preferred =
            mode_info.horizontal_resolution == 1280 && mode_info.vertical_resolution == 720;
        let current = unsafe { (*(*gop).mode).mode } == index;
        if is_preferred || area > best_area {
            selected = Some((index, mode_info, is_preferred, current));
            best_area = area;
        }
        unsafe { (bs.free_pool)(info.cast()) };
        if is_preferred {
            break;
        }
    }

    if let Some((index, _info, _preferred, current)) = selected {
        if !current {
            let status = unsafe { ((*gop).set_mode)(gop, index) };
            if status.is_error() {
                log(
                    st,
                    "[UEFI] preferred GOP SetMode failed; retaining firmware mode\r\n",
                );
            }
        }
    }

    let mode_ptr = unsafe { (*gop).mode };
    if mode_ptr.is_null() || unsafe { (*mode_ptr).info.is_null() } {
        return None;
    }
    let mode = unsafe { &*mode_ptr };
    let info = unsafe { &*mode.info };
    if !unsafe { supported_gop_info(info) } {
        return None;
    }
    let needed = (info.pixels_per_scan_line as u64)
        .checked_mul(info.vertical_resolution as u64)?
        .checked_mul(4)?;
    if mode.frame_buffer_base == 0 || needed > mode.frame_buffer_size as u64 {
        return None;
    }
    Some(FramebufferInfo {
        base: mode.frame_buffer_base,
        width: info.horizontal_resolution,
        height: info.vertical_resolution,
        stride: info.pixels_per_scan_line,
        pixel_format: info.pixel_format,
        size_bytes: mode.frame_buffer_size as u64,
    })
}

// ─── UEFI entry point ─────────────────────────────────────────────────────────

#[no_mangle]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "efiapi" fn efi_main(image: Handle, st: *mut efi::SystemTable) -> Status {
    let bs = unsafe { &*((*st).boot_services) };
    init_console(st);
    log(st, "[UEFI] VeyOS loader started\r\n");
    let rsdp_address = unsafe { find_acpi_rsdp(st) };
    if rsdp_address == 0 {
        log(
            st,
            "[UEFI] ACPI configuration table absent; kernel will use firmware scan fallback\r\n",
        );
    } else {
        log(st, "[UEFI] ACPI RSDP captured from configuration table\r\n");
    }

    let mut li: *mut loaded_image::Protocol = core::ptr::null_mut();
    let r = unsafe {
        (bs.handle_protocol)(
            image,
            &loaded_image::PROTOCOL_GUID as *const _ as *mut efi::Guid,
            &mut li as *mut *mut _ as *mut *mut core::ffi::c_void,
        )
    };
    if r.is_error() {
        die(st, "LoadedImage protocol failed", r);
    }

    let dev = unsafe { (*li).device_handle };

    let mut fs: *mut simple_file_system::Protocol = core::ptr::null_mut();
    let r = unsafe {
        (bs.handle_protocol)(
            dev,
            &simple_file_system::PROTOCOL_GUID as *const _ as *mut efi::Guid,
            &mut fs as *mut *mut _ as *mut *mut core::ffi::c_void,
        )
    };
    if r.is_error() {
        die(st, "SimpleFileSystem protocol failed", r);
    }

    let mut root: *mut file::Protocol = core::ptr::null_mut();
    let r = unsafe { ((*fs).open_volume)(fs, &mut root) };
    if r.is_error() {
        die(st, "open volume failed", r);
    }

    let kname: [u16; 12] = [
        b'\\' as u16,
        b'k' as u16,
        b'e' as u16,
        b'r' as u16,
        b'n' as u16,
        b'e' as u16,
        b'l' as u16,
        b'.' as u16,
        b'e' as u16,
        b'l' as u16,
        b'f' as u16,
        0,
    ];
    let mut kfh: *mut file::Protocol = core::ptr::null_mut();
    let r = unsafe {
        ((*root).open)(
            root,
            &mut kfh,
            kname.as_ptr() as *mut efi::Char16,
            file::MODE_READ,
            0,
        )
    };
    if r.is_error() {
        die(st, "open \\kernel.elf failed", r);
    }

    let mut info_buf = [0u8; 256];
    let mut info_sz: usize = 256;
    let r = unsafe {
        ((*kfh).get_info)(
            kfh,
            &FILE_INFO_GUID as *const RawGuid as *mut efi::Guid,
            &mut info_sz,
            info_buf.as_mut_ptr() as *mut core::ffi::c_void,
        )
    };
    if r.is_error() {
        die(st, "kernel.elf GetInfo failed", r);
    }

    let file_sz = unsafe { (*(info_buf.as_ptr() as *const EfiFileInfo)).file_size } as usize;
    if file_sz < core::mem::size_of::<Elf64Ehdr>() || file_sz > 128 * 1024 * 1024 {
        die(st, "kernel.elf size unsupported", Status::LOAD_ERROR);
    }
    log(st, "[UEFI] kernel.elf found, size=");
    log_hex64(st, file_sz as u64);
    log(st, "\r\n");

    let mut elf: *mut core::ffi::c_void = core::ptr::null_mut();
    let r = unsafe { (bs.allocate_pool)(MEM_LOADER_DATA, file_sz, &mut elf) };
    if r.is_error() {
        die(st, "allocate ELF read buffer failed", r);
    }

    let mut rd = file_sz;
    let r = unsafe { ((*kfh).read)(kfh, &mut rd, elf) };
    if r.is_error() {
        die(st, "read kernel.elf failed", r);
    }
    if rd != file_sz {
        die(st, "short read from kernel.elf", Status::LOAD_ERROR);
    }

    if unsafe { *(elf as *const u32) } != ELF_MAGIC {
        die(st, "kernel.elf has invalid ELF magic", Status::LOAD_ERROR);
    }

    let eh = unsafe { &*(elf as *const Elf64Ehdr) };
    let entry = eh.e_entry;
    let phoff = eh.e_phoff as usize;
    let phnum = eh.e_phnum as usize;
    let phesz = eh.e_phentsize as usize;
    let Some(ph_table_bytes) = phnum.checked_mul(phesz) else {
        die(st, "ELF program-header size overflow", Status::LOAD_ERROR);
    };
    if eh.e_ident[0..4] != [0x7f, b'E', b'L', b'F']
        || eh.e_ident[4] != 2
        || eh.e_ident[5] != 1
        || eh.e_machine != 62
        || phesz < core::mem::size_of::<Elf64Phdr>()
        || phoff
            .checked_add(ph_table_bytes)
            .is_none_or(|end| end > file_sz)
    {
        die(st, "kernel.elf headers invalid", Status::LOAD_ERROR);
    }

    let mut load_min = u64::MAX;
    let mut load_max = 0u64;
    for i in 0..phnum {
        let ph = unsafe { &*((elf as usize + phoff + i * phesz) as *const Elf64Phdr) };
        if ph.p_type != PT_LOAD || ph.p_memsz == 0 {
            continue;
        }

        if ph.p_filesz > ph.p_memsz
            || ph
                .p_offset
                .checked_add(ph.p_filesz)
                .is_none_or(|end| end > file_sz as u64)
        {
            die(st, "ELF load segment bounds invalid", Status::LOAD_ERROR);
        }
        let Some(raw_end) = ph.p_paddr.checked_add(ph.p_memsz) else {
            die(st, "ELF physical range overflow", Status::LOAD_ERROR);
        };
        let Some(rounded_end) = raw_end.checked_add(0xFFF) else {
            die(st, "ELF page range overflow", Status::LOAD_ERROR);
        };
        let start = ph.p_paddr & !0xFFF;
        let end = rounded_end & !0xFFF;
        if end <= start || !boot_alloc::valid_load_range(start, end - start, 1 << 32) {
            die(
                st,
                "ELF load segment outside mapped physical range",
                Status::LOAD_ERROR,
            );
        }
        if start < load_min {
            load_min = start;
        }
        if end > load_max {
            load_max = end;
        }
    }

    if load_min == u64::MAX || load_max <= load_min {
        die(
            st,
            "kernel.elf has no loadable segments",
            Status::LOAD_ERROR,
        );
    }

    if load_min < 0x0010_0000
        || entry < load_min
        || entry >= load_max
        || !boot_alloc::valid_load_range(load_min, load_max - load_min, 1 << 32)
    {
        die(st, "kernel entry/load range is invalid", Status::LOAD_ERROR);
    }
    let Ok(load_pages) = usize::try_from((load_max - load_min) / boot_alloc::PAGE_SIZE) else {
        die(st, "ELF load page count overflow", Status::LOAD_ERROR);
    };
    log(
        st,
        "[UEFI] AllocatePages AllocateAddress type=EfiLoaderData(2) base=",
    );
    log_hex64(st, load_min);
    log(st, " pages=");
    log_hex64(st, load_pages as u64);
    log(st, "\r\n");
    let mut load_base: PhysicalAddress = load_min;
    let r =
        unsafe { (bs.allocate_pages)(ALLOC_ADDRESS, MEM_LOADER_DATA, load_pages, &mut load_base) };
    if r.is_error() {
        log(st, "[UEFI] kernel AllocateAddress returned=");
        log_hex64(st, load_base);
        log(st, " status=");
        log_hex64(st, r.as_usize() as u64);
        log(st, "\r\n");
        die(st, "allocate kernel image at its linked address failed", r);
    }
    if load_base != load_min {
        die(
            st,
            "firmware changed exact kernel load address",
            Status::LOAD_ERROR,
        );
    }

    for i in 0..phnum {
        let ph = unsafe { &*((elf as usize + phoff + i * phesz) as *const Elf64Phdr) };
        if ph.p_type != PT_LOAD || ph.p_memsz == 0 {
            continue;
        }

        let paddr = ph.p_paddr;
        let memsz = ph.p_memsz as usize;
        let filesz = ph.p_filesz as usize;
        let foff = ph.p_offset as usize;

        unsafe {
            core::ptr::write_bytes(paddr as *mut u8, 0, memsz);
            if filesz > 0 {
                core::ptr::copy_nonoverlapping(
                    (elf as usize + foff) as *const u8,
                    paddr as *mut u8,
                    filesz,
                );
            }
        }
    }

    log(st, "[UEFI] ELF segments loaded\r\n");

    let mut boot_driver_base: u64 = 0;
    let mut boot_driver_len: u64 = 0;

    {
        let dname: [u16; 19] = [
            b'\\' as u16,
            b'd' as u16,
            b'r' as u16,
            b'i' as u16,
            b'v' as u16,
            b'e' as u16,
            b'r' as u16,
            b's' as u16,
            b'\\' as u16,
            b'd' as u16,
            b'e' as u16,
            b'm' as u16,
            b'o' as u16,
            b'.' as u16,
            b'a' as u16,
            b'd' as u16,
            b'r' as u16,
            b'v' as u16,
            0,
        ];
        let mut dfh: *mut file::Protocol = core::ptr::null_mut();
        let r = unsafe {
            ((*root).open)(
                root,
                &mut dfh,
                dname.as_ptr() as *mut efi::Char16,
                file::MODE_READ,
                0,
            )
        };
        if r.is_error() {
            log(st, "[UEFI] no \\drivers\\demo.adrv module\r\n");
        } else {
            let mut dinfo_buf = [0u8; 256];
            let mut dinfo_sz: usize = 256;
            let r = unsafe {
                ((*dfh).get_info)(
                    dfh,
                    &FILE_INFO_GUID as *const RawGuid as *mut efi::Guid,
                    &mut dinfo_sz,
                    dinfo_buf.as_mut_ptr() as *mut core::ffi::c_void,
                )
            };
            if r.is_error() {
                log(st, "[UEFI] demo.adrv GetInfo failed\r\n");
            } else {
                let module_sz =
                    unsafe { (*(dinfo_buf.as_ptr() as *const EfiFileInfo)).file_size } as usize;
                if module_sz == 0 || module_sz > BOOT_ADRV_MAX {
                    log(st, "[UEFI] demo.adrv size unsupported\r\n");
                } else {
                    let pages = module_sz.div_ceil(4096);
                    let mut module_base: PhysicalAddress = BOOTSTRAP_IDENTITY_LIMIT - 1;
                    log(
                        st,
                        "[UEFI] demo.adrv AllocateMaxAddress type=EfiLoaderData(2) pages=",
                    );
                    log_hex64(st, pages as u64);
                    log(st, " max=");
                    log_hex64(st, module_base);
                    log(st, "\r\n");
                    let r = unsafe {
                        (bs.allocate_pages)(
                            ALLOC_MAX_ADDRESS,
                            MEM_LOADER_DATA,
                            pages,
                            &mut module_base,
                        )
                    };
                    if r.is_error()
                        || !boot_alloc::valid_identity_range(
                            module_base,
                            pages,
                            BOOTSTRAP_IDENTITY_MIN,
                            BOOTSTRAP_IDENTITY_LIMIT,
                        )
                    {
                        log(st, "[UEFI] demo.adrv allocation unavailable; optional module skipped status=");
                        log_hex64(st, r.as_usize() as u64);
                        log(st, "\r\n");
                    } else {
                        unsafe {
                            core::ptr::write_bytes(module_base as *mut u8, 0, pages * 4096);
                        }
                        let mut rd = module_sz;
                        let r = unsafe {
                            ((*dfh).read)(dfh, &mut rd, module_base as *mut core::ffi::c_void)
                        };
                        if r.is_error() || rd != module_sz {
                            log(st, "[UEFI] demo.adrv read failed\r\n");
                        } else {
                            boot_driver_base = module_base;
                            boot_driver_len = module_sz as u64;
                            log(st, "[UEFI] demo.adrv loaded, size=");
                            log_hex64(st, module_sz as u64);
                            log(st, "\r\n");
                        }
                    }
                }
            }
        }
    }

    let mut fb_info: Option<FramebufferInfo> = None;
    {
        let mut gop: *mut graphics_output::Protocol = core::ptr::null_mut();
        let gop_r = unsafe {
            (bs.locate_protocol)(
                &graphics_output::PROTOCOL_GUID as *const _ as *mut efi::Guid,
                core::ptr::null_mut(),
                &mut gop as *mut *mut _ as *mut *mut core::ffi::c_void,
            )
        };
        if !gop_r.is_error() && !gop.is_null() {
            fb_info = unsafe { select_gop_mode(st, bs, gop) };
        }
        if let Some(fb) = fb_info {
            log(st, "[UEFI] GOP selected ");
            log_hex64(st, fb.width as u64);
            log(st, "x");
            log_hex64(st, fb.height as u64);
            log(st, " stride=");
            log_hex64(st, fb.stride as u64);
            log(st, " format=");
            log_hex64(st, fb.pixel_format as u64);
            log(st, " base=");
            log_hex64(st, fb.base);
            log(st, " bytes=");
            log_hex64(st, fb.size_bytes);
            log(st, "\r\n");
        } else {
            log(
                st,
                "[UEFI] no supported linear RGB/BGR GOP mode; using VGA fallback\r\n",
            );
        }
    }
    let fb_base = fb_info.map(|f| f.base).unwrap_or(0);
    let fb_base_for_pt = fb_base;

    // Capture the actual firmware map before acquiring any of the handoff
    // allocations. The diagnostic pass frees its temporary pool before return.
    unsafe { dump_firmware_memory_map(bs) };

    // UEFI allocations are chosen by firmware, not assumed to occupy QEMU's
    // conventional low pages. All bootstrap objects stay below 1 GiB because
    // the initial identity map covers the first 4 GiB and the kernel PMM limit
    // is 1 GiB. Their EfiLoaderData descriptors are handed off as reserved.
    let boot_info_page = unsafe {
        allocate_identity_pages(
            st,
            bs,
            "allocate boot info and E820 map",
            BOOT_INFO_MAP_PAGES,
        )
    };
    let boot_info_addr = boot_info_page;
    let pml4 = unsafe {
        allocate_identity_pages(st, bs, "allocate bootstrap page tables", PAGE_TABLE_PAGES)
    };
    let stack_base =
        unsafe { allocate_identity_pages(st, bs, "allocate bootstrap stack", KERN_STACK_PAGES) };
    let stack_top = stack_base + KERN_STACK_PAGES as u64 * boot_alloc::PAGE_SIZE;
    let trampoline = unsafe { allocate_identity_pages(st, bs, "allocate entry trampoline", 1) };
    let pdpt_pa = pml4 + boot_alloc::PAGE_SIZE;
    let pd0_pa = pml4 + 2 * boot_alloc::PAGE_SIZE;
    let pd1_pa = pml4 + 3 * boot_alloc::PAGE_SIZE;
    let pd2_pa = pml4 + 4 * boot_alloc::PAGE_SIZE;
    let pd3_pa = pml4 + 5 * boot_alloc::PAGE_SIZE;

    unsafe {
        core::ptr::write_bytes(pml4 as *mut u8, 0, PAGE_TABLE_PAGES * 4096);
        core::ptr::write_bytes(stack_base as *mut u8, 0, KERN_STACK_PAGES * 4096);
        core::ptr::write_bytes(trampoline as *mut u8, 0, 4096);

        *(pml4 as *mut u64) = pdpt_pa | 0x03;
        let pdpt = pdpt_pa as *mut u64;
        *pdpt.add(0) = pd0_pa | 0x03;
        *pdpt.add(1) = pd1_pa | 0x03;
        *pdpt.add(2) = pd2_pa | 0x03;
        *pdpt.add(3) = pd3_pa | 0x03;

        for gi in 0u64..4 {
            let pd = (pd0_pa + gi * boot_alloc::PAGE_SIZE) as *mut u64;
            for i in 0u64..512 {
                *pd.add(i as usize) = ((gi * 512 + i) << 21) | 0x83;
            }
        }

        if fb_base_for_pt >= 0x1_0000_0000 {
            let fb_end = fb_info
                .and_then(|fb| fb.base.checked_add(fb.size_bytes))
                .unwrap_or(0);
            if fb_end <= fb_base_for_pt || (fb_end - 1) >> 30 != fb_base_for_pt >> 30 {
                log(
                    st,
                    "[UEFI] GOP aperture crosses 1GiB boundary; using VGA fallback\r\n",
                );
                fb_info = None;
            } else {
                let pdpt_idx = (fb_base_for_pt >> 30) as usize;
                if pdpt_idx >= 512 {
                    log(st, "[UEFI] GOP aperture outside supported identity map; using VGA fallback\r\n");
                    fb_info = None;
                } else {
                    let pd_extra =
                        allocate_identity_pages(st, bs, "allocate framebuffer page table", 1);
                    core::ptr::write_bytes(pd_extra as *mut u8, 0, 4096);
                    let base_idx = pdpt_idx as u64 * 512;
                    let pd = pd_extra as *mut u64;
                    for i in 0u64..512 {
                        *pd.add(i as usize) = ((base_idx + i) << 21) | 0x83;
                    }
                    *pdpt.add(pdpt_idx) = pd_extra | 0x03;
                    log(st, "[UEFI] PT extended for FB above 4GB, pdpt[");
                    log_hex64(st, pdpt_idx as u64);
                    log(st, "]\r\n");
                }
            }
        }

        install_jump_trampoline(trampoline, pml4, stack_top, entry, boot_info_addr);
    }

    log(st, "[UEFI] preparing ExitBootServices\r\n");

    let mut map_sz: usize = 0;
    let mut map_key: usize = 0;
    let mut dsz: usize = 0;
    let mut dver: u32 = 0;

    let probe = unsafe {
        (bs.get_memory_map)(
            &mut map_sz,
            core::ptr::null_mut(),
            &mut map_key,
            &mut dsz,
            &mut dver,
        )
    };
    if !probe.is_error() || map_sz == 0 || dsz < core::mem::size_of::<efi::MemoryDescriptor>() {
        die(st, "UEFI memory map size query invalid", Status::LOAD_ERROR);
    }
    map_sz = map_sz
        .checked_add(dsz.checked_mul(32).unwrap_or(usize::MAX))
        .unwrap_or(usize::MAX);
    if map_sz == usize::MAX {
        die(st, "UEFI memory map size overflow", Status::LOAD_ERROR);
    }

    let mut mbuf: *mut core::ffi::c_void = core::ptr::null_mut();
    let r = unsafe { (bs.allocate_pool)(MEM_LOADER_DATA, map_sz, &mut mbuf) };
    if r.is_error() {
        die(st, "allocate memory map buffer failed", r);
    }

    let mut map_capacity = map_sz;
    let mut exited = false;
    let mut exit_attempts = 0usize;
    for attempt in 0..4 {
        exit_attempts = attempt + 1;
        let mut used = map_capacity;
        let r = unsafe {
            (bs.get_memory_map)(
                &mut used,
                mbuf as *mut efi::MemoryDescriptor,
                &mut map_key,
                &mut dsz,
                &mut dver,
            )
        };
        if r.is_error() {
            if r == Status::BUFFER_TOO_SMALL {
                // The pool resize changes the map, so the next loop iteration
                // always takes a fresh key before ExitBootServices.
                unsafe { (bs.free_pool)(mbuf) };
                map_sz = used
                    .checked_add(dsz.saturating_mul(32))
                    .unwrap_or(usize::MAX);
                if map_sz == usize::MAX {
                    die(st, "UEFI memory map resize overflow", Status::LOAD_ERROR);
                }
                let alloc = unsafe { (bs.allocate_pool)(MEM_LOADER_DATA, map_sz, &mut mbuf) };
                if alloc.is_error() {
                    die(st, "resize UEFI memory map buffer failed", alloc);
                }
                map_capacity = map_sz;
                continue;
            }
            die(st, "get memory map failed", r);
        }
        if dsz < core::mem::size_of::<efi::MemoryDescriptor>() || used % dsz != 0 {
            die(
                st,
                "UEFI memory map descriptor layout invalid",
                Status::LOAD_ERROR,
            );
        }
        let count = used / dsz;
        if count > E820_LIMIT as usize {
            die(
                st,
                "UEFI memory map exceeds boot-info capacity",
                Status::LOAD_ERROR,
            );
        }
        let e820 = (boot_info_addr as usize + BOOT_INFO_MAP_ENTRIES_OFFSET) as *mut E820Entry;
        let mut cnt = 0usize;
        for i in 0..count {
            let d = unsafe { &*((mbuf as usize + i * dsz) as *const efi::MemoryDescriptor) };
            let Some(length) = d.number_of_pages.checked_mul(4096) else {
                die(st, "UEFI descriptor size overflow", Status::LOAD_ERROR);
            };
            if d.physical_start.checked_add(length).is_none() {
                die(st, "UEFI descriptor range overflow", Status::LOAD_ERROR);
            }
            // LoaderData includes the live page tables, trampoline, stack,
            // BootInfo and this map. Keep all LoaderData unavailable to PMM
            // after ExitBootServices; firmware-owned BootServices/Conventional
            // memory becomes reclaimable only after a successful exit.
            let entry_type = boot_alloc::efi_memory_type_to_e820(d.r#type);
            unsafe {
                let e = &mut *e820.add(cnt);
                e.base = d.physical_start;
                e.length = length;
                e.entry_type = entry_type;
                e.acpi_attrs = 1;
            }
            cnt += 1;
        }
        unsafe {
            let boot_info = &mut *(boot_info_addr as *mut BootInfo);
            boot_info.memory_map = e820 as *const E820Entry;
            boot_info.memory_map_count = cnt as u64;
            boot_info.framebuffer = fb_info.unwrap_or(FramebufferInfo {
                base: 0,
                width: 0,
                height: 0,
                stride: 0,
                pixel_format: 0,
                size_bytes: 0,
            });
            boot_info.boot_driver = BootDriverInfo {
                base: boot_driver_base,
                length: boot_driver_len,
            };
            boot_info.rsdp_address = rsdp_address;
            boot_info.kernel_stack_base = stack_base;
            boot_info.kernel_stack_top = stack_top;
        }
        // Do not call any Boot Service between this map/key and the exit call.
        let exit_status = unsafe { (bs.exit_boot_services)(image, map_key) };
        if !exit_status.is_error() {
            exited = true;
            break;
        }
        if attempt == 3 {
            die(st, "ExitBootServices retry limit reached", exit_status);
        }
        // A stale map key is normal if firmware updated the map. Next loop
        // obtains a fresh map and translates it again before retrying.
    }
    if !exited {
        die(st, "ExitBootServices did not complete", Status::LOAD_ERROR);
    }

    serial_write(b"[UEFI] ExitBootServices succeeded attempts=");
    serial_hex64(exit_attempts as u64);
    serial_write(b"\r\n");

    serial_write(b"[UEFI] Jumping to kernel _start via low trampoline\r\n");

    unsafe {
        core::arch::asm!(
            "jmp {trampoline}",
            trampoline = in(reg) trampoline,
            options(noreturn),
        );
    }
}

unsafe fn find_acpi_rsdp(st: *mut efi::SystemTable) -> u64 {
    if st.is_null() {
        return 0;
    }
    let table = unsafe { &*st };
    if table.number_of_table_entries > 256 || table.configuration_table.is_null() {
        return 0;
    }
    let entries = unsafe {
        core::slice::from_raw_parts(table.configuration_table, table.number_of_table_entries)
    };
    for entry in entries {
        if entry.vendor_guid == system::ACPI_20_TABLE_GUID
            || entry.vendor_guid == system::ACPI_10_TABLE_GUID
        {
            return entry.vendor_table as u64;
        }
    }
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe {
            core::arch::asm!("hlt");
        }
    }
}
