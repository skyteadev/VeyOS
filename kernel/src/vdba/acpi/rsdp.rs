//! ACPI Root System Description Pointer (RSDP) Discovery and Validation.

pub const RSDP_SIGNATURE: &[u8; 8] = b"RSD PTR ";
pub const RSDP_V1_SIZE: usize = 20;
pub const RSDP_V2_SIZE: usize = 36;

/// Decoded Root System Description Pointer descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RsdpDescriptor {
    pub physical_address: u64,
    pub revision: u8,
    pub oem_id: [u8; 6],
    pub rsdt_address: u32,
    pub xsdt_address: u64,
    pub length: u32,
}

impl RsdpDescriptor {
    /// Returns true if this RSDP uses ACPI 2.0+ 64-bit XSDT.
    pub const fn is_acpi20(&self) -> bool {
        self.revision >= 2 && self.xsdt_address != 0
    }

    /// Returns the primary root table physical address (XSDT if ACPI 2.0, else RSDT).
    pub const fn root_table_address(&self) -> u64 {
        if self.is_acpi20() {
            self.xsdt_address
        } else {
            self.rsdt_address as u64
        }
    }
}

/// Compute and validate 8-bit checksum over a byte slice.
pub fn validate_checksum(bytes: &[u8]) -> bool {
    let mut sum = 0u8;
    for &b in bytes {
        sum = sum.wrapping_add(b);
    }
    sum == 0
}

/// Try to parse and validate an RSDP from a slice of raw bytes.
pub fn parse_rsdp(bytes: &[u8], phys_addr: u64) -> Option<RsdpDescriptor> {
    if bytes.len() < RSDP_V1_SIZE {
        return None;
    }

    if &bytes[0..8] != RSDP_SIGNATURE {
        return None;
    }

    // Validate ACPI 1.0 (20-byte) checksum
    if !validate_checksum(&bytes[0..RSDP_V1_SIZE]) {
        return None;
    }

    let mut oem_id = [0u8; 6];
    oem_id.copy_from_slice(&bytes[9..15]);

    let revision = bytes[15];
    let rsdt_address = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);

    let (xsdt_address, length) = if revision >= 2 && bytes.len() >= RSDP_V2_SIZE {
        let len = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        let check_len = len as usize;
        if check_len < RSDP_V2_SIZE
            || check_len > bytes.len()
            || !validate_checksum(&bytes[0..check_len])
        {
            return None;
        }
        let xsdt = u64::from_le_bytes([
            bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30], bytes[31],
        ]);
        (xsdt, len)
    } else {
        (0, RSDP_V1_SIZE as u32)
    };

    Some(RsdpDescriptor {
        physical_address: phys_addr,
        revision,
        oem_id,
        rsdt_address,
        xsdt_address,
        length,
    })
}

/// Scan physical memory for the ACPI RSDP structure.
///
/// Search areas according to ACPI Specification:
/// 1. Extended BIOS Data Area (EBDA) 1KB window.
/// 2. Main BIOS read-only memory space (0x000E0000 to 0x000FFFFF) on 16-byte boundaries.
pub fn find_rsdp() -> Option<RsdpDescriptor> {
    // 1. Check EBDA
    let ebda_seg = unsafe { core::ptr::read_volatile(0x040E as *const u16) };
    let ebda_phys = (ebda_seg as u64) << 4;
    if (0x80000..0xA0000).contains(&ebda_phys) {
        if let Some(rsdp) = scan_region(ebda_phys, 1024) {
            return Some(rsdp);
        }
    }

    // 2. Check Standard BIOS area (0xE0000..=0xFFFFF)
    if let Some(rsdp) = scan_region(0x000E_0000, 0x0002_0000) {
        return Some(rsdp);
    }

    // 3. Check E820 memory map for ACPI Reclaimable (3) and ACPI NVS (4) regions (UEFI / OVMF)
    let e820_count = unsafe { core::ptr::read_volatile(0x04FC as *const u16) };
    if e820_count > 0 && e820_count <= 128 {
        let entries_ptr = 0x0500 as *const crate::boot_info::E820Entry;
        for i in 0..e820_count as usize {
            let entry = unsafe { core::ptr::read_unaligned(entries_ptr.add(i)) };
            if entry.entry_type == 3 || entry.entry_type == 4 {
                let scan_len = (entry.length as usize).min(0x10_0000);
                if let Some(rsdp) = scan_region(entry.base, scan_len) {
                    return Some(rsdp);
                }
            }
        }
    }

    None
}

fn scan_region(base: u64, size: usize) -> Option<RsdpDescriptor> {
    let mut offset = 0usize;
    while offset.checked_add(RSDP_V1_SIZE)? <= size {
        let addr = base.checked_add(offset as u64)?;
        if addr.checked_add(RSDP_V2_SIZE as u64)? > 0x1_0000_0000 {
            return None;
        }
        let ptr = addr as *const u8;
        let mut slice = [0u8; RSDP_V2_SIZE];
        unsafe {
            for (i, b) in slice.iter_mut().enumerate() {
                *b = core::ptr::read_volatile(ptr.add(i));
            }
        }

        if let Some(rsdp) = parse_rsdp(&slice, addr) {
            return Some(rsdp);
        }

        offset += 16; // RSDP is always aligned on a 16-byte boundary
    }
    None
}
