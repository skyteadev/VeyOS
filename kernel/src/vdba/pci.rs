//! VDBA PCI / PCIe Subsystem.
//!
//! Provides configuration space I/O, device scanning, BAR decoding (I/O, 32-bit/64-bit MMIO),
//! capability parsing (MSI, MSI-X, PCIe, Power Management), and VDBA DeviceRegistry integration.

use crate::heap::IrqSpinlock;
use crate::port::{inb, inl, inw, outb, outl, outw};
use crate::vdba::device::{DeviceClass, DeviceLocation, DeviceMetadata};
use crate::vdba::error::VdbaResult;
use crate::vdba::registry::{allocate_device_id, register_device};

pub const CONFIG_ADDRESS: u16 = 0xCF8;
pub const CONFIG_DATA: u16 = 0xCFC;
pub const INVALID_VENDOR: u16 = 0xFFFF;
pub const MAX_PCI_DEVICES: usize = 64;
pub const MAX_CAPABILITIES: usize = 16;
pub const MAX_CAPABILITY_HOPS: usize = 48;

// Standard PCI Configuration Space Offsets
pub const PCI_REG_VENDOR_ID: u8 = 0x00;
pub const PCI_REG_DEVICE_ID: u8 = 0x02;
pub const PCI_REG_COMMAND: u8 = 0x04;
pub const PCI_REG_STATUS: u8 = 0x06;
pub const PCI_REG_REVISION_ID: u8 = 0x08;
pub const PCI_REG_PROG_IF: u8 = 0x09;
pub const PCI_REG_SUBCLASS: u8 = 0x0A;
pub const PCI_REG_CLASS_CODE: u8 = 0x0B;
pub const PCI_REG_HEADER_TYPE: u8 = 0x0E;
pub const PCI_REG_BAR0: u8 = 0x10;
pub const PCI_REG_CAPABILITIES_PTR: u8 = 0x34;
pub const PCI_REG_INTERRUPT_LINE: u8 = 0x3C;
pub const PCI_REG_INTERRUPT_PIN: u8 = 0x3D;

// PCI Status Register Flags
pub const PCI_STATUS_CAP_LIST: u16 = 1 << 4;

// PCI Command Register Flags
pub const PCI_CMD_IO_SPACE: u16 = 1 << 0;
pub const PCI_CMD_MEMORY_SPACE: u16 = 1 << 1;
pub const PCI_CMD_BUS_MASTER: u16 = 1 << 2;
pub const PCI_CMD_INTERRUPT_DISABLE: u16 = 1 << 10;

// Standard PCI Capability IDs
pub const PCI_CAP_ID_POWER_MGMT: u8 = 0x01;
pub const PCI_CAP_ID_MSI: u8 = 0x05;
pub const PCI_CAP_ID_PCIE: u8 = 0x10;
pub const PCI_CAP_ID_MSIX: u8 = 0x11;

/// Represents a validated PCI / PCIe hardware address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PciAddress {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl PciAddress {
    /// Create and validate a new PciAddress.
    pub const fn new(bus: u8, device: u8, function: u8) -> Option<Self> {
        if device > 31 || function > 7 {
            None
        } else {
            Some(Self {
                bus,
                device,
                function,
            })
        }
    }

    /// Construct a PciAddress without bounds checking.
    pub const fn new_unchecked(bus: u8, device: u8, function: u8) -> Self {
        Self {
            bus,
            device,
            function,
        }
    }

    /// Calculate the 32-bit configuration space port address for a given register offset.
    #[inline]
    pub const fn config_address(&self, offset: u8) -> u32 {
        0x8000_0000u32
            | ((self.bus as u32) << 16)
            | ((self.device as u32) << 11)
            | ((self.function as u32) << 8)
            | ((offset as u32) & 0xFC)
    }
}

/// Decoded Base Address Register (BAR) representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PciBar {
    Io {
        port: u16,
        size: u32,
    },
    Memory32 {
        base: u32,
        size: u32,
        prefetchable: bool,
    },
    Memory64 {
        base: u64,
        size: u64,
        prefetchable: bool,
    },
}

impl PciBar {
    /// Return the starting physical address (or I/O port).
    pub const fn base_address(&self) -> u64 {
        match *self {
            Self::Io { port, .. } => port as u64,
            Self::Memory32 { base, .. } => base as u64,
            Self::Memory64 { base, .. } => base,
        }
    }

    /// Return the size in bytes of the BAR mapping.
    pub const fn size(&self) -> u64 {
        match *self {
            Self::Io { size, .. } => size as u64,
            Self::Memory32 { size, .. } => size as u64,
            Self::Memory64 { size, .. } => size,
        }
    }

