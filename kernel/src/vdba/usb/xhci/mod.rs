//! VDBA xHCI (Extensible Host Controller Interface) Subsystem Driver.
//!
//! Compliant with xHCI Specification Revision 1.2.
//! Supports PCI detection, controller lifecycle, ring buffers, device enumeration,
//! and HID Keyboard/Mouse interrupt transfers.

pub mod context;
pub mod registers;
pub mod ring;

use crate::heap::IrqSpinlock;
use crate::paging::PAGE_SIZE;
use crate::pmm;
use crate::vdba::device::{DeviceClass, DeviceLocation, DeviceMetadata};
use crate::vdba::error::{VdbaError, VdbaResult};
use crate::vdba::pci::PciAddress;
use crate::vdba::registry::{allocate_device_id, register_device};
use crate::vdba::usb::descriptor::{
    DeviceDescriptor, EndpointDescriptor, ParsedConfiguration, HID_PROTOCOL_KEYBOARD,
    HID_PROTOCOL_MOUSE, HID_SUBCLASS_BOOT, USB_CLASS_HID,
};
use crate::vdba::usb::device::{UsbSetupPacket, UsbSpeed};
use crate::vdba::usb::hid::keyboard::UsbKeyboardState;
use crate::vdba::usb::hid::mouse::UsbMouseState;
use crate::vdba::usb::xhci::context::{
    endpoint_index, get_context_ptr, EndpointContextBuilder, RawContext, SlotContextBuilder,
};
use crate::vdba::usb::xhci::registers::*;
use crate::vdba::usb::xhci::ring::*;
use core::sync::atomic::{compiler_fence, AtomicBool, Ordering};

pub const MAX_XHCI_SLOTS: usize = 16;
// HCSParams1 reports the controller's real root-port count (up to 255).
// Slot capacity is separately constrained by MaxSlotsEn.
pub const MAX_XHCI_PORTS: usize = u8::MAX as usize;

#[inline]
pub(super) fn root_port_scan_count(controller_ports: u8) -> usize {
    (controller_ports as usize).min(MAX_XHCI_PORTS)
}

#[cfg(test)]
mod port_bound_tests {
    use super::root_port_scan_count;
    #[test]
    fn scans_reported_port_count_including_platform_ports_beyond_sixteen() {
        assert_eq!(root_port_scan_count(18), 18);
        assert_eq!(root_port_scan_count(255), 255);
        assert_eq!(root_port_scan_count(0), 0);
    }
}

/// Hardware information snapshot for diagnostics and shell output.
#[derive(Debug, Clone, Copy)]
pub struct XhciInfo {
    pub mmio_base: u64,
    pub max_slots: u8,
    pub max_ports: u8,
    pub hci_version: u16,
    pub is_running: bool,
    pub keyboard_slot: Option<u8>,
    pub mouse_slot: Option<u8>,
}

/// Active state for an enumerated USB endpoint on a slot.
struct SlotEndpointState {
    trb_ring_phys: u64,
    trb_ring_virt: *mut Trb,
    buffer_phys: u64,
    buffer_virt: *mut u8,
    buffer_len: usize,
    ep_index: u8,
    cycle_state: bool,
    enqueue_idx: usize,
}

/// Active slot tracking.
#[allow(dead_code)]
struct ActiveSlot {
    slot_id: u8,
    port_id: u8,
    speed: UsbSpeed,
    dev_context_phys: u64,
    dev_context_virt: *mut RawContext,
    ep0_ring_phys: u64,
    ep0_ring_virt: *mut Trb,
    ep0_cycle: bool,
    ep0_enqueue: usize,
    max_packet_size0: u16,
    interrupt_ep: Option<SlotEndpointState>,
    is_keyboard: bool,
    is_mouse: bool,
}

pub struct XhciDriver {
    pub pci_address: PciAddress,
    pub mmio_base: u64,
    pub cap_len: usize,
    pub op_base: u64,
    pub db_base: u64,
    pub rt_base: u64,
    pub max_slots: u8,
    pub max_ports: u8,
    pub csz_64: bool,
    pub is_running: bool,

    // DMA Allocation Bases
    pub dcbaa_phys: u64,
    pub dcbaa_virt: *mut u64,
    pub cmd_ring_phys: u64,
    pub cmd_ring_virt: *mut Trb,
    pub cmd_cycle: bool,
    pub cmd_enqueue: usize,

    pub event_ring_phys: u64,
    pub event_ring_virt: *mut Trb,
    pub event_cycle: bool,
    pub event_dequeue: usize,
    pub erst_phys: u64,

    // Active slots
    slots: [Option<ActiveSlot>; MAX_XHCI_SLOTS],
    pub keyboard_state: UsbKeyboardState,
    pub mouse_state: UsbMouseState,
    pub keyboard_slot_id: Option<u8>,
    pub mouse_slot_id: Option<u8>,
}

static XHCI_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut XHCI_DRIVER: Option<XhciDriver> = None;
static XHCI_INITIALIZED: AtomicBool = AtomicBool::new(false);

#[inline]
unsafe fn ring_doorbell_raw(db_base: u64, target_slot: u8, target_ep: u32) {
    let ptr = (db_base + (target_slot as u64 * 4)) as *mut u32;
    core::ptr::write_volatile(ptr, target_ep);
}

fn submit_interrupt_trb(db_base: u64, slot_id: u8, ep: &mut SlotEndpointState) {
    let idx = ep.enqueue_idx;
    let cycle = ep.cycle_state;
    let trb_ptr = unsafe { ep.trb_ring_virt.add(idx) };

    let normal_trb = Trb::new(
        ep.buffer_phys,
        ep.buffer_len as u32,
        (TRB_TYPE_NORMAL << 10) | TRB_IOC | (cycle as u32),
    );
    unsafe {
        core::ptr::write_volatile(trb_ptr, normal_trb);
    }
    compiler_fence(Ordering::SeqCst);

    ep.enqueue_idx += 1;
    if ep.enqueue_idx == TRANSFER_RING_SIZE - 1 {
        let link = Trb::link(ep.trb_ring_phys, true, ep.cycle_state);
        unsafe {
            core::ptr::write_volatile(ep.trb_ring_virt.add(TRANSFER_RING_SIZE - 1), link);
        }
        compiler_fence(Ordering::SeqCst);
        ep.enqueue_idx = 0;
        ep.cycle_state = !ep.cycle_state;
    }

    // Ring endpoint doorbell
    unsafe {
        ring_doorbell_raw(db_base, slot_id, ep.ep_index as u32);
    }
}

