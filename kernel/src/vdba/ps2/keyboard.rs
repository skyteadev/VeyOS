//! PS/2 Keyboard Driver, Scancode Decoder, and Key Event Translation.
//!
//! Translates raw PS/2 Set 1 scancodes into structured `KeyEvent` objects,
//! tracks modifier states (Shift, Ctrl, Alt, CapsLock, NumLock), and produces ASCII characters.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Keyboard Key Classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Unknown,
    // Letters
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    // Numbers
    Key0,
    Key1,
    Key2,
    Key3,
    Key4,
    Key5,
    Key6,
    Key7,
    Key8,
    Key9,
    // Punctuation & Symbols
    Space,
    Minus,
    Equal,
    LeftBracket,
    RightBracket,
    Semicolon,
    Quote,
    Backquote,
    Backslash,
    Comma,
    Period,
    Slash,
    // Control Keys
    Escape,
    Enter,
    Backspace,
    Tab,
    CapsLock,
    NumLock,
    ScrollLock,
    // Modifiers
    LeftShift,
    RightShift,
    LeftCtrl,
    RightCtrl,
    LeftAlt,
    RightAlt,
    LeftGui,
    RightGui,
    // Function Keys
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    // Navigation & Editing
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    // Keypad
    KeypadEnter,
    KeypadSlash,
    KeypadStar,
    KeypadMinus,
    KeypadPlus,
    KeypadPeriod,
    Keypad0,
    Keypad1,
    Keypad2,
    Keypad3,
    Keypad4,
    Keypad5,
    Keypad6,
    Keypad7,
    Keypad8,
    Keypad9,
}

/// Key State (Pressed / Released).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Pressed,
    Released,
}

/// Active Keyboard Modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub gui: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
    pub scroll_lock: bool,
}

/// Unified Decoded Key Event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub state: KeyState,
    pub modifiers: Modifiers,
    pub ascii: Option<u8>,
}

pub const SCANCODE_BUFFER_SIZE: usize = 256;
static mut SCANCODE_BUFFER: [u8; SCANCODE_BUFFER_SIZE] = [0; SCANCODE_BUFFER_SIZE];
static SCANCODE_HEAD: AtomicUsize = AtomicUsize::new(0);
static SCANCODE_TAIL: AtomicUsize = AtomicUsize::new(0);

// Global Modifier State Tracking
static SHIFT_LEFT: AtomicBool = AtomicBool::new(false);
static SHIFT_RIGHT: AtomicBool = AtomicBool::new(false);
static CTRL_LEFT: AtomicBool = AtomicBool::new(false);
static CTRL_RIGHT: AtomicBool = AtomicBool::new(false);
static ALT_LEFT: AtomicBool = AtomicBool::new(false);
static ALT_RIGHT: AtomicBool = AtomicBool::new(false);
static CAPS_LOCK: AtomicBool = AtomicBool::new(false);
static NUM_LOCK: AtomicBool = AtomicBool::new(true);
static SCROLL_LOCK: AtomicBool = AtomicBool::new(false);

// Decoder Prefix State
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecoderState {
    Normal,
    ExtendedE0,
    PauseSeq(u8),
}

static mut DECODER_STATE: DecoderState = DecoderState::Normal;

/// Push a raw scancode byte from the ISR into the circular buffer.
#[inline]
pub fn push_raw_scancode(scancode: u8) {
    let head = SCANCODE_HEAD.load(Ordering::Relaxed);
    let tail = SCANCODE_TAIL.load(Ordering::Relaxed);
    let next = (head + 1) % SCANCODE_BUFFER_SIZE;
    if next != tail {
        unsafe {
            SCANCODE_BUFFER[head] = scancode;
        }
        SCANCODE_HEAD.store(next, Ordering::Release);
    }
}

/// Pop a raw scancode from the circular buffer.
#[inline]
pub fn pop_raw_scancode() -> Option<u8> {
    let head = SCANCODE_HEAD.load(Ordering::Acquire);
    let tail = SCANCODE_TAIL.load(Ordering::Relaxed);
    if head == tail {
        None
    } else {
        let scancode = unsafe { SCANCODE_BUFFER[tail] };
        SCANCODE_TAIL.store((tail + 1) % SCANCODE_BUFFER_SIZE, Ordering::Relaxed);
        Some(scancode)
    }
}