    /// Return true if this BAR describes an MMIO region.
    pub const fn is_mmio(&self) -> bool {
        matches!(self, Self::Memory32 { .. } | Self::Memory64 { .. })
    }
}

/// Decoded PCI Capability descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PciCapability {
    PowerManagement {
        offset: u8,
    },
    Msi {
        offset: u8,
        is_64bit: bool,
        multiple_msg_capable: u8,
        enable: bool,
    },
    PciExpress {
        offset: u8,
        device_type: u8,
    },
    Msix {
        offset: u8,
        table_size: u16,
        table_bir: u8,
        table_offset: u32,
        enable: bool,
    },
    Other {
        id: u8,
        offset: u8,
    },
}

/// Rich descriptor representing an enumerated PCI/PCIe device function.
#[derive(Debug, Clone, Copy)]
pub struct PciDevice {
    pub address: PciAddress,
    pub vendor_id: u16,
    pub device_id: u16,
    pub command: u16,
    pub status: u16,
    pub revision_id: u8,
    pub prog_if: u8,
    pub subclass: u8,
    pub class_code: u8,
    pub header_type: u8,
    pub subsystem_vendor: u16,
    pub subsystem_id: u16,
    pub interrupt_line: u8,
    pub interrupt_pin: u8,
    pub bars: [Option<PciBar>; 6],
    pub capabilities: [Option<PciCapability>; MAX_CAPABILITIES],
    pub capability_count: usize,
}

impl PciDevice {
    /// Return the VDBA DeviceClass corresponding to this PCI device's class code.
    pub fn device_class(&self) -> DeviceClass {
        pci_class_to_device_class(self.class_code, self.subclass)
    }

    /// Enable Bus Mastering (DMA) and Memory Space access in the command register.
    pub fn enable_bus_mastering(&self) {
        let cmd = read_u16(self.address, PCI_REG_COMMAND);
        write_u16(
            self.address,
            PCI_REG_COMMAND,
            cmd | PCI_CMD_BUS_MASTER | PCI_CMD_MEMORY_SPACE,
        );
    }

    /// Enable I/O Space access in the command register.
    pub fn enable_io_space(&self) {
        let cmd = read_u16(self.address, PCI_REG_COMMAND);
        write_u16(self.address, PCI_REG_COMMAND, cmd | PCI_CMD_IO_SPACE);
    }

    /// Return the first MMIO BAR (useful for AHCI/xHCI/Intel GPU discovery).
    pub fn find_first_mmio_bar(&self) -> Option<PciBar> {
        for bar in self.bars.iter().flatten() {
            if bar.is_mmio() {
                return Some(*bar);
            }
        }
        None
    }
}

// -----------------------------------------------------------------------------
// PCI Configuration Space I/O Primitives (Type 1 mechanism)
// -----------------------------------------------------------------------------

static PCI_CONFIG_LOCK: IrqSpinlock = IrqSpinlock::new();

/// Read a 32-bit dword from PCI configuration space.
pub fn read_u32(addr: PciAddress, offset: u8) -> u32 {
    let port_addr = addr.config_address(offset);
    let rflags = PCI_CONFIG_LOCK.lock();
    let val = unsafe {
        outl(CONFIG_ADDRESS, port_addr);
        inl(CONFIG_DATA)
    };
    PCI_CONFIG_LOCK.unlock(rflags);
    val
}

/// Write a 32-bit dword to PCI configuration space.
pub fn write_u32(addr: PciAddress, offset: u8, val: u32) {
    let port_addr = addr.config_address(offset);
    let rflags = PCI_CONFIG_LOCK.lock();
    unsafe {
        outl(CONFIG_ADDRESS, port_addr);
        outl(CONFIG_DATA, val);
    }
    PCI_CONFIG_LOCK.unlock(rflags);
}

/// Read a 16-bit word from PCI configuration space.
pub fn read_u16(addr: PciAddress, offset: u8) -> u16 {
    let port_addr = addr.config_address(offset);
    let rflags = PCI_CONFIG_LOCK.lock();
    let val = unsafe {
        outl(CONFIG_ADDRESS, port_addr);
        inw(CONFIG_DATA + (offset as u16 & 0x02))
    };
    PCI_CONFIG_LOCK.unlock(rflags);
    val
}