#[allow(clippy::missing_safety_doc)]
impl XhciDriver {
    /// Read 32-bit register from Operational Space.
    #[inline]
    pub unsafe fn read_op32(&self, offset: u64) -> u32 {
        let ptr = (self.op_base + offset) as *const u32;
        core::ptr::read_volatile(ptr)
    }

    /// Write 32-bit register to Operational Space.
    #[inline]
    pub unsafe fn write_op32(&self, offset: u64, val: u32) {
        let ptr = (self.op_base + offset) as *mut u32;
        core::ptr::write_volatile(ptr, val);
    }

    /// Read 32-bit register from Runtime Space.
    #[inline]
    pub unsafe fn read_rt32(&self, offset: u64) -> u32 {
        let ptr = (self.rt_base + offset) as *const u32;
        core::ptr::read_volatile(ptr)
    }

    /// Write 32-bit register to Runtime Space.
    #[inline]
    pub unsafe fn write_rt32(&self, offset: u64, val: u32) {
        let ptr = (self.rt_base + offset) as *mut u32;
        core::ptr::write_volatile(ptr, val);
    }

    /// Write 64-bit register to Runtime Space.
    #[inline]
    pub unsafe fn write_rt64(&self, offset: u64, val: u64) {
        let ptr = (self.rt_base + offset) as *mut u64;
        core::ptr::write_volatile(ptr, val);
    }

    /// Ring Doorbell register.
    #[inline]
    pub unsafe fn ring_doorbell(&self, target_slot: u8, target_ep: u32) {
        ring_doorbell_raw(self.db_base, target_slot, target_ep);
    }

    /// Submit a command to the Command Ring and wait for its completion event.
    pub fn execute_command(&mut self, mut trb: Trb) -> VdbaResult<Trb> {
        let idx = self.cmd_enqueue;
        let trb_ptr = unsafe { self.cmd_ring_virt.add(idx) };
        let submitted_phys = self.cmd_ring_phys + (idx as u64 * core::mem::size_of::<Trb>() as u64);

        // Set cycle bit
        trb.control = (trb.control & !1) | (self.cmd_cycle as u32);
        unsafe {
            core::ptr::write_volatile(trb_ptr, trb);
        }
        compiler_fence(Ordering::SeqCst);

        self.cmd_enqueue += 1;
        if self.cmd_enqueue == CMD_RING_SIZE - 1 {
            // Update Link TRB
            let link = Trb::link(self.cmd_ring_phys, true, self.cmd_cycle);
            unsafe {
                core::ptr::write_volatile(self.cmd_ring_virt.add(CMD_RING_SIZE - 1), link);
            }
            compiler_fence(Ordering::SeqCst);
            self.cmd_enqueue = 0;
            self.cmd_cycle = !self.cmd_cycle;
        }

        // Ring Host Controller Doorbell (Slot 0, Target 0)
        unsafe {
            self.ring_doorbell(0, 0);
        }

        // Wait for Command Completion Event on Event Ring with bounded timeout
        for _ in 0..100_000 {
            if let Some(event) = self.check_event() {
                if event.trb_type() == TRB_TYPE_COMMAND_COMPLETION
                    && event.parameter == submitted_phys
                {
                    return Ok(event);
                }
            }
            let _ = crate::vdba::timer::sleep_us(10);
        }

        Err(VdbaError::Timeout)
    }

    /// Check if an event is waiting on the Event Ring.
    pub fn check_event(&mut self) -> Option<Trb> {
        let idx = self.event_dequeue;
        let event_ptr = unsafe { self.event_ring_virt.add(idx) };
        let event = unsafe { core::ptr::read_volatile(event_ptr) };

        if event.cycle_bit() == (self.event_cycle as u32) {
            self.event_dequeue += 1;
            if self.event_dequeue == EVENT_RING_SIZE {
                self.event_dequeue = 0;
                self.event_cycle = !self.event_cycle;
            }

            // Update ERDP in Interrupter 0
            let erdp = self.event_ring_phys + (idx as u64 * 16);
            unsafe {
                self.write_rt64(XHCI_RT_INTR0_BASE + XHCI_INTR_ERDP_LOW, erdp | ERDP_EHB);
            }

            Some(event)
        } else {
            None
        }
    }
}

