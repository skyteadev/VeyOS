//! PS/2 Controller Driver and Unified Input Subsystem for VDBA.
//!
//! Provides i8042 controller initialization, self-testing, dual-port (keyboard + mouse)
//! configuration, IRQ1/IRQ12 integration, and hardware-independent event decoders.

pub mod keyboard;
pub mod mouse;

pub use keyboard::{
    get_modifiers, keycode_to_ascii, poll_key_event, push_raw_scancode, KeyCode, KeyEvent,
    KeyState, Modifiers,
};
pub use mouse::{decode_mouse_packet, handle_packet_byte, poll_mouse_event, MouseEvent};

use crate::port::{inb, io_wait, outb};
use crate::vdba::error::{VdbaError, VdbaResult};
use crate::vdba::interrupts::{lapic_get_id, route_isa_irq, IRQ_VECTOR_KEYBOARD};

// Additional IRQ vector for Mouse (IRQ12 -> 0x2C)
pub const IRQ_VECTOR_MOUSE: u8 = 0x2C;

const PS2_DATA_PORT: u16 = 0x60;
const PS2_STATUS_PORT: u16 = 0x64;
const PS2_COMMAND_PORT: u16 = 0x64;

const STATUS_OUTPUT_FULL: u8 = 1 << 0;
const STATUS_INPUT_FULL: u8 = 1 << 1;

const CMD_READ_CONFIG: u8 = 0x20;
const CMD_WRITE_CONFIG: u8 = 0x60;
const CMD_DISABLE_PORT2: u8 = 0xA7;
const CMD_ENABLE_PORT2: u8 = 0xA8;
const CMD_TEST_PORT2: u8 = 0xA9;
const CMD_SELF_TEST: u8 = 0xAA;
const CMD_TEST_PORT1: u8 = 0xAB;
const CMD_DISABLE_PORT1: u8 = 0xAD;
const CMD_ENABLE_PORT1: u8 = 0xAE;
const CMD_WRITE_PORT2: u8 = 0xD4;

const KBD_CMD_ENABLE_SCANNING: u8 = 0xF4;
const MOUSE_CMD_SET_DEFAULTS: u8 = 0xF6;
const MOUSE_CMD_ENABLE_STREAMING: u8 = 0xF4;
const PS2_DEV_ACK: u8 = 0xFA;

static mut PS2_INITIALIZED: bool = false;
static mut KEYBOARD_AVAILABLE: bool = false;
static mut MOUSE_AVAILABLE: bool = false;

/// Returns true if the PS/2 controller driver is initialized.
pub fn is_initialized() -> bool {
    unsafe { PS2_INITIALIZED }
}

/// Returns true if the PS/2 keyboard is detected and operational.
pub fn is_keyboard_available() -> bool {
    unsafe { KEYBOARD_AVAILABLE }
}

/// Returns true if the PS/2 mouse is detected and operational.
pub fn is_mouse_available() -> bool {
    unsafe { MOUSE_AVAILABLE }
}

/// Polls until the controller input buffer is empty with bounded iterations.
fn wait_input_clear() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(PS2_STATUS_PORT) } & STATUS_INPUT_FULL == 0 {
            return true;
        }
        unsafe {
            io_wait();
        }
    }
    false
}

/// Polls until the controller output buffer has data available with bounded iterations.
fn wait_output_full() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(PS2_STATUS_PORT) } & STATUS_OUTPUT_FULL != 0 {
            return true;
        }
        unsafe {
            io_wait();
        }
    }
    false
}

/// Send a command to the 8042 controller (port 0x64).
fn write_command(cmd: u8) -> bool {
    if !wait_input_clear() {
        return false;
    }
    unsafe {
        outb(PS2_COMMAND_PORT, cmd);
    }
    true
}

/// Send data to the 8042 controller data port (port 0x60).
fn write_data(data: u8) -> bool {
    if !wait_input_clear() {
        return false;
    }
    unsafe {
        outb(PS2_DATA_PORT, data);
    }
    true
}

/// Read data from the 8042 data port with timeout.
fn read_data_timeout() -> Option<u8> {
    if wait_output_full() {
        Some(unsafe { inb(PS2_DATA_PORT) })
    } else {
        None
    }
}

/// Flush any lingering data from the controller output buffer.
fn flush_output() {
    for _ in 0..32 {
        if unsafe { inb(PS2_STATUS_PORT) } & STATUS_OUTPUT_FULL == 0 {
            break;
        }
        let _ = unsafe { inb(PS2_DATA_PORT) };
        unsafe {
            io_wait();
        }
    }
}

