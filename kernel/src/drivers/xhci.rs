use super::pci::XhciController;
use core::sync::atomic::{compiler_fence, Ordering};

const CMD_RING_TRBS: usize = 256;
const EVENT_RING_TRBS: usize = 256;
const EP_RING_TRBS: usize = 64;
const MAX_SCRATCHPADS: usize = 4;
pub const MAX_DEBUG_PORTS: usize = 32;

const USBCMD_RUN: u32 = 1 << 0;
const USBCMD_RESET: u32 = 1 << 1;
const USBSTS_HALTED: u32 = 1 << 0;
const USBSTS_CNR: u32 = 1 << 11;
const XHCI_EXT_CAP_LEGACY_SUPPORT: u32 = 1;
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PED: u32 = 1 << 1;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PP: u32 = 1 << 9;
const PORTSC_CHANGE_BITS: u32 =
    (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 21) | (1 << 22) | (1 << 23);
const PORTSC_RW_PRESERVE: u32 = PORTSC_PP;

const TRB_TYPE_NORMAL: u32 = 1;
const TRB_TYPE_SETUP_STAGE: u32 = 2;
const TRB_TYPE_DATA_STAGE: u32 = 3;
const TRB_TYPE_STATUS_STAGE: u32 = 4;
const TRB_TYPE_LINK: u32 = 6;
const TRB_TYPE_ENABLE_SLOT: u32 = 9;
const TRB_TYPE_DISABLE_SLOT: u32 = 10;
const TRB_TYPE_ADDRESS_DEVICE: u32 = 11;
const TRB_TYPE_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_COMMAND_COMPLETION_EVENT: u32 = 33;
const TRB_TYPE_PORT_STATUS_CHANGE_EVENT: u32 = 34;

const REQUEST_GET_DESCRIPTOR: u8 = 6;
const REQUEST_SET_CONFIGURATION: u8 = 9;
const REQUEST_SET_PROTOCOL: u8 = 11;
const DESC_DEVICE: u16 = 1;
const DESC_CONFIGURATION: u16 = 2;

const USB_CLASS_HID: u8 = 3;
const HID_SUBCLASS_BOOT: u8 = 1;
const HID_PROTOCOL_KEYBOARD: u8 = 1;

#[repr(C, align(64))]
struct TrbRing {
    trbs: [[u32; 4]; CMD_RING_TRBS],
}

#[repr(C, align(64))]
struct EventRing {
    trbs: [[u32; 4]; EVENT_RING_TRBS],
}

#[repr(C, align(64))]
struct Dcbaa {
    entries: [u64; 256],
}

#[repr(C, align(64))]
struct Erst {
    entries: [[u32; 4]; 1],
}

#[repr(C, align(4096))]
struct ScratchpadPages {
    bytes: [u8; 4096 * MAX_SCRATCHPADS],
}

static mut COMMAND_RING: TrbRing = TrbRing {
    trbs: [[0; 4]; CMD_RING_TRBS],
};
static mut EVENT_RING: EventRing = EventRing {
    trbs: [[0; 4]; EVENT_RING_TRBS],
};
static mut DCBAA: Dcbaa = Dcbaa { entries: [0; 256] };
static mut ERST: Erst = Erst {
    entries: [[0; 4]; 1],
};
static mut SCRATCHPAD_POINTERS: [u64; MAX_SCRATCHPADS] = [0; MAX_SCRATCHPADS];
static mut SCRATCHPAD_PAGES: ScratchpadPages = ScratchpadPages {
    bytes: [0; 4096 * MAX_SCRATCHPADS],
};
static mut BASIC_STARTED: bool = false;
static mut CMD_ENQUEUE: usize = 0;
static mut CMD_CYCLE: u32 = 1;
static mut EVENT_DEQUEUE: usize = 0;
static mut EVENT_CYCLE: u32 = 1;
static mut EVENT_ERDP: *mut u8 = core::ptr::null_mut();

#[repr(C, align(64))]
struct ContextStore {
    bytes: [u8; 4096],
}

#[repr(C, align(64))]
struct EpRing {
    trbs: [[u32; 4]; EP_RING_TRBS],
}

static mut INPUT_CONTEXT: ContextStore = ContextStore { bytes: [0; 4096] };
static mut DEVICE_CONTEXT: ContextStore = ContextStore { bytes: [0; 4096] };
static mut CONTROL_RING: EpRing = EpRing {
    trbs: [[0; 4]; EP_RING_TRBS],
};
static mut INTERRUPT_RING: EpRing = EpRing {
    trbs: [[0; 4]; EP_RING_TRBS],
};
static mut CONTROL_DATA: [u8; 256] = [0; 256];
static mut KEYBOARD_REPORT: [u8; 8] = [0; 8];
static mut KBD_SLOT: u8 = 0;
static mut KBD_EP_INDEX: u8 = 0;
static mut KBD_EP_DOORBELL: *mut u32 = core::ptr::null_mut();
static mut CONTROL_ENQUEUE: usize = 0;
static mut CONTROL_CYCLE: u32 = 1;
static mut KBD_RING_ENQUEUE: usize = 0;
static mut KBD_RING_CYCLE: u32 = 1;
static mut KBD_LAST_KEYS: [u8; 6] = [0; 6];
static mut KBD_STAGE: u8 = 0;
static mut KBD_LAST_COMPLETION: u8 = 0;
static mut KBD_LAST_PORT: u8 = 0;
static mut KBD_DEVICE_CLASS: u8 = 0;
static mut KBD_DEVICE_SUBCLASS: u8 = 0;
static mut KBD_DEVICE_PROTOCOL: u8 = 0;
static mut KBD_INTERFACE_CLASS: u8 = 0;
static mut KBD_INTERFACE_SUBCLASS: u8 = 0;
static mut KBD_INTERFACE_PROTOCOL: u8 = 0;
static mut KBD_ENDPOINT_ADDR: u8 = 0;
static mut KBD_ENDPOINT_ATTRS: u8 = 0;

