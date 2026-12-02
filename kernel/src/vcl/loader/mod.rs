//! VCL Executable Loaders (ELF and PE / Win32).

pub mod elf;
pub mod pe;

pub use elf::{ElfLoader, LoadedElf};
pub use pe::PeLoader;

use crate::vcl::error::VclResult;

/// Generic interface for parsing and validating executable binaries.
pub trait ExecutableLoader {
    /// Return the name of the executable loader.
    fn name(&self) -> &'static str;

    /// Probe whether the binary header matches this loader.
    fn probe(&self, bytes: &[u8]) -> bool;

    /// Validate headers and structure for architecture compatibility.
    fn validate_header(&self, bytes: &[u8]) -> VclResult<()>;

    /// Extract entry point virtual address from the binary header.
    fn entry_point(&self, bytes: &[u8]) -> VclResult<u64>;
}