/// Get current modifier snapshot.
pub fn get_modifiers() -> Modifiers {
    Modifiers {
        shift: SHIFT_LEFT.load(Ordering::Relaxed) || SHIFT_RIGHT.load(Ordering::Relaxed),
        ctrl: CTRL_LEFT.load(Ordering::Relaxed) || CTRL_RIGHT.load(Ordering::Relaxed),
        alt: ALT_LEFT.load(Ordering::Relaxed) || ALT_RIGHT.load(Ordering::Relaxed),
        gui: false,
        caps_lock: CAPS_LOCK.load(Ordering::Relaxed),
        num_lock: NUM_LOCK.load(Ordering::Relaxed),
        scroll_lock: SCROLL_LOCK.load(Ordering::Relaxed),
    }
}

/// Poll the raw scancode buffer and decode into the next `KeyEvent` if available.
pub fn poll_key_event() -> Option<KeyEvent> {
    while let Some(scancode) = pop_raw_scancode() {
        if let Some(event) = decode_scancode_step(scancode) {
            return Some(event);
        }
    }
    None
}

/// State machine processing one byte of scancode input.
pub fn decode_scancode_step(byte: u8) -> Option<KeyEvent> {
    unsafe {
        match DECODER_STATE {
            DecoderState::Normal => {
                if byte == 0xE0 {
                    DECODER_STATE = DecoderState::ExtendedE0;
                    None
                } else if byte == 0xE1 {
                    DECODER_STATE = DecoderState::PauseSeq(1);
                    None
                } else {
                    decode_set1_normal(byte)
                }
            }
            DecoderState::ExtendedE0 => {
                DECODER_STATE = DecoderState::Normal;
                decode_set1_extended(byte)
            }
            DecoderState::PauseSeq(step) => {
                // Pause sequence consists of 6 bytes: E1 1D 45 E1 9D C5
                if step < 5 {
                    DECODER_STATE = DecoderState::PauseSeq(step + 1);
                } else {
                    DECODER_STATE = DecoderState::Normal;
                }
                None
            }
        }
    }
}

/// Decode non-extended PS/2 Set 1 scancodes.
fn decode_set1_normal(byte: u8) -> Option<KeyEvent> {
    let is_release = (byte & 0x80) != 0;
    let make_code = byte & 0x7F;
    let state = if is_release {
        KeyState::Released
    } else {
        KeyState::Pressed
    };

    let code = match make_code {
        0x01 => KeyCode::Escape,
        0x02 => KeyCode::Key1,
        0x03 => KeyCode::Key2,
        0x04 => KeyCode::Key3,
        0x05 => KeyCode::Key4,
        0x06 => KeyCode::Key5,
        0x07 => KeyCode::Key6,
        0x08 => KeyCode::Key7,
        0x09 => KeyCode::Key8,
        0x0A => KeyCode::Key9,
        0x0B => KeyCode::Key0,
        0x0C => KeyCode::Minus,
        0x0D => KeyCode::Equal,
        0x0E => KeyCode::Backspace,
        0x0F => KeyCode::Tab,
        0x10 => KeyCode::Q,
        0x11 => KeyCode::W,
        0x12 => KeyCode::E,
        0x13 => KeyCode::R,
        0x14 => KeyCode::T,
        0x15 => KeyCode::Y,
        0x16 => KeyCode::U,
        0x17 => KeyCode::I,
        0x18 => KeyCode::O,
        0x19 => KeyCode::P,
        0x1A => KeyCode::LeftBracket,
        0x1B => KeyCode::RightBracket,
        0x1C => KeyCode::Enter,
        0x1D => {
            CTRL_LEFT.store(state == KeyState::Pressed, Ordering::Relaxed);
            KeyCode::LeftCtrl
        }
        0x1E => KeyCode::A,
        0x1F => KeyCode::S,
        0x20 => KeyCode::D,
        0x21 => KeyCode::F,
        0x22 => KeyCode::G,
        0x23 => KeyCode::H,
        0x24 => KeyCode::J,
        0x25 => KeyCode::K,
        0x26 => KeyCode::L,
        0x27 => KeyCode::Semicolon,
        0x28 => KeyCode::Quote,
        0x29 => KeyCode::Backquote,
        0x2A => {
            SHIFT_LEFT.store(state == KeyState::Pressed, Ordering::Relaxed);
            KeyCode::LeftShift
        }
        0x2B => KeyCode::Backslash,
        0x2C => KeyCode::Z,
        0x2D => KeyCode::X,
        0x2E => KeyCode::C,
        0x2F => KeyCode::V,
        0x30 => KeyCode::B,
        0x31 => KeyCode::N,
        0x32 => KeyCode::M,
        0x33 => KeyCode::Comma,
        0x34 => KeyCode::Period,
        0x35 => KeyCode::Slash,
        0x36 => {
            SHIFT_RIGHT.store(state == KeyState::Pressed, Ordering::Relaxed);
            KeyCode::RightShift
        }
        0x37 => KeyCode::KeypadStar,
        0x38 => {
            ALT_LEFT.store(state == KeyState::Pressed, Ordering::Relaxed);
            KeyCode::LeftAlt
        }
        0x39 => KeyCode::Space,
        0x3A => {
            if state == KeyState::Pressed {
                let current = CAPS_LOCK.load(Ordering::Relaxed);
                CAPS_LOCK.store(!current, Ordering::Relaxed);
            }
            KeyCode::CapsLock
        }
        0x3B => KeyCode::F1,
        0x3C => KeyCode::F2,
        0x3D => KeyCode::F3,
        0x3E => KeyCode::F4,
        0x3F => KeyCode::F5,
        0x40 => KeyCode::F6,
        0x41 => KeyCode::F7,
        0x42 => KeyCode::F8,
        0x43 => KeyCode::F9,
        0x44 => KeyCode::F10,
        0x45 => {
            if state == KeyState::Pressed {
                let current = NUM_LOCK.load(Ordering::Relaxed);
                NUM_LOCK.store(!current, Ordering::Relaxed);
            }
            KeyCode::NumLock
        }
        0x46 => {
            if state == KeyState::Pressed {
                let current = SCROLL_LOCK.load(Ordering::Relaxed);
                SCROLL_LOCK.store(!current, Ordering::Relaxed);
            }
            KeyCode::ScrollLock
        }
        0x47 => KeyCode::Keypad7,
        0x48 => KeyCode::Keypad8,
        0x49 => KeyCode::Keypad9,
        0x4A => KeyCode::KeypadMinus,
        0x4B => KeyCode::Keypad4,
        0x4C => KeyCode::Keypad5,
        0x4D => KeyCode::Keypad6,
        0x4E => KeyCode::KeypadPlus,
        0x4F => KeyCode::Keypad1,
        0x50 => KeyCode::Keypad2,
        0x51 => KeyCode::Keypad3,
        0x52 => KeyCode::Keypad0,
        0x53 => KeyCode::KeypadPeriod,
        0x57 => KeyCode::F11,
        0x58 => KeyCode::F12,
        _ => KeyCode::Unknown,
    };

    let mods = get_modifiers();
    let ascii = if state == KeyState::Pressed {
        keycode_to_ascii(code, &mods)
    } else {
        None
    };

    Some(KeyEvent {
        code,
        state,
        modifiers: mods,
        ascii,
    })
}