/// Initialize the VDBA xHCI subsystem from PCI configuration space.
pub fn init() -> VdbaResult<()> {
    crate::serial_write(b"[VDBA:USB] Scanning for PCI xHCI host controllers...\r\n");

    let pci_dev = match crate::vdba::pci::find_by_class(0x0C, 0x03) {
        Some(dev) if dev.prog_if == 0x30 => dev,
        _ => {
            crate::serial_write(b"[VDBA:USB] No xHCI USB controller found on PCI bus.\r\n");
            return Ok(());
        }
    };

    crate::serial_write(b"[VDBA:USB] xHCI controller detected @ ");
    crate::serial_hex8(pci_dev.address.bus);
    crate::serial_write(b":");
    crate::serial_hex8(pci_dev.address.device);
    crate::serial_write(b".");
    crate::serial_hex8(pci_dev.address.function);
    crate::serial_write(b"\r\n");

    // Enable Bus Mastering (DMA) and Memory Space on the PCI device
    pci_dev.enable_bus_mastering();

    // Decode BAR0 MMIO physical address
    let bar0 = pci_dev.bars[0].ok_or(VdbaError::DeviceNotFound)?;
    if !bar0.is_mmio() {
        crate::serial_write(b"[VDBA:USB] xHCI BAR0 is not an MMIO BAR\r\n");
        return Err(VdbaError::InvalidParameter);
    }
    let mmio_phys = bar0.base_address();
    let mmio_len = usize::try_from(bar0.size()).map_err(|_| VdbaError::InvalidParameter)?;
    if mmio_phys == 0
        || mmio_len < 0x20
        || mmio_phys.checked_add(mmio_len as u64).is_none()
    {
        return Err(VdbaError::InvalidParameter);
    }

    crate::serial_write(b"[VDBA:USB] xHCI MMIO BAR0 Base: 0x");
    crate::serial_hex64(mmio_phys);
    crate::serial_write(b"\r\n");

    let mmio_virt = if mmio_phys < 0x1_0000_0000 {
        mmio_phys
    } else {
        let region = unsafe {
            crate::vdba::mmio::VdbaMmioRegion::map(
                crate::paging::PhysAddr(mmio_phys),
                mmio_len,
            )?
        };
        region.virt_base().as_u64()
    };

    // Capability Registers
    let cap_len = unsafe { core::ptr::read_volatile(mmio_virt as *const u8) } as usize;
    let hci_version = unsafe { core::ptr::read_volatile((mmio_virt + 2) as *const u16) };
    let hcsparams1 = unsafe { core::ptr::read_volatile((mmio_virt + 4) as *const u32) };
    let hcsparams2 = unsafe { core::ptr::read_volatile((mmio_virt + 8) as *const u32) };
    let hccparams1 = unsafe { core::ptr::read_volatile((mmio_virt + 0x10) as *const u32) };
    let dboff = unsafe { core::ptr::read_volatile((mmio_virt + 0x14) as *const u32) } & !3;
    let rtsoff = unsafe { core::ptr::read_volatile((mmio_virt + 0x18) as *const u32) } & !0x1F;

    let max_slots = (hcsparams1 & 0xFF) as u8;
    let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
    let csz_64 = (hccparams1 & HCCPARAMS1_CSZ_64BYTE) != 0;
    let xecp = ((hccparams1 >> 16) & 0xFFFF) as usize;

    let op_base = mmio_virt + cap_len as u64;
    let db_base = mmio_virt + dboff as u64;
    let rt_base = mmio_virt + rtsoff as u64;
    let port_bytes = (max_ports as usize)
        .checked_mul(0x10)
        .ok_or(VdbaError::InvalidParameter)?;
    let port_end = (cap_len as usize)
        .checked_add(XHCI_OP_PORTSC_BASE as usize)
        .and_then(|v| v.checked_add(port_bytes))
        .ok_or(VdbaError::InvalidParameter)?;
    if cap_len < 0x20
        || (dboff as usize).checked_add((max_slots as usize + 1) * 4).is_none_or(|v| v > mmio_len)
        || (rtsoff as usize).checked_add(0x40).is_none_or(|v| v > mmio_len)
        || port_end > mmio_len
    {
        crate::serial_write(b"[VDBA:USB] Invalid xHCI BAR layout; refusing port scan\r\n");
        return Err(VdbaError::InvalidParameter);
    }

    crate::serial_write(b"[VDBA:USB] xHCI Version: 0x");
    crate::serial_hex16(hci_version);
    crate::serial_write(b", MaxSlots: ");
    crate::serial_dec(max_slots as u64);
    crate::serial_write(b", MaxPorts: ");
    crate::serial_dec(max_ports as u64);
    crate::serial_write(b", CSZ64: ");
    crate::serial_write(if csz_64 { b"yes\r\n" } else { b"no\r\n" });

    // BIOS Handoff (USBLEGSUP)
    if xecp != 0 {
        let mut cur_ext = mmio_virt + (xecp as u64 * 4);
        for _ in 0..16 {
            let val = unsafe { core::ptr::read_volatile(cur_ext as *const u32) };
            let cap_id = (val & 0xFF) as u8;
            if cap_id == XHCI_EXT_CAP_LEGSUP {
                if val & USBLEGSUP_BIOS_OWNED != 0 {
                    crate::serial_write(b"[VDBA:USB] Requesting BIOS to OS handoff...\r\n");
                    unsafe {
                        core::ptr::write_volatile(cur_ext as *mut u32, val | USBLEGSUP_OS_OWNED);
                    }
                    // Wait for BIOS to release ownership
                    for _ in 0..1000 {
                        let v = unsafe { core::ptr::read_volatile(cur_ext as *const u32) };
                        if v & USBLEGSUP_BIOS_OWNED == 0 {
                            break;
                        }
                        let _ = crate::vdba::timer::sleep_us(100);
                    }
                }
                break;
            }
            let next = ((val >> 8) & 0xFF) as usize;
            if next == 0 {
                break;
            }
            cur_ext += next as u64 * 4;
        }
    }

    // Halt and Reset Controller
    unsafe {
        let mut cmd = core::ptr::read_volatile((op_base + XHCI_OP_USBCMD) as *const u32);
        if cmd & USBCMD_RUN != 0 {
            cmd &= !USBCMD_RUN;
            core::ptr::write_volatile((op_base + XHCI_OP_USBCMD) as *mut u32, cmd);
            for _ in 0..1000 {
                let sts = core::ptr::read_volatile((op_base + XHCI_OP_USBSTS) as *const u32);
                if sts & USBSTS_HALTED != 0 {
                    break;
                }
                let _ = crate::vdba::timer::sleep_us(100);
            }
        }

        // Issue Host Controller Reset (HCRST)
        core::ptr::write_volatile((op_base + XHCI_OP_USBCMD) as *mut u32, USBCMD_RESET);
        for _ in 0..5000 {
            let cmd_val = core::ptr::read_volatile((op_base + XHCI_OP_USBCMD) as *const u32);
            let sts_val = core::ptr::read_volatile((op_base + XHCI_OP_USBSTS) as *const u32);
            if cmd_val & USBCMD_RESET == 0 && sts_val & USBSTS_CNR == 0 {
                break;
            }
            let _ = crate::vdba::timer::sleep_us(100);
        }
    }

    // Program MaxSlotsEn
    let enabled_slots = max_slots.min(MAX_XHCI_SLOTS as u8);
    unsafe {
        core::ptr::write_volatile((op_base + XHCI_OP_CONFIG) as *mut u32, enabled_slots as u32);
    }

    // Allocate DCBAA (Device Context Base Address Array - 256 * 8 bytes = 2048 bytes)
    let dcbaa_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
    let dcbaa_phys = dcbaa_frame.as_u64();
    let dcbaa_virt = dcbaa_frame.as_usize() as *mut u64;
    unsafe {
        core::ptr::write_bytes(dcbaa_virt as *mut u8, 0, PAGE_SIZE);
    }

    // Setup Scratchpad Buffers if required
    let max_scratchpads = (((hcsparams2 >> 21) & 0x1F) << 5) | ((hcsparams2 >> 27) & 0x1F);
    if max_scratchpads > 0 {
        let max_sp = (max_scratchpads as usize).min(16);
        let sp_table_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
        let sp_table_virt = sp_table_frame.as_usize() as *mut u64;
        unsafe {
            core::ptr::write_bytes(sp_table_virt as *mut u8, 0, PAGE_SIZE);
            for i in 0..max_sp {
                let sp_page = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
                core::ptr::write_bytes(sp_page.as_usize() as *mut u8, 0, PAGE_SIZE);
                *sp_table_virt.add(i) = sp_page.as_u64();
            }
            *dcbaa_virt = sp_table_frame.as_u64();
        }
    }

    // Write DCBAAP Register
    unsafe {
        core::ptr::write_volatile(
            (op_base + XHCI_OP_DCBAAP_LOW) as *mut u32,
            dcbaa_phys as u32,
        );
        core::ptr::write_volatile(
            (op_base + XHCI_OP_DCBAAP_HIGH) as *mut u32,
            (dcbaa_phys >> 32) as u32,
        );
    }

    // Allocate Command Ring (64 TRBs = 1024 bytes)
    let cmd_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
    let cmd_ring_phys = cmd_frame.as_u64();
    let cmd_ring_virt = cmd_frame.as_usize() as *mut Trb;
    unsafe {
        core::ptr::write_bytes(cmd_ring_virt as *mut u8, 0, PAGE_SIZE);
        // Link TRB at the end pointing back to beginning with Toggle Cycle (TC=1)
        *cmd_ring_virt.add(CMD_RING_SIZE - 1) = Trb::link(cmd_ring_phys, true, true);
        // Write CRCR (with Ring Cycle State RCS = 1)
        core::ptr::write_volatile(
            (op_base + XHCI_OP_CRCR_LOW) as *mut u32,
            (cmd_ring_phys as u32) | 1,
        );
        core::ptr::write_volatile(
            (op_base + XHCI_OP_CRCR_HIGH) as *mut u32,
            (cmd_ring_phys >> 32) as u32,
        );
    }

    // Allocate Event Ring (64 TRBs = 1024 bytes) and ERST (Event Ring Segment Table)
    let event_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
    let event_ring_phys = event_frame.as_u64();
    let event_ring_virt = event_frame.as_usize() as *mut Trb;

    let erst_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
    let erst_phys = erst_frame.as_u64();
    let erst_virt = erst_frame.as_usize() as *mut ErstEntry;

    unsafe {
        core::ptr::write_bytes(event_ring_virt as *mut u8, 0, PAGE_SIZE);
        core::ptr::write_bytes(erst_virt as *mut u8, 0, PAGE_SIZE);

        *erst_virt = ErstEntry {
            ring_segment_base_address: event_ring_phys,
            ring_segment_size: EVENT_RING_SIZE as u32,
            reserved: 0,
        };

        // Initialize Interrupter 0
        let intr0_base = rt_base + XHCI_RT_INTR0_BASE;
        core::ptr::write_volatile((intr0_base + XHCI_INTR_ERSTSZ) as *mut u32, 1);
        core::ptr::write_volatile(
            (intr0_base + XHCI_INTR_ERSTBA_LOW) as *mut u32,
            erst_phys as u32,
        );
        core::ptr::write_volatile(
            (intr0_base + XHCI_INTR_ERSTBA_HIGH) as *mut u32,
            (erst_phys >> 32) as u32,
        );
        core::ptr::write_volatile(
            (intr0_base + XHCI_INTR_ERDP_LOW) as *mut u32,
            (event_ring_phys as u32) | (ERDP_EHB as u32),
        );
        core::ptr::write_volatile(
            (intr0_base + XHCI_INTR_ERDP_HIGH) as *mut u32,
            (event_ring_phys >> 32) as u32,
        );
        core::ptr::write_volatile((intr0_base + XHCI_INTR_IMAN) as *mut u32, IMAN_IE);
    }

    // Start Controller: Set USBCMD.RUN = 1
    unsafe {
        let mut cmd = core::ptr::read_volatile((op_base + XHCI_OP_USBCMD) as *const u32);
        cmd |= USBCMD_RUN | USBCMD_INTE | USBCMD_HSEE;
        core::ptr::write_volatile((op_base + XHCI_OP_USBCMD) as *mut u32, cmd);

        for _ in 0..1000 {
            let sts = core::ptr::read_volatile((op_base + XHCI_OP_USBSTS) as *const u32);
            if sts & USBSTS_HALTED == 0 {
                break;
            }
            let _ = crate::vdba::timer::sleep_us(100);
        }
    }

    crate::serial_write(b"[VDBA:USB] xHCI Controller started successfully!\r\n");

    let mut driver = XhciDriver {
        pci_address: pci_dev.address,
        mmio_base: mmio_phys,
        cap_len,
        op_base,
        db_base,
        rt_base,
        max_slots: enabled_slots,
        max_ports,
        csz_64,
        is_running: true,
        dcbaa_phys,
        dcbaa_virt,
        cmd_ring_phys,
        cmd_ring_virt,
        cmd_cycle: true,
        cmd_enqueue: 0,
        event_ring_phys,
        event_ring_virt,
        event_cycle: true,
        event_dequeue: 0,
        erst_phys,
        slots: [const { None }; MAX_XHCI_SLOTS],
        keyboard_state: UsbKeyboardState::new(),
        mouse_state: UsbMouseState::new(),
        keyboard_slot_id: None,
        mouse_slot_id: None,
    };

    // Scan Root Hub Ports and Enumerate Connected Devices
    driver.enumerate_root_ports();

    // Register xHCI Host Controller in VDBA Device Registry
    let usb_dev_id = allocate_device_id();
    let usb_meta = DeviceMetadata::new(
        usb_dev_id,
        "usb-xhci0",
        DeviceClass::Usb,
        pci_dev.vendor_id,
        pci_dev.device_id,
        DeviceLocation::Pci {
            bus: pci_dev.address.bus,
            dev: pci_dev.address.device,
            func: pci_dev.address.function,
        },
    );
    if let Ok(m) = usb_meta {
        let _ = register_device(m);
    }

    let rflags = XHCI_LOCK.lock();
    unsafe {
        XHCI_DRIVER = Some(driver);
    }
    XHCI_LOCK.unlock(rflags);
    XHCI_INITIALIZED.store(true, Ordering::Release);

    Ok(())
}

