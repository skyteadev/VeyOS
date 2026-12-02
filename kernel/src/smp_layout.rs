//! Pure validation for the legacy INIT/SIPI trampoline memory layout.

pub const PAGE_SIZE: u64 = 4096;
pub const BELOW_1M: u64 = 0x10_0000;

pub const fn valid_trampoline_region(physical: u64, length: usize, config: u64) -> bool {
    if physical == 0
        || physical % PAGE_SIZE != 0
        || length == 0
        || length as u64 > PAGE_SIZE
        || config % 8 != 0
        || config >= BELOW_1M
    {
        return false;
    }
    let Some(trampoline_end) = physical.checked_add(length as u64) else {
        return false;
    };
    let Some(page_end) = physical.checked_add(PAGE_SIZE) else {
        return false;
    };
    let Some(config_end) = config.checked_add(56) else {
        return false;
    };
    if page_end > BELOW_1M || trampoline_end > page_end || config_end > BELOW_1M {
        return false;
    }
    !(physical < config_end && config < page_end)
}