#[derive(Clone, Copy)]
pub struct KeyboardDebug {
    pub ready: bool,
    pub stage: u8,
    pub completion: u8,
    pub port: u8,
    pub slot: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub iface_class: u8,
    pub iface_subclass: u8,
    pub iface_protocol: u8,
    pub endpoint_addr: u8,
    pub endpoint_attrs: u8,
}

#[derive(Clone, Copy)]
pub struct XhciInfo {
    pub mmio_base: u64,
    pub cap_length: u8,
    pub hci_version: u16,
    pub max_slots: u8,
    pub max_ports: u8,
    pub max_interrupts: u16,
    pub page_size: u32,
    pub connected_ports: u8,
    pub enabled_ports: u8,
    pub powered_ports: u8,
    pub reset_ports: u8,
    pub portsc_raw: [u32; MAX_DEBUG_PORTS],
    pub scratchpads: u8,
    pub basic_started: bool,
    pub ownership_handoff: bool,
}

pub fn inspect(controller: XhciController) -> Option<XhciInfo> {
    if controller.mmio_base == 0 {
        return None;
    }

    unsafe {
        let base = map_mmio_1gb(controller.mmio_base);
        let cap_length = read8(base, 0x00);
        let hci_version = read16(base, 0x02);
        let hcsparams1 = read32(base, 0x04);
        let hcsparams2 = read32(base, 0x08);
        let max_slots = (hcsparams1 & 0xFF) as u8;
        let max_interrupts = ((hcsparams1 >> 8) & 0x7FF) as u16;
        let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
        let scratchpads = ((((hcsparams2 >> 27) & 0x1F) << 5) | ((hcsparams2 >> 21) & 0x1F)) as u8;
        if cap_length == 0 || max_ports == 0 {
            return None;
        }

        let op = base.add(cap_length as usize);
        let page_size = read32(op, 0x08);
        // This path is intentionally observational. VDBA owns controller
        // initialization and device enumeration; bringing up the legacy
        // controller here would reset it a second time and invalidate slots,
        // rings, or a keyboard already selected by VDBA.
        let (connected_ports, enabled_ports, powered_ports, portsc_raw) = scan_ports(op, max_ports);

        Some(XhciInfo {
            mmio_base: controller.mmio_base,
            cap_length,
            hci_version,
            max_slots,
            max_ports,
            max_interrupts,
            page_size,
            connected_ports,
            enabled_ports,
            powered_ports,
            reset_ports: 0,
            portsc_raw,
            scratchpads,
            basic_started: false,
            ownership_handoff: false,
        })
    }
}

pub fn reset_port(controller: XhciController, port_number: u8) -> Option<XhciInfo> {
    if controller.mmio_base == 0 || port_number == 0 {
        return None;
    }

    unsafe {
        let base = map_mmio_1gb(controller.mmio_base);

        let cap_length = read8(base, 0x00);
        let hci_version = read16(base, 0x02);
        let hcsparams1 = read32(base, 0x04);
        let hcsparams2 = read32(base, 0x08);
        let hccparams1 = read32(base, 0x10);
        let max_slots = (hcsparams1 & 0xFF) as u8;
        let max_interrupts = ((hcsparams1 >> 8) & 0x7FF) as u16;
        let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
        let scratchpads = ((((hcsparams2 >> 27) & 0x1F) << 5) | ((hcsparams2 >> 21) & 0x1F)) as u8;

        if cap_length == 0 || max_ports == 0 || port_number > max_ports {
            return None;
        }

        let op = base.add(cap_length as usize);
        let page_size = read32(op, 0x08);
        let ownership_handoff = bios_os_handoff(base, hccparams1);
        let basic_started = basic_bringup(base, op, max_slots, scratchpads);

        power_ports(op as *mut u8, max_ports);
        wait_for_ports_to_settle();
        let reset_ports = if reset_one_port(op as *mut u8, port_number - 1) {
            1
        } else {
            0
        };
        wait_for_ports_to_settle();
        let (connected_ports, enabled_ports, powered_ports, portsc_raw) = scan_ports(op, max_ports);

        Some(XhciInfo {
            mmio_base: controller.mmio_base,
            cap_length,
            hci_version,
            max_slots,
            max_ports,
            max_interrupts,
            page_size,
            connected_ports,
            enabled_ports,
            powered_ports,
            reset_ports,
            portsc_raw,
            scratchpads,
            basic_started,
            ownership_handoff,
        })
    }
}

pub fn init_keyboard(controller: XhciController) -> bool {
    init_keyboard_on_port(controller, 0)
}

pub fn init_keyboard_on_port(controller: XhciController, only_port: u8) -> bool {
    if controller.mmio_base == 0 {
        return false;
    }

    unsafe {
        KBD_STAGE = 1;
        KBD_LAST_COMPLETION = 0;
        KBD_LAST_PORT = 0;
        KBD_SLOT = 0;
        KBD_EP_INDEX = 0;
        KBD_EP_DOORBELL = core::ptr::null_mut();

        let base = map_mmio_1gb(controller.mmio_base);
        let cap_length = read8(base, 0x00);
        let hcsparams1 = read32(base, 0x04);
        let hcsparams2 = read32(base, 0x08);
        let hccparams1 = read32(base, 0x10);
        let dboff = read32(base, 0x14) as usize;
        let max_slots = (hcsparams1 & 0xFF) as u8;
        let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
        let scratchpads = ((((hcsparams2 >> 27) & 0x1F) << 5) | ((hcsparams2 >> 21) & 0x1F)) as u8;
        let context_size = if hccparams1 & (1 << 2) != 0 {
            64usize
        } else {
            32usize
        };

        if cap_length == 0 || dboff == 0 || max_ports == 0 {
            return false;
        }

        let op = base.add(cap_length as usize);
        let _ = bios_os_handoff(base, hccparams1);
        reset_keyboard_state();
        BASIC_STARTED = false;
        if !basic_bringup(base, op, max_slots, scratchpads) {
            return false;
        }
        power_ports(op as *mut u8, max_ports);
        wait_for_ports_to_settle();
        let _ = reset_connected_ports(op as *mut u8, max_ports);
        wait_for_ports_to_settle();

        for port in 0..max_ports.min(32) {
            if only_port != 0 && only_port != port + 1 {
                continue;
            }
            let portsc = read32(op, 0x400 + port as usize * 0x10);
            if portsc & (PORTSC_CCS | PORTSC_PED) != (PORTSC_CCS | PORTSC_PED) {
                continue;
            }
            KBD_LAST_PORT = port + 1;
            if try_keyboard_on_port(base, op, dboff, context_size, port + 1, portsc) {
                KBD_STAGE = 11;
                return true;
            }
            if only_port != 0 {
                break;
            }
        }
    }

    false
}