/// Write a 16-bit word to PCI configuration space.
pub fn write_u16(addr: PciAddress, offset: u8, val: u16) {
    let port_addr = addr.config_address(offset);
    let rflags = PCI_CONFIG_LOCK.lock();
    unsafe {
        outl(CONFIG_ADDRESS, port_addr);
        outw(CONFIG_DATA + (offset as u16 & 0x02), val);
    }
    PCI_CONFIG_LOCK.unlock(rflags);
}

/// Read an 8-bit byte from PCI configuration space.
pub fn read_u8(addr: PciAddress, offset: u8) -> u8 {
    let port_addr = addr.config_address(offset);
    let rflags = PCI_CONFIG_LOCK.lock();
    let val = unsafe {
        outl(CONFIG_ADDRESS, port_addr);
        inb(CONFIG_DATA + (offset as u16 & 0x03))
    };
    PCI_CONFIG_LOCK.unlock(rflags);
    val
}

/// Write an 8-bit byte to PCI configuration space.
pub fn write_u8(addr: PciAddress, offset: u8, val: u8) {
    let port_addr = addr.config_address(offset);
    let rflags = PCI_CONFIG_LOCK.lock();
    unsafe {
        outl(CONFIG_ADDRESS, port_addr);
        outb(CONFIG_DATA + (offset as u16 & 0x03), val);
    }
    PCI_CONFIG_LOCK.unlock(rflags);
}

// -----------------------------------------------------------------------------
// BAR & Capabilities Decoding
// -----------------------------------------------------------------------------

/// Pure helper: decode the size in bytes of an I/O BAR from its raw probe mask.
///
/// Under the PCI Specification (Section 6.2.5.1):
/// - Bit 0 is hardwired to 1 (I/O space indicator).
/// - Bit 1 is reserved and hardwired to 0.
/// - On x86 systems, I/O space is 16-bit (up to 64KB). Devices return 0 or 1 in upper bits.
/// - Sizing mask is obtained by reading the programmable bits (bits 2..15 for 16-bit I/O).
pub const fn decode_io_bar_size(raw_mask: u32) -> u32 {
    let io_mask = (raw_mask as u16) & 0xFFFC;
    if io_mask == 0 {
        return 0;
    }
    let size = (!(io_mask)).wrapping_add(1) as u32;
    if size.is_power_of_two() {
        size
    } else {
        0
    }
}

/// Pure helper: decode the size in bytes of a 32-bit MMIO BAR from its raw probe mask.
///
/// Under the PCI Specification:
/// - Bit 0 is hardwired to 0 (Memory space).
/// - Bits 1..2 encode memory type (0 = 32-bit, 2 = 64-bit).
/// - Bit 3 is prefetchable.
/// - Bits 4..31 encode the base address alignment mask.
pub const fn decode_mem32_bar_size(raw_mask: u32) -> u32 {
    let mem_mask = raw_mask & 0xFFFF_FFF0;
    if mem_mask == 0 {
        return 0;
    }
    let size = (!mem_mask).wrapping_add(1);
    if size.is_power_of_two() {
        size
    } else {
        0
    }
}

/// Pure helper: decode the size in bytes of a 64-bit MMIO BAR from low and high probe masks.
pub const fn decode_mem64_bar_size(mask_low: u32, mask_high: u32) -> u64 {
    let mem_mask_low = (mask_low & 0xFFFF_FFF0) as u64;
    let full_mask = ((mask_high as u64) << 32) | mem_mask_low;
    if full_mask == 0 {
        return 0;
    }
    let size = (!full_mask).wrapping_add(1);
    if size.is_power_of_two() {
        size
    } else {
        0
    }
}

/// Probe the size of an I/O BAR safely without corrupting device state.
///
/// PCI Spec requirement: disable I/O and Memory decoding in Command register during sizing.
fn probe_bar_size_io(addr: PciAddress, offset: u8, orig_val: u32, class_code: u8) -> u32 {
    let orig_cmd = read_u16(addr, PCI_REG_COMMAND);
    if class_code != 0x03 {
        write_u16(
            addr,
            PCI_REG_COMMAND,
            orig_cmd & !(PCI_CMD_IO_SPACE | PCI_CMD_MEMORY_SPACE),
        );
    }

    write_u32(addr, offset, 0xFFFF_FFFF);
    let raw_mask = read_u32(addr, offset);
    write_u32(addr, offset, orig_val);

    if class_code != 0x03 {
        write_u16(addr, PCI_REG_COMMAND, orig_cmd);
    }
    decode_io_bar_size(raw_mask)
}

