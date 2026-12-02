//! VCL 64-bit ELF executable format loader and real PT_LOAD segment mapper.

use crate::paging::{PageTableFlags, VirtAddr, PAGE_SIZE};
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::loader::ExecutableLoader;
use crate::vcl::memory::address_space::ProcessAddressSpace;
use crate::vcl::memory::{USER_ADDR_END, USER_ADDR_START};

const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const EM_X86_64: u16 = 0x3E;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;

pub const PT_NULL: u32 = 0;
pub const PT_LOAD: u32 = 1;
pub const PT_DYNAMIC: u32 = 2;
pub const PT_INTERP: u32 = 3;
pub const PT_NOTE: u32 = 4;
pub const PT_SHLIB: u32 = 5;
pub const PT_PHDR: u32 = 6;
pub const PT_TLS: u32 = 7;
pub const PT_GNU_EH_FRAME: u32 = 0x6474e550;
pub const PT_GNU_STACK: u32 = 0x6474e551;
pub const PT_GNU_RELRO: u32 = 0x6474e552;

pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

/// Base address used when loading relocatable (ET_DYN / PIE) binaries.
pub const PIE_LOAD_BASE: u64 = 0x0000_0000_0040_0000;

/// Structured representation of a successfully loaded ELF binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadedElf {
    pub entry_point: u64,
    pub image_base: u64,
    pub image_size: u64,
    pub phdr_addr: u64,
    pub phdr_count: u16,
    pub phdr_entsize: u16,
    pub program_break: u64,
    pub is_pie: bool,
}

/// 64-bit ELF Program Header (56 bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct Elf64Phdr {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

#[derive(Default)]
pub struct ElfLoader;

impl ExecutableLoader for ElfLoader {
    fn name(&self) -> &'static str {
        "ELF64 Loader"
    }

    fn probe(&self, bytes: &[u8]) -> bool {
        bytes.len() >= 4 && bytes[0..4] == ELF_MAGIC
    }

    fn validate_header(&self, bytes: &[u8]) -> VclResult<()> {
        if bytes.len() < 64 {
            return Err(VclError::ExecutableFormatError);
        }
        if bytes[0..4] != ELF_MAGIC {
            return Err(VclError::ExecutableFormatError);
        }
        if bytes[4] != ELFCLASS64
            || bytes[5] != ELFDATA2LSB
            || bytes[6] != 1
            || !matches!(bytes[7], 0 | 3 | 0xfe)
            || u32::from_le_bytes(bytes[20..24].try_into().unwrap()) != 1
            || u16::from_le_bytes(bytes[52..54].try_into().unwrap()) != 64
        {
            return Err(VclError::ExecutableFormatError);
        }

        let e_type = u16::from_le_bytes([bytes[16], bytes[17]]);
        if e_type != ET_EXEC {
            return Err(VclError::ExecutableFormatError);
        }

        let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
        if e_machine != EM_X86_64 {
            return Err(VclError::ExecutableFormatError);
        }

        Ok(())
    }

    fn entry_point(&self, bytes: &[u8]) -> VclResult<u64> {
        self.validate_header(bytes)?;
        let entry_bytes: [u8; 8] = [
            bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30], bytes[31],
        ];
        Ok(u64::from_le_bytes(entry_bytes))
    }
}

