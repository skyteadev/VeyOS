//! ACPI High Precision Event Timer (HPET) Table Parser.

pub const HPET_SIGNATURE: &[u8; 4] = b"HPET";

/// Decoded High Precision Event Timer (HPET) Table Information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HpetInfo {
    pub event_timer_block_id: u32,
    pub address: u64,
    pub hpet_number: u8,
    pub main_counter_minimum_clock_tick: u16,
    pub page_protection: u8,
}

impl HpetInfo {
    pub const fn empty() -> Self {
        Self {
            event_timer_block_id: 0,
            address: 0xFED0_0000,
            hpet_number: 0,
            main_counter_minimum_clock_tick: 0,
            page_protection: 0,
        }
    }
}

/// Parse raw HPET table bytes.
pub fn parse_hpet(table_bytes: &[u8]) -> Option<HpetInfo> {
    if table_bytes.len() < 56 || &table_bytes[0..4] != HPET_SIGNATURE {
        return None;
    }

    let event_timer_block_id = u32::from_le_bytes([
        table_bytes[36],
        table_bytes[37],
        table_bytes[38],
        table_bytes[39],
    ]);

    // Base Address Structure (Generic Address Structure at offset 40..52)
    let address = u64::from_le_bytes([
        table_bytes[44],
        table_bytes[45],
        table_bytes[46],
        table_bytes[47],
        table_bytes[48],
        table_bytes[49],
        table_bytes[50],
        table_bytes[51],
    ]);

    let hpet_number = table_bytes[52];
    let min_tick = u16::from_le_bytes([table_bytes[53], table_bytes[54]]);
    let page_protection = table_bytes[55];

    Some(HpetInfo {
        event_timer_block_id,
        address,
        hpet_number,
        main_counter_minimum_clock_tick: min_tick,
        page_protection,
    })
}