/// Probe the size of a 32-bit MMIO BAR safely without corrupting device state.
///
/// PCI Spec requirement: disable I/O and Memory decoding in Command register during sizing.
fn probe_bar_size_mem32(addr: PciAddress, offset: u8, orig_val: u32, class_code: u8) -> u32 {
    let orig_cmd = read_u16(addr, PCI_REG_COMMAND);
    if class_code != 0x03 {
        write_u16(
            addr,
            PCI_REG_COMMAND,
            orig_cmd & !(PCI_CMD_IO_SPACE | PCI_CMD_MEMORY_SPACE),
        );
    }

    write_u32(addr, offset, 0xFFFF_FFFF);
    let raw_mask = read_u32(addr, offset);
    write_u32(addr, offset, orig_val);

    if class_code != 0x03 {
        write_u16(addr, PCI_REG_COMMAND, orig_cmd);
    }
    decode_mem32_bar_size(raw_mask)
}

/// Probe the size of a 64-bit MMIO BAR safely without corrupting device state.
///
/// PCI Spec requirement: disable I/O and Memory decoding in Command register during sizing.
fn probe_bar_size_mem64(
    addr: PciAddress,
    offset: u8,
    orig_low: u32,
    orig_high: u32,
    class_code: u8,
) -> u64 {
    let orig_cmd = read_u16(addr, PCI_REG_COMMAND);
    if class_code != 0x03 {
        write_u16(
            addr,
            PCI_REG_COMMAND,
            orig_cmd & !(PCI_CMD_IO_SPACE | PCI_CMD_MEMORY_SPACE),
        );
    }

    write_u32(addr, offset, 0xFFFF_FFFF);
    write_u32(addr, offset + 4, 0xFFFF_FFFF);

    let mask_low = read_u32(addr, offset);
    let mask_high = read_u32(addr, offset + 4);

    write_u32(addr, offset, orig_low);
    write_u32(addr, offset + 4, orig_high);

    if class_code != 0x03 {
        write_u16(addr, PCI_REG_COMMAND, orig_cmd);
    }
    decode_mem64_bar_size(mask_low, mask_high)
}

/// Decode all 6 Base Address Registers for a standard Header Type 0 endpoint.
pub fn read_bars(addr: PciAddress, class_code: u8) -> [Option<PciBar>; 6] {
    let mut bars = [None; 6];
    let mut i = 0usize;

    while i < 6 {
        let offset = PCI_REG_BAR0 + (i as u8 * 4);
        let bar_low = read_u32(addr, offset);

        if bar_low == 0 || bar_low == 0xFFFF_FFFF {
            i += 1;
            continue;
        }

        if (bar_low & 0x01) != 0 {
            // I/O Space BAR
            let port = (bar_low & 0xFFFC) as u16;
            let size = probe_bar_size_io(addr, offset, bar_low, class_code);
            bars[i] = Some(PciBar::Io { port, size });
            i += 1;
        } else {
            // Memory Space BAR
            let bar_type = (bar_low >> 1) & 0x03;
            let prefetchable = (bar_low & 0x08) != 0;

            if bar_type == 0x02 && i < 5 {
                // 64-bit MMIO BAR (consumes current slot and next slot)
                let bar_high = read_u32(addr, offset + 4);
                let base = ((bar_high as u64) << 32) | ((bar_low & 0xFFFF_FFF0) as u64);
                let size = probe_bar_size_mem64(addr, offset, bar_low, bar_high, class_code);
                bars[i] = Some(PciBar::Memory64 {
                    base,
                    size,
                    prefetchable,
                });
                i += 2; // Consume 2 slots
            } else {
                // 32-bit MMIO BAR
                let base = bar_low & 0xFFFF_FFF0;
                let size = probe_bar_size_mem32(addr, offset, bar_low, class_code);
                bars[i] = Some(PciBar::Memory32 {
                    base,
                    size,
                    prefetchable,
                });
                i += 1;
            }
        }
    }

    bars
}