/// Decode 0xE0-prefixed extended PS/2 Set 1 scancodes.
fn decode_set1_extended(byte: u8) -> Option<KeyEvent> {
    let is_release = (byte & 0x80) != 0;
    let make_code = byte & 0x7F;
    let state = if is_release {
        KeyState::Released
    } else {
        KeyState::Pressed
    };

    let code = match make_code {
        0x1C => KeyCode::KeypadEnter,
        0x1D => {
            CTRL_RIGHT.store(state == KeyState::Pressed, Ordering::Relaxed);
            KeyCode::RightCtrl
        }
        0x35 => KeyCode::KeypadSlash,
        0x38 => {
            ALT_RIGHT.store(state == KeyState::Pressed, Ordering::Relaxed);
            KeyCode::RightAlt
        }
        0x47 => KeyCode::Home,
        0x48 => KeyCode::Up,
        0x49 => KeyCode::PageUp,
        0x4B => KeyCode::Left,
        0x4D => KeyCode::Right,
        0x4F => KeyCode::End,
        0x50 => KeyCode::Down,
        0x51 => KeyCode::PageDown,
        0x52 => KeyCode::Insert,
        0x53 => KeyCode::Delete,
        0x5B => KeyCode::LeftGui,
        0x5C => KeyCode::RightGui,
        _ => KeyCode::Unknown,
    };

    let mods = get_modifiers();
    let ascii = if state == KeyState::Pressed {
        keycode_to_ascii(code, &mods)
    } else {
        None
    };

    Some(KeyEvent {
        code,
        state,
        modifiers: mods,
        ascii,
    })
}