pub fn keyboard_debug() -> KeyboardDebug {
    unsafe {
        KeyboardDebug {
            ready: KBD_SLOT != 0 && KBD_EP_INDEX != 0 && !KBD_EP_DOORBELL.is_null(),
            stage: KBD_STAGE,
            completion: KBD_LAST_COMPLETION,
            port: KBD_LAST_PORT,
            slot: KBD_SLOT,
            class: KBD_DEVICE_CLASS,
            subclass: KBD_DEVICE_SUBCLASS,
            protocol: KBD_DEVICE_PROTOCOL,
            iface_class: KBD_INTERFACE_CLASS,
            iface_subclass: KBD_INTERFACE_SUBCLASS,
            iface_protocol: KBD_INTERFACE_PROTOCOL,
            endpoint_addr: KBD_ENDPOINT_ADDR,
            endpoint_attrs: KBD_ENDPOINT_ATTRS,
        }
    }
}

pub fn keyboard_stage_name(stage: u8) -> &'static str {
    match stage {
        0 => "idle",
        1 => "scan",
        2 => "enable-slot",
        3 => "address",
        4 => "get-device",
        5 => "get-cfg9",
        6 => "get-config",
        7 => "find-hid",
        8 => "set-config",
        9 => "set-protocol",
        10 => "config-ep",
        11 => "ready",
        _ => "unknown",
    }
}

pub fn poll_keyboard() {
    unsafe {
        if KBD_SLOT == 0 || KBD_EP_INDEX == 0 || KBD_EP_DOORBELL.is_null() {
            return;
        }

        core::ptr::write_bytes(core::ptr::addr_of_mut!(KEYBOARD_REPORT) as *mut u8, 0, 8);
        let buffer = core::ptr::addr_of!(KEYBOARD_REPORT) as u64;
        if !submit_interrupt_in(buffer, 8) {
            return;
        }
        if !wait_transfer_event(KBD_SLOT, KBD_EP_INDEX, 50_000) {
            return;
        }
        handle_keyboard_report();
    }
}

pub fn basic_started() -> bool {
    unsafe { BASIC_STARTED }
}

unsafe fn reset_keyboard_state() {
    KBD_SLOT = 0;
    KBD_EP_INDEX = 0;
    KBD_EP_DOORBELL = core::ptr::null_mut();
    CONTROL_ENQUEUE = 0;
    CONTROL_CYCLE = 1;
    KBD_RING_ENQUEUE = 0;
    KBD_RING_CYCLE = 1;
    KBD_LAST_KEYS = [0; 6];
    KBD_LAST_COMPLETION = 0;
}

unsafe fn basic_bringup(base: *const u8, op: *const u8, max_slots: u8, scratchpads: u8) -> bool {
    if BASIC_STARTED {
        return true;
    }

    let cap = base;
    let dboff = read32(cap, 0x14) as usize;
    let rtsoff = read32(cap, 0x18) as usize;
    if dboff == 0 || rtsoff == 0 {
        return false;
    }

    // Stop the controller if firmware left it running.
    let mut usbcmd = read32(op, 0x00);
    if usbcmd & USBCMD_RUN != 0 {
        write32(op as *mut u8, 0x00, usbcmd & !USBCMD_RUN);
        if !wait_status(op, USBSTS_HALTED, true) {
            return false;
        }
    }

    // Reset controller and wait for "controller not ready" to clear.
    usbcmd = read32(op, 0x00);
    write32(op as *mut u8, 0x00, usbcmd | USBCMD_RESET);
    if !wait_command_clear(op, USBCMD_RESET) || !wait_status(op, USBSTS_CNR, false) {
        return false;
    }

    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(COMMAND_RING) as *mut u8,
        0,
        core::mem::size_of::<TrbRing>(),
    );
    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(EVENT_RING) as *mut u8,
        0,
        core::mem::size_of::<EventRing>(),
    );
    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(DCBAA) as *mut u8,
        0,
        core::mem::size_of::<Dcbaa>(),
    );
    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(ERST) as *mut u8,
        0,
        core::mem::size_of::<Erst>(),
    );

    setup_scratchpads(scratchpads);

    let cmd_ring = core::ptr::addr_of!(COMMAND_RING.trbs) as u64;
    let event_ring = core::ptr::addr_of!(EVENT_RING.trbs) as u64;
    let erst = core::ptr::addr_of!(ERST.entries) as u64;
    let dcbaa = core::ptr::addr_of!(DCBAA.entries) as u64;

    // Link TRB at the end of command ring points back to the first TRB.
    COMMAND_RING.trbs[CMD_RING_TRBS - 1][0] = cmd_ring as u32;
    COMMAND_RING.trbs[CMD_RING_TRBS - 1][1] = (cmd_ring >> 32) as u32;
    COMMAND_RING.trbs[CMD_RING_TRBS - 1][3] = (TRB_TYPE_LINK << 10) | 0x3;
    CMD_ENQUEUE = 0;
    CMD_CYCLE = 1;
    EVENT_DEQUEUE = 0;
    EVENT_CYCLE = 1;
    EVENT_ERDP = core::ptr::null_mut();

    ERST.entries[0][0] = event_ring as u32;
    ERST.entries[0][1] = (event_ring >> 32) as u32;
    ERST.entries[0][2] = EVENT_RING_TRBS as u32;
    ERST.entries[0][3] = 0;

    write64(op as *mut u8, 0x30, dcbaa);
    write64(op as *mut u8, 0x18, cmd_ring | 1);
    write32(op as *mut u8, 0x38, max_slots.min(32) as u32);

    let runtime = (cap as usize + rtsoff) as *mut u8;
    let interrupter0 = runtime.add(0x20);
    write32(interrupter0, 0x08, 1);
    write64(interrupter0, 0x10, erst);
    write64(interrupter0, 0x18, event_ring);
    EVENT_ERDP = interrupter0.add(0x18);

    write32(op as *mut u8, 0x00, read32(op, 0x00) | USBCMD_RUN);
    if !wait_status(op, USBSTS_HALTED, false) {
        return false;
    }

    // Ring doorbell 0 once; later command code will own producer indices.
    let doorbells = (cap as usize + dboff) as *mut u32;
    core::ptr::write_volatile(doorbells, 0);

    BASIC_STARTED = true;
    true
}

