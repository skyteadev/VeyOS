pub const ADRV_MAGIC: [u8; 4] = *b"ADRV";
pub const ADRV_VERSION: u16 = 1;
pub const ADRV_ARCH_X86_64: u16 = 0x8664;
pub const ADRV_MIN_HEADER_LEN: usize = 36;

const MAX_DRIVERS: usize = 8;
const MAX_NAME_LEN: usize = 32;
const MAX_ENTRY_LEN: usize = 32;

pub const ADRV_ABI_V1: u16 = 1;
const FLAG_ABI_FAKE_INIT: u32 = 1;

#[repr(u16)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DriverType {
    Unknown = 0,
    Usb = 1,
    Network = 2,
    Storage = 3,
    Display = 4,
    Filesystem = 5,
}

#[derive(Clone, Copy)]
pub struct Header {
    pub version: u16,
    pub header_len: u16,
    pub arch: u16,
    pub driver_type: u16,
    pub flags: u32,
    pub payload_offset: u32,
    pub payload_len: u32,
    pub entry_name_offset: u32,
    pub entry_name_len: u16,
    pub checksum: u32,
}

pub struct Image<'a> {
    pub header: Header,
    pub payload: &'a [u8],
    pub entry_name: &'a [u8],
}

#[derive(Clone, Copy)]
pub struct DriverInfo {
    pub name: [u8; MAX_NAME_LEN],
    pub name_len: usize,
    pub entry_name: [u8; MAX_ENTRY_LEN],
    pub entry_name_len: usize,
    pub driver_type: u16,
    pub flags: u32,
    pub payload_len: u32,
    pub checksum: u32,
    pub abi_version: u16,
    pub state: DriverState,
    pub last_status: u32,
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DriverState {
    Loaded = 0,
    Active = 1,
    Stopped = 2,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    TooSmall,
    BadMagic,
    BadVersion,
    BadArch,
    BadHeaderLength,
    BadPayloadRange,
    BadEntryNameRange,
    BadChecksum,
    BadName,
    AlreadyLoaded,
    AlreadyActive,
    NotActive,
    DriverActive,
    UnsupportedAbi,
    RegistryFull,
    NotFound,
}

#[derive(Clone, Copy)]
struct DriverSlot {
    used: bool,
    info: DriverInfo,
}

const EMPTY_INFO: DriverInfo = DriverInfo {
    name: [0; MAX_NAME_LEN],
    name_len: 0,
    entry_name: [0; MAX_ENTRY_LEN],
    entry_name_len: 0,
    driver_type: 0,
    flags: 0,
    payload_len: 0,
    checksum: 0,
    abi_version: 0,
    state: DriverState::Stopped,
    last_status: 0,
};

const EMPTY_SLOT: DriverSlot = DriverSlot {
    used: false,
    info: EMPTY_INFO,
};

static mut DRIVERS: [DriverSlot; MAX_DRIVERS] = [EMPTY_SLOT; MAX_DRIVERS];

pub fn parse(blob: &[u8]) -> Result<Image<'_>, LoadError> {
    if blob.len() < ADRV_MIN_HEADER_LEN {
        return Err(LoadError::TooSmall);
    }

    if blob[0..4] != ADRV_MAGIC {
        return Err(LoadError::BadMagic);
    }

    let header = Header {
        version: le_u16(blob, 4),
        header_len: le_u16(blob, 6),
        arch: le_u16(blob, 8),
        driver_type: le_u16(blob, 10),
        flags: le_u32(blob, 12),
        payload_offset: le_u32(blob, 16),
        payload_len: le_u32(blob, 20),
        entry_name_offset: le_u32(blob, 24),
        entry_name_len: le_u16(blob, 28),
        checksum: le_u32(blob, 32),
    };

    if header.version != ADRV_VERSION {
        return Err(LoadError::BadVersion);
    }
    if header.arch != ADRV_ARCH_X86_64 {
        return Err(LoadError::BadArch);
    }
    if (header.header_len as usize) > blob.len()
        || (header.header_len as usize) < ADRV_MIN_HEADER_LEN
    {
        return Err(LoadError::BadHeaderLength);
    }
    if header.checksum != 0 && checksum(blob) != header.checksum {
        return Err(LoadError::BadChecksum);
    }

    let payload = checked_range(blob, header.payload_offset, header.payload_len)
        .ok_or(LoadError::BadPayloadRange)?;
    let entry_name = checked_range(blob, header.entry_name_offset, header.entry_name_len as u32)
        .ok_or(LoadError::BadEntryNameRange)?;

