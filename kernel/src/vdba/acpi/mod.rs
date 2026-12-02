//! VDBA ACPI (Advanced Configuration and Power Interface) Subsystem.
//!
//! Provides RSDP detection, XSDT/RSDT table enumeration, SDT header checksum validation,
//! MADT APIC/IO-APIC/ISO interrupt routing, MCFG PCIe MMIO base decoding, FADT, and HPET parsing.

pub mod fadt;
pub mod hpet;
pub mod madt;
pub mod mcfg;
pub mod rsdp;
pub mod sdt;

pub use fadt::{parse_fadt, FadtInfo};
pub use hpet::{parse_hpet, HpetInfo};
pub use madt::{parse_madt, InterruptOverride, IoApicInfo, LocalApicInfo, MadtInfo, NmiInfo};
pub use mcfg::{parse_mcfg, McfgInfo, PcieMcfgSegment};
pub use rsdp::{find_rsdp, parse_rsdp, validate_checksum, RsdpDescriptor};
pub use sdt::{parse_root_table, read_sdt_header, AcpiTableDesc, SdtHeader, TableRegistry};

use crate::vdba::error::VdbaResult;
use core::sync::atomic::{AtomicU64, Ordering};

static RSDP_HINT: AtomicU64 = AtomicU64::new(0);

/// Record the firmware-provided RSDP physical address before ACPI initialization.
pub fn set_rsdp_hint(address: u64) {
    RSDP_HINT.store(address, Ordering::Release);
}

/// Global decoded ACPI system topology and hardware description.
#[derive(Debug, Clone, Copy)]
pub struct AcpiSystemInfo {
    pub rsdp: Option<RsdpDescriptor>,
    pub tables: TableRegistry,
    pub madt: Option<MadtInfo>,
    pub mcfg: Option<McfgInfo>,
    pub fadt: Option<FadtInfo>,
    pub hpet: Option<HpetInfo>,
}

impl AcpiSystemInfo {
    pub const fn empty() -> Self {
        Self {
            rsdp: None,
            tables: TableRegistry::new(),
            madt: None,
            mcfg: None,
            fadt: None,
            hpet: None,
        }
    }
}

static mut SYSTEM_INFO: AcpiSystemInfo = AcpiSystemInfo::empty();
static mut ACPI_INITIALIZED: bool = false;

/// Returns a reference to the parsed ACPI system info if initialized.
pub fn get_system_info() -> Option<&'static AcpiSystemInfo> {
    unsafe {
        if ACPI_INITIALIZED {
            Some(&SYSTEM_INFO)
        } else {
            None
        }
    }
}

/// Resolves an ISA IRQ number to its APIC Global System Interrupt (GSI), polarity, and trigger mode.
pub fn resolve_isa_irq(
    isa_irq: u8,
) -> (
    u32,
    bool, /* active_low */
    bool, /* level_triggered */
) {
    if let Some(info) = get_system_info() {
        if let Some(madt) = &info.madt {
            return madt.resolve_isa_irq(isa_irq);
        }
    }
    (isa_irq as u32, false, false)
}

/// Find an ACPI table descriptor by its 4-character signature (e.g. b"APIC", b"MCFG", b"FACP", b"HPET").
pub fn find_table(sig: &[u8; 4]) -> Option<AcpiTableDesc> {
    let info = get_system_info()?;
    info.tables.find(sig)
}

