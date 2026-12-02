//! xHCI Register Offsets, Bitfields, and MMIO Accessors.
//!
//! Compliant with xHCI Specification Revision 1.2.

// -----------------------------------------------------------------------------
// Capability Registers (Offsets from MMIO Base)
// -----------------------------------------------------------------------------
pub const XHCI_CAP_CAPLENGTH: u64 = 0x00;
pub const XHCI_CAP_HCIVERSION: u64 = 0x02;
pub const XHCI_CAP_HCSPARAMS1: u64 = 0x04;
pub const XHCI_CAP_HCSPARAMS2: u64 = 0x08;
pub const XHCI_CAP_HCSPARAMS3: u64 = 0x0C;
pub const XHCI_CAP_HCCPARAMS1: u64 = 0x10;
pub const XHCI_CAP_DBOFF: u64 = 0x14;
pub const XHCI_CAP_RTSOFF: u64 = 0x18;
pub const XHCI_CAP_HCCPARAMS2: u64 = 0x1C;

// HCCPARAMS1 Flags
pub const HCCPARAMS1_64BIT_ADDR: u32 = 1 << 0;
pub const HCCPARAMS1_CSZ_64BYTE: u32 = 1 << 2; // Context Size (0=32 bytes, 1=64 bytes)

// -----------------------------------------------------------------------------
// Operational Registers (Offsets from MMIO Base + CAPLENGTH)
// -----------------------------------------------------------------------------
pub const XHCI_OP_USBCMD: u64 = 0x00;
pub const XHCI_OP_USBSTS: u64 = 0x04;
pub const XHCI_OP_PAGESIZE: u64 = 0x08;
pub const XHCI_OP_DNCTRL: u64 = 0x14;
pub const XHCI_OP_CRCR_LOW: u64 = 0x18;
pub const XHCI_OP_CRCR_HIGH: u64 = 0x1C;
pub const XHCI_OP_DCBAAP_LOW: u64 = 0x30;
pub const XHCI_OP_DCBAAP_HIGH: u64 = 0x34;
pub const XHCI_OP_CONFIG: u64 = 0x38;
pub const XHCI_OP_PORTSC_BASE: u64 = 0x400;

// USBCMD Flags
pub const USBCMD_RUN: u32 = 1 << 0;
pub const USBCMD_RESET: u32 = 1 << 1;
pub const USBCMD_INTE: u32 = 1 << 2;
pub const USBCMD_HSEE: u32 = 1 << 3;

// USBSTS Flags
pub const USBSTS_HALTED: u32 = 1 << 0;
pub const USBSTS_HSE: u32 = 1 << 2;
pub const USBSTS_EINT: u32 = 1 << 3;
pub const USBSTS_PCD: u32 = 1 << 4;
pub const USBSTS_CNR: u32 = 1 << 11; // Controller Not Ready

// PORTSC Flags
pub const PORTSC_CCS: u32 = 1 << 0; // Current Connect Status
pub const PORTSC_PED: u32 = 1 << 1; // Port Enabled/Disabled
pub const PORTSC_OCA: u32 = 1 << 3; // Over-current Active
pub const PORTSC_PR: u32 = 1 << 4; // Port Reset
pub const PORTSC_PLS_MASK: u32 = 0x0F << 5; // Port Link State
pub const PORTSC_PP: u32 = 1 << 9; // Port Power
pub const PORTSC_SPEED_MASK: u32 = 0x0F << 10; // Port Speed
pub const PORTSC_SPEED_SHIFT: u32 = 10;
pub const PORTSC_CSC: u32 = 1 << 17; // Connect Status Change
pub const PORTSC_PEC: u32 = 1 << 18; // Port Enabled/Disabled Change
pub const PORTSC_WRC: u32 = 1 << 19; // Warm Port Reset Change
pub const PORTSC_OCC: u32 = 1 << 20; // Over-current Change
pub const PORTSC_PRC: u32 = 1 << 21; // Port Reset Change
pub const PORTSC_PLC: u32 = 1 << 22; // Port Link State Change
pub const PORTSC_CEC: u32 = 1 << 23; // Config Error Change

pub const PORTSC_RW1C_BITS: u32 =
    PORTSC_CSC | PORTSC_PEC | PORTSC_WRC | PORTSC_OCC | PORTSC_PRC | PORTSC_PLC | PORTSC_CEC;

pub const PORTSC_PRESERVE_MASK: u32 = PORTSC_PP;

// -----------------------------------------------------------------------------
// Runtime Registers (Offsets from MMIO Base + RTSOFF)
// -----------------------------------------------------------------------------
pub const XHCI_RT_MFINDEX: u64 = 0x00;
pub const XHCI_RT_INTR0_BASE: u64 = 0x20;

// Interrupter Registers (Offsets from Interrupter Base)
pub const XHCI_INTR_IMAN: u64 = 0x00;
pub const XHCI_INTR_IMOD: u64 = 0x04;
pub const XHCI_INTR_ERSTSZ: u64 = 0x08;
pub const XHCI_INTR_ERSTBA_LOW: u64 = 0x10;
pub const XHCI_INTR_ERSTBA_HIGH: u64 = 0x14;
pub const XHCI_INTR_ERDP_LOW: u64 = 0x18;
pub const XHCI_INTR_ERDP_HIGH: u64 = 0x1C;

// Interrupter Flags
pub const IMAN_IP: u32 = 1 << 0; // Interrupt Pending
pub const IMAN_IE: u32 = 1 << 1; // Interrupt Enable
pub const ERDP_EHB: u64 = 1 << 3; // Event Handler Busy

// Extended Capabilities
pub const XHCI_EXT_CAP_LEGSUP: u8 = 1;
pub const XHCI_EXT_CAP_PROTOCOL: u8 = 2;

// USBLEGSUP (Legacy Support) Bits
pub const USBLEGSUP_BIOS_OWNED: u32 = 1 << 16;
pub const USBLEGSUP_OS_OWNED: u32 = 1 << 24;
