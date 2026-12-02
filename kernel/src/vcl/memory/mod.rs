//! VCL User/Kernel memory safety, pointer validation, and virtual memory operations.

pub mod address_space;
pub mod protection;
pub mod stack;
pub mod tests;

pub use address_space::{ProcessAddressSpace, VmaRegion};
pub use stack::{KernelStack, UserStack};

use crate::vcl::error::{VclError, VclResult};
use core::marker::PhantomData;
use core::mem::{align_of, size_of};

/// Canonical userspace virtual address range on x86_64.
pub const USER_ADDR_START: usize = 0x0000_0080_0000_0000;
pub const USER_ADDR_END: usize = 0x0000_0100_0000_0000;

/// Type-safe, validated pointer into user-space memory.
#[derive(Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct UserPtr<T> {
    addr: usize,
    _marker: PhantomData<*mut T>,
}

impl<T> Clone for UserPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for UserPtr<T> {}

impl<T> UserPtr<T> {
    /// Construct and validate a UserPtr from a raw integer virtual address.
    pub fn new(addr: usize) -> VclResult<Self> {
        validate_user_ptr(addr, size_of::<T>(), align_of::<T>())?;
        Ok(Self {
            addr,
            _marker: PhantomData,
        })
    }

    /// Construct a UserPtr from an address without range validation (used for kernel self-tests).
    ///
    /// # Safety
    /// Caller must ensure `addr` points to valid memory of size `size_of::<T>()` with proper alignment.
    pub unsafe fn from_raw_unchecked(addr: usize) -> Self {
        Self {
            addr,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub fn as_usize(&self) -> usize {
        self.addr
    }

    #[inline]
    pub fn as_ptr(&self) -> *const T {
        self.addr as *const T
    }

    #[inline]
    pub fn as_mut_ptr(&self) -> *mut T {
        self.addr as *mut T
    }
}

/// Type-safe validated slice reference into user-space memory.
#[derive(Debug, PartialEq, Eq)]
pub struct UserSlice<T> {
    ptr: UserPtr<T>,
    len: usize,
}

impl<T> Clone for UserSlice<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for UserSlice<T> {}

impl<T> UserSlice<T> {
    pub fn new(addr: usize, len: usize) -> VclResult<Self> {
        let total_size = len
            .checked_mul(size_of::<T>())
            .ok_or(VclError::BadAddress)?;
        validate_user_ptr(addr, total_size, align_of::<T>())?;
        let ptr = UserPtr {
            addr,
            _marker: PhantomData,
        };
        Ok(Self { ptr, len })
    }

    /// Construct a UserSlice without range validation (used for kernel self-tests).
    ///
    /// # Safety
    /// Caller must ensure memory from `addr` for `len * size_of::<T>()` bytes is valid.
    pub unsafe fn from_raw_unchecked(addr: usize, len: usize) -> Self {
        Self {
            ptr: UserPtr::from_raw_unchecked(addr),
            len,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn ptr(&self) -> UserPtr<T> {
        self.ptr
    }
}

/// Plain wire values: all bit patterns valid, initialized bytes, no padding.
/// # Safety
/// Implementors must obey all three requirements; bool/references/enums are forbidden.
pub unsafe trait UserValue: Copy {}
macro_rules! wire { ($($t:ty),*) => { $(unsafe impl UserValue for $t {})* }; }
wire!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);
unsafe impl<T: UserValue, const N: usize> UserValue for [T; N] {}
unsafe impl UserValue for crate::vcl::time::Timespec {}
unsafe impl UserValue for crate::vcl::io::VclStat {}
unsafe impl UserValue for crate::vcl::compat::linux::LinuxUtsname {}
const _: () = {
    assert!(size_of::<crate::vcl::time::Timespec>() == 16);
    assert!(size_of::<crate::vcl::io::VclStat>() == 88);
    assert!(size_of::<crate::vcl::compat::linux::LinuxUtsname>() == 390);
};

fn with_user_space<R>(f: impl FnOnce(&ProcessAddressSpace) -> VclResult<R>) -> VclResult<R> {
    crate::vcl::process::with_process(crate::vcl::process::get_current_pid(), |p| {
        let a = p.address_space.as_ref().ok_or(VclError::BadAddress)?;
        f(a)
    })
    .map_err(|_| VclError::BadAddress)?
}
pub fn validate_user_ptr(addr: usize, size: usize, align: usize) -> VclResult<()> {
    address_space::user_range(addr, size)?;
    if align != 0 && !addr.is_multiple_of(align) {
        return Err(VclError::BadAddress);
    }
    with_user_space(|a| a.validate_access(addr, size, false))
}
pub fn validate_user_write_range(addr: usize, size: usize) -> VclResult<()> {
    with_user_space(|a| a.validate_access(addr, size, true))
}
pub fn validate_user_range(addr: usize, size: usize) -> VclResult<()> {
    validate_user_ptr(addr, size, 1)
}
pub fn validate_user_str(addr: usize, _max_len: usize) -> VclResult<UserPtr<u8>> {
    UserPtr::new(addr)
}

// PROCESS_LOCK disables preemption and pins both mappings and owning frames.
// No user virtual dereference or fault recovery trampoline is needed on this BSP.
fn copy_bytes(addr: usize, kernel: *mut u8, len: usize, write: bool) -> VclResult<()> {
    with_user_space(|a| unsafe { a.copy_bytes(addr, kernel, len, write) })
}
pub fn copy_from_user<T: UserValue>(ptr: UserPtr<T>) -> VclResult<T> {
    let mut value = core::mem::MaybeUninit::<T>::uninit();
    copy_bytes(
        ptr.addr,
        value.as_mut_ptr() as *mut u8,
        size_of::<T>(),
        false,
    )?;
    Ok(unsafe { value.assume_init() })
}
pub fn copy_to_user<T: UserValue>(ptr: UserPtr<T>, value: &T) -> VclResult<()> {
    copy_bytes(ptr.addr, value as *const T as *mut u8, size_of::<T>(), true)
}
pub fn copy_from_user_slice<T: UserValue>(src: UserSlice<T>, dest: &mut [T]) -> VclResult<()> {
    if dest.len() < src.len {
        return Err(VclError::BufferTooSmall);
    }
    let len = src
        .len
        .checked_mul(size_of::<T>())
        .ok_or(VclError::BadAddress)?;
    if len == 0 {
        return Ok(());
    }
    copy_bytes(src.ptr.addr, dest.as_mut_ptr() as *mut u8, len, false)
}
pub fn copy_to_user_slice<T: UserValue>(dest: UserSlice<T>, src: &[T]) -> VclResult<()> {
    if dest.len < src.len() {
        return Err(VclError::BufferTooSmall);
    }
    let len = src
        .len()
        .checked_mul(size_of::<T>())
        .ok_or(VclError::BadAddress)?;
    if len == 0 {
        return Ok(());
    }
    copy_bytes(dest.ptr.addr, src.as_ptr() as *mut u8, len, true)
}
pub fn copy_str_from_user(ptr: UserPtr<u8>, max_len: usize, dest: &mut [u8]) -> VclResult<usize> {
    let limit = max_len.min(dest.len());
    if limit == 0 {
        return Err(VclError::BufferTooSmall);
    }
    with_user_space(|a| {
        for (i, item) in dest.iter_mut().enumerate().take(limit) {
            let addr = ptr.addr.checked_add(i).ok_or(VclError::BadAddress)?;
            let mut b = 0u8;
            unsafe {
                a.copy_bytes(addr, &mut b, 1, false)?;
            }
            if b == 0 {
                return Ok(i);
            }
            *item = b;
        }
        Err(VclError::BufferTooSmall)
    })
}

/// Memory protection flags for mmap/mprotect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmapProt(pub u32);

impl MmapProt {
    pub const NONE: Self = Self(0x0);
    pub const READ: Self = Self(0x1);
    pub const WRITE: Self = Self(0x2);
    pub const EXEC: Self = Self(0x4);
}

/// Memory mapping flags for mmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmapFlags(pub u32);

impl MmapFlags {
    pub const SHARED: Self = Self(0x01);
    pub const PRIVATE: Self = Self(0x02);
    pub const FIXED: Self = Self(0x10);
    pub const ANONYMOUS: Self = Self(0x20);
}
