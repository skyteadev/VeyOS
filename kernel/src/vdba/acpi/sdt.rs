//! ACPI System Description Table (SDT) Header and Root Table (XSDT/RSDT) Parser.

pub const SDT_HEADER_SIZE: usize = 36;
pub const MAX_ACPI_TABLES: usize = 32;

/// Standard 36-byte ACPI Description Table Header.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct SdtHeader {
    pub signature: [u8; 4],
    pub length: u32,
    pub revision: u8,
    pub checksum: u8,
    pub oem_id: [u8; 6],
    pub oem_table_id: [u8; 8],
    pub oem_revision: u32,
    pub creator_id: [u8; 4],
    pub creator_revision: u32,
}

impl SdtHeader {
    pub fn signature_as_str(&self) -> &str {
        core::str::from_utf8(&self.signature).unwrap_or("????")
    }
}

/// Metadata descriptor of a validated ACPI table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpiTableDesc {
    pub signature: [u8; 4],
    pub physical_address: u64,
    pub length: u32,
    pub revision: u8,
    pub oem_id: [u8; 6],
}

/// Validated list of all discovered ACPI tables.
#[derive(Debug, Clone, Copy)]
pub struct TableRegistry {
    pub tables: [Option<AcpiTableDesc>; MAX_ACPI_TABLES],
    pub count: usize,
}

impl Default for TableRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TableRegistry {
    pub const fn new() -> Self {
        Self {
            tables: [None; MAX_ACPI_TABLES],
            count: 0,
        }
    }

    pub fn add(&mut self, desc: AcpiTableDesc) -> bool {
        if self.count < MAX_ACPI_TABLES {
            self.tables[self.count] = Some(desc);
            self.count += 1;
            true
        } else {
            false
        }
    }

    pub fn find(&self, signature: &[u8; 4]) -> Option<AcpiTableDesc> {
        for slot in self.tables[..self.count].iter().flatten() {
            if &slot.signature == signature {
                return Some(*slot);
            }
        }
        None
    }
}

/// Read and validate an SDT Header from a physical address.
///
/// # Safety
/// The caller must guarantee that `phys_addr` is a valid, readable memory address
/// mapped in the current address space.
pub unsafe fn read_sdt_header(phys_addr: u64) -> Option<SdtHeader> {
    // The current VMM identity maps physical 0..4 GiB; reject addresses outside
    // that explicit window before dereferencing firmware-provided pointers.
    if phys_addr == 0 || phys_addr.checked_add(SDT_HEADER_SIZE as u64)? > 0x1_0000_0000 {
        return None;
    }

    let ptr = phys_addr as *const SdtHeader;
    let header = core::ptr::read_unaligned(ptr);

    if header.length < SDT_HEADER_SIZE as u32 || header.length > 0x10_0000 {
        return None;
    }
    if phys_addr.checked_add(header.length as u64)? > 0x1_0000_0000 {
        return None;
    }

    // Validate checksum across the full table
    let byte_ptr = phys_addr as *const u8;
    let mut sum = 0u8;
    for i in 0..(header.length as usize) {
        sum = sum.wrapping_add(core::ptr::read_volatile(byte_ptr.add(i)));
    }

    if sum == 0 {
        Some(header)
    } else {
        None
    }
}

/// Parse XSDT (64-bit pointers) or RSDT (32-bit pointers) and populate the TableRegistry.
pub fn parse_root_table(root_phys: u64, is_xsdt: bool) -> Option<TableRegistry> {
    let header = unsafe { read_sdt_header(root_phys)? };
    let expected_sig: &[u8; 4] = if is_xsdt { b"XSDT" } else { b"RSDT" };

    if &header.signature != expected_sig {
        return None;
    }

    let mut registry = TableRegistry::new();
    let body_len = (header.length as usize).saturating_sub(SDT_HEADER_SIZE);
    let entry_size = if is_xsdt { 8 } else { 4 };
    if body_len % entry_size != 0 {
        return None;
    }
    let num_entries = body_len / entry_size;

    let body_ptr = (root_phys + SDT_HEADER_SIZE as u64) as *const u8;

    for i in 0..num_entries {
        let table_phys = if is_xsdt {
            unsafe { core::ptr::read_unaligned(body_ptr.add(i * 8) as *const u64) }
        } else {
            let addr32 = unsafe { core::ptr::read_unaligned(body_ptr.add(i * 4) as *const u32) };
            addr32 as u64
        };

        if table_phys == 0 {
            continue;
        }

        if let Some(tbl_hdr) = unsafe { read_sdt_header(table_phys) } {
            let desc = AcpiTableDesc {
                signature: tbl_hdr.signature,
                physical_address: table_phys,
                length: tbl_hdr.length,
                revision: tbl_hdr.revision,
                oem_id: tbl_hdr.oem_id,
            };
            registry.add(desc);
        }
    }

    Some(registry)
}