impl ElfLoader {
    /// Parse ELF Program Headers and map all PT_LOAD segments into target address space.
    pub fn load_into_address_space(
        &self,
        bytes: &[u8],
        aspace: &mut ProcessAddressSpace,
    ) -> VclResult<LoadedElf> {
        self.validate_header(bytes)?;

        let e_type = u16::from_le_bytes([bytes[16], bytes[17]]);
        let is_pie = e_type == ET_DYN;
        let mut e_entry = self.entry_point(bytes)?;

        let e_phoff = u64::from_le_bytes([
            bytes[32], bytes[33], bytes[34], bytes[35], bytes[36], bytes[37], bytes[38], bytes[39],
        ]) as usize;
        let e_phentsize = u16::from_le_bytes([bytes[54], bytes[55]]) as usize;
        let e_phnum = u16::from_le_bytes([bytes[56], bytes[57]]) as usize;

        if e_phentsize != core::mem::size_of::<Elf64Phdr>() || e_phnum == 0 || e_phnum > 64 {
            return Err(VclError::ExecutableFormatError);
        }

        let total_ph_size = e_phnum
            .checked_mul(e_phentsize)
            .ok_or(VclError::ExecutableFormatError)?;
        if e_phoff
            .checked_add(total_ph_size)
            .is_none_or(|end| end > bytes.len())
        {
            return Err(VclError::ExecutableFormatError);
        }

        // Determine load bias for PIE binaries
        let load_bias = if is_pie { PIE_LOAD_BASE } else { 0 };
        if is_pie {
            e_entry = e_entry.checked_add(load_bias).ok_or(VclError::BadAddress)?;
        }

        let mut image_base = u64::MAX;
        let mut image_end = 0u64;
        let mut max_vaddr_end = 0u64;
        let mut phdr_vaddr = 0u64;

        let mut entry_executable = false;
        // Check for PT_INTERP and PT_PHDR
        for i in 0..e_phnum {
            let ph_offset = e_phoff + i * e_phentsize;
            let phdr_ptr = bytes[ph_offset..ph_offset + core::mem::size_of::<Elf64Phdr>()].as_ptr()
                as *const Elf64Phdr;
            let phdr = unsafe { core::ptr::read_unaligned(phdr_ptr) };

            if matches!(phdr.p_type, PT_INTERP | PT_DYNAMIC | PT_TLS) {
                return Err(VclError::ExecutableFormatError);
            }
            if phdr.p_type == PT_PHDR {
                phdr_vaddr = phdr
                    .p_vaddr
                    .checked_add(load_bias)
                    .ok_or(VclError::BadAddress)?;
            }
        }

        for i in 0..e_phnum {
            let ph_offset = e_phoff + i * e_phentsize;
            let phdr_ptr = bytes[ph_offset..ph_offset + core::mem::size_of::<Elf64Phdr>()].as_ptr()
                as *const Elf64Phdr;
            let phdr = unsafe { core::ptr::read_unaligned(phdr_ptr) };

            if phdr.p_type != PT_LOAD || phdr.p_memsz == 0 {
                continue;
            }

            // ELF segment congruence and representable permissions.
            if phdr.p_flags & !7 != 0
                || phdr.p_flags & PF_R == 0
                || (phdr.p_align > 1
                    && (!phdr.p_align.is_power_of_two()
                        || phdr.p_vaddr % phdr.p_align != phdr.p_offset % phdr.p_align))
            {
                return Err(VclError::ExecutableFormatError);
            }
            // Validate segment size invariants
            if phdr.p_filesz > phdr.p_memsz {
                return Err(VclError::ExecutableFormatError);
            }

            let file_start = phdr.p_offset as usize;
            let file_end = file_start
                .checked_add(phdr.p_filesz as usize)
                .ok_or(VclError::ExecutableFormatError)?;
            if file_end > bytes.len() {
                return Err(VclError::ExecutableFormatError);
            }

            let vaddr = phdr
                .p_vaddr
                .checked_add(load_bias)
                .ok_or(VclError::BadAddress)?;
            let memsz = phdr.p_memsz;
            if phdr.p_flags & PF_X != 0
                && e_entry >= vaddr
                && e_entry < vaddr.checked_add(memsz).ok_or(VclError::BadAddress)?
            {
                entry_executable = true;
            }
            if (vaddr as usize) < USER_ADDR_START
                || (vaddr.checked_add(memsz).ok_or(VclError::BadAddress)?) as usize > USER_ADDR_END
            {
                return Err(VclError::BadAddress);
            }

            // If phdr was not explicitly identified by PT_PHDR, see if it is inside this segment
            if phdr_vaddr == 0 && phdr.p_offset <= e_phoff as u64 {
                let offset_in_seg = e_phoff as u64 - phdr.p_offset;
                if offset_in_seg + total_ph_size as u64 <= phdr.p_filesz {
                    phdr_vaddr = vaddr + offset_in_seg;
                }
            }

            if vaddr < image_base {
                image_base = vaddr;
            }
            if vaddr.checked_add(memsz).ok_or(VclError::BadAddress)? > image_end {
                image_end = vaddr.checked_add(memsz).ok_or(VclError::BadAddress)?;
            }
            if vaddr.checked_add(memsz).ok_or(VclError::BadAddress)? > max_vaddr_end {
                max_vaddr_end = vaddr.checked_add(memsz).ok_or(VclError::BadAddress)?;
            }

            // Calculate page-aligned virtual range
            let page_offset = (vaddr & (PAGE_SIZE as u64 - 1)) as usize;
            let aligned_vaddr = vaddr & !(PAGE_SIZE as u64 - 1);
            let total_memsz = memsz as usize + page_offset;
            let aligned_memsz = total_memsz.div_ceil(PAGE_SIZE) * PAGE_SIZE;
            let page_count = aligned_memsz / PAGE_SIZE;

            // Determine page permissions
            let mut flags = PageTableFlags::USER | PageTableFlags::PRESENT;
            if phdr.p_flags & PF_W != 0 {
                flags = flags | PageTableFlags::WRITABLE;
            }
            if phdr.p_flags & PF_X == 0 {
                flags = flags | PageTableFlags::NO_EXECUTE;
            }

            // Map pages and copy data
            let mut file_copied = 0usize;
            for p in 0..page_count {
                let page_vaddr = VirtAddr::new(aligned_vaddr + (p * PAGE_SIZE) as u64);
                let frame = aspace.allocate_user_page(page_vaddr, flags)?;

                unsafe {
                    let frame_ptr = frame.as_usize() as *mut u8;
                    core::ptr::write_bytes(frame_ptr, 0, PAGE_SIZE);

                    let frame_start_offset = if p == 0 { page_offset } else { 0 };
                    let frame_space = PAGE_SIZE - frame_start_offset;
                    let remaining_file_bytes = phdr.p_filesz as usize - file_copied;

                    if remaining_file_bytes > 0 {
                        let to_copy = frame_space.min(remaining_file_bytes);
                        let src_slice =
                            &bytes[file_start + file_copied..file_start + file_copied + to_copy];
                        core::ptr::copy_nonoverlapping(
                            src_slice.as_ptr(),
                            frame_ptr.add(frame_start_offset),
                            to_copy,
                        );
                        file_copied += to_copy;
                    }
                }
            }
        }

        if !entry_executable {
            return Err(VclError::ExecutableFormatError);
        }
        aspace.validate_access(e_entry as usize, 1, false)?;
        if image_base == u64::MAX {
            return Err(VclError::ExecutableFormatError);
        }

        let program_break = max_vaddr_end.div_ceil(PAGE_SIZE as u64) * PAGE_SIZE as u64;

        // Default phdr_addr if not located within file segments
        if phdr_vaddr != 0
            && aspace
                .validate_access(phdr_vaddr as usize, total_ph_size, false)
                .is_err()
        {
            return Err(VclError::ExecutableFormatError);
        }
        // AT_PHDR=0 explicitly denotes an unmapped program-header table.

        Ok(LoadedElf {
            entry_point: e_entry,
            image_base,
            image_size: image_end - image_base,
            phdr_addr: phdr_vaddr,
            phdr_count: e_phnum as u16,
            phdr_entsize: e_phentsize as u16,
            program_break,
            is_pie,
        })
    }
}