/// Pure helper translating KeyCode and Modifiers to printable ASCII.
pub fn keycode_to_ascii(code: KeyCode, mods: &Modifiers) -> Option<u8> {
    let shift = mods.shift;
    let caps = mods.caps_lock;

    match code {
        KeyCode::A => Some(if shift ^ caps { b'A' } else { b'a' }),
        KeyCode::B => Some(if shift ^ caps { b'B' } else { b'b' }),
        KeyCode::C => Some(if shift ^ caps { b'C' } else { b'c' }),
        KeyCode::D => Some(if shift ^ caps { b'D' } else { b'd' }),
        KeyCode::E => Some(if shift ^ caps { b'E' } else { b'e' }),
        KeyCode::F => Some(if shift ^ caps { b'F' } else { b'f' }),
        KeyCode::G => Some(if shift ^ caps { b'G' } else { b'g' }),
        KeyCode::H => Some(if shift ^ caps { b'H' } else { b'h' }),
        KeyCode::I => Some(if shift ^ caps { b'I' } else { b'i' }),
        KeyCode::J => Some(if shift ^ caps { b'J' } else { b'j' }),
        KeyCode::K => Some(if shift ^ caps { b'K' } else { b'k' }),
        KeyCode::L => Some(if shift ^ caps { b'L' } else { b'l' }),
        KeyCode::M => Some(if shift ^ caps { b'M' } else { b'm' }),
        KeyCode::N => Some(if shift ^ caps { b'N' } else { b'n' }),
        KeyCode::O => Some(if shift ^ caps { b'O' } else { b'o' }),
        KeyCode::P => Some(if shift ^ caps { b'P' } else { b'p' }),
        KeyCode::Q => Some(if shift ^ caps { b'Q' } else { b'q' }),
        KeyCode::R => Some(if shift ^ caps { b'R' } else { b'r' }),
        KeyCode::S => Some(if shift ^ caps { b'S' } else { b's' }),
        KeyCode::T => Some(if shift ^ caps { b'T' } else { b't' }),
        KeyCode::U => Some(if shift ^ caps { b'U' } else { b'u' }),
        KeyCode::V => Some(if shift ^ caps { b'V' } else { b'v' }),
        KeyCode::W => Some(if shift ^ caps { b'W' } else { b'w' }),
        KeyCode::X => Some(if shift ^ caps { b'X' } else { b'x' }),
        KeyCode::Y => Some(if shift ^ caps { b'Y' } else { b'y' }),
        KeyCode::Z => Some(if shift ^ caps { b'Z' } else { b'z' }),

        KeyCode::Key1 => Some(if shift { b'!' } else { b'1' }),
        KeyCode::Key2 => Some(if shift { b'@' } else { b'2' }),
        KeyCode::Key3 => Some(if shift { b'#' } else { b'3' }),
        KeyCode::Key4 => Some(if shift { b'$' } else { b'4' }),
        KeyCode::Key5 => Some(if shift { b'%' } else { b'5' }),
        KeyCode::Key6 => Some(if shift { b'^' } else { b'6' }),
        KeyCode::Key7 => Some(if shift { b'&' } else { b'7' }),
        KeyCode::Key8 => Some(if shift { b'*' } else { b'8' }),
        KeyCode::Key9 => Some(if shift { b'(' } else { b'9' }),
        KeyCode::Key0 => Some(if shift { b')' } else { b'0' }),

        KeyCode::Space => Some(b' '),
        KeyCode::Minus => Some(if shift { b'_' } else { b'-' }),
        KeyCode::Equal => Some(if shift { b'+' } else { b'=' }),
        KeyCode::LeftBracket => Some(if shift { b'{' } else { b'[' }),
        KeyCode::RightBracket => Some(if shift { b'}' } else { b']' }),
        KeyCode::Semicolon => Some(if shift { b':' } else { b';' }),
        KeyCode::Quote => Some(if shift { b'"' } else { b'\'' }),
        KeyCode::Backquote => Some(if shift { b'~' } else { b'`' }),
        KeyCode::Backslash => Some(if shift { b'|' } else { b'\\' }),
        KeyCode::Comma => Some(if shift { b'<' } else { b',' }),
        KeyCode::Period => Some(if shift { b'>' } else { b'.' }),
        KeyCode::Slash => Some(if shift { b'?' } else { b'/' }),

        KeyCode::Enter | KeyCode::KeypadEnter => Some(b'\n'),
        KeyCode::Backspace => Some(0x08),
        KeyCode::Tab => Some(b'\t'),
        KeyCode::Escape => Some(0x1B),

        KeyCode::Keypad0 => Some(b'0'),
        KeyCode::Keypad1 => Some(b'1'),
        KeyCode::Keypad2 => Some(b'2'),
        KeyCode::Keypad3 => Some(b'3'),
        KeyCode::Keypad4 => Some(b'4'),
        KeyCode::Keypad5 => Some(b'5'),
        KeyCode::Keypad6 => Some(b'6'),
        KeyCode::Keypad7 => Some(b'7'),
        KeyCode::Keypad8 => Some(b'8'),
        KeyCode::Keypad9 => Some(b'9'),
        KeyCode::KeypadPlus => Some(b'+'),
        KeyCode::KeypadMinus => Some(b'-'),
        KeyCode::KeypadStar => Some(b'*'),
        KeyCode::KeypadSlash => Some(b'/'),
        KeyCode::KeypadPeriod => Some(b'.'),

        _ => None,
    }
}