unsafe fn power_ports(op: *mut u8, max_ports: u8) {
    for port in 0..max_ports.min(32) {
        let offset = 0x400 + port as usize * 0x10;
        let portsc = read32(op as *const u8, offset);
        write32(
            op,
            offset,
            (portsc & PORTSC_RW_PRESERVE) | PORTSC_PP | PORTSC_CHANGE_BITS,
        );
    }

    for _ in 0..200_000 {
        core::hint::spin_loop();
    }
}

unsafe fn bios_os_handoff(base: *const u8, hccparams1: u32) -> bool {
    let mut offset = ((hccparams1 >> 16) & 0xFFFF) as usize * 4;
    let mut hops = 0;

    while offset != 0 && hops < 32 {
        let cap = read32(base, offset);
        let cap_id = cap & 0xFF;
        let next = ((cap >> 8) & 0xFF) as usize * 4;

        if cap_id == XHCI_EXT_CAP_LEGACY_SUPPORT {
            let legsup = offset;
            let mut value = read32(base, legsup);
            value |= 1 << 24; // OS Owned Semaphore
            write32(base as *mut u8, legsup, value);

            for _ in 0..1_000_000 {
                value = read32(base, legsup);
                if value & (1 << 16) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }

            // Clear legacy SMI enables/status bits so firmware stops poking USB.
            write32(base as *mut u8, legsup + 4, 0xFFFF_0000);
            return read32(base, legsup) & (1 << 24) != 0;
        }

        if next == 0 {
            break;
        }
        offset += next;
        hops += 1;
    }

    false
}

unsafe fn reset_connected_ports(op: *mut u8, max_ports: u8) -> u8 {
    let mut reset_ports = 0u8;

    for port in 0..max_ports.min(32) {
        if reset_one_port(op, port) {
            reset_ports = reset_ports.saturating_add(1);
        }
    }

    reset_ports
}

unsafe fn reset_one_port(op: *mut u8, port: u8) -> bool {
    let offset = 0x400 + port as usize * 0x10;
    let portsc = read32(op as *const u8, offset);
    if portsc & PORTSC_CCS == 0 || portsc & PORTSC_PED != 0 {
        return false;
    }

    write32(
        op,
        offset,
        (portsc & PORTSC_RW_PRESERVE) | PORTSC_PP | PORTSC_PR | PORTSC_CHANGE_BITS,
    );

    for _ in 0..1_000_000 {
        if read32(op as *const u8, offset) & PORTSC_PR == 0 {
            break;
        }
        core::hint::spin_loop();
    }

    for _ in 0..1_000_000 {
        core::hint::spin_loop();
    }

    let after = read32(op as *const u8, offset);
    write32(
        op,
        offset,
        (after & PORTSC_RW_PRESERVE) | PORTSC_PP | PORTSC_CHANGE_BITS,
    );
    true
}

fn wait_for_ports_to_settle() {
    for _ in 0..10_000_000 {
        core::hint::spin_loop();
    }
}

unsafe fn scan_ports(op: *const u8, max_ports: u8) -> (u8, u8, u8, [u32; MAX_DEBUG_PORTS]) {
    let mut connected_ports = 0u8;
    let mut enabled_ports = 0u8;
    let mut powered_ports = 0u8;
    let mut portsc_raw = [0u32; MAX_DEBUG_PORTS];

    for port in 0..max_ports.min(32) {
        let portsc = read32(op, 0x400 + port as usize * 0x10);
        if (port as usize) < MAX_DEBUG_PORTS {
            portsc_raw[port as usize] = portsc;
        }
        if portsc & PORTSC_CCS != 0 {
            connected_ports = connected_ports.saturating_add(1);
        }
        if portsc & PORTSC_PED != 0 {
            enabled_ports = enabled_ports.saturating_add(1);
        }
        if portsc & PORTSC_PP != 0 {
            powered_ports = powered_ports.saturating_add(1);
        }
    }

    (connected_ports, enabled_ports, powered_ports, portsc_raw)
}

unsafe fn setup_scratchpads(count: u8) {
    let count = (count as usize).min(MAX_SCRATCHPADS);
    if count == 0 {
        return;
    }

    let pages = core::ptr::addr_of!(SCRATCHPAD_PAGES.bytes) as u64;
    for (i, ptr) in SCRATCHPAD_POINTERS.iter_mut().enumerate().take(count) {
        *ptr = pages + (i as u64 * 4096);
    }

    DCBAA.entries[0] = core::ptr::addr_of!(SCRATCHPAD_POINTERS) as u64;
}

