#![allow(dead_code)]
#![allow(static_mut_refs)]

use crate::block::{BlockDevice, BlockError};
use crate::drivers::pci;
use crate::paging::{self, MmioRegion, PageTableFlags, PhysAddr};
use crate::pmm;

// Generic Host Control Register offsets (from ABAR)
const HBA_CAP: usize = 0x00; // Host Capabilities
const HBA_GHC: usize = 0x04; // Global Host Control
const HBA_IS: usize = 0x08; // Interrupt Status
const HBA_PI: usize = 0x0C; // Ports Implemented
const HBA_VS: usize = 0x10; // Version

// Port Register offsets (from Port Base = ABAR + 0x100 + port * 0x80)
const PORT_CLB: usize = 0x00; // Command List Base Address (low 32)
const PORT_CLBU: usize = 0x04; // Command List Base Address (high 32)
const PORT_FB: usize = 0x08; // FIS Base Address (low 32)
const PORT_FBU: usize = 0x0C; // FIS Base Address (high 32)
const PORT_IS: usize = 0x10; // Port Interrupt Status
const PORT_IE: usize = 0x14; // Port Interrupt Enable
const PORT_CMD: usize = 0x18; // Port Command and Status
const PORT_TFD: usize = 0x20; // Port Task File Data
const PORT_SIG: usize = 0x24; // Port Signature
const PORT_SSTS: usize = 0x28; // Port SATA Status
const PORT_SCTL: usize = 0x2C; // Port SATA Control
const PORT_SERR: usize = 0x30; // Port SATA Error
const PORT_SACT: usize = 0x34; // Port SATA Active
const PORT_CI: usize = 0x38; // Port Command Issue

// Bits and Signatures
const HBA_GHC_AE: u32 = 1 << 31; // AHCI Enable
const HBA_GHC_HR: u32 = 1 << 0; // HBA Reset
const PORT_CMD_ST: u32 = 1 << 0; // Start Command Processing
const PORT_CMD_FRE: u32 = 1 << 4; // FIS Receive Enable
const PORT_CMD_FR: u32 = 1 << 14; // FIS Receive Running
const PORT_CMD_CR: u32 = 1 << 15; // Command List Running

const SATA_SIG_ATA: u32 = 0x00000101; // SATA ATA Drive
const PORT_DET_PRESENT: u32 = 0x3; // Device detected and Phy established
const PORT_IPM_ACTIVE: u32 = 0x1; // Active interface power state

const ATA_CMD_READ_DMA_EXT: u8 = 0x25;
const ATA_CMD_WRITE_DMA_EXT: u8 = 0x35;
const ATA_CMD_IDENTIFY: u8 = 0xEC;
const ATA_CMD_FLUSH_CACHE: u8 = 0xE7;
const ATA_CMD_FLUSH_CACHE_EXT: u8 = 0xEA;
const FIS_TYPE_REG_H2D: u8 = 0x27;

// Memory layout within the 4KB DMA page allocated for the active port:
//   Offset 0x000 .. 0x3FF: Command List (32 headers * 32 bytes = 1024 bytes)
//   Offset 0x400 .. 0x4FF: Received FIS (256 bytes)
//   Offset 0x500 .. 0x5FF: Command Table 0 (128 bytes + 1 PRDT entry = 144 bytes)
//   Offset 0x800 .. 0xFFF: 2048-byte Bounce / Sector Transfer Buffer
const CL_OFFSET: usize = 0x000;
const FB_OFFSET: usize = 0x400;
const CT_OFFSET: usize = 0x500;
const DATA_OFFSET: usize = 0x800;