/// Initialize the VDBA ACPI subsystem.
pub fn init() -> VdbaResult<()> {
    crate::serial_write(b"[VDBA] ACPI subsystem init\r\n");

    run_acpi_selftests();

    let rsdp = match (|| {
        let hint = RSDP_HINT.load(Ordering::Acquire);
        if hint == 0
            || hint
                .checked_add(rsdp::RSDP_V2_SIZE as u64)
                .is_none_or(|end| end > 0x1_0000_0000)
        {
            None
        } else {
            let mut bytes = [0u8; 36];
            unsafe {
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = core::ptr::read_volatile((hint as *const u8).add(index));
                }
            }
            parse_rsdp(&bytes, hint)
        }
    })()
    .or_else(find_rsdp)
    {
        Some(r) => {
            crate::serial_write(b"[VDBA:ACPI] RSDP found at ");
            crate::serial_hex64(r.physical_address);
            crate::serial_write(b" (v");
            crate::serial_dec(r.revision as u64);
            crate::serial_write(b", OEM=");
            crate::serial_write(&r.oem_id);
            crate::serial_write(b")\r\n");
            r
        }
        None => {
            crate::serial_write(b"[VDBA:ACPI:WARN] No valid RSDP detected in BIOS/EBDA\r\n");
            unsafe {
                ACPI_INITIALIZED = true;
            }
            return Ok(());
        }
    };

    let root_phys = rsdp.root_table_address();
    let is_xsdt = rsdp.is_acpi20();

    crate::serial_write(b"[VDBA:ACPI] Root Table: ");
    crate::serial_write(if is_xsdt { b"XSDT @ " } else { b"RSDT @ " });
    crate::serial_hex64(root_phys);
    crate::serial_write(b"\r\n");

    let tables = match parse_root_table(root_phys, is_xsdt) {
        Some(t) => {
            crate::serial_write(b"[VDBA:ACPI] Discovered ");
            crate::serial_dec(t.count as u64);
            crate::serial_write(b" ACPI table(s)\r\n");
            t
        }
        None => {
            crate::serial_write(b"[VDBA:ACPI:WARN] Failed to parse root table\r\n");
            TableRegistry::new()
        }
    };

    // Log discovered tables
    for slot in tables.tables[..tables.count].iter().flatten() {
        crate::serial_write(b"[VDBA:ACPI]   Table '");
        crate::serial_write(&slot.signature);
        crate::serial_write(b"' @ ");
        crate::serial_hex64(slot.physical_address);
        crate::serial_write(b" (len=");
        crate::serial_dec(slot.length as u64);
        crate::serial_write(b")\r\n");
    }

    // Parse MADT (APIC)
    let madt = if let Some(madt_desc) = tables.find(b"APIC") {
        let mut buffer = [0u8; 1024];
        let copy_len = (madt_desc.length as usize).min(buffer.len());
        unsafe {
            let ptr = madt_desc.physical_address as *const u8;
            for (i, b) in buffer[..copy_len].iter_mut().enumerate() {
                *b = core::ptr::read_volatile(ptr.add(i));
            }
        }
        if let Some(parsed) = parse_madt(&buffer[..copy_len]) {
            crate::serial_write(b"[VDBA:ACPI] MADT: LAPIC=");
            crate::serial_hex64(parsed.local_apic_address);
            crate::serial_write(b", CPUs=");
            crate::serial_dec(parsed.local_apic_count as u64);
            crate::serial_write(b", IOAPICs=");
            crate::serial_dec(parsed.io_apic_count as u64);
            crate::serial_write(b", ISOs=");
            crate::serial_dec(parsed.override_count as u64);
            crate::serial_write(b"\r\n");
            Some(parsed)
        } else {
            None
        }
    } else {
        None
    };

    // Parse MCFG (PCIe ECAM)
    let mcfg = if let Some(mcfg_desc) = tables.find(b"MCFG") {
        let mut buffer = [0u8; 256];
        let copy_len = (mcfg_desc.length as usize).min(buffer.len());
        unsafe {
            let ptr = mcfg_desc.physical_address as *const u8;
            for (i, b) in buffer[..copy_len].iter_mut().enumerate() {
                *b = core::ptr::read_volatile(ptr.add(i));
            }
        }
        if let Some(parsed) = parse_mcfg(&buffer[..copy_len]) {
            crate::serial_write(b"[VDBA:ACPI] MCFG: Segments=");
            crate::serial_dec(parsed.segment_count as u64);
            for seg in parsed.segments[..parsed.segment_count].iter().flatten() {
                crate::serial_write(b" (base=");
                crate::serial_hex64(seg.base_address);
                crate::serial_write(b", bus=");
                crate::serial_dec(seg.start_bus as u64);
                crate::serial_write(b"..");
                crate::serial_dec(seg.end_bus as u64);
                crate::serial_write(b")");
            }
            crate::serial_write(b"\r\n");
            Some(parsed)
        } else {
            None
        }
    } else {
        None
    };

    // Parse FADT (FACP)
    let fadt = if let Some(fadt_desc) = tables.find(b"FACP") {
        let mut buffer = [0u8; 256];
        let copy_len = (fadt_desc.length as usize).min(buffer.len());
        unsafe {
            let ptr = fadt_desc.physical_address as *const u8;
            for (i, b) in buffer[..copy_len].iter_mut().enumerate() {
                *b = core::ptr::read_volatile(ptr.add(i));
            }
        }
        parse_fadt(&buffer[..copy_len])
    } else {
        None
    };

    // Parse HPET
    let hpet = if let Some(hpet_desc) = tables.find(b"HPET") {
        let mut buffer = [0u8; 128];
        let copy_len = (hpet_desc.length as usize).min(buffer.len());
        unsafe {
            let ptr = hpet_desc.physical_address as *const u8;
            for (i, b) in buffer[..copy_len].iter_mut().enumerate() {
                *b = core::ptr::read_volatile(ptr.add(i));
            }
        }
        if let Some(parsed) = parse_hpet(&buffer[..copy_len]) {
            crate::serial_write(b"[VDBA:ACPI] HPET: Address=");
            crate::serial_hex64(parsed.address);
            crate::serial_write(b"\r\n");
            Some(parsed)
        } else {
            None
        }
    } else {
        None
    };

    unsafe {
        SYSTEM_INFO = AcpiSystemInfo {
            rsdp: Some(rsdp),
            tables,
            madt,
            mcfg,
            fadt,
            hpet,
        };
        ACPI_INITIALIZED = true;
    }

    Ok(())
}