/// Safely traverse and parse standard PCI capability list (preventing cycles and invalid offsets).
pub fn read_capabilities(
    addr: PciAddress,
    status: u16,
) -> ([Option<PciCapability>; MAX_CAPABILITIES], usize) {
    let mut caps = [None; MAX_CAPABILITIES];
    let mut count = 0usize;

    if (status & PCI_STATUS_CAP_LIST) == 0 {
        return (caps, count);
    }

    let mut cap_ptr = read_u8(addr, PCI_REG_CAPABILITIES_PTR) & 0xFC;
    let mut hops = 0usize;

    while cap_ptr >= 0x40 && hops < MAX_CAPABILITY_HOPS && count < MAX_CAPABILITIES {
        let cap_id = read_u8(addr, cap_ptr);
        let next_ptr = read_u8(addr, cap_ptr + 1) & 0xFC;

        let cap_desc = match cap_id {
            PCI_CAP_ID_POWER_MGMT => PciCapability::PowerManagement { offset: cap_ptr },
            PCI_CAP_ID_MSI => {
                let msg_ctrl = read_u16(addr, cap_ptr + 2);
                let is_64bit = (msg_ctrl & (1 << 7)) != 0;
                let multiple_msg_capable = ((msg_ctrl >> 1) & 0x07) as u8;
                let enable = (msg_ctrl & 1) != 0;
                PciCapability::Msi {
                    offset: cap_ptr,
                    is_64bit,
                    multiple_msg_capable,
                    enable,
                }
            }
            PCI_CAP_ID_PCIE => {
                let pcie_flags = read_u16(addr, cap_ptr + 2);
                let dev_type = ((pcie_flags >> 4) & 0x0F) as u8;
                PciCapability::PciExpress {
                    offset: cap_ptr,
                    device_type: dev_type,
                }
            }
            PCI_CAP_ID_MSIX => {
                let msg_ctrl = read_u16(addr, cap_ptr + 2);
                let table_size = (msg_ctrl & 0x07FF) + 1;
                let enable = (msg_ctrl & (1 << 15)) != 0;
                let table_reg = read_u32(addr, cap_ptr + 4);
                let table_bir = (table_reg & 0x07) as u8;
                let table_offset = table_reg & !0x07;
                PciCapability::Msix {
                    offset: cap_ptr,
                    table_size,
                    table_bir,
                    table_offset,
                    enable,
                }
            }
            other => PciCapability::Other {
                id: other,
                offset: cap_ptr,
            },
        };

        caps[count] = Some(cap_desc);
        count += 1;

        if next_ptr == 0 || next_ptr == cap_ptr {
            break;
        }
        cap_ptr = next_ptr;
        hops += 1;
    }

    (caps, count)
}

/// Map PCI Class & Subclass to VDBA DeviceClass.
pub const fn pci_class_to_device_class(class_code: u8, subclass: u8) -> DeviceClass {
    match class_code {
        0x01 => DeviceClass::Block, // Mass Storage Controller (SCSI, IDE, SATA/AHCI, NVMe)
        0x02 => DeviceClass::Network, // Network Controller (Ethernet, Wi-Fi)
        0x03 => DeviceClass::Display, // Display Controller (VGA, XGA, 3D, Intel iGPU)
        0x06 => DeviceClass::Bus,   // Bridge Device (Host/PCI, PCI/PCI, ISA)
        0x07 => DeviceClass::Serial, // Simple Communication Controller (Serial, UART)
        0x09 => DeviceClass::Input, // Input Device Controller (Keyboard, Mouse, Gameport)
        0x0C => match subclass {
            0x03 => DeviceClass::Usb, // Serial Bus Controller (USB UHCI/OHCI/EHCI/xHCI)
            _ => DeviceClass::Bus,
        },
        _ => DeviceClass::Unknown,
    }
}

// -----------------------------------------------------------------------------
// PCI Device Storage & Enumeration Engine
// -----------------------------------------------------------------------------

static mut DISCOVERED_DEVICES: [Option<PciDevice>; MAX_PCI_DEVICES] = [None; MAX_PCI_DEVICES];
static mut DISCOVERED_COUNT: usize = 0;

