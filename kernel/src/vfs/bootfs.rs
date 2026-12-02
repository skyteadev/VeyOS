//! Optional read-only boot filesystem populated from QEMU fw_cfg, not kernel
//! include_bytes or a SATA write. No DMA, installation, or runtime resolution.
use super::{VfsError as E, VfsFileType, VfsMetadata};
use alloc::vec::Vec;
pub const PATH: &str = "/boot/compat-test";
static mut IMAGE: Option<Vec<u8>> = None;
fn select(key: u16) {
    unsafe {
        crate::port::outw(0x510, key);
    }
}
fn bytes(out: &mut [u8]) {
    for b in out {
        *b = unsafe { crate::port::inb(0x511) };
    }
}
/// Boot/root only, before publishing the immutable mount. IF is masked for the
/// entire fw_cfg transaction because selector and byte cursor are shared state.
pub fn init() -> Result<bool, E> {
    let lock = crate::heap::IrqSpinlock::new();
    let flags = lock.lock();
    let result = (|| {
        if unsafe { IMAGE.is_some() } {
            return Ok(true);
        }
        select(0);
        let mut signature = [0; 4];
        bytes(&mut signature);
        if signature != *b"QEMU" {
            return Ok(false);
        }
        select(0x19);
        let mut count = [0; 4];
        bytes(&mut count);
        let count = u32::from_be_bytes(count);
        if count > 128 {
            return Err(E::InvalidArg);
        }
        let mut found = None;
        for _ in 0..count {
            let mut entry = [0; 64];
            bytes(&mut entry);
            let name = &entry[8..64];
            let expected = b"opt/veyos/compat.elf";
            if &name[..expected.len()] == expected && name[expected.len()] == 0 {
                found = Some((
                    u16::from_be_bytes([entry[4], entry[5]]),
                    u32::from_be_bytes(entry[..4].try_into().unwrap()) as usize,
                ));
            }
        }
        let Some((key, size)) = found else {
            return Ok(false);
        };
        if size == 0 || size > 65536 {
            return Err(E::InvalidArg);
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size).map_err(|_| E::NoSpace)?;
        data.resize(size, 0);
        select(key);
        bytes(&mut data);
        unsafe {
            IMAGE = Some(data);
        }
        Ok(true)
    })();
    lock.unlock(flags);
    result
}

/// Require an explicit QEMU fw_cfg capability token before destructive disk diagnostics.
/// The test still checks that the target device is a blank disposable image before format.
pub fn m16_disposable_disk_token_present() -> bool {
    const TOKEN_NAME: &[u8] = b"opt/veyos/m16-disposable";
    const TOKEN: &[u8] = b"VEYOS-M16-DISPOSABLE-DISK-ONLY\n";
    let lock = crate::heap::IrqSpinlock::new();
    let flags = lock.lock();
    let result = (|| {
        select(0);
        let mut signature = [0; 4];
        bytes(&mut signature);
        if signature != *b"QEMU" {
            return false;
        }
        select(0x19);
        let mut count = [0; 4];
        bytes(&mut count);
        let count = u32::from_be_bytes(count);
        if count > 128 {
            return false;
        }
        let mut found = None;
        for _ in 0..count {
            let mut entry = [0; 64];
            bytes(&mut entry);
            let name = &entry[8..64];
            if name.starts_with(TOKEN_NAME)
                && name.get(TOKEN_NAME.len()) == Some(&0)
                && u32::from_be_bytes(entry[..4].try_into().unwrap()) as usize == TOKEN.len()
            {
                found = Some(u16::from_be_bytes([entry[4], entry[5]]));
            }
        }
        let Some(key) = found else { return false };
        select(key);
        let mut got = [0; TOKEN.len()];
        bytes(&mut got);
        got == TOKEN
    })();
    lock.unlock(flags);
    result
}

/// Explicit QEMU-only switch used by SMP regression runs. Absence means the
/// normal AP kernel-worker scheduler policy; the value `off` parks APs.
pub fn smp_scheduler_forced_off() -> bool {
    const NAME: &[u8] = b"opt/veyos/smp-mode";
    let lock = crate::heap::IrqSpinlock::new();
    let flags = lock.lock();
    let result = (|| {
        select(0);
        let mut signature = [0; 4];
        bytes(&mut signature);
        if signature != *b"QEMU" {
            return false;
        }
        select(0x19);
        let mut count = [0; 4];
        bytes(&mut count);
        let count = u32::from_be_bytes(count);
        if count > 128 {
            return false;
        }
        let mut found = None;
        for _ in 0..count {
            let mut entry = [0; 64];
            bytes(&mut entry);
            let name = &entry[8..64];
            if name.starts_with(NAME) && name.get(NAME.len()) == Some(&0) {
                found = Some((
                    u16::from_be_bytes([entry[4], entry[5]]),
                    u32::from_be_bytes(entry[..4].try_into().unwrap()),
                ));
            }
        }
        let Some((key, size)) = found else {
            return false;
        };
        if size != 3 {
            return false;
        }
        select(key);
        let mut value = [0; 3];
        bytes(&mut value);
        value == *b"off"
    })();
    lock.unlock(flags);
    result
}
pub fn metadata() -> Result<VfsMetadata, E> {
    let image = unsafe { IMAGE.as_ref().ok_or(E::NotFound)? };
    Ok(VfsMetadata {
        ino: 1,
        file_type: VfsFileType::File,
        size: image.len() as u64,
        blocks: image.len().div_ceil(512) as u64,
        mode: 0o100555,
        uid: 0,
        gid: 0,
        link_count: 1,
        created_at: 0,
        modified_at: 0,
    })
}
pub fn metadata_path(path: &str) -> Result<VfsMetadata, E> {
    let mut meta = metadata()?;
    if path == PATH {
        return Ok(meta);
    }
    if path == "/boot" {
        meta.ino = 2;
        meta.file_type = VfsFileType::Directory;
        meta.size = 0;
        meta.blocks = 0;
        meta.mode = 0o40555;
        return Ok(meta);
    }
    Err(E::NotFound)
}
pub fn read(offset: u64, buf: &mut [u8]) -> Result<usize, E> {
    let image = unsafe { IMAGE.as_ref().ok_or(E::NotFound)? };
    let offset = usize::try_from(offset).map_err(|_| E::BadSeek)?;
    if offset >= image.len() {
        return Ok(0);
    }
    let n = buf.len().min(image.len() - offset);
    buf[..n].copy_from_slice(&image[offset..offset + n]);
    Ok(n)
}