impl XhciDriver {
    /// Scan all root hub ports, reset connected ports, and enumerate devices.
    pub fn enumerate_root_ports(&mut self) {
        let ports_to_scan = root_port_scan_count(self.max_ports);

        for port_idx in 0..ports_to_scan {
            let port_id = (port_idx + 1) as u8;
            let portsc_offset = XHCI_OP_PORTSC_BASE + (port_idx as u64 * 0x10);

            let portsc = unsafe { self.read_op32(portsc_offset) };
            if portsc & PORTSC_CCS != 0 {
                crate::serial_write(b"[VDBA:USB] Port ");
                crate::serial_dec(port_id as u64);
                crate::serial_write(b" connected: resetting port...\r\n");

                // Issue Port Reset (PR=1) preserving power and clearing change bits
                unsafe {
                    self.write_op32(
                        portsc_offset,
                        (portsc & PORTSC_PRESERVE_MASK) | PORTSC_PR | PORTSC_RW1C_BITS,
                    );
                }

                // Wait for port reset to complete (PR -> 0 and PED -> 1)
                let mut speed = UsbSpeed::Full;
                for _ in 0..500 {
                    let sc = unsafe { self.read_op32(portsc_offset) };
                    if sc & PORTSC_PR == 0 && sc & PORTSC_PED != 0 {
                        let speed_code = (sc & PORTSC_SPEED_MASK) >> PORTSC_SPEED_SHIFT;
                        speed = match speed_code {
                            1 => UsbSpeed::Full,
                            2 => UsbSpeed::Low,
                            3 => UsbSpeed::High,
                            4 => UsbSpeed::Super,
                            5 => UsbSpeed::SuperPlus,
                            _ => UsbSpeed::Full,
                        };
                        break;
                    }
                    let _ = crate::vdba::timer::sleep_ms(1);
                }

                crate::serial_write(b"[VDBA:USB] Port ");
                crate::serial_dec(port_id as u64);
                crate::serial_write(b" reset complete, speed: ");
                crate::serial_write_str(speed.as_str());
                crate::serial_write(b"\r\n");

                // Enumerate device on this port
                if let Err(err) = self.enumerate_device(port_id, speed) {
                    crate::serial_write(b"[VDBA:USB] Failed to enumerate device on Port ");
                    crate::serial_dec(port_id as u64);
                    crate::serial_write(b": err=");
                    crate::serial_write_str(err.as_str());
                    crate::serial_write(b"\r\n");
                }
            }
        }
    }

