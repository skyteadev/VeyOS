#[path = "../kernel/src/vdba/acpi/madt.rs"]
mod madt;

fn table_with_records(records: &[&[u8]]) -> Vec<u8> {
    let length = 44 + records.iter().map(|record| record.len()).sum::<usize>();
    let mut table = vec![0u8; length];
    table[0..4].copy_from_slice(b"APIC");
    table[4..8].copy_from_slice(&(length as u32).to_le_bytes());
    table[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
    let mut offset = 44;
    for record in records {
        table[offset..offset + record.len()].copy_from_slice(record);
        offset += record.len();
    }
    table
}

#[test]
fn decodes_legacy_and_x2apic_ids_and_enable_flags() {
    let legacy = [0, 8, 0x17, 2, 1, 0, 0, 0];
    let x2 = [9, 16, 0, 0, 0x34, 0x12, 0, 0, 3, 0, 0, 0, 0x78, 0x56, 0, 0];
    let disabled = [9, 16, 0, 0, 0x35, 0x12, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0];
    let table = table_with_records(&[&legacy, &x2, &disabled]);
    let result = madt::parse_madt(&table).unwrap();
    assert_eq!(result.local_apic_count, 3);
    assert_eq!(result.local_apics[0].unwrap().processor_id, 0x17);
    assert_eq!(result.local_apics[0].unwrap().apic_id, 2);
    assert_eq!(result.local_apics[1].unwrap().processor_id, 0x5678);
    assert_eq!(result.local_apics[1].unwrap().apic_id, 0x1234);
    assert!(result.local_apics[1].unwrap().enabled);
    assert!(!result.local_apics[2].unwrap().enabled);
}

#[test]
fn rejects_truncated_entry_and_mismatched_declared_length() {
    let short = table_with_records(&[&[9, 16, 0]]);
    assert!(madt::parse_madt(&short).is_none());
    let mut bad_length = table_with_records(&[]);
    bad_length[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(madt::parse_madt(&bad_length).is_none());
}

#[test]
fn rejects_duplicate_enabled_apic_ids() {
    let first = [0, 8, 0, 3, 1, 0, 0, 0];
    let second = [9, 16, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
    assert!(madt::parse_madt(&table_with_records(&[&first, &second])).is_none());
}

#[test]
fn accepts_duplicate_id_only_when_one_entry_is_disabled() {
    let active = [0, 8, 0, 3, 1, 0, 0, 0];
    let disabled = [9, 16, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0];
    let result = madt::parse_madt(&table_with_records(&[&active, &disabled])).unwrap();
    assert_eq!(result.local_apic_count, 2);
}
