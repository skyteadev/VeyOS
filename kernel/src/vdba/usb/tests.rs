//! Hardware-Independent USB Subsystem Self-Tests.
//!
//! Validates descriptor parsing, endpoint discovery, HID report decoding,
//! TRB bitfields, and ring cycle-state logic without requiring physical hardware.

use crate::vdba::input::KeyCode;
use crate::vdba::usb::descriptor::*;
use crate::vdba::usb::device::UsbSetupPacket;
use crate::vdba::usb::hid::keyboard::{hid_usage_to_keycode, UsbKeyboardState, HID_MOD_LSHIFT};
use crate::vdba::usb::hid::mouse::UsbMouseState;
use crate::vdba::usb::xhci::ring::*;

/// Execute all hardware-independent USB self-tests.
pub fn run_selftests() {
    crate::serial_write(b"[VDBA:USB] Running hardware-independent self-tests...\r\n");

    test_device_descriptor_parsing();
    test_configuration_descriptor_parsing();
    test_hid_keyboard_decoding();
    test_hid_mouse_decoding();
    test_xhci_trb_construction();
    test_ring_cycle_and_link();
    test_root_port_count_bound();

    crate::serial_write(b"[VDBA:USB] Self-tests passed successfully (7/7)!\r\n");
}

fn test_root_port_count_bound() {
    assert_eq!(super::xhci::root_port_scan_count(18), 18);
    assert_eq!(super::xhci::root_port_scan_count(255), 255);
    assert_eq!(super::xhci::root_port_scan_count(0), 0);
}

fn test_device_descriptor_parsing() {
    // Standard QEMU USB Keyboard Device Descriptor
    let valid_dev_desc: [u8; 18] = [
        18, // bLength
        1,  // bDescriptorType (Device)
        0x00, 0x02, // bcdUSB (2.0)
        0x00, // bDeviceClass (Per Interface)
        0x00, // bDeviceSubClass
        0x00, // bDeviceProtocol
        64,   // bMaxPacketSize0
        0x34, 0x12, // idVendor (0x1234)
        0x78, 0x56, // idProduct (0x5678)
        0x00, 0x01, // bcdDevice (1.00)
        1, 2, 3, // String indices
        1, // bNumConfigurations
    ];

    let desc =
        DeviceDescriptor::parse(&valid_dev_desc).expect("valid device descriptor parse failed");
    assert!(desc.length == 18);
    assert!(desc.descriptor_type == DESC_TYPE_DEVICE);
    assert!(desc.bcd_usb == 0x0200);
    assert!(desc.vendor_id == 0x1234);
    assert!(desc.product_id == 0x5678);
    assert!(desc.max_packet_size0 == 64);
    assert!(desc.num_configurations == 1);

    // Truncated descriptor should fail gracefully
    assert!(DeviceDescriptor::parse(&valid_dev_desc[..10]).is_err());

    // Wrong descriptor type should fail
    let mut invalid_type = valid_dev_desc;
    invalid_type[1] = 2; // Config instead of Device
    assert!(DeviceDescriptor::parse(&invalid_type).is_err());
}

fn test_configuration_descriptor_parsing() {
    // Full composite configuration with HID interface and interrupt endpoint
    let raw_config: [u8; 34] = [
        // Configuration Descriptor (9 bytes)
        9, // bLength
        2, // bDescriptorType (Configuration)
        34, 0,    // wTotalLength (34 bytes)
        1,    // bNumInterfaces
        1,    // bConfigurationValue
        0,    // iConfiguration
        0xA0, // bmAttributes (Bus Powered, Remote Wakeup)
        50,   // bMaxPower (100mA)
        // Interface Descriptor (9 bytes)
        9, // bLength
        4, // bDescriptorType (Interface)
        0, // bInterfaceNumber
        0, // bAlternateSetting
        1, // bNumEndpoints
        3, // bInterfaceClass (HID)
        1, // bInterfaceSubClass (Boot)
        1, // bInterfaceProtocol (Keyboard)
        0, // iInterface
        // HID Descriptor (9 bytes)
        9,    // bLength
        0x21, // bDescriptorType (HID)
        0x11, 0x01, // bcdHID (1.11)
        0,    // bCountryCode
        1,    // bNumDescriptors
        0x22, // bDescriptorType (Report)
        65, 0, // wDescriptorLength (65)
        // Endpoint Descriptor (7 bytes)
        7,    // bLength
        5,    // bDescriptorType (Endpoint)
        0x81, // bEndpointAddress (EP1 IN)
        3,    // bmAttributes (Interrupt)
        8, 0,  // wMaxPacketSize (8 bytes)
        10, // bInterval (10ms)
    ];

    let parsed = ParsedConfiguration::parse(&raw_config).expect("valid configuration parse failed");
    assert!(parsed.descriptor.total_length == 34);
    assert!(parsed.interface_count == 1);

    let iface = parsed.interfaces[0].expect("missing interface 0");
    assert!(iface.descriptor.interface_class == USB_CLASS_HID);
    assert!(iface.descriptor.interface_subclass == HID_SUBCLASS_BOOT);
    assert!(iface.descriptor.interface_protocol == HID_PROTOCOL_KEYBOARD);

    let hid = iface.hid_descriptor.expect("missing HID descriptor");
    assert!(hid.report_descriptor_length == 65);

    assert!(iface.endpoint_count == 1);
    let ep = iface.endpoints[0].expect("missing endpoint 0");
    assert!(ep.endpoint_address == 0x81);
    assert!(ep.is_in());
    assert!(ep.transfer_type() == 3);
    assert!(ep.max_packet_size == 8);
    assert!(ep.interval == 10);
}