/// Enumerate all PCI buses (0..=255), devices (0..31), and functions (0..7).
pub fn enumerate_all_buses() -> usize {
    crate::serial_write(b"[VDBA:PCI] scanning PCI configuration space...\r\n");
    let mut found_count = 0usize;

    unsafe {
        DISCOVERED_COUNT = 0;
        for slot in DISCOVERED_DEVICES.iter_mut() {
            *slot = None;
        }
    }

    let host_bridge_htype = read_u8(PciAddress::new_unchecked(0, 0, 0), PCI_REG_HEADER_TYPE);
    let max_buses: u16 = if (host_bridge_htype & 0x80) != 0 {
        8
    } else {
        1
    };

    for bus in 0u16..max_buses {
        for device in 0u8..32 {
            let addr_fn0 = PciAddress::new_unchecked(bus as u8, device, 0);
            let vendor_id = read_u16(addr_fn0, PCI_REG_VENDOR_ID);

            if vendor_id == INVALID_VENDOR {
                continue;
            }

            let header_type = read_u8(addr_fn0, PCI_REG_HEADER_TYPE);
            let num_functions = if (header_type & 0x80) != 0 { 8 } else { 1 };

            for function in 0u8..num_functions {
                let addr = PciAddress::new_unchecked(bus as u8, device, function);
                let vendor = read_u16(addr, PCI_REG_VENDOR_ID);

                if vendor == INVALID_VENDOR {
                    continue;
                }

                let device_id = read_u16(addr, PCI_REG_DEVICE_ID);
                let command = read_u16(addr, PCI_REG_COMMAND);
                let status = read_u16(addr, PCI_REG_STATUS);
                let revision_id = read_u8(addr, PCI_REG_REVISION_ID);
                let prog_if = read_u8(addr, PCI_REG_PROG_IF);
                let subclass = read_u8(addr, PCI_REG_SUBCLASS);
                let class_code = read_u8(addr, PCI_REG_CLASS_CODE);
                let htype = read_u8(addr, PCI_REG_HEADER_TYPE) & 0x7F;

                let (subsystem_vendor, subsystem_id) = if htype == 0 {
                    (read_u16(addr, 0x2C), read_u16(addr, 0x2E))
                } else {
                    (0, 0)
                };

                let interrupt_line = read_u8(addr, PCI_REG_INTERRUPT_LINE);
                let interrupt_pin = read_u8(addr, PCI_REG_INTERRUPT_PIN);

                let bars = if htype == 0 && class_code != 0x06 {
                    read_bars(addr, class_code)
                } else {
                    [None; 6]
                };

                let (capabilities, capability_count) = read_capabilities(addr, status);

                let pci_dev = PciDevice {
                    address: addr,
                    vendor_id: vendor,
                    device_id,
                    command,
                    status,
                    revision_id,
                    prog_if,
                    subclass,
                    class_code,
                    header_type: htype,
                    subsystem_vendor,
                    subsystem_id,
                    interrupt_line,
                    interrupt_pin,
                    bars,
                    capabilities,
                    capability_count,
                };

                // Store in static discovered array
                unsafe {
                    if DISCOVERED_COUNT < MAX_PCI_DEVICES {
                        DISCOVERED_DEVICES[DISCOVERED_COUNT] = Some(pci_dev);
                        DISCOVERED_COUNT += 1;
                    }
                }
                found_count += 1;

                // Log concise discovery information
                log_discovered_device(&pci_dev);

                // Register into VDBA DeviceRegistry
                register_into_vdba(&pci_dev);
            }
        }
    }

    crate::serial_write(b"[VDBA] PCI enumeration complete: ");
    crate::serial_dec(found_count as u64);
    crate::serial_write(b" device(s)\r\n");

    found_count
}

/// Register an enumerated PCI device into VDBA DeviceRegistry.
fn register_into_vdba(dev: &PciDevice) {
    let dev_id = allocate_device_id();
    let class = dev.device_class();

    let mut name = [0u8; 32];
    let prefix = match class {
        DeviceClass::Block => b"pci_blk",
        DeviceClass::Network => b"pci_net",
        DeviceClass::Display => b"pci_gpu",
        DeviceClass::Usb => b"pci_usb",
        DeviceClass::Bus => b"pci_bus",
        _ => b"pci_dev",
    };

    name[..prefix.len()].copy_from_slice(prefix);
    let mut off = prefix.len();
    name[off] = b'_';
    off += 1;

    // Hex bus:dev.fn format: e.g. "pci_gpu_00_02_0"
    let hex_chars = b"0123456789abcdef";
    name[off] = hex_chars[(dev.address.bus as usize >> 4) & 0xF];
    name[off + 1] = hex_chars[dev.address.bus as usize & 0xF];
    name[off + 2] = b'_';
    name[off + 3] = hex_chars[(dev.address.device as usize >> 4) & 0xF];
    name[off + 4] = hex_chars[dev.address.device as usize & 0xF];
    name[off + 5] = b'_';
    name[off + 6] = hex_chars[dev.address.function as usize & 0x7];
    let name_len = off + 7;

    let meta = DeviceMetadata {
        id: dev_id,
        name,
        name_len,
        class,
        vendor_id: dev.vendor_id,
        device_id: dev.device_id,
        location: DeviceLocation::Pci {
            bus: dev.address.bus,
            dev: dev.address.device,
            func: dev.address.function,
        },
    };

    let _ = register_device(meta);
}

