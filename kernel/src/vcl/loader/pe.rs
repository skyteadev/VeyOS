//! VCL Windows Portable Executable (PE / PE32+) format loader and validator.

use crate::vcl::error::{VclError, VclResult};
use crate::vcl::loader::ExecutableLoader;

const DOS_MAGIC: u16 = 0x5A4D; // "MZ"
const PE_SIGNATURE: u32 = 0x0000_4550; // "PE\0\0"
const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664; // x86_64
const PE32_PLUS_MAGIC: u16 = 0x020B; // 64-bit Optional Header

#[derive(Default)]
pub struct PeLoader;

impl ExecutableLoader for PeLoader {
    fn name(&self) -> &'static str {
        "PE64 / Win32 Loader"
    }

    fn probe(&self, bytes: &[u8]) -> bool {
        if bytes.len() < 64 {
            return false;
        }
        u16::from_le_bytes([bytes[0], bytes[1]]) == DOS_MAGIC
    }

    fn validate_header(&self, bytes: &[u8]) -> VclResult<()> {
        if !self.probe(bytes) {
            return Err(VclError::ExecutableFormatError);
        }

        // Read e_lfanew at offset 0x3C
        let lfanew =
            u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
        if lfanew.checked_add(56).is_none_or(|end| end > bytes.len()) {
            return Err(VclError::ExecutableFormatError);
        }

        // Check PE Signature
        let pe_sig = u32::from_le_bytes([
            bytes[lfanew],
            bytes[lfanew + 1],
            bytes[lfanew + 2],
            bytes[lfanew + 3],
        ]);
        if pe_sig != PE_SIGNATURE {
            return Err(VclError::ExecutableFormatError);
        }

        // Machine field in COFF File Header (offset +4)
        let machine = u16::from_le_bytes([bytes[lfanew + 4], bytes[lfanew + 5]]);
        if machine != IMAGE_FILE_MACHINE_AMD64 {
            return Err(VclError::ExecutableFormatError);
        }

        let optional_size = u16::from_le_bytes([bytes[lfanew + 20], bytes[lfanew + 21]]) as usize;
        if optional_size < 32
            || lfanew
                .checked_add(24 + optional_size)
                .is_none_or(|end| end > bytes.len())
        {
            return Err(VclError::ExecutableFormatError);
        }
        // Optional Header Magic (offset +24)
        let opt_magic = u16::from_le_bytes([bytes[lfanew + 24], bytes[lfanew + 25]]);
        if opt_magic != PE32_PLUS_MAGIC {
            return Err(VclError::ExecutableFormatError);
        }

        Ok(())
    }

    fn entry_point(&self, bytes: &[u8]) -> VclResult<u64> {
        self.validate_header(bytes)?;
        let lfanew =
            u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;

        // AddressOfEntryPoint is at OptionalHeader + 16 (lfanew + 24 + 16 = lfanew + 40)
        let entry_rva = u32::from_le_bytes([
            bytes[lfanew + 40],
            bytes[lfanew + 41],
            bytes[lfanew + 42],
            bytes[lfanew + 43],
        ]) as u64;

        // ImageBase is at OptionalHeader + 24 (lfanew + 24 + 24 = lfanew + 48)
        let image_base = u64::from_le_bytes([
            bytes[lfanew + 48],
            bytes[lfanew + 49],
            bytes[lfanew + 50],
            bytes[lfanew + 51],
            bytes[lfanew + 52],
            bytes[lfanew + 53],
            bytes[lfanew + 54],
            bytes[lfanew + 55],
        ]);

        image_base
            .checked_add(entry_rva)
            .ok_or(VclError::ExecutableFormatError)
    }
}