    Ok(Image {
        header,
        payload,
        entry_name,
    })
}

pub fn load_named(name: &[u8], blob: &[u8]) -> Result<DriverInfo, LoadError> {
    let image = parse(blob)?;
    let (clean_name, clean_name_len) = copy_name(name, MAX_NAME_LEN)?;
    let (entry_name, entry_name_len) = copy_name(image.entry_name, MAX_ENTRY_LEN)?;

    unsafe {
        if find_slot(&clean_name, clean_name_len).is_some() {
            return Err(LoadError::AlreadyLoaded);
        }

        let slot = find_free_slot().ok_or(LoadError::RegistryFull)?;
        let info = DriverInfo {
            name: clean_name,
            name_len: clean_name_len,
            entry_name,
            entry_name_len,
            driver_type: image.header.driver_type,
            flags: image.header.flags,
            payload_len: image.header.payload_len,
            checksum: image.header.checksum,
            abi_version: ADRV_ABI_V1,
            state: DriverState::Loaded,
            last_status: 0,
        };
        DRIVERS[slot] = DriverSlot { used: true, info };
        Ok(info)
    }
}

pub fn unload(name: &[u8]) -> Result<(), LoadError> {
    let (clean_name, clean_name_len) = copy_name(name, MAX_NAME_LEN)?;
    unsafe {
        let slot = find_slot(&clean_name, clean_name_len).ok_or(LoadError::NotFound)?;
        if DRIVERS[slot].info.state == DriverState::Active {
            return Err(LoadError::DriverActive);
        }
        DRIVERS[slot] = EMPTY_SLOT;
        Ok(())
    }
}

pub fn start(name: &[u8]) -> Result<DriverInfo, LoadError> {
    let (clean_name, clean_name_len) = copy_name(name, MAX_NAME_LEN)?;
    unsafe {
        let slot = find_slot(&clean_name, clean_name_len).ok_or(LoadError::NotFound)?;
        if DRIVERS[slot].info.state == DriverState::Active {
            return Err(LoadError::AlreadyActive);
        }
        if DRIVERS[slot].info.abi_version != ADRV_ABI_V1 {
            return Err(LoadError::UnsupportedAbi);
        }

        let status = run_fake_init(&DRIVERS[slot].info)?;
        DRIVERS[slot].info.state = DriverState::Active;
        DRIVERS[slot].info.last_status = status;
        Ok(DRIVERS[slot].info)
    }
}

pub fn stop(name: &[u8]) -> Result<DriverInfo, LoadError> {
    let (clean_name, clean_name_len) = copy_name(name, MAX_NAME_LEN)?;
    unsafe {
        let slot = find_slot(&clean_name, clean_name_len).ok_or(LoadError::NotFound)?;
        if DRIVERS[slot].info.state != DriverState::Active {
            return Err(LoadError::NotActive);
        }

        DRIVERS[slot].info.state = DriverState::Stopped;
        DRIVERS[slot].info.last_status = 0;
        Ok(DRIVERS[slot].info)
    }
}

pub fn loaded_count() -> usize {
    unsafe { DRIVERS.iter().filter(|s| s.used).count() }
}

pub fn for_each(mut f: impl FnMut(DriverInfo)) {
    unsafe {
        for slot in DRIVERS.iter() {
            if slot.used {
                f(slot.info);
            }
        }
    }
}

pub fn type_name(driver_type: u16) -> &'static str {
    match driver_type {
        1 => "usb",
        2 => "net",
        3 => "storage",
        4 => "display",
        5 => "fs",
        _ => "unknown",
    }
}

pub fn state_name(state: DriverState) -> &'static str {
    match state {
        DriverState::Loaded => "loaded",
        DriverState::Active => "active",
        DriverState::Stopped => "stopped",
    }
}

pub fn error_name(err: LoadError) -> &'static str {
    match err {
        LoadError::TooSmall => "file too small",
        LoadError::BadMagic => "bad magic",
        LoadError::BadVersion => "bad version",
        LoadError::BadArch => "bad arch",
        LoadError::BadHeaderLength => "bad header length",
        LoadError::BadPayloadRange => "bad payload range",
        LoadError::BadEntryNameRange => "bad entry name range",
        LoadError::BadChecksum => "bad checksum",
        LoadError::BadName => "bad name",
        LoadError::AlreadyLoaded => "already loaded",
        LoadError::AlreadyActive => "already active",
        LoadError::NotActive => "not active",
        LoadError::DriverActive => "driver active",
        LoadError::UnsupportedAbi => "unsupported ABI",
        LoadError::RegistryFull => "registry full",
        LoadError::NotFound => "not found",
    }
}