unsafe fn try_keyboard_on_port(
    base: *const u8,
    _op: *const u8,
    dboff: usize,
    context_size: usize,
    port_number: u8,
    portsc: u32,
) -> bool {
    KBD_STAGE = 2;
    KBD_SLOT = 0;
    KBD_EP_INDEX = 0;
    KBD_EP_DOORBELL = core::ptr::null_mut();
    KBD_LAST_COMPLETION = 0;
    KBD_DEVICE_CLASS = 0;
    KBD_DEVICE_SUBCLASS = 0;
    KBD_DEVICE_PROTOCOL = 0;
    KBD_INTERFACE_CLASS = 0;
    KBD_INTERFACE_SUBCLASS = 0;
    KBD_INTERFACE_PROTOCOL = 0;
    KBD_ENDPOINT_ADDR = 0;
    KBD_ENDPOINT_ATTRS = 0;
    let slot = match enable_slot(base, dboff) {
        Some(slot) => slot,
        None => return false,
    };
    KBD_SLOT = slot;

    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(INPUT_CONTEXT) as *mut u8,
        0,
        core::mem::size_of::<ContextStore>(),
    );
    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(DEVICE_CONTEXT) as *mut u8,
        0,
        core::mem::size_of::<ContextStore>(),
    );
    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(CONTROL_RING) as *mut u8,
        0,
        core::mem::size_of::<EpRing>(),
    );
    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(INTERRUPT_RING) as *mut u8,
        0,
        core::mem::size_of::<EpRing>(),
    );

    let input = core::ptr::addr_of_mut!(INPUT_CONTEXT.bytes) as *mut u8;
    let device = core::ptr::addr_of!(DEVICE_CONTEXT.bytes) as u64;
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(DCBAA.entries[slot as usize]),
        device,
    );

    write_ctx(input, context_size, 0, 1, 0x3); // Add Slot + EP0 contexts.
    let speed = ((portsc >> 10) & 0xF).max(1);
    let slot_ctx = input.add(context_size);
    write_ctx_raw(slot_ctx, 0, (speed << 20) | (1 << 27));
    write_ctx_raw(slot_ctx, 1, (port_number as u32) << 16);

    let control_ring = core::ptr::addr_of!(CONTROL_RING.trbs) as u64;
    CONTROL_RING.trbs[EP_RING_TRBS - 1][0] = control_ring as u32;
    CONTROL_RING.trbs[EP_RING_TRBS - 1][1] = (control_ring >> 32) as u32;
    CONTROL_RING.trbs[EP_RING_TRBS - 1][3] = (TRB_TYPE_LINK << 10) | 0x3;
    CONTROL_ENQUEUE = 0;
    CONTROL_CYCLE = 1;

    let ep0 = input.add(context_size * 2);
    let ep0_mps = 8u32;
    write_ctx_raw(ep0, 1, (3 << 1) | (4 << 3) | (ep0_mps << 16));
    write_ctx_raw(ep0, 2, (control_ring as u32) | 1);
    write_ctx_raw(ep0, 3, (control_ring >> 32) as u32);
    write_ctx_raw(ep0, 4, 8);

    KBD_STAGE = 3;
    compiler_fence(Ordering::SeqCst);
    if !address_device(
        base,
        dboff,
        slot,
        core::ptr::addr_of!(INPUT_CONTEXT.bytes) as u64,
    ) {
        let _ = disable_slot(base, dboff, slot);
        return false;
    }
    KBD_EP_DOORBELL = (base as usize + dboff + slot as usize * 4) as *mut u32;

    KBD_STAGE = 4;
    let mut dev_desc = [0u8; 18];
    if !control_get_descriptor(slot, DESC_DEVICE, 0, &mut dev_desc) {
        let _ = disable_slot(base, dboff, slot);
        return false;
    }
    KBD_DEVICE_CLASS = dev_desc[4];
    KBD_DEVICE_SUBCLASS = dev_desc[5];
    KBD_DEVICE_PROTOCOL = dev_desc[6];

    KBD_STAGE = 5;
    let mut cfg9 = [0u8; 9];
    if !control_get_descriptor(slot, DESC_CONFIGURATION, 0, &mut cfg9) || cfg9[1] != 2 {
        let _ = disable_slot(base, dboff, slot);
        return false;
    }
    let total_len = ((cfg9[3] as usize) << 8) | cfg9[2] as usize;
    let cfg_len = total_len.min(128);
    KBD_STAGE = 6;
    let mut cfg = [0u8; 128];
    if !control_get_descriptor(slot, DESC_CONFIGURATION, 0, &mut cfg[..cfg_len]) {
        let _ = disable_slot(base, dboff, slot);
        return false;
    }

    KBD_STAGE = 7;
    let (interface, ep_addr, ep_mps, interval) = match find_keyboard_endpoint(&cfg[..cfg_len]) {
        Some(info) => info,
        None => {
            let _ = disable_slot(base, dboff, slot);
            return false;
        }
    };

    KBD_STAGE = 8;
    if !control_set_configuration(slot, cfg[5]) {
        let _ = disable_slot(base, dboff, slot);
        return false;
    }
    KBD_STAGE = 9;
    let _ = control_set_protocol_boot(slot, interface);

    KBD_STAGE = 10;
    if !configure_interrupt_endpoint(base, dboff, slot, context_size, ep_addr, ep_mps, interval) {
        let _ = disable_slot(base, dboff, slot);
        return false;
    }

    true
}

unsafe fn enable_slot(base: *const u8, dboff: usize) -> Option<u8> {
    submit_command([0, 0, 0, TRB_TYPE_ENABLE_SLOT << 10], base, dboff)
}

unsafe fn disable_slot(base: *const u8, dboff: usize, slot: u8) -> Option<u8> {
    if slot == 0 {
        return None;
    }
    submit_command(
        [
            0,
            0,
            0,
            (TRB_TYPE_DISABLE_SLOT << 10) | ((slot as u32) << 24),
        ],
        base,
        dboff,
    )
}

unsafe fn address_device(base: *const u8, dboff: usize, slot: u8, input_ctx: u64) -> bool {
    submit_command(
        [
            input_ctx as u32,
            (input_ctx >> 32) as u32,
            0,
            (TRB_TYPE_ADDRESS_DEVICE << 10) | ((slot as u32) << 24),
        ],
        base,
        dboff,
    )
    .is_some()
}