    /// Enumerate a single USB device on a reset root port.
    fn enumerate_device(&mut self, port_id: u8, speed: UsbSpeed) -> VdbaResult<()> {
        // 1. Issue Enable Slot command to allocate a Device Slot from controller
        let enable_slot_trb = Trb::new(0, 0, TRB_TYPE_ENABLE_SLOT << 10);
        let event = self.execute_command(enable_slot_trb)?;

        if event.completion_code() != COMP_SUCCESS {
            crate::serial_write(b"[VDBA:USB] Enable Slot failed port=");
            crate::serial_dec(port_id as u64);
            crate::serial_write(b" completion=");
            crate::serial_dec(event.completion_code() as u64);
            crate::serial_write(b" slot=");
            crate::serial_dec(event.slot_id() as u64);
            crate::serial_write(b"\r\n");
            return Err(VdbaError::DeviceFault);
        }

        let slot_id = event.slot_id();
        crate::serial_write(b"[VDBA:USB] Device Slot allocated: ");
        crate::serial_dec(slot_id as u64);
        crate::serial_write(b"\r\n");

        // 2. Allocate Device Context & Input Context
        let dev_ctx_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
        let dev_ctx_phys = dev_ctx_frame.as_u64();
        let dev_ctx_virt = dev_ctx_frame.as_usize() as *mut RawContext;
        unsafe {
            core::ptr::write_bytes(dev_ctx_virt as *mut u8, 0, PAGE_SIZE);
            *self.dcbaa_virt.add(slot_id as usize) = dev_ctx_phys;
        }

        let input_ctx_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
        let input_ctx_phys = input_ctx_frame.as_u64();
        let input_ctx_virt = input_ctx_frame.as_usize() as *mut RawContext;
        unsafe {
            core::ptr::write_bytes(input_ctx_virt as *mut u8, 0, PAGE_SIZE);
        }

        // 3. Allocate EP0 Transfer Ring
        let ep0_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
        let ep0_ring_phys = ep0_frame.as_u64();
        let ep0_ring_virt = ep0_frame.as_usize() as *mut Trb;
        unsafe {
            core::ptr::write_bytes(ep0_ring_virt as *mut u8, 0, PAGE_SIZE);
            *ep0_ring_virt.add(TRANSFER_RING_SIZE - 1) = Trb::link(ep0_ring_phys, true, true);
        }

        let default_mps = speed.default_ep0_max_packet_size();

        // 4. Initialize Input Context for Address Device
        unsafe {
            core::ptr::write_bytes(input_ctx_virt as *mut u8, 0, PAGE_SIZE);

            // Input Control Context (index 0): Add Slot (bit 0) and EP0 (bit 1)
            let ctrl_ctx = get_context_ptr(input_ctx_virt, 0, self.csz_64);
            (*ctrl_ctx).dwords[1] = (1 << 0) | (1 << 1);

            // Slot Context (index 1)
            let slot_ctx = get_context_ptr(input_ctx_virt, 1, self.csz_64);
            SlotContextBuilder::build(
                &mut *slot_ctx,
                speed,
                port_id,
                1, // Context Entries = 1 (EP0 only)
            );

            // EP0 Context (index 2)
            let ep0_ctx = get_context_ptr(input_ctx_virt, 2, self.csz_64);
            EndpointContextBuilder::build_control(&mut *ep0_ctx, default_mps, ep0_ring_phys);
        }

        // 5. Issue Address Device command (with BSR=0)
        let addr_trb = Trb::new(
            input_ctx_phys,
            0,
            (TRB_TYPE_ADDRESS_DEVICE << 10) | ((slot_id as u32) << 24),
        );
        let addr_event = self.execute_command(addr_trb)?;
        if addr_event.completion_code() != COMP_SUCCESS {
            crate::serial_write(b"[VDBA:USB] Address Device failed: code=");
            crate::serial_dec(addr_event.completion_code() as u64);
            crate::serial_write(b"\r\n");
            return Err(VdbaError::DeviceFault);
        }

        crate::serial_write(b"[VDBA:USB] Device address assigned: slot=");
        crate::serial_dec(slot_id as u64);
        crate::serial_write(b"\r\n");

        let mut slot_entry = ActiveSlot {
            slot_id,
            port_id,
            speed,
            dev_context_phys: dev_ctx_phys,
            dev_context_virt: dev_ctx_virt,
            ep0_ring_phys,
            ep0_ring_virt,
            ep0_cycle: true,
            ep0_enqueue: 0,
            max_packet_size0: default_mps,
            interrupt_ep: None,
            is_keyboard: false,
            is_mouse: false,
        };

        // 6. Read 18-byte Device Descriptor via Control Transfer
        let mut desc_buf = [0u8; 18];
        let setup_dev_desc = UsbSetupPacket::get_descriptor(1, 0, 18);
        self.control_transfer_slot(&mut slot_entry, setup_dev_desc, Some(&mut desc_buf))?;

        let dev_desc = DeviceDescriptor::parse(&desc_buf)?;
        crate::serial_write(b"[VDBA:USB] VID=0x");
        crate::serial_hex16(dev_desc.vendor_id);
        crate::serial_write(b" PID=0x");
        crate::serial_hex16(dev_desc.product_id);
        crate::serial_write(b" Class=0x");
        crate::serial_hex8(dev_desc.device_class);
        crate::serial_write(b"\r\n");

        // 7. Read Configuration Descriptor (9 bytes first for total length)
        let mut config_hdr_buf = [0u8; 9];
        let setup_cfg_hdr = UsbSetupPacket::get_descriptor(2, 0, 9);
        self.control_transfer_slot(&mut slot_entry, setup_cfg_hdr, Some(&mut config_hdr_buf))?;

        let total_cfg_len = u16::from_le_bytes([config_hdr_buf[2], config_hdr_buf[3]]) as usize;
        let mut full_cfg_buf = [0u8; 256];
        let read_len = total_cfg_len.min(full_cfg_buf.len());
        let setup_full_cfg = UsbSetupPacket::get_descriptor(2, 0, read_len as u16);
        self.control_transfer_slot(
            &mut slot_entry,
            setup_full_cfg,
            Some(&mut full_cfg_buf[..read_len]),
        )?;

        let parsed_cfg = ParsedConfiguration::parse(&full_cfg_buf[..read_len])?;

        // 8. Find HID Interface & Interrupt IN Endpoint
        let mut found_hid_keyboard = false;
        let mut found_hid_mouse = false;
        let mut interrupt_ep_desc: Option<EndpointDescriptor> = None;
        let mut iface_num: u8 = 0;

        for i in 0..parsed_cfg.interface_count {
            if let Some(iface) = parsed_cfg.interfaces[i] {
                if iface.descriptor.interface_class == USB_CLASS_HID {
                    let boot_keyboard = iface.descriptor.interface_subclass == HID_SUBCLASS_BOOT
                        && iface.descriptor.interface_protocol == HID_PROTOCOL_KEYBOARD;
                    let boot_mouse = iface.descriptor.interface_subclass == HID_SUBCLASS_BOOT
                        && iface.descriptor.interface_protocol == HID_PROTOCOL_MOUSE;
                    let selected = if boot_keyboard && !found_hid_keyboard {
                        found_hid_keyboard = true;
                        iface_num = iface.descriptor.interface_number;
                        true
                    } else if boot_mouse && !found_hid_keyboard && !found_hid_mouse {
                        found_hid_mouse = true;
                        iface_num = iface.descriptor.interface_number;
                        true
                    } else { false };

                    // Endpoint must belong to the selected boot interface.
                    if selected {
                        for ep in iface.endpoints.iter().take(iface.endpoint_count).flatten() {
                            if ep.is_in() && ep.transfer_type() == 3 {
                                interrupt_ep_desc = Some(*ep);
                                break;
                            }
                        }
                    }
                }
            }
        }

        // 9. Issue SET_CONFIGURATION
        let set_cfg_setup =
            UsbSetupPacket::set_configuration(parsed_cfg.descriptor.configuration_value);
        self.control_transfer_slot(&mut slot_entry, set_cfg_setup, None)?;
        crate::serial_write(b"[VDBA:USB] Configuration selected: ");
        crate::serial_dec(parsed_cfg.descriptor.configuration_value as u64);
        crate::serial_write(b"\r\n");

        // 10. If HID keyboard or mouse, configure Interrupt Endpoint
        if let Some(ep_desc) = interrupt_ep_desc {
            let ep_idx = endpoint_index(ep_desc.endpoint_number(), true) as u8;

            let intr_ring_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
            let intr_ring_phys = intr_ring_frame.as_u64();
            let intr_ring_virt = intr_ring_frame.as_usize() as *mut Trb;

            let intr_buf_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
            let intr_buf_phys = intr_buf_frame.as_u64();
            let intr_buf_virt = intr_buf_frame.as_usize() as *mut u8;

            unsafe {
                core::ptr::write_bytes(intr_ring_virt as *mut u8, 0, PAGE_SIZE);
                core::ptr::write_bytes(intr_buf_virt, 0, PAGE_SIZE);
                *intr_ring_virt.add(TRANSFER_RING_SIZE - 1) = Trb::link(intr_ring_phys, true, true);
            }

            // Issue Configure Endpoint command to xHCI
            unsafe {
                core::ptr::write_bytes(input_ctx_virt as *mut u8, 0, PAGE_SIZE);

                // Input Control Context: Add Slot Context + Add Target EP
                let ctrl_ctx = get_context_ptr(input_ctx_virt, 0, self.csz_64);
                (*ctrl_ctx).dwords[1] = (1 << 0) | (1 << ep_idx);

                // Slot Context: Update Context Entries = ep_idx
                let slot_ctx = get_context_ptr(input_ctx_virt, 1, self.csz_64);
                SlotContextBuilder::build(&mut *slot_ctx, speed, port_id, ep_idx);

                // Target Endpoint Context: index = ep_idx + 1 in Input Context
                let ep_ctx = get_context_ptr(input_ctx_virt, 1 + ep_idx as usize, self.csz_64);
                EndpointContextBuilder::build_interrupt_in(
                    &mut *ep_ctx,
                    ep_desc.max_packet_size & 0x07FF,
                    ep_desc.interval,
                    intr_ring_phys,
                );
            }

            let cfg_ep_trb = Trb::new(
                input_ctx_phys,
                0,
                (TRB_TYPE_CONFIGURE_ENDPOINT << 10) | ((slot_id as u32) << 24),
            );
            let cfg_ep_event = self.execute_command(cfg_ep_trb)?;
            if cfg_ep_event.completion_code() != COMP_SUCCESS {
                crate::serial_write(b"[VDBA:USB] Configure Endpoint failed: code=");
                crate::serial_dec(cfg_ep_event.completion_code() as u64);
                crate::serial_write(b"\r\n");
            } else {
                crate::serial_write(b"[VDBA:USB] Interrupt IN endpoint configured (ep_idx=");
                crate::serial_dec(ep_idx as u64);
                crate::serial_write(b")\r\n");

                let mut ep_state = SlotEndpointState {
                    trb_ring_phys: intr_ring_phys,
                    trb_ring_virt: intr_ring_virt,
                    buffer_phys: intr_buf_phys,
                    buffer_virt: intr_buf_virt,
                    buffer_len: if found_hid_keyboard { 8 } else { 4 },
                    ep_index: ep_idx,
                    cycle_state: true,
                    enqueue_idx: 0,
                };

                if found_hid_keyboard {
                    slot_entry.is_keyboard = true;
                    self.keyboard_slot_id = Some(slot_id);

                    // Set Boot Protocol (0) & Set Idle (0)
                    self.control_transfer_slot(
                        &mut slot_entry,
                        UsbSetupPacket::hid_set_protocol(iface_num, 0),
                        None,
                    )?;
                    let _ = self.control_transfer_slot(
                        &mut slot_entry,
                        UsbSetupPacket::hid_set_idle(iface_num, 0, 0),
                        None,
                    );

                    crate::serial_write(b"[VDBA:USB] USB HID Keyboard registered on slot ");
                    crate::serial_dec(slot_id as u64);
                    crate::serial_write(b"\r\n");

                    submit_interrupt_trb(self.db_base, slot_id, &mut ep_state);
                } else if found_hid_mouse {
                    slot_entry.is_mouse = true;
                    self.mouse_slot_id = Some(slot_id);

                    let _ = self.control_transfer_slot(
                        &mut slot_entry,
                        UsbSetupPacket::hid_set_protocol(iface_num, 0),
                        None,
                    );

                    crate::serial_write(b"[VDBA:USB] USB HID Mouse registered on slot ");
                    crate::serial_dec(slot_id as u64);
                    crate::serial_write(b"\r\n");

                    submit_interrupt_trb(self.db_base, slot_id, &mut ep_state);
                }

                slot_entry.interrupt_ep = Some(ep_state);
            }
        }

        self.slots[(slot_id - 1) as usize] = Some(slot_entry);
        crate::serial_write(b"[VDBA:USB] Device enumeration complete for slot ");
        crate::serial_dec(slot_id as u64);
        crate::serial_write(b"\r\n");

        Ok(())
    }

