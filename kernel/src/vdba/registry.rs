//! VDBA Device and Driver Registry with thread/IRQ-safe synchronization.

use crate::heap::IrqSpinlock;
use crate::vdba::device::{DeviceId, DeviceMetadata};
use crate::vdba::driver::Driver;
use crate::vdba::error::{VdbaError, VdbaResult};
use core::sync::atomic::{AtomicU32, Ordering};

pub const MAX_DEVICES: usize = 64;
pub const MAX_DRIVERS: usize = 32;

#[derive(Clone, Copy)]
struct DeviceSlot {
    used: bool,
    metadata: Option<DeviceMetadata>,
}

impl DeviceSlot {
    const fn empty() -> Self {
        Self {
            used: false,
            metadata: None,
        }
    }
}

struct DriverSlot {
    used: bool,
    driver: Option<&'static mut dyn Driver>,
}

impl DriverSlot {
    const fn empty() -> Self {
        Self {
            used: false,
            driver: None,
        }
    }
}

static REGISTRY_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut DEVICE_REGISTRY: [DeviceSlot; MAX_DEVICES] = [DeviceSlot::empty(); MAX_DEVICES];
static mut DRIVER_REGISTRY: [DriverSlot; MAX_DRIVERS] = [
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
    DriverSlot::empty(),
];
static NEXT_DEVICE_ID: AtomicU32 = AtomicU32::new(1);

/// Allocate a new unique DeviceId.
pub fn allocate_device_id() -> DeviceId {
    DeviceId::new(NEXT_DEVICE_ID.fetch_add(1, Ordering::Relaxed))
}

/// Register a new device into VDBA registry. Rejects duplicates by ID or name.
pub fn register_device(meta: DeviceMetadata) -> VdbaResult<DeviceId> {
    let rflags = REGISTRY_LOCK.lock();

    unsafe {
        // Check for duplicates
        for slot in DEVICE_REGISTRY.iter() {
            if slot.used {
                if let Some(existing) = &slot.metadata {
                    if existing.id == meta.id {
                        REGISTRY_LOCK.unlock(rflags);
                        return Err(VdbaError::AlreadyRegistered);
                    }
                    if existing.name_len == meta.name_len
                        && existing.name[..existing.name_len] == meta.name[..meta.name_len]
                    {
                        REGISTRY_LOCK.unlock(rflags);
                        return Err(VdbaError::AlreadyRegistered);
                    }
                }
            }
        }

        // Find free slot
        for slot in DEVICE_REGISTRY.iter_mut() {
            if !slot.used {
                slot.used = true;
                slot.metadata = Some(meta);
                REGISTRY_LOCK.unlock(rflags);
                return Ok(meta.id);
            }
        }
    }

    REGISTRY_LOCK.unlock(rflags);
    Err(VdbaError::RegistryFull)
}

/// Unregister a device by DeviceId.
pub fn unregister_device(id: DeviceId) -> VdbaResult<()> {
    let rflags = REGISTRY_LOCK.lock();

    unsafe {
        for slot in DEVICE_REGISTRY.iter_mut() {
            if slot.used {
                if let Some(meta) = &slot.metadata {
                    if meta.id == id {
                        slot.used = false;
                        slot.metadata = None;
                        REGISTRY_LOCK.unlock(rflags);
                        return Ok(());
                    }
                }
            }
        }
    }

    REGISTRY_LOCK.unlock(rflags);
    Err(VdbaError::DeviceNotFound)
}

/// Retrieve device metadata by DeviceId.
pub fn get_device(id: DeviceId) -> Option<DeviceMetadata> {
    let rflags = REGISTRY_LOCK.lock();

    let result = unsafe {
        DEVICE_REGISTRY
            .iter()
            .find(|s| s.used && s.metadata.as_ref().is_some_and(|m| m.id == id))
            .and_then(|s| s.metadata)
    };

    REGISTRY_LOCK.unlock(rflags);
    result
}

/// Look up a device by its human-readable name string.
pub fn find_device_by_name(name: &str) -> Option<DeviceMetadata> {
    let bytes = name.as_bytes();
    let rflags = REGISTRY_LOCK.lock();

    let result = unsafe {
        DEVICE_REGISTRY
            .iter()
            .find(|s| {
                s.used
                    && s.metadata.as_ref().is_some_and(|m| {
                        m.name_len == bytes.len() && &m.name[..m.name_len] == bytes
                    })
            })
            .and_then(|s| s.metadata)
    };

    REGISTRY_LOCK.unlock(rflags);
    result
}