#[cfg(feature = "m16-vdfs-persistence-test")]
static M16_FLUSH_LOGGED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct CommandHeader {
    pub flags_cfl: u16,
    pub prdtl: u16,
    pub prdbc: u32,
    pub ctba: u32,
    pub ctbau: u32,
    pub rsv: [u32; 4],
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct PrdtEntry {
    pub dba: u32,
    pub dbau: u32,
    pub rsv: u32,
    pub dbc_i: u32,
}

#[repr(C, packed)]
pub struct CommandTable {
    pub cfis: [u8; 64],
    pub acmd: [u8; 16],
    pub rsv: [u8; 48],
    pub prdt: [PrdtEntry; 1],
}

#[repr(C, packed)]
pub struct FisRegH2D {
    pub fis_type: u8,
    pub pm_c: u8,
    pub command: u8,
    pub featurel: u8,
    pub lba0: u8,
    pub lba1: u8,
    pub lba2: u8,
    pub device: u8,
    pub lba3: u8,
    pub lba4: u8,
    pub lba5: u8,
    pub featureh: u8,
    pub countl: u8,
    pub counth: u8,
    pub icc: u8,
    pub control: u8,
    pub rsv: [u8; 4],
}

pub struct SataDrive {
    pub port_num: u8,
    pub port_offset: usize,
    pub mmio: MmioRegion,
    pub dma_page: PhysAddr,
    pub sector_count: u64,
    write_cache_enabled: bool,
    flush_command: Option<u8>,
}

impl SataDrive {
    #[inline]
    fn port_read32(&self, reg: usize) -> u32 {
        self.mmio.read32(self.port_offset + reg)
    }

    #[inline]
    fn port_write32(&self, reg: usize, val: u32) {
        self.mmio.write32(self.port_offset + reg, val);
    }

    fn stop_cmd(&self) {
        let mut cmd = self.port_read32(PORT_CMD);
        cmd &= !PORT_CMD_ST;
        cmd &= !PORT_CMD_FRE;
        self.port_write32(PORT_CMD, cmd);

        // Wait until CR and FR are cleared
        for _ in 0..100_000 {
            let cur = self.port_read32(PORT_CMD);
            if (cur & (PORT_CMD_CR | PORT_CMD_FR)) == 0 {
                break;
            }
        }
    }

    fn start_cmd(&self) {
        // Wait until CR is cleared
        for _ in 0..100_000 {
            if (self.port_read32(PORT_CMD) & PORT_CMD_CR) == 0 {
                break;
            }
        }

        let mut cmd = self.port_read32(PORT_CMD);
        cmd |= PORT_CMD_FRE;
        cmd |= PORT_CMD_ST;
        self.port_write32(PORT_CMD, cmd);
    }

    fn execute_ata_cmd(
        &mut self,
        cmd: u8,
        lba: u64,
        sector_count: usize,
        is_write: bool,
        buffer_phys: PhysAddr,
    ) -> Result<(), BlockError> {
        if sector_count == 0 {
            return Err(BlockError::InvalidLba);
        }

        // Clear interrupt status
        self.port_write32(PORT_IS, 0xFFFF_FFFF);

        let byte_count = sector_count
            .checked_mul(512)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(BlockError::InvalidLba)?;
        let has_data = matches!(
            cmd,
            ATA_CMD_READ_DMA_EXT | ATA_CMD_WRITE_DMA_EXT | ATA_CMD_IDENTIFY
        );

        let dma_base = self.dma_page.as_usize();
        let cl_ptr = (dma_base + CL_OFFSET) as *mut CommandHeader;
        let ct_ptr = (dma_base + CT_OFFSET) as *mut CommandTable;

        unsafe {
            // Zero Command Table
            core::ptr::write_bytes(ct_ptr as *mut u8, 0, core::mem::size_of::<CommandTable>());

            // Setup PRDT entry 0
            if has_data {
                (*ct_ptr).prdt[0] = PrdtEntry {
                    dba: (buffer_phys.as_u64() & 0xFFFF_FFFF) as u32,
                    dbau: ((buffer_phys.as_u64() >> 32) & 0xFFFF_FFFF) as u32,
                    rsv: 0,
                    dbc_i: (byte_count - 1) & 0x3F_FFFF, // DBC (0-indexed byte count)
                };
            }

            // Setup Command FIS (Register H2D)
            let cfis = &mut *((*ct_ptr).cfis.as_mut_ptr() as *mut FisRegH2D);
            cfis.fis_type = FIS_TYPE_REG_H2D;
            cfis.pm_c = 0x80; // 1 in bit 7 -> Command
            cfis.command = cmd;
            cfis.device = 1 << 6; // LBA mode

            cfis.lba0 = (lba & 0xFF) as u8;
            cfis.lba1 = ((lba >> 8) & 0xFF) as u8;
            cfis.lba2 = ((lba >> 16) & 0xFF) as u8;
            cfis.lba3 = ((lba >> 24) & 0xFF) as u8;
            cfis.lba4 = ((lba >> 32) & 0xFF) as u8;
            cfis.lba5 = ((lba >> 40) & 0xFF) as u8;

            cfis.featurel = 0;
            cfis.featureh = 0;
            cfis.countl = (sector_count & 0xFF) as u8;
            cfis.counth = ((sector_count >> 8) & 0xFF) as u8;
            cfis.control = 0;

            // Setup Command Header 0
            let ct_phys = self.dma_page.as_u64() + CT_OFFSET as u64;
            let cfl = 5u16; // 5 DWORDs = 20 bytes
            let write_bit = if is_write { 1 << 6 } else { 0 };

            (*cl_ptr).flags_cfl = cfl | write_bit;
            (*cl_ptr).prdtl = if has_data { 1 } else { 0 };
            (*cl_ptr).prdbc = 0;
            (*cl_ptr).ctba = (ct_phys & 0xFFFF_FFFF) as u32;
            (*cl_ptr).ctbau = ((ct_phys >> 32) & 0xFFFF_FFFF) as u32;
            (*cl_ptr).rsv = [0; 4];
        }

        // Issue command on Slot 0
        self.port_write32(PORT_CI, 1 << 0);

        // Poll for completion with timeout
        let mut timeout = 500_000u32;
        while timeout > 0 {
            let ci = self.port_read32(PORT_CI);
            if (ci & (1 << 0)) == 0 {
                // Command completed
                let is = self.port_read32(PORT_IS);
                if (is & (1 << 30)) != 0 {
                    // Task file error status
                    return Err(BlockError::IoError);
                }
                let tfd = self.port_read32(PORT_TFD);
                if (tfd & 0x01) != 0 {
                    // ERR bit set
                    return Err(BlockError::DeviceFault);
                }
                return Ok(());
            }
            timeout -= 1;
            core::hint::spin_loop();
        }

        Err(BlockError::Timeout)
    }

    /// Run ATA IDENTIFY command to read device capacity
    pub fn identify(&mut self) -> Result<u64, BlockError> {
        let bounce_phys = PhysAddr(self.dma_page.as_u64() + DATA_OFFSET as u64);
        let bounce_ptr = (self.dma_page.as_usize() + DATA_OFFSET) as *const u16;

        self.execute_ata_cmd(ATA_CMD_IDENTIFY, 0, 1, false, bounce_phys)?;

        unsafe {
            // Words 100-103: 48-bit total sectors (LBA48)
            let lba48_sectors = (*bounce_ptr.add(100) as u64)
                | ((*bounce_ptr.add(101) as u64) << 16)
                | ((*bounce_ptr.add(102) as u64) << 32)
                | ((*bounce_ptr.add(103) as u64) << 48);

            if lba48_sectors > 0 {
                self.sector_count = lba48_sectors;
            } else {
                // Fallback: Words 60-61 (28-bit total sectors)
                let lba28_sectors =
                    (*bounce_ptr.add(60) as u64) | ((*bounce_ptr.add(61) as u64) << 16);
                if lba28_sectors > 0 {
                    self.sector_count = lba28_sectors;
                }
            }

            // Words 83/86 report command support/enabled state, word 85 cache state.
            let word83 = *bounce_ptr.add(83);
            let word85 = *bounce_ptr.add(85);
            let word86 = *bounce_ptr.add(86);
            // Word 83 carries the command-set validity marker. Word 86 carries
            // enabled bits and does not use the same marker on this device.
            let command_sets_valid = word83 & 0xC000 == 0x4000;
            self.write_cache_enabled = word85 & (1 << 5) != 0;
            self.flush_command = if self.write_cache_enabled {
                if command_sets_valid && word83 & (1 << 13) != 0 && word86 & (1 << 13) != 0 {
                    Some(ATA_CMD_FLUSH_CACHE_EXT)
                } else if command_sets_valid && word83 & (1 << 12) != 0 && word86 & (1 << 12) != 0 {
                    Some(ATA_CMD_FLUSH_CACHE)
                } else {
                    None
                }
            } else {
                None
            };
            #[cfg(feature = "m16-vdfs-persistence-test")]
            {
                crate::serial_write(b"[M16] ATA IDENTIFY word83=");
                crate::serial_hex16(word83);
                crate::serial_write(b" word86=");
                crate::serial_hex16(word86);
                crate::serial_write(b" word85=");
                crate::serial_hex16(word85);
                crate::serial_write(b"\r\n");
            }
            #[cfg(feature = "m16-vdfs-persistence-test")]
            if self.write_cache_enabled {
                crate::serial_write(if self.flush_command.is_some() {
                    b"[M16] ATA write cache enabled; flush command supported\r\n"
                } else {
                    b"[M16] ATA write cache enabled; flush command unavailable\r\n"
                });
            } else {
                crate::serial_write(b"[M16] ATA write cache disabled; flush is not required\r\n");
            }
        }

        Ok(self.sector_count)
    }
}

impl BlockDevice for SataDrive {
    fn block_size(&self) -> usize {
        512
    }

    fn block_count(&self) -> u64 {
        self.sector_count
    }

    fn read_blocks(&mut self, lba: u64, count: usize, buffer: &mut [u8]) -> Result<(), BlockError> {
        if count == 0 {
            return Ok(());
        }
        let total_bytes = count.checked_mul(512).ok_or(BlockError::InvalidLba)?;
        if buffer.len() < total_bytes {
            return Err(BlockError::BufferTooSmall);
        }
        if lba
            .checked_add(count as u64)
            .is_none_or(|end| end > self.sector_count)
        {
            return Err(BlockError::OutOfBounds);
        }

        let bounce_phys = PhysAddr(self.dma_page.as_u64() + DATA_OFFSET as u64);
        let bounce_ptr = (self.dma_page.as_usize() + DATA_OFFSET) as *const u8;

        // Transfer in chunks of up to 4 sectors (2048 bytes)
        let mut sectors_left = count;
        let mut cur_lba = lba;
        let mut buf_offset = 0;

        while sectors_left > 0 {
            let chunk_sectors = sectors_left.min(4);
            let chunk_bytes = chunk_sectors * 512;

            self.execute_ata_cmd(
                ATA_CMD_READ_DMA_EXT,
                cur_lba,
                chunk_sectors,
                false,
                bounce_phys,
            )?;

            unsafe {
                core::ptr::copy_nonoverlapping(
                    bounce_ptr,
                    buffer.as_mut_ptr().add(buf_offset),
                    chunk_bytes,
                );
            }

            sectors_left -= chunk_sectors;
            cur_lba += chunk_sectors as u64;
            buf_offset += chunk_bytes;
        }

        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, count: usize, buffer: &[u8]) -> Result<(), BlockError> {
        if count == 0 {
            return Ok(());
        }
        let total_bytes = count.checked_mul(512).ok_or(BlockError::InvalidLba)?;
        if buffer.len() < total_bytes {
            return Err(BlockError::BufferTooSmall);
        }
        if lba
            .checked_add(count as u64)
            .is_none_or(|end| end > self.sector_count)
        {
            return Err(BlockError::OutOfBounds);
        }

        let bounce_phys = PhysAddr(self.dma_page.as_u64() + DATA_OFFSET as u64);
        let bounce_ptr = (self.dma_page.as_usize() + DATA_OFFSET) as *mut u8;

        let mut sectors_left = count;
        let mut cur_lba = lba;
        let mut buf_offset = 0;

        while sectors_left > 0 {
            let chunk_sectors = sectors_left.min(4);
            let chunk_bytes = chunk_sectors * 512;

            unsafe {
                core::ptr::copy_nonoverlapping(
                    buffer.as_ptr().add(buf_offset),
                    bounce_ptr,
                    chunk_bytes,
                );
            }

            self.execute_ata_cmd(
                ATA_CMD_WRITE_DMA_EXT,
                cur_lba,
                chunk_sectors,
                true,
                bounce_phys,
            )?;

            sectors_left -= chunk_sectors;
            cur_lba += chunk_sectors as u64;
            buf_offset += chunk_bytes;
        }

        Ok(())
    }

    fn flush(&mut self) -> Result<(), BlockError> {
        if !self.write_cache_enabled {
            return Ok(());
        }
        let command = self.flush_command.ok_or(BlockError::Unsupported)?;
        #[cfg(feature = "m16-vdfs-persistence-test")]
        if !M16_FLUSH_LOGGED.swap(true, core::sync::atomic::Ordering::Relaxed) {
            crate::serial_write(if command == ATA_CMD_FLUSH_CACHE_EXT {
                b"[M16] ATA FLUSH CACHE EXT command issued\r\n"
            } else {
                b"[M16] ATA FLUSH CACHE command issued\r\n"
            });
        }
        self.execute_ata_cmd(
            command,
            0,
            1,
            false,
            PhysAddr(self.dma_page.as_u64() + DATA_OFFSET as u64),
        )
    }
}

// Global active SATA drive
static mut ACTIVE_SATA_DRIVE: Option<SataDrive> = None;

/// Initialize AHCI SATA Subsystem
pub fn init() -> Option<&'static mut SataDrive> {
    crate::serial_write(b"[AHCI] Probing PCI for AHCI SATA controller...\r\n");

    let pci_summary = pci::scan();
    let ahci_ctrl = match pci_summary.ahci {
        Some(c) => c,
        None => {
            crate::serial_write(b"[AHCI] No SATA controller/device present\r\n");
            return None;
        }
    };

    crate::serial_write(b"[AHCI] Controller detected at B/D/F ");
    crate::serial_hex16(
        ((ahci_ctrl.bus as u16) << 8)
            | ((ahci_ctrl.device as u16) << 3)
            | (ahci_ctrl.function as u16),
    );
    crate::serial_write(b" ABAR=");
    crate::serial_hex64(ahci_ctrl.abar);
    crate::serial_write(b"\r\n");

    if ahci_ctrl.abar == 0 {
        crate::serial_write(b"[AHCI] ABAR is invalid (0)\r\n");
        return None;
    }

    // Enable PCI Bus Mastering and Memory Space
    pci::enable_bus_mastering(ahci_ctrl.bus, ahci_ctrl.device, ahci_ctrl.function);

    // Map ABAR MMIO (size 0x2000 covers Generic Host Control and all 32 ports)
    let mmio = match paging::map_mmio(PhysAddr(ahci_ctrl.abar), 0x2000, PageTableFlags::empty()) {
        Ok(m) => m,
        Err(_) => {
            crate::serial_write(b"[AHCI] Failed to map ABAR MMIO\r\n");
            return None;
        }
    };

    crate::serial_write(b"[AHCI] ABAR mapped to virtual ");
    crate::serial_hex64(mmio.virt_addr().as_u64());
    crate::serial_write(b"\r\n");

    let trans = paging::translate(mmio.virt_addr());
    crate::serial_write(b"[AHCI] Translate virt_base -> ");
    if let Some(pa) = trans {
        crate::serial_hex64(pa.as_u64());
    } else {
        crate::serial_write(b"NONE");
    }
    crate::serial_write(b"\r\n");

    let cmd_val = pci::read_u32(ahci_ctrl.bus, ahci_ctrl.device, ahci_ctrl.function, 0x04);
    crate::serial_write(b"[AHCI] PCI CMD/STATUS: ");
    crate::serial_hex32(cmd_val);
    crate::serial_write(b"\r\n");

    crate::serial_write(b"[AHCI] Reading GHC...\r\n");
    let ghc = mmio.read32(HBA_GHC);
    crate::serial_write(b"[AHCI] GHC read: ");
    crate::serial_hex32(ghc);
    crate::serial_write(b"\r\n");

    mmio.write32(HBA_GHC, ghc | HBA_GHC_AE);
    crate::serial_write(b"[AHCI] GHC written AE=1\r\n");

    // Read Ports Implemented bitmask
    let pi = mmio.read32(HBA_PI);
    crate::serial_write(b"[AHCI] Ports Implemented (PI): ");
    crate::serial_hex32(pi);
    crate::serial_write(b"\r\n");

    // Find first active SATA port
    let mut found_port: Option<(u8, usize)> = None;
    for p in 0u8..32 {
        if (pi & (1 << p)) != 0 {
            let port_offset = 0x100 + (p as usize) * 0x80;
            let ssts = mmio.read32(port_offset + PORT_SSTS);
            let det = ssts & 0x0F;
            let ipm = (ssts >> 8) & 0x0F;
            let sig = mmio.read32(port_offset + PORT_SIG);

            if det == PORT_DET_PRESENT && ipm == PORT_IPM_ACTIVE && sig == SATA_SIG_ATA {
                crate::serial_write(b"[AHCI] SATA drive detected on Port ");
                crate::serial_dec(p as u64);
                crate::serial_write(b"\r\n");
                found_port = Some((p, port_offset));
                break;
            }
        }
    }

    let (port_num, port_offset) = match found_port {
        Some(p) => p,
        None => {
            crate::serial_write(b"[AHCI] No SATA drive connected on active ports\r\n");
            return None;
        }
    };

    // Allocate 1 dedicated 4KB physical frame for port DMA structures
    let dma_page = match pmm::alloc_page() {
        Some(p) => p,
        None => {
            crate::serial_write(b"[AHCI] Failed to allocate DMA frame from PMM\r\n");
            return None;
        }
    };

    // Zero the DMA frame
    unsafe {
        core::ptr::write_bytes(dma_page.as_usize() as *mut u8, 0, pmm::PAGE_SIZE);
    }

    let mut drive = SataDrive {
        port_num,
        port_offset,
        mmio,
        dma_page,
        sector_count: 131072, // Default 64 MiB
        write_cache_enabled: false,
        flush_command: None,
    };

    // Stop command engine before configuring base addresses
    drive.stop_cmd();

    // Program Command List and Received FIS Base Addresses
    let cl_phys = dma_page.as_u64() + CL_OFFSET as u64;
    let fb_phys = dma_page.as_u64() + FB_OFFSET as u64;

    drive.port_write32(PORT_CLB, (cl_phys & 0xFFFF_FFFF) as u32);
    drive.port_write32(PORT_CLBU, ((cl_phys >> 32) & 0xFFFF_FFFF) as u32);
    drive.port_write32(PORT_FB, (fb_phys & 0xFFFF_FFFF) as u32);
    drive.port_write32(PORT_FBU, ((fb_phys >> 32) & 0xFFFF_FFFF) as u32);

    // Clear error and interrupt registers
    drive.port_write32(PORT_SERR, 0xFFFF_FFFF);
    drive.port_write32(PORT_IS, 0xFFFF_FFFF);

    // Start port command engine
    drive.start_cmd();

    crate::serial_write(b"[AHCI] Port ");
    crate::serial_dec(port_num as u64);
    crate::serial_write(b" initialized and ready\r\n");

    // Run IDENTIFY to detect disk capacity
    if let Ok(sectors) = drive.identify() {
        crate::serial_write(b"[AHCI] IDENTIFY successful: ");
        crate::serial_dec(sectors);
        crate::serial_write(b" sectors (");
        crate::serial_dec(sectors * 512 / (1024 * 1024));
        crate::serial_write(b" MB)\r\n");
    }

    #[cfg(feature = "m16-vdfs-persistence-test")]
    if crate::vfs::bootfs::m16_disposable_disk_token_present() {
        match crate::vdfs::tests::run_m16_persistence_probe(&mut drive) {
            Ok(()) => crate::serial_write(b"[M16] VDFS persistence probe completed\r\n"),
            Err(_) => crate::serial_write(b"[M16] VDFS persistence probe FAILED\r\n"),
        }
    }

    // Never write or format media during normal boot.
    #[cfg(feature = "disposable-disk-tests")]
    {
        run_ahci_selftests(&mut drive);
        crate::vdfs::run_selftests(&mut drive);
    }

    unsafe {
        ACTIVE_SATA_DRIVE = Some(drive);
        ACTIVE_SATA_DRIVE.as_mut()
    }
}

