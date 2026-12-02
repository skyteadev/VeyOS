//! Checked arithmetic shared by the UEFI loader and host-side allocation tests.

pub const PAGE_SIZE: u64 = 4096;

pub fn page_bytes(pages: usize) -> Option<u64> {
    u64::try_from(pages).ok()?.checked_mul(PAGE_SIZE)
}

pub fn page_range_end(base: u64, pages: usize) -> Option<u64> {
    base.checked_add(page_bytes(pages)?)
}

/// UEFI bootstrap tables and stack must be reachable through the initial
/// identity map. `limit` is exclusive.
pub fn valid_identity_range(base: u64, pages: usize, minimum: u64, limit: u64) -> bool {
    base >= minimum
        && base % PAGE_SIZE == 0
        && pages != 0
        && page_range_end(base, pages).is_some_and(|end| end <= limit)
}

pub fn valid_load_range(base: u64, bytes: u64, limit: u64) -> bool {
    bytes != 0 && base.checked_add(bytes).is_some_and(|end| end <= limit)
}

/// Translate UEFI types to the legacy E820 categories consumed by PMM.
/// LoaderData stays reserved because the kernel continues using the loader's
/// page tables, trampoline, handoff map and bootstrap stack after EBS.
pub fn efi_memory_type_to_e820(efi_type: u32) -> u32 {
    match efi_type {
        1 | 3 | 4 | 7 => 1,
        9 => 3,
        10 => 4,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_count_and_end_are_checked() {
        assert_eq!(page_bytes(6), Some(24_576));
        assert_eq!(page_range_end(0x1000, 6), Some(0x7000));
        assert_eq!(page_bytes(usize::MAX), None);
        assert_eq!(page_range_end(u64::MAX - 0xfff, 1), None);
    }

    #[test]
    fn identity_mapping_rejects_unaligned_and_out_of_window_ranges() {
        assert!(valid_identity_range(0x20_0000, 6, 0x20_0000, 1 << 30));
        assert!(!valid_identity_range(0x1000, 6, 0x20_0000, 1 << 30));
        assert!(!valid_identity_range(0x1001, 1, 0x20_0000, 1 << 30));
        assert!(!valid_identity_range(
            (1 << 30) - 4096,
            2,
            0x20_0000,
            1 << 30
        ));
        assert!(!valid_identity_range(0, 0, 0x20_0000, 1 << 30));
    }

    #[test]
    fn load_ranges_reject_overflow_and_crossing() {
        assert!(valid_load_range(0x1000, 0x2000, 0x4000));
        assert!(!valid_load_range(0x3000, 0x2000, 0x4000));
        assert!(!valid_load_range(u64::MAX - 7, 16, u64::MAX));
        assert!(!valid_load_range(0, 0, 4096));
    }

    #[test]
    fn loader_owned_memory_is_never_published_as_free() {
        assert_eq!(efi_memory_type_to_e820(1), 1); // LoaderCode, unused after handoff.
        assert_eq!(efi_memory_type_to_e820(2), 2); // LoaderData still owns live pages.
        assert_eq!(efi_memory_type_to_e820(3), 1); // BootServicesCode after EBS.
        assert_eq!(efi_memory_type_to_e820(4), 1); // BootServicesData after EBS.
        assert_eq!(efi_memory_type_to_e820(7), 1); // Conventional.
        assert_eq!(efi_memory_type_to_e820(9), 3); // ACPI reclaimable.
        assert_eq!(efi_memory_type_to_e820(10), 4); // ACPI NVS.
        assert_eq!(efi_memory_type_to_e820(11), 2); // Unknown is reserved.
    }
}