    /// Submit a synchronous Control Transfer to a slot's Endpoint 0.
    fn control_transfer_slot(
        &mut self,
        slot: &mut ActiveSlot,
        setup: UsbSetupPacket,
        mut data: Option<&mut [u8]>,
    ) -> VdbaResult<usize> {
        let ep0_ring = slot.ep0_ring_virt;
        let mut idx = slot.ep0_enqueue;
        let cycle = slot.ep0_cycle;

        // 1. Setup Stage TRB
        let setup_bytes =
            unsafe { core::slice::from_raw_parts(&setup as *const UsbSetupPacket as *const u8, 8) };
        let param_u64 = u64::from_le_bytes([
            setup_bytes[0],
            setup_bytes[1],
            setup_bytes[2],
            setup_bytes[3],
            setup_bytes[4],
            setup_bytes[5],
            setup_bytes[6],
            setup_bytes[7],
        ]);

        let trt = if setup.length == 0 {
            0 // No data stage
        } else if setup.request_type & 0x80 != 0 {
            3 // IN data stage
        } else {
            2 // OUT data stage
        };

        let setup_trb = Trb::new(
            param_u64,
            8, // Length of setup packet
            (TRB_TYPE_SETUP_STAGE << 10) | TRB_IDT | (trt << 16) | (cycle as u32),
        );
        unsafe {
            core::ptr::write_volatile(ep0_ring.add(idx), setup_trb);
        }
        idx = (idx + 1) % (TRANSFER_RING_SIZE - 1);

        // 2. Data Stage TRB (if length > 0)
        let mut data_phys = 0u64;
        if let Some(ref mut d) = data {
            let data_len = d.len();
            if data_len > 0 {
                let data_frame = pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?;
                data_phys = data_frame.as_u64();
                let data_virt = data_frame.as_usize() as *mut u8;

                if trt == 2 {
                    // Host to Device: Copy input data to DMA frame
                    unsafe {
                        core::ptr::copy_nonoverlapping(d.as_ptr(), data_virt, data_len);
                    }
                }

                let dir_flag = if trt == 3 { TRB_DIR_IN } else { 0 };
                let data_trb = Trb::new(
                    data_phys,
                    data_len as u32,
                    (TRB_TYPE_DATA_STAGE << 10) | dir_flag | (cycle as u32),
                );
                unsafe {
                    core::ptr::write_volatile(ep0_ring.add(idx), data_trb);
                }
                idx = (idx + 1) % (TRANSFER_RING_SIZE - 1);
            }
        }

        // 3. Status Stage TRB
        let status_dir = if trt == 3 { 0 } else { TRB_DIR_IN };
        let status_trb = Trb::new(
            0,
            0,
            (TRB_TYPE_STATUS_STAGE << 10) | TRB_IOC | status_dir | (cycle as u32),
        );
        unsafe {
            core::ptr::write_volatile(ep0_ring.add(idx), status_trb);
        }
        idx = (idx + 1) % (TRANSFER_RING_SIZE - 1);

        slot.ep0_enqueue = idx;
        compiler_fence(Ordering::SeqCst);

        // Ring Doorbell for slot (Target = 1 for EP0)
        unsafe {
            self.ring_doorbell(slot.slot_id, 1);
        }

        // Wait for Transfer Event
        let mut success = false;
        for _ in 0..100_000 {
            if let Some(event) = self.check_event() {
                if event.trb_type() == TRB_TYPE_TRANSFER_EVENT {
                    if event.completion_code() == COMP_SUCCESS
                        || event.completion_code() == COMP_SHORT_PACKET
                    {
                        success = true;
                        break;
                    } else {
                        crate::serial_write(b"[VDBA:USB] Transfer Event error code: ");
                        crate::serial_dec(event.completion_code() as u64);
                        crate::serial_write(b"\r\n");
                        break;
                    }
                }
            }
            let _ = crate::vdba::timer::sleep_us(10);
        }

        if !success {
            return Err(VdbaError::DeviceFault);
        }

        // Copy read data back to caller buffer
        if let Some(ref mut d) = data {
            if trt == 3 && data_phys != 0 {
                let data_virt = data_phys as *const u8;
                unsafe {
                    core::ptr::copy_nonoverlapping(data_virt, d.as_mut_ptr(), d.len());
                }
            }
        }

        Ok(setup.length as usize)
    }