unsafe fn configure_interrupt_endpoint(
    base: *const u8,
    dboff: usize,
    slot: u8,
    context_size: usize,
    ep_addr: u8,
    mps: u16,
    interval: u8,
) -> bool {
    let ep_num = ep_addr & 0x0F;
    let ep_index = ep_num * 2 + if ep_addr & 0x80 != 0 { 1 } else { 0 };
    if ep_index == 0 || (ep_index as usize + 1) * context_size >= 4096 {
        return false;
    }

    core::ptr::write_bytes(
        core::ptr::addr_of_mut!(INPUT_CONTEXT) as *mut u8,
        0,
        core::mem::size_of::<ContextStore>(),
    );
    let input = core::ptr::addr_of_mut!(INPUT_CONTEXT.bytes) as *mut u8;
    write_ctx(input, context_size, 0, 1, 1 | (1u32 << ep_index));

    let slot_ctx = input.add(context_size);
    let device = core::ptr::addr_of!(DEVICE_CONTEXT.bytes) as *const u8;
    core::ptr::copy_nonoverlapping(device, slot_ctx, context_size);
    let slot0 = read_ctx_raw(slot_ctx, 0);
    write_ctx_raw(
        slot_ctx,
        0,
        (slot0 & !(0x1F << 27)) | ((ep_index as u32) << 27),
    );

    let int_ring = core::ptr::addr_of!(INTERRUPT_RING.trbs) as u64;
    INTERRUPT_RING.trbs[EP_RING_TRBS - 1][0] = int_ring as u32;
    INTERRUPT_RING.trbs[EP_RING_TRBS - 1][1] = (int_ring >> 32) as u32;
    INTERRUPT_RING.trbs[EP_RING_TRBS - 1][3] = (TRB_TYPE_LINK << 10) | 0x3;

    // Input Context starts with the Input Control Context. Device Context Index
    // 0 (slot) therefore lives at +1, EP0 DCI 1 at +2, EP1 IN DCI 3 at +4.
    let ep_ctx = input.add(context_size * (ep_index as usize + 1));
    let interval_value = if interval == 0 {
        0
    } else {
        (interval - 1).min(15) as u32
    };
    write_ctx_raw(ep_ctx, 0, interval_value << 16);
    write_ctx_raw(ep_ctx, 1, (3 << 1) | (7 << 3) | ((mps as u32) << 16));
    write_ctx_raw(ep_ctx, 2, (int_ring as u32) | 1);
    write_ctx_raw(ep_ctx, 3, (int_ring >> 32) as u32);
    write_ctx_raw(ep_ctx, 4, ((mps as u32) << 16) | 8);

    let input_ctx = core::ptr::addr_of!(INPUT_CONTEXT.bytes) as u64;
    let ok = submit_command(
        [
            input_ctx as u32,
            (input_ctx >> 32) as u32,
            0,
            (TRB_TYPE_CONFIGURE_ENDPOINT << 10) | ((slot as u32) << 24),
        ],
        base,
        dboff,
    )
    .is_some();

    if ok {
        KBD_SLOT = slot;
        KBD_EP_INDEX = ep_index;
        KBD_EP_DOORBELL = (base as usize + dboff + slot as usize * 4) as *mut u32;
        KBD_RING_ENQUEUE = 0;
        KBD_RING_CYCLE = 1;
        KBD_LAST_KEYS = [0; 6];
    }

    ok
}

unsafe fn submit_command(mut trb: [u32; 4], base: *const u8, dboff: usize) -> Option<u8> {
    KBD_LAST_COMPLETION = 0;
    let idx = CMD_ENQUEUE;
    trb[3] = (trb[3] & !1) | CMD_CYCLE;
    write_command_trb(idx, trb);

    CMD_ENQUEUE += 1;
    if CMD_ENQUEUE >= CMD_RING_TRBS - 1 {
        CMD_ENQUEUE = 0;
        CMD_CYCLE ^= 1;
    }

    let doorbells = (base as usize + dboff) as *mut u32;
    compiler_fence(Ordering::SeqCst);
    core::ptr::write_volatile(doorbells, 0);
    wait_command_event()
}

unsafe fn wait_command_event() -> Option<u8> {
    for _ in 0..2_000_000 {
        if let Some(event) = next_event() {
            let trb_type = (event[3] >> 10) & 0x3F;
            if trb_type == TRB_TYPE_COMMAND_COMPLETION_EVENT {
                let completion = (event[2] >> 24) & 0xFF;
                KBD_LAST_COMPLETION = completion as u8;
                if completion == 1 {
                    return Some((event[3] >> 24) as u8);
                }
                return None;
            }
        }
        core::hint::spin_loop();
    }
    None
}

unsafe fn next_event() -> Option<[u32; 4]> {
    let trb = read_event_trb(EVENT_DEQUEUE);
    if (trb[3] & 1) != EVENT_CYCLE {
        return None;
    }

    EVENT_DEQUEUE += 1;
    if EVENT_DEQUEUE >= EVENT_RING_TRBS {
        EVENT_DEQUEUE = 0;
        EVENT_CYCLE ^= 1;
    }
    if !EVENT_ERDP.is_null() {
        let next = core::ptr::addr_of!(EVENT_RING.trbs[EVENT_DEQUEUE]) as u64;
        write64(EVENT_ERDP, 0, next | (1 << 3));
    }
    Some(trb)
}

unsafe fn read_event_trb(index: usize) -> [u32; 4] {
    [
        core::ptr::read_volatile(core::ptr::addr_of!(EVENT_RING.trbs[index][0])),
        core::ptr::read_volatile(core::ptr::addr_of!(EVENT_RING.trbs[index][1])),
        core::ptr::read_volatile(core::ptr::addr_of!(EVENT_RING.trbs[index][2])),
        core::ptr::read_volatile(core::ptr::addr_of!(EVENT_RING.trbs[index][3])),
    ]
}

unsafe fn write_command_trb(index: usize, trb: [u32; 4]) {
    core::ptr::write_volatile(core::ptr::addr_of_mut!(COMMAND_RING.trbs[index][0]), trb[0]);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(COMMAND_RING.trbs[index][1]), trb[1]);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(COMMAND_RING.trbs[index][2]), trb[2]);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(COMMAND_RING.trbs[index][3]), trb[3]);
}