pub fn get_active_drive() -> Option<&'static mut SataDrive> {
    unsafe { ACTIVE_SATA_DRIVE.as_mut() }
}

fn run_ahci_selftests(drive: &mut SataDrive) {
    crate::serial_write(b"[AHCI] Running SATA Read/Write/Verify self-tests...\r\n");

    let test_lba = 100u64;
    let mut write_buf = [0u8; 1024];
    let mut read_buf = [0u8; 1024];

    for (i, byte) in write_buf.iter_mut().enumerate() {
        *byte = ((i * 7 + 13) & 0xFF) as u8;
    }

    if drive.write_blocks(test_lba, 2, &write_buf).is_err() {
        panic!("AHCI Self-Test Failed: write_blocks failed");
    }
    crate::serial_write(b"[AHCI] WRITE test passed (2 sectors at LBA 100)\r\n");

    if drive.read_blocks(test_lba, 2, &mut read_buf).is_err() {
        panic!("AHCI Self-Test Failed: read_blocks failed");
    }
    crate::serial_write(b"[AHCI] READ test passed\r\n");

    for i in 0..1024 {
        if read_buf[i] != write_buf[i] {
            panic!("AHCI Self-Test Failed: byte mismatch in read-back verification");
        }
    }

    crate::serial_write(b"[AHCI] READ-BACK verify passed (1024 bytes matched 100%)!\r\n");
}
