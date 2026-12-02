//! VCL User/Kernel memory safety, pointer validation, and virtual memory operations.

pub mod address_space;
pub mod stack;

pub use address_space::{ProcessAddressSpace, VmaRegion};
pub use stack::{KernelStack, UserStack};

use crate::vcl::error::{VclError, VclResult};
use core::marker::PhantomData;
use core::mem::{align_of, size_of};

/// Canonical userspace virtual address range on x86_64.
pub const USER_ADDR_START: usize = 0x0000_0000_0001_0000;
pub const USER_ADDR_END: usize = 0x0000_7FFF_FFFF_FFFF;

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

/// Validate that an address range is within valid user virtual memory space and properly aligned.
pub fn validate_user_ptr(addr: usize, size: usize, align: usize) -> VclResult<()> {
    if addr == 0 {
        return Err(VclError::InvalidPointer);
    }
    if align > 0 && !addr.is_multiple_of(align) {
        return Err(VclError::BadAddress);
    }
    let end = addr.checked_add(size).ok_or(VclError::BadAddress)?;
    if addr < USER_ADDR_START || end > USER_ADDR_END {
        return Err(VclError::BadAddress);
    }
    Ok(())
}

/// Validate a user memory range.
pub fn validate_user_range(addr: usize, size: usize) -> VclResult<()> {
    validate_user_ptr(addr, size, 1)
}

/// Validate user string pointer.
pub fn validate_user_str(addr: usize, _max_len: usize) -> VclResult<UserPtr<u8>> {
    UserPtr::new(addr)
}

/// Safely copy a single value from userspace memory into kernel space.
pub fn copy_from_user<T: Copy>(user_ptr: UserPtr<T>) -> VclResult<T> {
    let src = user_ptr.as_ptr();
    unsafe { Ok(core::ptr::read_volatile(src)) }
}

/// Safely copy a single value from kernel space into userspace memory.
pub fn copy_to_user<T: Copy>(user_ptr: UserPtr<T>, val: &T) -> VclResult<()> {
    let dst = user_ptr.as_mut_ptr();
    unsafe {
        core::ptr::write_volatile(dst, *val);
    }
    Ok(())
}

/// Safely copy a slice of elements from userspace memory into a kernel buffer.
pub fn copy_from_user_slice<T: Copy>(user_slice: UserSlice<T>, dest: &mut [T]) -> VclResult<()> {
    if dest.len() < user_slice.len {
        return Err(VclError::BufferTooSmall);
    }
    if user_slice.len == 0 {
        return Ok(());
    }

    let src = user_slice.ptr.as_ptr();
    unsafe {
        core::ptr::copy_nonoverlapping(src, dest.as_mut_ptr(), user_slice.len);
    }
    Ok(())
}

/// Safely copy a slice of elements from a kernel buffer into userspace memory.
pub fn copy_to_user_slice<T: Copy>(dest_user_slice: UserSlice<T>, src: &[T]) -> VclResult<()> {
    if dest_user_slice.len < src.len() {
        return Err(VclError::BufferTooSmall);
    }
    if src.is_empty() {
        return Ok(());
    }

    let dst = dest_user_slice.ptr.as_mut_ptr();
    unsafe {
        core::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len());
    }
    Ok(())
}

/// Safely copy a null-terminated string from userspace into a kernel buffer.
pub fn copy_str_from_user(
    user_ptr: UserPtr<u8>,
    max_len: usize,
    dest: &mut [u8],
) -> VclResult<usize> {
    if max_len == 0 || dest.is_empty() {
        return Err(VclError::BufferTooSmall);
    }

    let limit = max_len.min(dest.len());
    let src = user_ptr.as_ptr();

    for (i, item) in dest.iter_mut().enumerate().take(limit) {
        let b = unsafe { core::ptr::read_volatile(src.add(i)) };
        if b == 0 {
            return Ok(i);
        }
        *item = b;
    }

    Err(VclError::BufferTooSmall)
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