unsafe fn control_get_descriptor(slot: u8, desc_type: u16, index: u16, out: &mut [u8]) -> bool {
    let len = out.len().min(256);
    if len == 0 {
        return false;
    }

    core::ptr::write_bytes(core::ptr::addr_of_mut!(CONTROL_DATA) as *mut u8, 0, 256);
    let setup = setup_packet(
        0x80,
        REQUEST_GET_DESCRIPTOR,
        (desc_type << 8) | index,
        0,
        len as u16,
    );
    if !control_transfer(
        slot,
        setup,
        true,
        core::ptr::addr_of!(CONTROL_DATA) as u64,
        len as u32,
    ) {
        return false;
    }

    for i in 0..len {
        out[i] = core::ptr::read_volatile(core::ptr::addr_of!(CONTROL_DATA[i]));
    }
    true
}

unsafe fn control_set_configuration(slot: u8, config: u8) -> bool {
    let setup = setup_packet(0x00, REQUEST_SET_CONFIGURATION, config as u16, 0, 0);
    control_transfer(slot, setup, false, 0, 0)
}

unsafe fn control_set_protocol_boot(slot: u8, interface: u8) -> bool {
    let setup = setup_packet(0x21, REQUEST_SET_PROTOCOL, 0, interface as u16, 0);
    control_transfer(slot, setup, false, 0, 0)
}

fn setup_packet(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> u64 {
    (request_type as u64)
        | ((request as u64) << 8)
        | ((value as u64) << 16)
        | ((index as u64) << 32)
        | ((length as u64) << 48)
}

unsafe fn control_transfer(slot: u8, setup: u64, data_in: bool, data_ptr: u64, len: u32) -> bool {
    KBD_LAST_COMPLETION = 0;
    let transfer_type = if len == 0 {
        0
    } else if data_in {
        3
    } else {
        2
    };
    push_control_trb([
        setup as u32,
        (setup >> 32) as u32,
        8,
        (TRB_TYPE_SETUP_STAGE << 10) | (transfer_type << 16) | (1 << 6),
    ]);

    if len != 0 {
        push_control_trb([
            data_ptr as u32,
            (data_ptr >> 32) as u32,
            len,
            (TRB_TYPE_DATA_STAGE << 10) | (if data_in { 1 << 16 } else { 0 }),
        ]);
    }

    push_control_trb([
        0,
        0,
        0,
        (TRB_TYPE_STATUS_STAGE << 10) | (if data_in { 0 } else { 1 << 16 }) | (1 << 5),
    ]);

    let doorbell = core::ptr::addr_of!(KBD_EP_DOORBELL).read();
    if doorbell.is_null() {
        return false;
    }
    compiler_fence(Ordering::SeqCst);
    core::ptr::write_volatile(doorbell, 1);
    wait_transfer_event(slot, 1, 2_000_000)
}

unsafe fn push_control_trb(mut trb: [u32; 4]) {
    trb[3] = (trb[3] & !1) | CONTROL_CYCLE;
    write_control_trb(CONTROL_ENQUEUE, trb);
    CONTROL_ENQUEUE += 1;
    if CONTROL_ENQUEUE >= EP_RING_TRBS - 1 {
        CONTROL_ENQUEUE = 0;
        CONTROL_CYCLE ^= 1;
    }
}

unsafe fn write_control_trb(index: usize, trb: [u32; 4]) {
    core::ptr::write_volatile(core::ptr::addr_of_mut!(CONTROL_RING.trbs[index][0]), trb[0]);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(CONTROL_RING.trbs[index][1]), trb[1]);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(CONTROL_RING.trbs[index][2]), trb[2]);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(CONTROL_RING.trbs[index][3]), trb[3]);
}

unsafe fn wait_transfer_event(slot: u8, ep_index: u8, timeout: usize) -> bool {
    for _ in 0..timeout {
        if let Some(event) = next_event() {
            let trb_type = (event[3] >> 10) & 0x3F;
            if trb_type == TRB_TYPE_PORT_STATUS_CHANGE_EVENT {
                continue;
            }
            if trb_type == TRB_TYPE_TRANSFER_EVENT {
                let completion = (event[2] >> 24) & 0xFF;
                KBD_LAST_COMPLETION = completion as u8;
                let event_slot = (event[3] >> 24) as u8;
                let event_ep = ((event[3] >> 16) & 0x1F) as u8;
                if completion == 1 && event_slot == slot && event_ep == ep_index {
                    return true;
                }
            }
        }
        core::hint::spin_loop();
    }
    false
}

fn find_keyboard_endpoint(cfg: &[u8]) -> Option<(u8, u8, u16, u8)> {
    let mut i = 0usize;
    let mut hid_interface = None;
    let mut boot_keyboard_interface = None;

    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len == 0 || i + len > cfg.len() {
            break;
        }
        let dtype = cfg[i + 1];

        if dtype == 4 && len >= 9 {
            let iface = cfg[i + 2];
            let class = cfg[i + 5];
            let subclass = cfg[i + 6];
            let protocol = cfg[i + 7];
            if class == USB_CLASS_HID {
                unsafe {
                    KBD_INTERFACE_CLASS = class;
                    KBD_INTERFACE_SUBCLASS = subclass;
                    KBD_INTERFACE_PROTOCOL = protocol;
                }
                hid_interface = Some(iface);
                boot_keyboard_interface =
                    if subclass == HID_SUBCLASS_BOOT && protocol == HID_PROTOCOL_KEYBOARD {
                        Some(iface)
                    } else {
                        None
                    };
            } else {
                hid_interface = None;
                boot_keyboard_interface = None;
            }
        } else if dtype == 5 && len >= 7 {
            if let Some(iface) = boot_keyboard_interface.or(hid_interface) {
                let ep_addr = cfg[i + 2];
                let attrs_raw = cfg[i + 3];
                let attrs = attrs_raw & 0x3;
                if ep_addr & 0x80 != 0 && attrs == 3 {
                    let mps = (cfg[i + 4] as u16) | ((cfg[i + 5] as u16) << 8);
                    let interval = cfg[i + 6];
                    unsafe {
                        KBD_ENDPOINT_ADDR = ep_addr;
                        KBD_ENDPOINT_ATTRS = attrs_raw;
                    }
                    return Some((iface, ep_addr, mps.max(8), interval));
                }
            }
        }

        i += len;
    }

    None
}