pub fn build_demo_image(out: &mut [u8]) -> Option<usize> {
    let entry = b"demo_init";
    let payload = b"abi=1\ninit=demo_init\nmessage=VeyOS dynamic driver demo\n";
    let entry_offset = ADRV_MIN_HEADER_LEN;
    let payload_offset = entry_offset + entry.len();
    let total_len = payload_offset + payload.len();
    if out.len() < total_len {
        return None;
    }

    for byte in out.iter_mut().take(total_len) {
        *byte = 0;
    }

    out[0..4].copy_from_slice(&ADRV_MAGIC);
    put_u16(out, 4, ADRV_VERSION);
    put_u16(out, 6, ADRV_MIN_HEADER_LEN as u16);
    put_u16(out, 8, ADRV_ARCH_X86_64);
    put_u16(out, 10, DriverType::Usb as u16);
    put_u32(out, 12, FLAG_ABI_FAKE_INIT);
    put_u32(out, 16, payload_offset as u32);
    put_u32(out, 20, payload.len() as u32);
    put_u32(out, 24, entry_offset as u32);
    put_u16(out, 28, entry.len() as u16);
    put_u32(out, 32, 0);

    out[entry_offset..entry_offset + entry.len()].copy_from_slice(entry);
    out[payload_offset..payload_offset + payload.len()].copy_from_slice(payload);
    Some(total_len)
}

fn checked_range(blob: &[u8], offset: u32, len: u32) -> Option<&[u8]> {
    let start = offset as usize;
    let len = len as usize;
    let end = start.checked_add(len)?;

    if start > blob.len() || end > blob.len() {
        None
    } else {
        Some(&blob[start..end])
    }
}

fn copy_name<const N: usize>(name: &[u8], max_len: usize) -> Result<([u8; N], usize), LoadError> {
    let mut start = 0usize;
    while start < name.len() && name[start] == b' ' {
        start += 1;
    }
    let mut end = name.len();
    while end > start && name[end - 1] == b' ' {
        end -= 1;
    }
    if start >= end || end - start > max_len || end - start > N {
        return Err(LoadError::BadName);
    }

    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().take(end - start).enumerate() {
        let ch = name[start + i];
        if !(0x21..=0x7E).contains(&ch) || ch == b'/' || ch == b'\\' {
            return Err(LoadError::BadName);
        }
        *slot = ch;
    }
    Ok((out, end - start))
}

unsafe fn find_slot(name: &[u8; MAX_NAME_LEN], name_len: usize) -> Option<usize> {
    DRIVERS.iter().position(|slot| {
        slot.used
            && slot.info.name_len == name_len
            && slot.info.name[..name_len] == name[..name_len]
    })
}

unsafe fn find_free_slot() -> Option<usize> {
    DRIVERS.iter().position(|slot| !slot.used)
}

fn run_fake_init(info: &DriverInfo) -> Result<u32, LoadError> {
    if info.flags & FLAG_ABI_FAKE_INIT == 0 {
        return Err(LoadError::UnsupportedAbi);
    }
    if !name_eq(&info.entry_name, info.entry_name_len, b"demo_init") {
        return Err(LoadError::UnsupportedAbi);
    }

    Ok(0xA001)
}

fn name_eq(name: &[u8; MAX_ENTRY_LEN], name_len: usize, other: &[u8]) -> bool {
    if name_len != other.len() {
        return false;
    }
    for i in 0..name_len {
        if name[i] != other[i] {
            return false;
        }
    }
    true
}

fn checksum(blob: &[u8]) -> u32 {
    let mut sum = 0u32;
    for (i, &byte) in blob.iter().enumerate() {
        if (32..36).contains(&i) {
            continue;
        }
        sum = sum.wrapping_add(byte as u32);
    }
    sum
}

fn le_u16(blob: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([blob[offset], blob[offset + 1]])
}

fn le_u32(blob: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        blob[offset],
        blob[offset + 1],
        blob[offset + 2],
        blob[offset + 3],
    ])
}

fn put_u16(out: &mut [u8], offset: usize, value: u16) {
    let bytes = value.to_le_bytes();
    out[offset] = bytes[0];
    out[offset + 1] = bytes[1];
}

fn put_u32(out: &mut [u8], offset: usize, value: u32) {
    let bytes = value.to_le_bytes();
    out[offset] = bytes[0];
    out[offset + 1] = bytes[1];
    out[offset + 2] = bytes[2];
    out[offset + 3] = bytes[3];
}
