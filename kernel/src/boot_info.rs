// Typed BootInfo passed from bootloader to kernel _start via RDI (System V ABI)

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
    pub pixel_format: u32, // UEFI GOP: 0 = RGBX, 1 = BGRX; other formats are unsupported
    pub size_bytes: u64,   // firmware-reported framebuffer aperture length
}

impl FramebufferInfo {
    pub const fn empty() -> Self {
        Self {
            base: 0,
            width: 0,
            height: 0,
            stride: 0,
            pixel_format: 0,
            size_bytes: 0,
        }
    }

    #[inline]
    pub fn is_gop(&self) -> bool {
        self.base > 0x0010_0000
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BootDriverInfo {
    pub base: u64,
    pub length: u64,
}

impl BootDriverInfo {
    pub const fn empty() -> Self {
        Self { base: 0, length: 0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BootInfo {
    pub memory_map: *const E820Entry,
    pub memory_map_count: u64,
    pub framebuffer: FramebufferInfo,
    pub boot_driver: BootDriverInfo,
    /// Physical RSDP address supplied by UEFI configuration tables; zero on BIOS.
    pub rsdp_address: u64,
    /// Physical bootstrap stack range selected by the loader and reserved from PMM.
    pub kernel_stack_base: u64,
    pub kernel_stack_top: u64,
}

// Compile-time ABI assertions to ensure matching size and alignment with Assembly/UEFI loader
const _: () = {
    assert!(core::mem::size_of::<E820Entry>() == 24);
    assert!(core::mem::size_of::<FramebufferInfo>() == 32);
    assert!(core::mem::size_of::<BootDriverInfo>() == 16);
    assert!(core::mem::size_of::<BootInfo>() == 88);
    assert!(core::mem::size_of::<BootInfo>() + 512 * core::mem::size_of::<E820Entry>() <= 4 * 4096);
};