    /// Poll all pending events from the xHCI Event Ring and process reports.
    pub fn poll(&mut self) {
        while let Some(event) = self.check_event() {
            if event.trb_type() == TRB_TYPE_TRANSFER_EVENT {
                let slot_id = event.slot_id();
                let ep_id = event.endpoint_id();

                if slot_id > 0 && (slot_id as usize) <= MAX_XHCI_SLOTS {
                    if let Some(ref mut slot) = self.slots[(slot_id - 1) as usize] {
                        if let Some(ref mut ep) = slot.interrupt_ep {
                            if ep.ep_index == ep_id {
                                if slot.is_keyboard {
                                    let report = unsafe {
                                        core::slice::from_raw_parts(ep.buffer_virt, ep.buffer_len)
                                    };
                                    self.keyboard_state.process_report(report);
                                } else if slot.is_mouse {
                                    let report = unsafe {
                                        core::slice::from_raw_parts(ep.buffer_virt, ep.buffer_len)
                                    };
                                    self.mouse_state.process_report(report);
                                }

                                // Re-queue next interrupt transfer for continuous event streaming
                                submit_interrupt_trb(self.db_base, slot.slot_id, ep);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Query whether the USB xHCI controller is initialized and ready.
pub fn is_initialized() -> bool {
    XHCI_INITIALIZED.load(Ordering::Acquire)
}

/// Query whether a USB keyboard was discovered and initialized.
pub fn is_keyboard_available() -> bool {
    let rflags = XHCI_LOCK.lock();
    let res = unsafe {
        XHCI_DRIVER
            .as_ref()
            .map(|drv| drv.keyboard_slot_id.is_some())
            .unwrap_or(false)
    };
    XHCI_LOCK.unlock(rflags);
    res
}

/// Query whether a USB mouse was discovered and initialized.
pub fn is_mouse_available() -> bool {
    let rflags = XHCI_LOCK.lock();
    let res = unsafe {
        XHCI_DRIVER
            .as_ref()
            .map(|drv| drv.mouse_slot_id.is_some())
            .unwrap_or(false)
    };
    XHCI_LOCK.unlock(rflags);
    res
}

/// Poll USB host controller for input events.
pub fn poll() {
    let rflags = XHCI_LOCK.lock();
    unsafe {
        if let Some(ref mut drv) = XHCI_DRIVER {
            drv.poll();
        }
    }
    XHCI_LOCK.unlock(rflags);
}

/// Get hardware snapshot for shell diagnostics.
pub fn get_info() -> Option<XhciInfo> {
    let rflags = XHCI_LOCK.lock();
    let info = unsafe {
        XHCI_DRIVER.as_ref().map(|drv| XhciInfo {
            mmio_base: drv.mmio_base,
            max_slots: drv.max_slots,
            max_ports: drv.max_ports,
            hci_version: 0x0100,
            is_running: drv.is_running,
            keyboard_slot: drv.keyboard_slot_id,
            mouse_slot: drv.mouse_slot_id,
        })
    };
    XHCI_LOCK.unlock(rflags);
    info
}

/// Read one root-port status register without altering PORTSC write-one-clear bits.
pub fn root_port_status(port_id: u8) -> Option<u32> {
    if port_id == 0 { return None; }
    let flags = XHCI_LOCK.lock();
    let value = unsafe {
        XHCI_DRIVER.as_ref().and_then(|drv| {
            if port_id > drv.max_ports { None }
            else { Some(drv.read_op32(XHCI_OP_PORTSC_BASE + ((port_id as u64 - 1) * 0x10))) }
        })
    };
    XHCI_LOCK.unlock(flags);
    value
}

pub fn keyboard_port_id() -> Option<u8> {
    let flags = XHCI_LOCK.lock();
    let value = unsafe {
        XHCI_DRIVER.as_ref().and_then(|drv| drv.keyboard_slot_id.and_then(|slot| {
            drv.slots.get((slot - 1) as usize).and_then(Option::as_ref).map(|entry| entry.port_id)
        }))
    };
    XHCI_LOCK.unlock(flags);
    value
}

pub fn enumerated_kind_on_port(port_id: u8) -> Option<&'static str> {
    let flags = XHCI_LOCK.lock();
    let kind = unsafe {
        XHCI_DRIVER.as_ref().and_then(|drv| drv.slots.iter().flatten()
            .find(|slot| slot.port_id == port_id)
            .map(|slot| if slot.is_keyboard { "HID-keyboard" }
                else if slot.is_mouse { "HID-mouse" } else { "USB-device" }))
    };
    XHCI_LOCK.unlock(flags);
    kind
}
