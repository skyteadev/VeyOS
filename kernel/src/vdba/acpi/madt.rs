//! ACPI Multiple APIC Description Table (MADT / "APIC") Parser.

pub const MADT_SIGNATURE: &[u8; 4] = b"APIC";

pub const MAX_LOCAL_APICS: usize = 32;
pub const MAX_IO_APICS: usize = 8;
pub const MAX_INTERRUPT_OVERRIDES: usize = 16;
pub const MAX_NMI_ENTRIES: usize = 8;

pub const MADT_TYPE_LOCAL_APIC: u8 = 0;
pub const MADT_TYPE_IO_APIC: u8 = 1;
pub const MADT_TYPE_INTERRUPT_SOURCE_OVERRIDE: u8 = 2;
pub const MADT_TYPE_NMI: u8 = 4;
pub const MADT_TYPE_LOCAL_APIC_OVERRIDE: u8 = 5;
pub const MADT_TYPE_LOCAL_X2APIC: u8 = 9;

/// Processor Local APIC record (Type 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalApicInfo {
    pub processor_id: u32,
    pub apic_id: u32,
    pub enabled: bool,
}

/// I/O APIC record (Type 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoApicInfo {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

/// Interrupt Source Override record (Type 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterruptOverride {
    pub bus: u8, // 0 = ISA
    pub source_irq: u8,
    pub global_system_interrupt: u32,
    pub flags: u16,
}

impl InterruptOverride {
    /// Returns true if the interrupt is active-low.
    pub const fn is_active_low(&self) -> bool {
        (self.flags & 0x03) == 0x03
    }

    /// Returns true if the interrupt is level-triggered.
    pub const fn is_level_triggered(&self) -> bool {
        (self.flags & 0x0C) == 0x0C
    }
}

/// Local APIC NMI record (Type 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NmiInfo {
    pub processor_id: u8,
    pub flags: u16,
    pub lint_n: u8,
}

/// Decoded MADT Information Structure.
#[derive(Debug, Clone, Copy)]
pub struct MadtInfo {
    pub local_apic_address: u64,
    pub pcat_compat: bool,
    pub local_apics: [Option<LocalApicInfo>; MAX_LOCAL_APICS],
    pub local_apic_count: usize,
    pub io_apics: [Option<IoApicInfo>; MAX_IO_APICS],
    pub io_apic_count: usize,
    pub overrides: [Option<InterruptOverride>; MAX_INTERRUPT_OVERRIDES],
    pub override_count: usize,
    pub nmis: [Option<NmiInfo>; MAX_NMI_ENTRIES],
    pub nmi_count: usize,
}

impl MadtInfo {
    pub const fn empty() -> Self {
        Self {
            local_apic_address: 0xFEE0_0000,
            pcat_compat: false,
            local_apics: [None; MAX_LOCAL_APICS],
            local_apic_count: 0,
            io_apics: [None; MAX_IO_APICS],
            io_apic_count: 0,
            overrides: [None; MAX_INTERRUPT_OVERRIDES],
            override_count: 0,
            nmis: [None; MAX_NMI_ENTRIES],
            nmi_count: 0,
        }
    }

    /// Resolve an ISA IRQ to its Global System Interrupt (GSI), polarity, and trigger mode.
    pub fn resolve_isa_irq(
        &self,
        isa_irq: u8,
    ) -> (
        u32,
        bool, /* active_low */
        bool, /* level_triggered */
    ) {
        for ovr in self.overrides[..self.override_count].iter().flatten() {
            if ovr.bus == 0 && ovr.source_irq == isa_irq {
                return (
                    ovr.global_system_interrupt,
                    ovr.is_active_low(),
                    ovr.is_level_triggered(),
                );
            }
        }
        // Default ISA mapping: 1:1, Active-High, Edge-Triggered
        (isa_irq as u32, false, false)
    }
}