unsafe fn submit_interrupt_in(buffer: u64, len: u32) -> bool {
    let idx = KBD_RING_ENQUEUE;
    write_interrupt_trb(
        idx,
        [
            buffer as u32,
            (buffer >> 32) as u32,
            len,
            (TRB_TYPE_NORMAL << 10) | (1 << 5) | KBD_RING_CYCLE,
        ],
    );

    KBD_RING_ENQUEUE += 1;
    if KBD_RING_ENQUEUE >= EP_RING_TRBS - 1 {
        KBD_RING_ENQUEUE = 0;
        KBD_RING_CYCLE ^= 1;
    }

    compiler_fence(Ordering::SeqCst);
    core::ptr::write_volatile(KBD_EP_DOORBELL, KBD_EP_INDEX as u32);
    true
}

unsafe fn write_interrupt_trb(index: usize, trb: [u32; 4]) {
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(INTERRUPT_RING.trbs[index][0]),
        trb[0],
    );
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(INTERRUPT_RING.trbs[index][1]),
        trb[1],
    );
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(INTERRUPT_RING.trbs[index][2]),
        trb[2],
    );
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(INTERRUPT_RING.trbs[index][3]),
        trb[3],
    );
}

#[allow(clippy::needless_range_loop)]
unsafe fn handle_keyboard_report() {
    let mods = core::ptr::read_volatile(core::ptr::addr_of!(KEYBOARD_REPORT[0]));
    let shift = mods & 0x22 != 0;
    for i in 2..8 {
        let key = core::ptr::read_volatile(core::ptr::addr_of!(KEYBOARD_REPORT[i]));
        if key == 0 || key_in_last_report(key) {
            continue;
        }
        if let Some(ch) = hid_key_to_ascii(key, shift) {
            crate::keyboard::push_ascii(ch);
        }
    }
    for i in 0..6 {
        KBD_LAST_KEYS[i] = core::ptr::read_volatile(core::ptr::addr_of!(KEYBOARD_REPORT[i + 2]));
    }
}

unsafe fn key_in_last_report(key: u8) -> bool {
    for &k in &KBD_LAST_KEYS {
        if k == key {
            return true;
        }
    }
    false
}

fn hid_key_to_ascii(key: u8, shift: bool) -> Option<u8> {
    match key {
        0x04..=0x1D => {
            let base = if shift { b'A' } else { b'a' };
            Some(base + (key - 0x04))
        }
        0x1E..=0x26 => {
            let normal = b"123456789";
            let shifted = b"!@#$%^&*(";
            Some(if shift {
                shifted[(key - 0x1E) as usize]
            } else {
                normal[(key - 0x1E) as usize]
            })
        }
        0x27 => Some(if shift { b')' } else { b'0' }),
        0x28 => Some(b'\n'),
        0x29 => Some(0x1B),
        0x2A => Some(0x08),
        0x2B => Some(b'\t'),
        0x2C => Some(b' '),
        0x2D => Some(if shift { b'_' } else { b'-' }),
        0x2E => Some(if shift { b'+' } else { b'=' }),
        0x2F => Some(if shift { b'{' } else { b'[' }),
        0x30 => Some(if shift { b'}' } else { b']' }),
        0x31 => Some(if shift { b'|' } else { b'\\' }),
        0x33 => Some(if shift { b':' } else { b';' }),
        0x34 => Some(if shift { b'"' } else { b'\'' }),
        0x35 => Some(if shift { b'~' } else { b'`' }),
        0x36 => Some(if shift { b'<' } else { b',' }),
        0x37 => Some(if shift { b'>' } else { b'.' }),
        0x38 => Some(if shift { b'?' } else { b'/' }),
        _ => None,
    }
}

unsafe fn write_ctx(base: *mut u8, context_size: usize, ctx: usize, dword: usize, value: u32) {
    write_ctx_raw(base.add(ctx * context_size), dword, value);
}

unsafe fn write_ctx_raw(ctx: *mut u8, dword: usize, value: u32) {
    core::ptr::write_volatile(ctx.add(dword * 4) as *mut u32, value);
}

unsafe fn read_ctx_raw(ctx: *const u8, dword: usize) -> u32 {
    core::ptr::read_volatile(ctx.add(dword * 4) as *const u32)
}

unsafe fn wait_status(op: *const u8, bit: u32, set: bool) -> bool {
    for _ in 0..1_000_000 {
        let value = read32(op, 0x04);
        if ((value & bit) != 0) == set {
            return true;
        }
    }
    false
}

unsafe fn wait_command_clear(op: *const u8, bit: u32) -> bool {
    for _ in 0..1_000_000 {
        if read32(op, 0x00) & bit == 0 {
            return true;
        }
    }
    false
}

unsafe fn map_mmio_1gb(phys: u64) -> *const u8 {
    if phys < 0x1_0000_0000 {
        phys as *const u8
    } else {
        match crate::paging::map_mmio(
            crate::paging::PhysAddr(phys),
            0x10000,
            crate::paging::PageTableFlags::PRESENT
                | crate::paging::PageTableFlags::WRITABLE
                | crate::paging::PageTableFlags::CACHE_DISABLE,
        ) {
            Ok(region) => region.virt_addr().as_u64() as *const u8,
            Err(_) => phys as *const u8,
        }
    }
}

unsafe fn read8(base: *const u8, offset: usize) -> u8 {
    core::ptr::read_volatile(base.add(offset))
}

unsafe fn read16(base: *const u8, offset: usize) -> u16 {
    core::ptr::read_volatile(base.add(offset) as *const u16)
}

unsafe fn read32(base: *const u8, offset: usize) -> u32 {
    core::ptr::read_volatile(base.add(offset) as *const u32)
}

unsafe fn write32(base: *mut u8, offset: usize, value: u32) {
    core::ptr::write_volatile(base.add(offset) as *mut u32, value);
}

unsafe fn write64(base: *mut u8, offset: usize, value: u64) {
    core::ptr::write_volatile(base.add(offset) as *mut u64, value);
}