/// Concise, informative serial logger for detected PCI devices.
fn log_discovered_device(dev: &PciDevice) {
    crate::serial_write(b"[VDBA:PCI] ");
    crate::serial_hex8(dev.address.bus);
    crate::serial_write(b":");
    crate::serial_hex8(dev.address.device);
    crate::serial_write(b".");
    crate::serial_dec(dev.address.function as u64);
    crate::serial_write(b" vendor=");
    crate::serial_hex16(dev.vendor_id);
    crate::serial_write(b" device=");
    crate::serial_hex16(dev.device_id);
    crate::serial_write(b" class=");
    crate::serial_hex8(dev.class_code);
    crate::serial_write(b":");
    crate::serial_hex8(dev.subclass);
    crate::serial_write(b" (");
    crate::serial_write_str(dev.device_class().as_str());
    crate::serial_write(b")\r\n");

    for (idx, bar_opt) in dev.bars.iter().enumerate() {
        if let Some(bar) = bar_opt {
            crate::serial_write(b"           BAR");
            crate::serial_dec(idx as u64);
            crate::serial_write(b" ");
            match bar {
                PciBar::Io { port, size } => {
                    crate::serial_write(b"I/O port=");
                    crate::serial_hex16(*port);
                    crate::serial_write(b" size=");
                    crate::serial_hex32(*size);
                }
                PciBar::Memory32 {
                    base,
                    size,
                    prefetchable,
                } => {
                    crate::serial_write(b"MMIO32 base=");
                    crate::serial_hex32(*base);
                    crate::serial_write(b" size=");
                    crate::serial_hex32(*size);
                    if *prefetchable {
                        crate::serial_write(b" [prefetchable]");
                    }
                }
                PciBar::Memory64 {
                    base,
                    size,
                    prefetchable,
                } => {
                    crate::serial_write(b"MMIO64 base=");
                    crate::serial_hex64(*base);
                    crate::serial_write(b" size=");
                    crate::serial_hex64(*size);
                    if *prefetchable {
                        crate::serial_write(b" [prefetchable]");
                    }
                }
            }
            crate::serial_write(b"\r\n");
        }
    }

    for cap_opt in dev.capabilities[..dev.capability_count].iter().flatten() {
        match cap_opt {
            PciCapability::PowerManagement { offset } => {
                crate::serial_write(b"           Capability: Power Management @0x");
                crate::serial_hex8(*offset);
                crate::serial_write(b"\r\n");
            }
            PciCapability::Msi {
                offset, is_64bit, ..
            } => {
                crate::serial_write(b"           Capability: MSI @0x");
                crate::serial_hex8(*offset);
                if *is_64bit {
                    crate::serial_write(b" (64-bit)");
                }
                crate::serial_write(b"\r\n");
            }
            PciCapability::PciExpress {
                offset,
                device_type,
            } => {
                crate::serial_write(b"           Capability: PCI Express @0x");
                crate::serial_hex8(*offset);
                crate::serial_write(b" type=");
                crate::serial_dec(*device_type as u64);
                crate::serial_write(b"\r\n");
            }
            PciCapability::Msix {
                offset, table_size, ..
            } => {
                crate::serial_write(b"           Capability: MSI-X @0x");
                crate::serial_hex8(*offset);
                crate::serial_write(b" table_size=");
                crate::serial_dec(*table_size as u64);
                crate::serial_write(b"\r\n");
            }
            _ => {}
        }
    }
}

// -----------------------------------------------------------------------------
// Public Query API
// -----------------------------------------------------------------------------

/// Initialize the PCI subsystem and enumerate all devices.
pub fn init() -> VdbaResult<()> {
    crate::serial_write(b"[VDBA] PCI subsystem init\r\n");
    run_pci_selftests();
    enumerate_all_buses();
    Ok(())
}

/// Return a slice view over all discovered PCI devices.
pub fn enumerate() -> &'static [PciDevice] {
    unsafe {
        let count = DISCOVERED_COUNT.min(MAX_PCI_DEVICES);
        core::slice::from_raw_parts(DISCOVERED_DEVICES.as_ptr() as *const PciDevice, count)
    }
}

/// Find a discovered PCI device by vendor ID and device ID.
pub fn find_by_vendor_device(vendor: u16, device: u16) -> Option<&'static PciDevice> {
    enumerate()
        .iter()
        .find(|dev| dev.vendor_id == vendor && dev.device_id == device)
}

/// Find the first discovered PCI device matching a class code and subclass.
pub fn find_by_class(class_code: u8, subclass: u8) -> Option<&'static PciDevice> {
    enumerate()
        .iter()
        .find(|dev| dev.class_code == class_code && dev.subclass == subclass)
}

// -----------------------------------------------------------------------------
// Pure, Hardware-Independent Self Tests
// -----------------------------------------------------------------------------

