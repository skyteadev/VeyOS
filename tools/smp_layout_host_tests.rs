#[path = "../kernel/src/smp_layout.rs"]
mod smp_layout;

#[test]
fn accepts_aligned_disjoint_sipi_region_and_config() {
    assert!(smp_layout::valid_trampoline_region(0x8000, 256, 0x9000));
}

#[test]
fn rejects_unaligned_oversized_and_overlapping_layouts() {
    assert!(!smp_layout::valid_trampoline_region(0x8001, 64, 0x9000));
    assert!(!smp_layout::valid_trampoline_region(0x8000, 4097, 0x9000));
    assert!(!smp_layout::valid_trampoline_region(0x8000, 64, 0x8800));
    assert!(!smp_layout::valid_trampoline_region(0xFF000, 256, 0xFEFF8));
}
