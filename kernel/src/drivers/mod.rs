pub mod ahci;
pub mod pci;
pub mod xhci;

#[derive(Clone, Copy)]
pub struct DriverStatus {
    pub pci_devices: u16,
    pub xhci: Option<pci::XhciController>,
    pub xhci_info: Option<xhci::XhciInfo>,
    pub ahci: Option<pci::AhciController>,
    pub sata_ready: bool,
}

static mut STATUS: DriverStatus = DriverStatus {
    pci_devices: 0,
    xhci: None,
    xhci_info: None,
    ahci: None,
    sata_ready: false,
};

pub fn init() -> DriverStatus {
    let pci_summary = pci::scan();
    let xhci_info = match pci_summary.xhci {
        Some(controller) => xhci::inspect(controller),
        None => None,
    };

    let sata_ready = ahci::init().is_some();

    let status = DriverStatus {
        pci_devices: pci_summary.devices,
        xhci: pci_summary.xhci,
        xhci_info,
        ahci: pci_summary.ahci,
        sata_ready,
    };

    unsafe {
        STATUS = status;
    }

    status
}

#[allow(dead_code)]
pub fn status() -> DriverStatus {
    unsafe { STATUS }
}

pub fn refresh_xhci() -> DriverStatus {
    unsafe {
        if let Some(controller) = STATUS.xhci {
            STATUS.xhci_info = xhci::inspect(controller);
        }
        STATUS
    }
}

pub fn reset_xhci_port(port_number: u8) -> DriverStatus {
    // VDBA owns active xHCI slots and transfer rings. A legacy reset could
    // invalidate those resources, so this compatibility entrypoint is now
    // diagnostic-only until coordinated VDBA teardown exists.
    let _ = port_number;
    status()
}

pub fn init_usb_keyboard() -> bool {
    // The legacy keyboard path initializes the controller independently.
    // USB HID enumeration is owned by VDBA to avoid double initialization.
    false
}

pub fn init_usb_keyboard_on_port(port_number: u8) -> bool {
    let _ = port_number;
    false
}

pub fn poll_usb_keyboard() {
    xhci::poll_keyboard();
}

pub fn usb_keyboard_debug() -> xhci::KeyboardDebug {
    xhci::keyboard_debug()
}

pub fn usb_keyboard_stage_name(stage: u8) -> &'static str {
    xhci::keyboard_stage_name(stage)
}