pub fn run_pci_selftests() {
    crate::serial_write(b"[VDBA:PCI] Running hardware-independent self-tests...\r\n");

    // 1. PciAddress validation
    assert!(PciAddress::new(0, 0, 0).is_some());
    assert!(PciAddress::new(255, 31, 7).is_some());
    assert!(PciAddress::new(0, 32, 0).is_none());
    assert!(PciAddress::new(0, 0, 8).is_none());

    // 2. Configuration address encoding
    let addr = PciAddress::new(1, 2, 3).unwrap();
    let cfg = addr.config_address(0x10);
    let expected = 0x8000_0000 | (1 << 16) | (2 << 11) | (3 << 8) | 0x10;
    if cfg != expected {
        panic!("PCI Self-Test Failed: config_address calculation mismatch");
    }

    // 3. BAR Classification & Slot Consumption
    let bar_io = PciBar::Io {
        port: 0xC000,
        size: 256,
    };
    if bar_io.is_mmio() || bar_io.base_address() != 0xC000 || bar_io.size() != 256 {
        panic!("PCI Self-Test Failed: Io BAR metadata mismatch");
    }

    let bar_mem32 = PciBar::Memory32 {
        base: 0xFEB0_0000,
        size: 0x10000,
        prefetchable: false,
    };
    if !bar_mem32.is_mmio()
        || bar_mem32.base_address() != 0xFEB0_0000
        || bar_mem32.size() != 0x10000
    {
        panic!("PCI Self-Test Failed: Memory32 BAR metadata mismatch");
    }

    let bar_mem64 = PciBar::Memory64 {
        base: 0x0000_0001_8000_0000,
        size: 0x1000_0000,
        prefetchable: true,
    };
    if !bar_mem64.is_mmio()
        || bar_mem64.base_address() != 0x0000_0001_8000_0000
        || bar_mem64.size() != 0x1000_0000
    {
        panic!("PCI Self-Test Failed: Memory64 BAR metadata mismatch");
    }

    // 4. BAR Size Decoding Edge-Case Verification
    // I/O BAR: 16 bytes (0x10), 64 bytes (0x40), 4 bytes (0x04), 256 bytes (0x100), 0/unimplemented
    assert_eq!(decode_io_bar_size(0xFFFF_FFF1), 16);
    assert_eq!(decode_io_bar_size(0xFFFF_FFC1), 64);
    assert_eq!(decode_io_bar_size(0x0000_FFF1), 16); // 16-bit device with top 16 bits zero
    assert_eq!(decode_io_bar_size(0xFFFF_FFFD), 4);
    assert_eq!(decode_io_bar_size(0xFFFF_FF01), 256);
    assert_eq!(decode_io_bar_size(0x0000_0000), 0);

    // Memory32 BAR: 4KB (0x1000), 64KB (0x10000), 16MB (0x1000000), 0/unimplemented
    assert_eq!(decode_mem32_bar_size(0xFFFF_F000), 0x1000);
    assert_eq!(decode_mem32_bar_size(0xFFFF_0000), 0x10000);
    assert_eq!(decode_mem32_bar_size(0xFF00_0008), 0x0100_0000);
    assert_eq!(decode_mem32_bar_size(0x0000_0000), 0);

    // Memory64 BAR: 32MB (0x2000000), 4GB (0x100000000), 0/unimplemented
    assert_eq!(decode_mem64_bar_size(0xFE00_0004, 0xFFFF_FFFF), 0x0200_0000);
    assert_eq!(
        decode_mem64_bar_size(0x0000_0004, 0xFFFF_FFFF),
        0x0001_0000_0000
    );
    assert_eq!(decode_mem64_bar_size(0x0000_0000, 0x0000_0000), 0);

    // 5. Class Code mapping
    if pci_class_to_device_class(0x01, 0x06) != DeviceClass::Block {
        panic!("PCI Self-Test Failed: AHCI class mapping mismatch");
    }
    if pci_class_to_device_class(0x03, 0x00) != DeviceClass::Display {
        panic!("PCI Self-Test Failed: GPU class mapping mismatch");
    }
    if pci_class_to_device_class(0x0C, 0x03) != DeviceClass::Usb {
        panic!("PCI Self-Test Failed: USB class mapping mismatch");
    }
    if pci_class_to_device_class(0x06, 0x00) != DeviceClass::Bus {
        panic!("PCI Self-Test Failed: Host bridge class mapping mismatch");
    }

    crate::serial_write(b"[VDBA:PCI] Self-tests passed successfully!\r\n");
}