fn test_hid_keyboard_decoding() {
    assert!(hid_usage_to_keycode(0x04) == Some(KeyCode::A));
    assert!(hid_usage_to_keycode(0x28) == Some(KeyCode::Enter));
    assert!(hid_usage_to_keycode(0x29) == Some(KeyCode::Escape));
    assert!(hid_usage_to_keycode(0x2C) == Some(KeyCode::Space));
    assert!(hid_usage_to_keycode(0x52) == Some(KeyCode::Up));
    assert!(hid_usage_to_keycode(0x4F) == Some(KeyCode::Right));
    assert!(hid_usage_to_keycode(0x50) == Some(KeyCode::Left));
    assert!(hid_usage_to_keycode(0x51) == Some(KeyCode::Down));
    assert!(hid_usage_to_keycode(0x4A) == Some(KeyCode::Home));
    assert!(hid_usage_to_keycode(0x4D) == Some(KeyCode::End));
    assert!(hid_usage_to_keycode(0x4B) == Some(KeyCode::PageUp));
    assert!(hid_usage_to_keycode(0x4E) == Some(KeyCode::PageDown));
    assert!(hid_usage_to_keycode(0xFF).is_none());

    let mut kbd_state = UsbKeyboardState::new();

    // 1. Press 'A' with Left Shift: report = [0x02, 0, 0x04, 0, 0, 0, 0, 0]
    let report_press_a = [HID_MOD_LSHIFT, 0, 0x04, 0, 0, 0, 0, 0];
    kbd_state.process_report(&report_press_a);

    // 2. Release 'A' but keep Shift: report = [0x02, 0, 0, 0, 0, 0, 0, 0]
    let report_release_a = [HID_MOD_LSHIFT, 0, 0, 0, 0, 0, 0, 0];
    kbd_state.process_report(&report_release_a);

    // 3. Release Shift: report = [0, 0, 0, 0, 0, 0, 0, 0]
    let report_all_released = [0u8; 8];
    kbd_state.process_report(&report_all_released);
}

fn test_hid_mouse_decoding() {
    let mut mouse_state = UsbMouseState::new();

    // Standard 3-byte boot mouse report: Left Click (bit 0=1), dx=+5, dy=-10
    let report: [u8; 3] = [1, 5, 246]; // 246 as i8 = -10
    mouse_state.process_report(&report);
    assert!(mouse_state.prev_buttons == 1);
}

fn test_xhci_trb_construction() {
    // Normal TRB
    let normal_trb = Trb::new(0x1000_2000, 64, (TRB_TYPE_NORMAL << 10) | TRB_IOC | 1);
    assert!(normal_trb.trb_type() == TRB_TYPE_NORMAL);
    assert!(normal_trb.cycle_bit() == 1);
    assert!(normal_trb.parameter == 0x1000_2000);

    // Link TRB
    let link_trb = Trb::link(0x8000_0000, true, true);
    assert!(link_trb.trb_type() == TRB_TYPE_LINK);
    assert!(link_trb.control & TRB_TOGGLE_CYCLE != 0);
    assert!(link_trb.cycle_bit() == 1);
    assert!(link_trb.parameter == 0x8000_0000);

    // Setup SetupPacket
    let setup = UsbSetupPacket::get_descriptor(1, 0, 18);
    assert!(setup.request == UsbSetupPacket::GET_DESCRIPTOR);
    assert!(setup.value == 0x0100);
    assert!(setup.length == 18);
}

fn test_ring_cycle_and_link() {
    static mut TEST_TRBS: [Trb; 4] = [Trb::empty(); 4];
    let trb_slice = unsafe { &mut TEST_TRBS };

    let mut ring = CommandRing::new(trb_slice, 0x1000);
    assert!(ring.cycle_state);
    assert!(ring.enqueue_index == 0);

    // Enqueue 1
    let p1 = ring
        .enqueue(Trb::new(100, 0, TRB_TYPE_ENABLE_SLOT << 10))
        .unwrap();
    assert!(p1 == 0x1000);
    assert!(ring.enqueue_index == 1);

    // Enqueue 2
    let p2 = ring
        .enqueue(Trb::new(200, 0, TRB_TYPE_ENABLE_SLOT << 10))
        .unwrap();
    assert!(p2 == 0x1010);
    assert!(ring.enqueue_index == 2);

    // Enqueue 3 (last data slot before Link TRB at index 3)
    let p3 = ring
        .enqueue(Trb::new(300, 0, TRB_TYPE_ENABLE_SLOT << 10))
        .unwrap();
    assert!(p3 == 0x1020);
    // Should wrap around and toggle cycle bit!
    assert!(ring.enqueue_index == 0);
    assert!(!ring.cycle_state);
}
