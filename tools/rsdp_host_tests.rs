mod boot_info {
    #[repr(C, packed)]
    pub struct E820Entry {
        pub base: u64,
        pub length: u64,
        pub entry_type: u32,
        pub acpi_attrs: u32,
    }
}

#[path = "../kernel/src/vdba/acpi/rsdp.rs"]
mod rsdp;

fn valid_rsdp_v2(length: u32) -> [u8; 36] {
    let mut bytes = [0u8; 36];
    bytes[0..8].copy_from_slice(b"RSD PTR ");
    bytes[9..15].copy_from_slice(b"VEYOS ");
    bytes[15] = 2;
    bytes[20..24].copy_from_slice(&length.to_le_bytes());
    bytes[24..32].copy_from_slice(&0x1234_5000u64.to_le_bytes());
    let sum20 = bytes[..20]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    bytes[8] = sum20.wrapping_neg();
    let sum36 = bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    bytes[32] = sum36.wrapping_neg();
    bytes
}

#[test]
fn accepts_checked_acpi_v2_descriptor() {
    let bytes = valid_rsdp_v2(36);
    let parsed = rsdp::parse_rsdp(&bytes, 0xE0000).unwrap();
    assert!(parsed.is_acpi20());
    assert_eq!(parsed.root_table_address(), 0x1234_5000);
}

#[test]
fn rejects_extended_length_not_fully_present() {
    let bytes = valid_rsdp_v2(64);
    assert!(rsdp::parse_rsdp(&bytes, 0xE0000).is_none());
}

#[test]
fn rejects_bad_extended_checksum() {
    let mut bytes = valid_rsdp_v2(36);
    bytes[35] ^= 0x80;
    assert!(rsdp::parse_rsdp(&bytes, 0xE0000).is_none());
}
