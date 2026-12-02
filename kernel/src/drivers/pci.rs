use crate::port::{inl, outl};

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;
const INVALID_VENDOR: u16 = 0xFFFF;

// PCI Class Codes
const CLASS_MASS_STORAGE: u8 = 0x01;
const CLASS_SERIAL_BUS: u8 = 0x0C;

// PCI Subclass Codes
const SUBCLASS_SATA: u8 = 0x06;
const SUBCLASS_USB: u8 = 0x03;

// PCI Programming Interface Codes
const PROGIF_AHCI: u8 = 0x01;
const PROGIF_XHCI: u8 = 0x30;

#[derive(Clone, Copy, Debug)]
pub struct XhciController {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub mmio_base: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct AhciController {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub abar: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct PciLocation {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct ScanSummary {
    pub devices: u16,
    pub xhci: Option<XhciController>,
    pub ahci: Option<AhciController>,
    pub virtio_gpu: Option<PciLocation>,
}

#[derive(Clone, Copy)]
struct PciFunction {
    bus: u8,
    device: u8,
    function: u8,
    vendor_id: u16,
    device_id: u16,
    class_code: u8,
    subclass: u8,
    prog_if: u8,
}

pub fn scan() -> ScanSummary {
    let mut devices = 0u16;
    let mut xhci = None;
    let mut ahci = None;
    let mut virtio_gpu = None;

    for bus in 0u16..=255 {
        for device in 0u8..32 {
            let vendor = read_vendor(bus as u8, device, 0);
            if vendor == INVALID_VENDOR {
                continue;
            }

            let header_type = read_u8(bus as u8, device, 0, 0x0E);
            let functions = if header_type & 0x80 != 0 { 8 } else { 1 };

            for function in 0u8..functions {
                let vendor = read_vendor(bus as u8, device, function);
                if vendor == INVALID_VENDOR {
                    continue;
                }

                devices = devices.saturating_add(1);
                let func = read_function(bus as u8, device, function, vendor);

                // Modern VirtIO-GPU PCI transport (VirtIO 1.x device ID).
                if virtio_gpu.is_none() && func.vendor_id == 0x1AF4 && func.device_id == 0x1050 {
                    virtio_gpu = Some(PciLocation {
                        bus: func.bus,
                        device: func.device,
                        function: func.function,
                    });
                }

                // xHCI USB Controller
                if xhci.is_none()
                    && func.class_code == CLASS_SERIAL_BUS
                    && func.subclass == SUBCLASS_USB
                    && func.prog_if == PROGIF_XHCI
                {
                    xhci = Some(XhciController {
                        bus: func.bus,
                        device: func.device,
                        function: func.function,
                        vendor_id: func.vendor_id,
                        device_id: func.device_id,
                        mmio_base: read_bar_mmio_base(func.bus, func.device, func.function, 0),
                    });
                }

                // AHCI SATA Controller (Class 0x01, Subclass 0x06, ProgIF 0x01)
                if ahci.is_none()
                    && func.class_code == CLASS_MASS_STORAGE
                    && func.subclass == SUBCLASS_SATA
                    && func.prog_if == PROGIF_AHCI
                {
                    // BAR 5 is ABAR (AHCI Base Address Register)
                    let abar = read_bar_mmio_base(func.bus, func.device, func.function, 5);
                    ahci = Some(AhciController {
                        bus: func.bus,
                        device: func.device,
                        function: func.function,
                        vendor_id: func.vendor_id,
                        device_id: func.device_id,
                        abar,
                    });
                }
            }
        }
    }

    ScanSummary {
        devices,
        xhci,
        ahci,
        virtio_gpu,
    }
}

/// Enable PCI Memory Space (bit 1) and Bus Mastering (bit 2)
pub fn enable_bus_mastering(bus: u8, device: u8, function: u8) {
    let cmd = read_u16(bus, device, function, 0x04);
    write_u16(bus, device, function, 0x04, cmd | 0x0006);
}

fn read_function(bus: u8, device: u8, function: u8, vendor_id: u16) -> PciFunction {
    let reg0 = read_u32(bus, device, function, 0x00);
    let reg2 = read_u32(bus, device, function, 0x08);

    PciFunction {
        bus,
        device,
        function,
        vendor_id,
        device_id: (reg0 >> 16) as u16,
        class_code: (reg2 >> 24) as u8,
        subclass: (reg2 >> 16) as u8,
        prog_if: (reg2 >> 8) as u8,
    }
}

pub fn read_bar_mmio_base(bus: u8, device: u8, function: u8, bar_index: u8) -> u64 {
    let offset = 0x10 + (bar_index * 4);
    let low = read_u32(bus, device, function, offset);

    if low & 0x1 != 0 {
        return 0; // I/O Space BAR, not MMIO
    }

    let base_low = (low & 0xFFFF_FFF0) as u64;
    let bar_type = (low >> 1) & 0x3;

    if bar_type == 0x2 {
        // 64-bit BAR
        let high = read_u32(bus, device, function, offset + 4) as u64;
        (high << 32) | base_low
    } else {
        base_low
    }
}

fn read_vendor(bus: u8, device: u8, function: u8) -> u16 {
    read_u32(bus, device, function, 0x00) as u16
}

pub fn read_u8(bus: u8, device: u8, function: u8, offset: u8) -> u8 {
    let value = read_u32(bus, device, function, offset & !0x3);
    ((value >> ((offset & 0x3) * 8)) & 0xFF) as u8
}

pub fn read_u16(bus: u8, device: u8, function: u8, offset: u8) -> u16 {
    let val32 = read_u32(bus, device, function, offset & !0x3);
    ((val32 >> ((offset & 0x2) * 8)) & 0xFFFF) as u16
}

pub fn write_u16(bus: u8, device: u8, function: u8, offset: u8, val: u16) {
    let aligned_offset = offset & !0x3;
    let shift = (offset & 0x2) * 8;
    let old_val = read_u32(bus, device, function, aligned_offset);
    let new_val = (old_val & !(0xFFFF << shift)) | ((val as u32) << shift);
    write_u32(bus, device, function, aligned_offset, new_val);
}

pub fn write_u32(bus: u8, device: u8, function: u8, offset: u8, val: u32) {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | ((offset as u32) & 0xFC);

    unsafe {
        outl(CONFIG_ADDRESS, address);
        outl(CONFIG_DATA, val);
    }
}

pub fn read_u32(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | ((offset as u32) & 0xFC);

    unsafe {
        outl(CONFIG_ADDRESS, address);
        inl(CONFIG_DATA)
    }
}
