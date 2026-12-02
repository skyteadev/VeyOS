//! ACPI PCI Express Memory-Mapped Configuration Space (MCFG) Parser.

pub const MCFG_SIGNATURE: &[u8; 4] = b"MCFG";
pub const MAX_MCFG_SEGMENTS: usize = 4;

/// PCI Express Memory-Mapped Configuration Space segment allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcieMcfgSegment {
    pub base_address: u64,
    pub pci_segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

/// Decoded MCFG information containing all PCIe ECAM segments.
#[derive(Debug, Clone, Copy)]
pub struct McfgInfo {
    pub segments: [Option<PcieMcfgSegment>; MAX_MCFG_SEGMENTS],
    pub segment_count: usize,
}

impl McfgInfo {
    pub const fn empty() -> Self {
        Self {
            segments: [None; MAX_MCFG_SEGMENTS],
            segment_count: 0,
        }
    }

    /// Calculate the physical ECAM MMIO address for a given (segment, bus, device, function, offset).
    pub fn get_ecam_address(
        &self,
        segment: u16,
        bus: u8,
        device: u8,
        function: u8,
        offset: u16,
    ) -> Option<u64> {
        for seg in self.segments[..self.segment_count].iter().flatten() {
            if seg.pci_segment == segment && bus >= seg.start_bus && bus <= seg.end_bus {
                let bus_offset = (bus - seg.start_bus) as u64;
                let dev_offset = (device as u64) & 0x1F;
                let func_offset = (function as u64) & 0x07;
                let reg_offset = (offset as u64) & 0x0FFF;

                let addr = seg.base_address
                    | (bus_offset << 20)
                    | (dev_offset << 15)
                    | (func_offset << 12)
                    | reg_offset;
                return Some(addr);
            }
        }
        None
    }
}

/// Parse raw MCFG table bytes into structured `McfgInfo`.
pub fn parse_mcfg(table_bytes: &[u8]) -> Option<McfgInfo> {
    if table_bytes.len() < 44 || &table_bytes[0..4] != MCFG_SIGNATURE {
        return None;
    }

    let mut info = McfgInfo::empty();
    let mut offset = 44usize; // 36-byte SDT header + 8-byte reserved
    let len = table_bytes.len();

    while offset + 16 <= len && info.segment_count < MAX_MCFG_SEGMENTS {
        let entry = &table_bytes[offset..offset + 16];
        let base_address = u64::from_le_bytes([
            entry[0], entry[1], entry[2], entry[3], entry[4], entry[5], entry[6], entry[7],
        ]);
        let pci_segment = u16::from_le_bytes([entry[8], entry[9]]);
        let start_bus = entry[10];
        let end_bus = entry[11];

        info.segments[info.segment_count] = Some(PcieMcfgSegment {
            base_address,
            pci_segment,
            start_bus,
            end_bus,
        });
        info.segment_count += 1;

        offset += 16;
    }

    Some(info)
}