/// Hardware-independent self-tests verifying ACPI checksums, data structures, and table decoders.
pub fn run_acpi_selftests() {
    crate::serial_write(b"[VDBA:ACPI] Running hardware-independent self-tests...\r\n");

    // 1. Checksum verification
    let valid_bytes = [0x01, 0x02, 0x03, 0xFA]; // Sum = 256 = 0 (mod 256)
    let invalid_bytes = [0x01, 0x02, 0x03, 0x04];
    assert!(validate_checksum(&valid_bytes));
    assert!(!validate_checksum(&invalid_bytes));

    // 2. RSDP Parsing Test (ACPI 1.0)
    let mut mock_rsdp_v1 = [0u8; 20];
    mock_rsdp_v1[0..8].copy_from_slice(b"RSD PTR ");
    mock_rsdp_v1[9..15].copy_from_slice(b"VEYOS ");
    mock_rsdp_v1[15] = 0; // ACPI 1.0
    mock_rsdp_v1[16..20].copy_from_slice(&0x000F_0000u32.to_le_bytes());
    // Compute checksum
    let mut sum1 = 0u8;
    for &b in &mock_rsdp_v1[..] {
        sum1 = sum1.wrapping_add(b);
    }
    mock_rsdp_v1[8] = (0u8).wrapping_sub(sum1);
    assert!(validate_checksum(&mock_rsdp_v1));

    let parsed_rsdp = parse_rsdp(&mock_rsdp_v1, 0x000E_0000).expect("Mock RSDP v1 parse failed");
    assert_eq!(parsed_rsdp.revision, 0);
    assert_eq!(parsed_rsdp.rsdt_address, 0x000F_0000);
    assert_eq!(parsed_rsdp.root_table_address(), 0x000F_0000);
    assert!(!parsed_rsdp.is_acpi20());

    // 3. Mock MADT Parsing Test
    let mut mock_madt = [0u8; 44 + 8 + 12 + 10];
    mock_madt[0..4].copy_from_slice(b"APIC");
    let total_len = mock_madt.len() as u32;
    mock_madt[4..8].copy_from_slice(&total_len.to_le_bytes());
    mock_madt[8] = 1; // revision
    mock_madt[9] = 0; // checksum placeholder
    mock_madt[10..16].copy_from_slice(b"VEYOS ");
    mock_madt[16..24].copy_from_slice(b"VEYOSAP ");
    mock_madt[36..40].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
    mock_madt[40..44].copy_from_slice(&1u32.to_le_bytes()); // PCAT_COMPAT = 1

    // Type 0: Local APIC (Processor 1, APIC ID 0, Enabled)
    mock_madt[44] = 0; // Type
    mock_madt[45] = 8; // Length
    mock_madt[46] = 1; // Processor ID
    mock_madt[47] = 0; // APIC ID
    mock_madt[48..52].copy_from_slice(&1u32.to_le_bytes()); // Enabled

    // Type 1: I/O APIC (ID 2, Addr 0xFEC00000, GSI 0)
    mock_madt[52] = 1; // Type
    mock_madt[53] = 12; // Length
    mock_madt[54] = 2; // IOAPIC ID
    mock_madt[55] = 0; // Reserved
    mock_madt[56..60].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
    mock_madt[60..64].copy_from_slice(&0u32.to_le_bytes()); // GSI Base = 0

    // Type 2: Interrupt Source Override (Bus 0 ISA, IRQ 0 -> GSI 2, Edge/High flags = 0)
    mock_madt[64] = 2; // Type
    mock_madt[65] = 10; // Length
    mock_madt[66] = 0; // Bus (ISA)
    mock_madt[67] = 0; // Source IRQ 0 (Timer)
    mock_madt[68..72].copy_from_slice(&2u32.to_le_bytes()); // GSI 2
    mock_madt[72..74].copy_from_slice(&0u16.to_le_bytes()); // Flags

    let madt_info = parse_madt(&mock_madt).expect("Mock MADT parse failed");
    assert_eq!(madt_info.local_apic_address, 0xFEE0_0000);
    assert!(madt_info.pcat_compat);
    assert_eq!(madt_info.local_apic_count, 1);
    assert_eq!(madt_info.local_apics[0].unwrap().apic_id, 0);
    assert_eq!(madt_info.io_apic_count, 1);
    assert_eq!(madt_info.io_apics[0].unwrap().address, 0xFEC0_0000);
    assert_eq!(madt_info.override_count, 1);

    // Verify IRQ 0 resolves to GSI 2
    let (gsi, active_low, level) = madt_info.resolve_isa_irq(0);
    assert_eq!(gsi, 2);
    assert!(!active_low);
    assert!(!level);

    // Verify non-overridden IRQ 1 resolves to GSI 1 (1:1 default)
    let (gsi1, _, _) = madt_info.resolve_isa_irq(1);
    assert_eq!(gsi1, 1);

    // 4. Mock MCFG Parsing Test
    let mut mock_mcfg = [0u8; 44 + 16];
    mock_mcfg[0..4].copy_from_slice(b"MCFG");
    let mcfg_len = mock_mcfg.len() as u32;
    mock_mcfg[4..8].copy_from_slice(&mcfg_len.to_le_bytes());
    // Entry 0: Base 0xE000_0000, Segment 0, Bus 0..63
    mock_mcfg[44..52].copy_from_slice(&0xE000_0000u64.to_le_bytes());
    mock_mcfg[52..54].copy_from_slice(&0u16.to_le_bytes()); // Segment 0
    mock_mcfg[54] = 0; // Start bus
    mock_mcfg[55] = 63; // End bus

    let mcfg_info = parse_mcfg(&mock_mcfg).expect("Mock MCFG parse failed");
    assert_eq!(mcfg_info.segment_count, 1);
    let seg = mcfg_info.segments[0].unwrap();
    assert_eq!(seg.base_address, 0xE000_0000);
    assert_eq!(seg.start_bus, 0);
    assert_eq!(seg.end_bus, 63);

    // Test ECAM address calculation for 00:01.1 reg 0x10
    let ecam_addr = mcfg_info
        .get_ecam_address(0, 0, 1, 1, 0x10)
        .expect("ECAM address calculation failed");
    assert_eq!(ecam_addr, 0xE000_0000 | (1 << 15) | (1 << 12) | 0x10);

    crate::serial_write(b"[VDBA:ACPI] Self-tests passed successfully!\r\n");
}