/// Return total number of active registered devices.
pub fn device_count() -> usize {
    let rflags = REGISTRY_LOCK.lock();
    let count = unsafe { DEVICE_REGISTRY.iter().filter(|s| s.used).count() };
    REGISTRY_LOCK.unlock(rflags);
    count
}

/// Iterate over all registered devices.
pub fn for_each_device(mut f: impl FnMut(&DeviceMetadata)) {
    let rflags = REGISTRY_LOCK.lock();
    unsafe {
        for slot in DEVICE_REGISTRY.iter() {
            if slot.used {
                if let Some(meta) = &slot.metadata {
                    f(meta);
                }
            }
        }
    }
    REGISTRY_LOCK.unlock(rflags);
}

/// Register a driver implementation. Rejects duplicates with identical name.
pub fn register_driver(driver: &'static mut dyn Driver) -> VdbaResult<()> {
    let name = driver.name();
    let rflags = REGISTRY_LOCK.lock();

    unsafe {
        for slot in DRIVER_REGISTRY.iter() {
            if slot.used {
                if let Some(existing) = &slot.driver {
                    if existing.name() == name {
                        REGISTRY_LOCK.unlock(rflags);
                        return Err(VdbaError::AlreadyRegistered);
                    }
                }
            }
        }

        for slot in DRIVER_REGISTRY.iter_mut() {
            if !slot.used {
                slot.used = true;
                slot.driver = Some(driver);
                REGISTRY_LOCK.unlock(rflags);
                return Ok(());
            }
        }
    }

    REGISTRY_LOCK.unlock(rflags);
    Err(VdbaError::RegistryFull)
}

/// Unregister a driver by its name.
pub fn unregister_driver(name: &str) -> VdbaResult<()> {
    let rflags = REGISTRY_LOCK.lock();

    unsafe {
        for slot in DRIVER_REGISTRY.iter_mut() {
            if slot.used {
                if let Some(d) = &slot.driver {
                    if d.name() == name {
                        slot.used = false;
                        slot.driver = None;
                        REGISTRY_LOCK.unlock(rflags);
                        return Ok(());
                    }
                }
            }
        }
    }

    REGISTRY_LOCK.unlock(rflags);
    Err(VdbaError::DriverNotFound)
}

/// Look up a registered driver by name.
pub fn find_driver(name: &str) -> Option<&'static dyn Driver> {
    let rflags = REGISTRY_LOCK.lock();

    let result = unsafe {
        DRIVER_REGISTRY
            .iter()
            .find(|s| s.used && s.driver.as_ref().is_some_and(|d| d.name() == name))
            .and_then(|s| s.driver.as_ref().map(|d| &**d as &dyn Driver))
    };

    REGISTRY_LOCK.unlock(rflags);
    result
}

/// Return total number of active registered drivers.
pub fn driver_count() -> usize {
    let rflags = REGISTRY_LOCK.lock();
    let count = unsafe { DRIVER_REGISTRY.iter().filter(|s| s.used).count() };
    REGISTRY_LOCK.unlock(rflags);
    count
}

/// Iterate over all registered drivers.
pub fn for_each_driver(mut f: impl FnMut(&dyn Driver)) {
    let rflags = REGISTRY_LOCK.lock();
    unsafe {
        for slot in DRIVER_REGISTRY.iter() {
            if slot.used {
                if let Some(d) = &slot.driver {
                    f(&**d);
                }
            }
        }
    }
    REGISTRY_LOCK.unlock(rflags);
}

/// Reset registry state (used by self-tests).
#[allow(dead_code)]
pub(crate) fn reset_for_test() {
    let rflags = REGISTRY_LOCK.lock();
    unsafe {
        for slot in DEVICE_REGISTRY.iter_mut() {
            *slot = DeviceSlot::empty();
        }
        for slot in DRIVER_REGISTRY.iter_mut() {
            *slot = DriverSlot::empty();
        }
    }
    NEXT_DEVICE_ID.store(1, Ordering::Relaxed);
    REGISTRY_LOCK.unlock(rflags);
}