/// Initialize the 8042 PS/2 controller, probe keyboard & mouse ports, and route IRQ1 / IRQ12.
pub fn init() -> VdbaResult<()> {
    if is_initialized() {
        return Ok(());
    }

    crate::serial_write(
        b"[VDBA:PS2] Initializing PS/2 controller...
",
    );

    // 1. Run hardware-independent self-tests
    run_ps2_selftests();

    // 2. Disable both PS/2 ports during initialization
    write_command(CMD_DISABLE_PORT1);
    write_command(CMD_DISABLE_PORT2);
    flush_output();

    // 3. Read Controller Configuration Byte
    if !write_command(CMD_READ_CONFIG) {
        crate::serial_write(
            b"[VDBA:PS2:WARN] Failed to read PS/2 config byte
",
        );
        return Err(VdbaError::DeviceFault);
    }

    let mut config = match read_data_timeout() {
        Some(b) => b,
        None => {
            crate::serial_write(
                b"[VDBA:PS2:WARN] Timeout reading PS/2 config
",
            );
            return Err(VdbaError::Timeout);
        }
    };

    // Check if second port (mouse) is supported by checking bit 5 (clock disable)
    let is_dual_channel = (config & (1 << 5)) != 0;

    // Clear IRQ enable bits (bit 0 = IRQ1, bit 1 = IRQ12) and keep translation bit 6 enabled
    config &= !(1 | (1 << 1));
    config |= 1 << 6; // Ensure Set 2 -> Set 1 translation is active

    if !write_command(CMD_WRITE_CONFIG) || !write_data(config) {
        crate::serial_write(b"[VDBA:PS2:WARN] Failed to write initial PS/2 config\r\n");
        return Err(VdbaError::DeviceFault);
    }

    // 4. Controller Self-Test (0xAA)
    if !write_command(CMD_SELF_TEST) {
        return Err(VdbaError::DeviceFault);
    }

    match read_data_timeout() {
        Some(0x55) => {
            crate::serial_write(b"[VDBA:PS2] Controller self-test: PASS\r\n");
        }
        Some(other) => {
            crate::serial_write(b"[VDBA:PS2:WARN] Controller self-test failed: code=");
            crate::serial_hex8(other);
            crate::serial_write(b"\r\n");
            return Err(VdbaError::DeviceFault);
        }
        None => {
            crate::serial_write(b"[VDBA:PS2:WARN] Controller self-test timeout\r\n");
            return Err(VdbaError::Timeout);
        }
    }

    // Rewrite config byte in case self-test reset it
    write_command(CMD_WRITE_CONFIG);
    write_data(config);

    // 5. Test Port 1 (Keyboard)
    let mut kbd_ok = false;
    if write_command(CMD_TEST_PORT1) {
        if let Some(0x00) = read_data_timeout() {
            kbd_ok = true;
        }
    }

    // 6. Test Port 2 (Mouse) if dual channel
    let mut mouse_ok = false;
    if is_dual_channel && write_command(CMD_TEST_PORT2) {
        if let Some(0x00) = read_data_timeout() {
            mouse_ok = true;
        }
    }

    // 7. Enable and configure Keyboard (Port 1)
    if kbd_ok {
        write_command(CMD_ENABLE_PORT1);
        // Enable keyboard scanning
        if write_data(KBD_CMD_ENABLE_SCANNING) {
            let ack = read_data_timeout();
            if ack == Some(PS2_DEV_ACK) {
                // Keyboard acknowledged enable command
            }
        }
        unsafe {
            KEYBOARD_AVAILABLE = true;
        }
        crate::serial_write(b"[VDBA:PS2] Keyboard: detected\r\n");
    } else {
        crate::serial_write(b"[VDBA:PS2] Keyboard: not detected\r\n");
    }

    // 8. Enable and configure Mouse (Port 2)
    if mouse_ok {
        write_command(CMD_ENABLE_PORT2);
        // Set defaults
        write_command(CMD_WRITE_PORT2);
        if write_data(MOUSE_CMD_SET_DEFAULTS) {
            let _ = read_data_timeout();
        }
        // Enable mouse streaming
        write_command(CMD_WRITE_PORT2);
        if write_data(MOUSE_CMD_ENABLE_STREAMING) {
            let _ = read_data_timeout();
        }
        unsafe {
            MOUSE_AVAILABLE = true;
        }
        crate::serial_write(b"[VDBA:PS2] Mouse: detected\r\n");
    } else {
        crate::serial_write(b"[VDBA:PS2] Mouse: not detected\r\n");
    }

    // 9. Re-enable IRQs in Controller Config Byte
    if kbd_ok {
        config |= 1; // Enable Port 1 IRQ (IRQ1)
    }
    if mouse_ok {
        config |= 1 << 1; // Enable Port 2 IRQ (IRQ12)
    }
    config &= !(1 << 4); // Enable Port 1 clock
    if mouse_ok {
        config &= !(1 << 5); // Enable Port 2 clock
    }

    write_command(CMD_WRITE_CONFIG);
    write_data(config);

    // 10. Route IRQ1 (Keyboard) and IRQ12 (Mouse) via VDBA I/O APIC routing
    let lapic_id = lapic_get_id();

    if kbd_ok {
        route_isa_irq(1, IRQ_VECTOR_KEYBOARD, lapic_id)?;
        crate::serial_write(b"[VDBA:PS2] IRQ1 keyboard handler installed (vector=0x21)\r\n");
    }

    if mouse_ok {
        route_isa_irq(12, IRQ_VECTOR_MOUSE, lapic_id)?;
        crate::serial_write(b"[VDBA:PS2] IRQ12 mouse handler installed (vector=0x2C)\r\n");
    }

    unsafe {
        PS2_INITIALIZED = true;
    }

    Ok(())
}

