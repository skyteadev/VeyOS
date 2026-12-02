//! ACPI Fixed ACPI Description Table (FADT / "FACP") Parser.

pub const FADT_SIGNATURE: &[u8; 4] = b"FACP";

/// Decoded Fixed ACPI Description Table Information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FadtInfo {
    pub firmware_ctrl: u32,
    pub dsdt: u32,
    pub preferred_pm_profile: u8,
    pub sci_interrupt: u16,
    pub smi_command_port: u32,
    pub acpi_enable: u8,
    pub acpi_disable: u8,
    pub pm1a_event_block: u32,
    pub pm1b_event_block: u32,
    pub pm1a_control_block: u32,
    pub pm1b_control_block: u32,
    pub pm2_control_block: u32,
    pub pm_timer_block: u32,
    pub reset_reg_address: u64,
    pub reset_value: u8,
    pub x_dsdt: u64,
}

impl FadtInfo {
    pub const fn empty() -> Self {
        Self {
            firmware_ctrl: 0,
            dsdt: 0,
            preferred_pm_profile: 0,
            sci_interrupt: 9,
            smi_command_port: 0,
            acpi_enable: 0,
            acpi_disable: 0,
            pm1a_event_block: 0,
            pm1b_event_block: 0,
            pm1a_control_block: 0,
            pm1b_control_block: 0,
            pm2_control_block: 0,
            pm_timer_block: 0,
            reset_reg_address: 0,
            reset_value: 0,
            x_dsdt: 0,
        }
    }
}

/// Parse raw FADT table bytes.
pub fn parse_fadt(table_bytes: &[u8]) -> Option<FadtInfo> {
    if table_bytes.len() < 116 || &table_bytes[0..4] != FADT_SIGNATURE {
        return None;
    }

    let mut info = FadtInfo::empty();
    info.firmware_ctrl = u32::from_le_bytes([
        table_bytes[36],
        table_bytes[37],
        table_bytes[38],
        table_bytes[39],
    ]);
    info.dsdt = u32::from_le_bytes([
        table_bytes[40],
        table_bytes[41],
        table_bytes[42],
        table_bytes[43],
    ]);
    info.preferred_pm_profile = table_bytes[45];
    info.sci_interrupt = u16::from_le_bytes([table_bytes[46], table_bytes[47]]);
    info.smi_command_port = u32::from_le_bytes([
        table_bytes[48],
        table_bytes[49],
        table_bytes[50],
        table_bytes[51],
    ]);
    info.acpi_enable = table_bytes[52];
    info.acpi_disable = table_bytes[53];
    info.pm1a_event_block = u32::from_le_bytes([
        table_bytes[56],
        table_bytes[57],
        table_bytes[58],
        table_bytes[59],
    ]);
    info.pm1b_event_block = u32::from_le_bytes([
        table_bytes[60],
        table_bytes[61],
        table_bytes[62],
        table_bytes[63],
    ]);
    info.pm1a_control_block = u32::from_le_bytes([
        table_bytes[64],
        table_bytes[65],
        table_bytes[66],
        table_bytes[67],
    ]);
    info.pm1b_control_block = u32::from_le_bytes([
        table_bytes[68],
        table_bytes[69],
        table_bytes[70],
        table_bytes[71],
    ]);
    info.pm2_control_block = u32::from_le_bytes([
        table_bytes[72],
        table_bytes[73],
        table_bytes[74],
        table_bytes[75],
    ]);
    info.pm_timer_block = u32::from_le_bytes([
        table_bytes[76],
        table_bytes[77],
        table_bytes[78],
        table_bytes[79],
    ]);

    if table_bytes.len() >= 148 {
        info.x_dsdt = u64::from_le_bytes([
            table_bytes[140],
            table_bytes[141],
            table_bytes[142],
            table_bytes[143],
            table_bytes[144],
            table_bytes[145],
            table_bytes[146],
            table_bytes[147],
        ]);
    }

    Some(info)
}