/// Parse raw MADT table bytes into structured `MadtInfo`.
pub fn parse_madt(table_bytes: &[u8]) -> Option<MadtInfo> {
    if table_bytes.len() < 44 || &table_bytes[0..4] != MADT_SIGNATURE {
        return None;
    }

    let mut info = MadtInfo::empty();
    let lapic_addr_32 = u32::from_le_bytes([
        table_bytes[36],
        table_bytes[37],
        table_bytes[38],
        table_bytes[39],
    ]);
    info.local_apic_address = lapic_addr_32 as u64;

    let flags = u32::from_le_bytes([
        table_bytes[40],
        table_bytes[41],
        table_bytes[42],
        table_bytes[43],
    ]);
    info.pcat_compat = (flags & 1) != 0;

    let declared_len = u32::from_le_bytes(table_bytes[4..8].try_into().ok()?) as usize;
    if declared_len < 44 || declared_len > table_bytes.len() {
        return None;
    }
    let mut offset = 44usize;
    let len = declared_len;

    while offset < len {
        if len - offset < 2 {
            return None;
        }
        let entry_type = table_bytes[offset];
        let entry_len = table_bytes[offset + 1] as usize;

        let end = offset.checked_add(entry_len)?;
        if entry_len < 2 || end > len {
            return None;
        }

        let record = &table_bytes[offset..end];

        match entry_type {
            MADT_TYPE_LOCAL_APIC if record.len() >= 8 => {
                let processor_id = record[2] as u32;
                let apic_id = record[3] as u32;
                let apic_flags = u32::from_le_bytes([record[4], record[5], record[6], record[7]]);
                let enabled = (apic_flags & 1) != 0;

                if info.local_apic_count == MAX_LOCAL_APICS {
                    return None;
                }
                if enabled
                    && info.local_apics[..info.local_apic_count]
                        .iter()
                        .flatten()
                        .any(|cpu| cpu.enabled && cpu.apic_id == apic_id)
                {
                    return None;
                }
                info.local_apics[info.local_apic_count] = Some(LocalApicInfo {
                    processor_id,
                    apic_id,
                    enabled,
                });
                info.local_apic_count += 1;
            }
            MADT_TYPE_LOCAL_X2APIC if record.len() >= 16 => {
                let apic_id = u32::from_le_bytes(record[4..8].try_into().ok()?);
                let flags = u32::from_le_bytes(record[8..12].try_into().ok()?);
                let processor_id = u32::from_le_bytes(record[12..16].try_into().ok()?);
                let enabled = (flags & 3) != 0; // Enabled or online-capable.
                if info.local_apic_count == MAX_LOCAL_APICS {
                    return None;
                }
                if enabled
                    && info.local_apics[..info.local_apic_count]
                        .iter()
                        .flatten()
                        .any(|cpu| cpu.enabled && cpu.apic_id == apic_id)
                {
                    return None;
                }
                info.local_apics[info.local_apic_count] = Some(LocalApicInfo {
                    processor_id,
                    apic_id,
                    enabled,
                });
                info.local_apic_count += 1;
            }
            MADT_TYPE_LOCAL_APIC if record.len() < 8 => return None,
            MADT_TYPE_LOCAL_X2APIC if record.len() < 16 => return None,
            MADT_TYPE_IO_APIC if record.len() >= 12 => {
                let id = record[2];
                let address = u32::from_le_bytes([record[4], record[5], record[6], record[7]]);
                let gsi_base = u32::from_le_bytes([record[8], record[9], record[10], record[11]]);

                if info.io_apic_count < MAX_IO_APICS {
                    info.io_apics[info.io_apic_count] = Some(IoApicInfo {
                        id,
                        address,
                        gsi_base,
                    });
                    info.io_apic_count += 1;
                }
            }
            MADT_TYPE_INTERRUPT_SOURCE_OVERRIDE if record.len() >= 10 => {
                let bus = record[2];
                let source_irq = record[3];
                let global_system_interrupt =
                    u32::from_le_bytes([record[4], record[5], record[6], record[7]]);
                let ovr_flags = u16::from_le_bytes([record[8], record[9]]);

                if info.override_count < MAX_INTERRUPT_OVERRIDES {
                    info.overrides[info.override_count] = Some(InterruptOverride {
                        bus,
                        source_irq,
                        global_system_interrupt,
                        flags: ovr_flags,
                    });
                    info.override_count += 1;
                }
            }
            MADT_TYPE_NMI if record.len() >= 6 => {
                let processor_id = record[2];
                let nmi_flags = u16::from_le_bytes([record[3], record[4]]);
                let lint_n = record[5];

                if info.nmi_count < MAX_NMI_ENTRIES {
                    info.nmis[info.nmi_count] = Some(NmiInfo {
                        processor_id,
                        flags: nmi_flags,
                        lint_n,
                    });
                    info.nmi_count += 1;
                }
            }
            MADT_TYPE_LOCAL_APIC_OVERRIDE if record.len() >= 12 => {
                let lapic_64 = u64::from_le_bytes([
                    record[4], record[5], record[6], record[7], record[8], record[9], record[10],
                    record[11],
                ]);
                info.local_apic_address = lapic_64;
            }
            _ => {}
        }

        offset = end;
    }

    Some(info)
}
