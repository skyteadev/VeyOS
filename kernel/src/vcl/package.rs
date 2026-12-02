//! VCL Cross-Platform Package format detection and metadata abstraction.

/// Supported package and binary formats in the VeyOS Compatibility ecosystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageFormat {
    Deb,
    Rpm,
    AppImage,
    Pe,
    Elf,
    Unknown,
}

impl PackageFormat {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Deb => "Debian Package (.deb)",
            Self::Rpm => "RedHat Package (.rpm)",
            Self::AppImage => "AppImage standalone bundle",
            Self::Pe => "Portable Executable (PE / .exe)",
            Self::Elf => "Executable and Linkable Format (ELF)",
            Self::Unknown => "Unknown / Unsupported Format",
        }
    }
}

pub const MAX_PKG_NAME_LEN: usize = 64;

/// Metadata describing a cross-platform software package.
#[derive(Debug, Clone, Copy)]
pub struct PackageMetadata {
    pub format: PackageFormat,
    pub name: [u8; MAX_PKG_NAME_LEN],
    pub name_len: usize,
    pub payload_size: usize,
}

impl PackageMetadata {
    pub fn new(format: PackageFormat, name_str: &str, payload_size: usize) -> Self {
        let bytes = name_str.as_bytes();
        let len = bytes.len().min(MAX_PKG_NAME_LEN);
        let mut name = [0u8; MAX_PKG_NAME_LEN];
        name[..len].copy_from_slice(&bytes[..len]);

        Self {
            format,
            name,
            name_len: len,
            payload_size,
        }
    }

    pub fn name_as_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("<unknown>")
    }
}

/// Detect the package or binary format from the initial magic header bytes.
pub fn detect_format(bytes: &[u8]) -> PackageFormat {
    if bytes.len() < 8 {
        return PackageFormat::Unknown;
    }

    // 1. Debian .deb (Unix ar archive starting with "!<arch>\n")
    if bytes.len() >= 8 && &bytes[0..8] == b"!<arch>\n" {
        return PackageFormat::Deb;
    }

    // 2. RedHat .rpm (Magic: 0xED 0xAB 0xEE 0xDB)
    if bytes.len() >= 4
        && bytes[0] == 0xED
        && bytes[1] == 0xAB
        && bytes[2] == 0xEE
        && bytes[3] == 0xDB
    {
        return PackageFormat::Rpm;
    }

    // 3. AppImage (ELF binary with "AI\x02" magic at offset 8)
    if bytes.len() >= 12
        && bytes[0] == 0x7F
        && bytes[1] == b'E'
        && bytes[2] == b'L'
        && bytes[3] == b'F'
        && bytes[8] == b'A'
        && bytes[9] == b'I'
        && bytes[10] == 0x02
    {
        return PackageFormat::AppImage;
    }

    // 4. Standard ELF binary
    if bytes.len() >= 4
        && bytes[0] == 0x7F
        && bytes[1] == b'E'
        && bytes[2] == b'L'
        && bytes[3] == b'F'
    {
        return PackageFormat::Elf;
    }

    // 5. Windows Portable Executable (MZ header)
    if bytes.len() >= 2 && bytes[0] == b'M' && bytes[1] == b'Z' {
        return PackageFormat::Pe;
    }

    PackageFormat::Unknown
}