/// Hardware-independent self-tests verifying scancode translation, modifier tracking,
/// extended sequence decoding, and mouse packet parsing.
pub fn run_ps2_selftests() {
    crate::serial_write(b"[VDBA:PS2] Running hardware-independent self-tests...\r\n");

    // 1. Normal Key Press: 'A' (Scancode 0x1E)
    let ev_a = keyboard::decode_scancode_step(0x1E);
    assert!(ev_a.is_some());
    let ev_a = ev_a.unwrap();
    assert_eq!(ev_a.code, KeyCode::A);
    assert_eq!(ev_a.state, KeyState::Pressed);
    assert_eq!(ev_a.ascii, Some(b'a'));

    // 2. Normal Key Release: 'A' (Scancode 0x9E)
    let ev_a_rel = keyboard::decode_scancode_step(0x9E);
    assert!(ev_a_rel.is_some());
    let ev_a_rel = ev_a_rel.unwrap();
    assert_eq!(ev_a_rel.code, KeyCode::A);
    assert_eq!(ev_a_rel.state, KeyState::Released);
    assert_eq!(ev_a_rel.ascii, None);

    // 3. Shift + 'A' -> 'A'
    // Press Left Shift (0x2A)
    let ev_shift = keyboard::decode_scancode_step(0x2A);
    assert!(ev_shift.is_some());
    assert_eq!(ev_shift.unwrap().code, KeyCode::LeftShift);
    assert!(get_modifiers().shift);

    // Press 'A' with shift active
    let ev_a_shifted = keyboard::decode_scancode_step(0x1E);
    assert!(ev_a_shifted.is_some());
    assert_eq!(ev_a_shifted.unwrap().ascii, Some(b'A'));

    // Release Left Shift (0xAA)
    let _ = keyboard::decode_scancode_step(0xAA);
    assert!(!get_modifiers().shift);

    // 4. Extended Key: Up Arrow (0xE0, 0x48)
    assert!(keyboard::decode_scancode_step(0xE0).is_none());
    let ev_up = keyboard::decode_scancode_step(0x48);
    assert!(ev_up.is_some());
    let ev_up = ev_up.unwrap();
    assert_eq!(ev_up.code, KeyCode::Up);
    assert_eq!(ev_up.state, KeyState::Pressed);

    // 5. Extended Key: Down Arrow Release (0xE0, 0xD0)
    assert!(keyboard::decode_scancode_step(0xE0).is_none());
    let ev_down_rel = keyboard::decode_scancode_step(0xD0);
    assert!(ev_down_rel.is_some());
    let ev_down_rel = ev_down_rel.unwrap();
    assert_eq!(ev_down_rel.code, KeyCode::Down);
    assert_eq!(ev_down_rel.state, KeyState::Released);

    // 6. Pause sequence (6 bytes: E1 1D 45 E1 9D C5)
    assert!(keyboard::decode_scancode_step(0xE1).is_none());
    assert!(keyboard::decode_scancode_step(0x1D).is_none());
    assert!(keyboard::decode_scancode_step(0x45).is_none());
    assert!(keyboard::decode_scancode_step(0xE1).is_none());
    assert!(keyboard::decode_scancode_step(0x9D).is_none());
    assert!(keyboard::decode_scancode_step(0xC5).is_none());

    // 7. Mouse Packet: Left click + dx=5, dy=10
    // Byte 0: 0x09 (bit 3=1, bit 0=Left)
    let mouse_ev1 = decode_mouse_packet(0x09, 5, 10);
    assert!(mouse_ev1.is_some());
    let mouse_ev1 = mouse_ev1.unwrap();
    assert!(mouse_ev1.left_button);
    assert!(!mouse_ev1.right_button);
    assert_eq!(mouse_ev1.dx, 5);
    assert_eq!(mouse_ev1.dy, 10);

    // 8. Mouse Packet: Right click + negative dx (-3) and negative dy (-8)
    // Byte 0: 0x3A (bit 3=1, bit 1=Right, bit 4=X sign, bit 5=Y sign)
    let mouse_ev2 = decode_mouse_packet(0x3A, (-3i8) as u8, (-8i8) as u8);
    assert!(mouse_ev2.is_some());
    let mouse_ev2 = mouse_ev2.unwrap();
    assert!(!mouse_ev2.left_button);
    assert!(mouse_ev2.right_button);
    assert_eq!(mouse_ev2.dx, -3);
    assert_eq!(mouse_ev2.dy, -8);

    crate::serial_write(b"[VDBA:PS2] Self-tests passed successfully!\r\n");
}
