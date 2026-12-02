//! VDBA Network Device interface, MAC address primitives, and mock loopback driver.

use crate::vdba::device::DeviceId;

pub const DEFAULT_MTU: usize = 1500;
pub const ETH_HEADER_LEN: usize = 14;
pub const MAX_PACKET_LEN: usize = 1518;

/// Standard 48-bit IEEE 802.3 Ethernet Media Access Control (MAC) address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacAddress(pub [u8; 6]);

impl MacAddress {
    pub const BROADCAST: Self = Self([0xFF; 6]);
    pub const ZERO: Self = Self([0x00; 6]);

    pub const fn new(bytes: [u8; 6]) -> Self {
        Self(bytes)
    }

    pub const fn is_broadcast(&self) -> bool {
        self.0[0] == 0xFF
            && self.0[1] == 0xFF
            && self.0[2] == 0xFF
            && self.0[3] == 0xFF
            && self.0[4] == 0xFF
            && self.0[5] == 0xFF
    }

    pub const fn is_multicast(&self) -> bool {
        (self.0[0] & 0x01) != 0 && !self.is_broadcast()
    }

    pub const fn is_unicast(&self) -> bool {
        (self.0[0] & 0x01) == 0
    }
}

/// Network device specific errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VdbaNetError {
    LinkDown,
    BufferTooSmall,
    QueueFull,
    NoPacket,
    HardwareError,
    InvalidPacket,
}

/// Standardized VDBA Network Interface Device trait.
pub trait VdbaNetworkDevice {
    /// Return the VDBA DeviceId.
    fn device_id(&self) -> DeviceId;

    /// Return the hardware MAC address.
    fn mac_address(&self) -> MacAddress;

    /// Return the Maximum Transmission Unit (MTU) in bytes.
    fn mtu(&self) -> usize;

    /// Query the physical link state.
    fn is_link_up(&self) -> bool;

    /// Transmit an Ethernet frame packet.
    fn transmit(&mut self, packet: &[u8]) -> Result<(), VdbaNetError>;

    /// Poll and receive the next pending Ethernet frame into `buffer`.
    /// Returns the number of bytes read on success.
    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, VdbaNetError>;
}

const MOCK_QUEUE_CAPACITY: usize = 8;

/// In-memory mock loopback network device for VDBA validation and test pipelines.
pub struct MockNetworkDevice {
    id: DeviceId,
    mac: MacAddress,
    mtu: usize,
    link_up: bool,
    queue: [[u8; MAX_PACKET_LEN]; MOCK_QUEUE_CAPACITY],
    queue_lens: [usize; MOCK_QUEUE_CAPACITY],
    head: usize,
    tail: usize,
    count: usize,
}

impl MockNetworkDevice {
    pub fn new(id: DeviceId, mac: MacAddress) -> Self {
        Self {
            id,
            mac,
            mtu: DEFAULT_MTU,
            link_up: true,
            queue: [[0u8; MAX_PACKET_LEN]; MOCK_QUEUE_CAPACITY],
            queue_lens: [0usize; MOCK_QUEUE_CAPACITY],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    pub fn set_link(&mut self, up: bool) {
        self.link_up = up;
    }
}

impl VdbaNetworkDevice for MockNetworkDevice {
    fn device_id(&self) -> DeviceId {
        self.id
    }

    fn mac_address(&self) -> MacAddress {
        self.mac
    }

    fn mtu(&self) -> usize {
        self.mtu
    }

    fn is_link_up(&self) -> bool {
        self.link_up
    }

    fn transmit(&mut self, packet: &[u8]) -> Result<(), VdbaNetError> {
        if !self.link_up {
            return Err(VdbaNetError::LinkDown);
        }
        if packet.is_empty() || packet.len() > MAX_PACKET_LEN {
            return Err(VdbaNetError::InvalidPacket);
        }
        if self.count >= MOCK_QUEUE_CAPACITY {
            return Err(VdbaNetError::QueueFull);
        }

        self.queue[self.tail][..packet.len()].copy_from_slice(packet);
        self.queue_lens[self.tail] = packet.len();
        self.tail = (self.tail + 1) % MOCK_QUEUE_CAPACITY;
        self.count += 1;

        Ok(())
    }

    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, VdbaNetError> {
        if !self.link_up {
            return Err(VdbaNetError::LinkDown);
        }
        if self.count == 0 {
            return Err(VdbaNetError::NoPacket);
        }

        let len = self.queue_lens[self.head];
        if buffer.len() < len {
            return Err(VdbaNetError::BufferTooSmall);
        }

        buffer[..len].copy_from_slice(&self.queue[self.head][..len]);
        self.head = (self.head + 1) % MOCK_QUEUE_CAPACITY;
        self.count -= 1;

        Ok(len)
    }
}
