//! VDBA - Vey Driver Basic & API Architecture.
//!
//! Provides standardized device models, driver registries, MMIO/DMA/IRQ abstractions,
//! and block/network device interfaces for VeyOS.

pub mod acpi;
pub mod block;
pub mod device;
pub mod dma;
pub mod driver;
pub mod error;
pub mod input;
pub mod interrupts;
pub mod irq;
pub mod mmio;
pub mod network;
pub mod pci;
pub mod ps2;
pub mod registry;
pub mod timer;
pub mod usb;

pub use acpi::{
    find_table as acpi_find_table, get_system_info as acpi_get_system_info,
    resolve_isa_irq as acpi_resolve_isa_irq, AcpiSystemInfo, AcpiTableDesc, FadtInfo, HpetInfo,
    InterruptOverride, IoApicInfo, LocalApicInfo, MadtInfo, McfgInfo, PcieMcfgSegment,
    RsdpDescriptor,
};
pub use block::{BlockDeviceAdapter, VdbaBlockDevice};
pub use device::{DeviceClass, DeviceId, DeviceLocation, DeviceMetadata};
pub use dma::DmaBuffer;
pub use driver::{Driver, DriverState};
pub use error::{VdbaError, VdbaResult};
pub use input::{pop_event as pop_input_event, push_event as push_input_event, InputEvent};
pub use interrupts::{
    disable_legacy_pic, end_of_interrupt as apic_end_of_interrupt, lapic_get_id, lapic_get_version,
    mask_irq as apic_mask_irq, route_isa_irq as apic_route_isa_irq, unmask_irq as apic_unmask_irq,
    IrqRoute, IRQ_VECTOR_BASE, IRQ_VECTOR_KEYBOARD, IRQ_VECTOR_LAPIC_TIMER, IRQ_VECTOR_MOUSE,
    IRQ_VECTOR_TIMER,
};
pub use irq::{dispatch_irq, register_irq_handler, unregister_irq_handler};
pub use mmio::VdbaMmioRegion;
pub use network::{MacAddress, MockNetworkDevice, VdbaNetError, VdbaNetworkDevice};
pub use pci::{
    enumerate as pci_enumerate, find_by_class as pci_find_by_class,
    find_by_vendor_device as pci_find_by_vendor_device, PciAddress, PciBar, PciCapability,
    PciDevice,
};
pub use ps2::{
    get_modifiers, is_keyboard_available as ps2_keyboard_available,
    is_mouse_available as ps2_mouse_available, keycode_to_ascii, KeyCode, KeyEvent, KeyState,
    Modifiers, MouseEvent,
};
pub use registry::{
    allocate_device_id, device_count, driver_count, find_device_by_name, find_driver,
    for_each_device, for_each_driver, get_device, register_device, register_driver,
    unregister_device, unregister_driver,
};
pub use timer::{
    hpet_frequency_hz, hpet_read_counter, now_ms, now_ns, now_us, sleep_ms, sleep_ns, sleep_us,
    tick_count, tick_frequency_hz, tsc_frequency_hz, tsc_read_counter, uptime_ms, uptime_ns,
    Clocksource, ClocksourceInfo, ClocksourceKind,
};
pub use usb::{
    is_keyboard_available as usb_keyboard_available, is_mouse_available as usb_mouse_available,
    poll as usb_poll, ConfigurationDescriptor, DeviceDescriptor, EndpointDescriptor, HidDescriptor,
    InterfaceDescriptor, ParsedConfiguration, UsbDevice, UsbDeviceAddress, UsbDirection,
    UsbEndpoint, UsbHostController, UsbSetupPacket, UsbSpeed, UsbTransfer, UsbTransferStatus,
    UsbTransferType, XhciDriver, XhciInfo,
};

use crate::block::{BlockDevice, BlockError};

static mut VDBA_INITIALIZED: bool = false;

/// Returns true if VDBA subsystem has completed initialization.
pub fn is_initialized() -> bool {
    unsafe { VDBA_INITIALIZED }
}

/// Initialize the VDBA subsystem, register discovered hardware devices, and run self-tests.
pub fn init() {
    crate::serial_write(b"[VDBA] Initializing Vey Driver Basic & API Subsystem...\r\n");

    // 1. Run core VDBA self-tests first
    run_selftests();

    // 2. Initialize VDBA PCI Subsystem and enumerate all hardware devices
    let _ = pci::init();

    // 3. Initialize VDBA ACPI Subsystem (RSDP, MADT, MCFG, FADT, HPET)
    let _ = acpi::init();

    // 4. Initialize VDBA Interrupt Controller Subsystem (IDT, LAPIC, IOAPIC, IRQ Routing)
    let _ = interrupts::init();

    // 5. Initialize VDBA High-Precision Timer and Clocksource Subsystem (HPET/TSC/LAPIC tick)
    let _ = timer::init();

    // 6. Initialize VDBA PS/2 Controller Subsystem (Keyboard & Mouse)
    let _ = ps2::init();

    // 7. Initialize VDBA USB Subsystem (xHCI Host Controller & HID)
    let _ = usb::init();

    // 8. Register Platform/Display Device
    let display_id = allocate_device_id();
    let display_meta = DeviceMetadata::new(
        display_id,
        "display0",
        DeviceClass::Display,
        0x1234,
        0x1111,
        DeviceLocation::Platform,
    );
    if let Ok(m) = display_meta {
        let _ = register_device(m);
    }

    // Register PS/2 Keyboard device if present
    if ps2::is_keyboard_available() {
        let kbd_id = allocate_device_id();
        if let Ok(m) = DeviceMetadata::new(
            kbd_id,
            "ps2_kbd",
            DeviceClass::Input,
            0x0000,
            0x0001,
            DeviceLocation::Platform,
        ) {
            let _ = register_device(m);
        }
    }

    // Register PS/2 Mouse device if present
    if ps2::is_mouse_available() {
        let mouse_id = allocate_device_id();
        if let Ok(m) = DeviceMetadata::new(
            mouse_id,
            "ps2_mouse",
            DeviceClass::Input,
            0x0000,
            0x0002,
            DeviceLocation::Platform,
        ) {
            let _ = register_device(m);
        }
    }

    // Register USB Keyboard device if present
    if usb::is_keyboard_available() {
        let usb_kbd_id = allocate_device_id();
        if let Ok(m) = DeviceMetadata::new(
            usb_kbd_id,
            "usb_kbd0",
            DeviceClass::Input,
            0x0001,
            0x0001,
            DeviceLocation::Platform,
        ) {
            let _ = register_device(m);
        }
    }

    // Register USB Mouse device if present
    if usb::is_mouse_available() {
        let usb_mouse_id = allocate_device_id();
        if let Ok(m) = DeviceMetadata::new(
            usb_mouse_id,
            "usb_mouse0",
            DeviceClass::Input,
            0x0001,
            0x0002,
            DeviceLocation::Platform,
        ) {
            let _ = register_device(m);
        }
    }

    unsafe {
        VDBA_INITIALIZED = true;
    }

    crate::serial_write(b"[VDBA] Ready - registered devices: ");
    crate::serial_dec(device_count() as u64);
    crate::serial_write(b", registered drivers: ");
    crate::serial_dec(driver_count() as u64);
    crate::serial_write(b"\r\n");
}

struct TestDriver {
    name: &'static str,
    state: DriverState,
}

impl Driver for TestDriver {
    fn name(&self) -> &'static str {
        self.name
    }

    fn device_class(&self) -> DeviceClass {
        DeviceClass::Block
    }

    fn probe(&mut self, device: &DeviceMetadata) -> VdbaResult<bool> {
        if device.class == DeviceClass::Block {
            self.state = DriverState::Probed;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn init(&mut self, _device: &DeviceMetadata) -> VdbaResult<()> {
        self.state = DriverState::Active;
        Ok(())
    }

    fn shutdown(&mut self) -> VdbaResult<()> {
        self.state = DriverState::Stopped;
        Ok(())
    }
}

static mut TEST_DRIVER_INST: TestDriver = TestDriver {
    name: "test_block_driver",
    state: DriverState::Unregistered,
};

struct MockBlockDevice {
    data: [u8; 1024],
}

impl BlockDevice for MockBlockDevice {
    fn block_size(&self) -> usize {
        512
    }

    fn block_count(&self) -> u64 {
        2
    }

    fn read_blocks(&mut self, lba: u64, count: usize, buffer: &mut [u8]) -> Result<(), BlockError> {
        if lba + count as u64 > 2 {
            return Err(BlockError::InvalidLba);
        }
        let offset = lba as usize * 512;
        let len = count * 512;
        if buffer.len() < len {
            return Err(BlockError::BufferTooSmall);
        }
        buffer[..len].copy_from_slice(&self.data[offset..offset + len]);
        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, count: usize, buffer: &[u8]) -> Result<(), BlockError> {
        if lba + count as u64 > 2 {
            return Err(BlockError::InvalidLba);
        }
        let offset = lba as usize * 512;
        let len = count * 512;
        if buffer.len() < len {
            return Err(BlockError::BufferTooSmall);
        }
        self.data[offset..offset + len].copy_from_slice(&buffer[..len]);
        Ok(())
    }
}

/// Comprehensive self-test suite for VDBA subsystems.
pub fn run_selftests() {
    crate::serial_write(b"[VDBA] Running subsystem self-tests...\r\n");

    // 1. Device Registration & Duplicate Handling
    let t_id1 = DeviceId::new(9901);
    let t_meta1 = DeviceMetadata::new(
        t_id1,
        "test_dev1",
        DeviceClass::Block,
        0x8086,
        0x1234,
        DeviceLocation::Virtual,
    )
    .expect("VDBA Self-Test: DeviceMetadata::new failed");

    let reg_res1 = register_device(t_meta1);
    if reg_res1.is_err() {
        panic!("VDBA Self-Test Failed: register_device failed");
    }

    // Duplicate ID rejection
    let dup_id_meta = DeviceMetadata::new(
        t_id1,
        "test_dev2",
        DeviceClass::Block,
        0x8086,
        0x1234,
        DeviceLocation::Virtual,
    )
    .expect("VDBA Self-Test: DeviceMetadata::new failed");
    if register_device(dup_id_meta) != Err(VdbaError::AlreadyRegistered) {
        panic!("VDBA Self-Test Failed: duplicate device ID was not rejected");
    }

    // Duplicate Name rejection
    let dup_name_meta = DeviceMetadata::new(
        DeviceId::new(9902),
        "test_dev1",
        DeviceClass::Block,
        0x8086,
        0x1234,
        DeviceLocation::Virtual,
    )
    .expect("VDBA Self-Test: DeviceMetadata::new failed");
    if register_device(dup_name_meta) != Err(VdbaError::AlreadyRegistered) {
        panic!("VDBA Self-Test Failed: duplicate device name was not rejected");
    }

    // Lookup
    let found = get_device(t_id1);
    if found.is_none() || found.unwrap().name_as_str() != "test_dev1" {
        panic!("VDBA Self-Test Failed: get_device returned incorrect metadata");
    }

    // 2. Driver Registration, Lifecycle & Lookup
    let driver_ref = unsafe { &mut TEST_DRIVER_INST };
    if register_driver(driver_ref).is_err() {
        panic!("VDBA Self-Test Failed: register_driver failed");
    }

    let lookup_driver = find_driver("test_block_driver");
    if lookup_driver.is_none() || lookup_driver.unwrap().name() != "test_block_driver" {
        panic!("VDBA Self-Test Failed: find_driver failed");
    }

    // Driver probe and init lifecycle
    let driver_mut = unsafe { &mut TEST_DRIVER_INST };
    let probe_ok = driver_mut
        .probe(&t_meta1)
        .expect("VDBA Self-Test: probe failed");
    if !probe_ok || driver_mut.state != DriverState::Probed {
        panic!("VDBA Self-Test Failed: driver probe state mismatch");
    }

    driver_mut
        .init(&t_meta1)
        .expect("VDBA Self-Test: init failed");
    if driver_mut.state != DriverState::Active {
        panic!("VDBA Self-Test Failed: driver init state mismatch");
    }

    driver_mut
        .shutdown()
        .expect("VDBA Self-Test: shutdown failed");
    if driver_mut.state != DriverState::Stopped {
        panic!("VDBA Self-Test Failed: driver shutdown state mismatch");
    }

    // Unregister test driver & device
    let _ = unregister_driver("test_block_driver");
    let _ = unregister_device(t_id1);

    // 3. DMA Buffer Allocation & Memory Invariants
    let mut dma = DmaBuffer::alloc_zeroed(8192).expect("VDBA Self-Test: DMA allocation failed");
    crate::serial_write(b"[VDBA] DMA physical address: ");
    crate::serial_hex64(dma.phys_addr().as_u64());
    crate::serial_write(b"\r\n");
    if dma.size() != 8192 || dma.page_count() != 2 {
        panic!("VDBA Self-Test Failed: DMA buffer size/pages incorrect");
    }
    if dma.phys_addr().as_u64() == 0 || (dma.phys_addr().as_u64() & 0xFFF) != 0 {
        panic!("VDBA Self-Test Failed: DMA physical address not page-aligned");
    }

    // Verify zeroed contents
    let slice = dma.as_slice();
    if slice[0] != 0 || slice[4095] != 0 || slice[8191] != 0 {
        panic!("VDBA Self-Test Failed: DMA buffer not zeroed");
    }

    // Test write and read back
    let mut_slice = dma.as_mut_slice();
    mut_slice[0] = 0xAA;
    mut_slice[4096] = 0xBB;
    if dma.as_slice()[0] != 0xAA || dma.as_slice()[4096] != 0xBB {
        panic!("VDBA Self-Test Failed: DMA read/write mismatch");
    }
    dma.dealloc();

    // 4. MMIO Bounds Checking Self-Test
    let mmio_frame =
        crate::pmm::alloc_page().expect("VDBA Self-Test: MMIO test frame alloc failed");
    let raw_region = crate::paging::MmioRegion::new(
        mmio_frame,
        crate::paging::VirtAddr(mmio_frame.as_u64()),
        4096,
        1,
    );
    let mmio = VdbaMmioRegion::from_raw_region(raw_region);
    if mmio.size() < 4096 {
        panic!("VDBA Self-Test Failed: MMIO region size mismatch");
    }
    mmio.try_write32(0, 0x1234_5678)
        .expect("VDBA Self-Test: MMIO try_write32 failed");
    let r32 = mmio
        .try_read32(0)
        .expect("VDBA Self-Test: MMIO try_read32 failed");
    if r32 != 0x1234_5678 {
        panic!("VDBA Self-Test Failed: MMIO read32 mismatch");
    }
    if mmio.try_read8(4096) != Err(VdbaError::OutOfBounds) {
        panic!("VDBA Self-Test Failed: MMIO try_read8 out of bounds not rejected");
    }
    if mmio.try_write32(4096 - 2, 0) != Err(VdbaError::OutOfBounds) {
        panic!("VDBA Self-Test Failed: MMIO try_write32 partial overflow not rejected");
    }
    let _ = crate::pmm::free_page(mmio_frame);

    // 5. Block Device Adapter Self-Test
    let mut mock_blk = MockBlockDevice { data: [0u8; 1024] };
    let mut adapter = BlockDeviceAdapter::new(DeviceId::new(9904), &mut mock_blk);
    if adapter.sector_size() != 512 || adapter.sector_count() != 2 {
        panic!("VDBA Self-Test Failed: BlockDeviceAdapter size/count mismatch");
    }
    let write_data = [0x42u8; 512];
    adapter
        .write(0, 1, &write_data)
        .expect("VDBA Self-Test: BlockDeviceAdapter write failed");
    let mut read_data = [0u8; 512];
    adapter
        .read(0, 1, &mut read_data)
        .expect("VDBA Self-Test: BlockDeviceAdapter read failed");
    if read_data != write_data {
        panic!("VDBA Self-Test Failed: BlockDeviceAdapter data mismatch");
    }

    // 6. Mock Network Device Tests
    let net_id = DeviceId::new(9905);
    let mac = MacAddress::new([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
    if !mac.is_unicast() || mac.is_broadcast() || mac.is_multicast() {
        panic!("VDBA Self-Test Failed: MacAddress categorization incorrect");
    }

    let mut net_dev = MockNetworkDevice::new(net_id, mac);
    if net_dev.mtu() != network::DEFAULT_MTU || !net_dev.is_link_up() {
        panic!("VDBA Self-Test Failed: MockNetworkDevice initial parameters mismatch");
    }

    let test_packet = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    net_dev
        .transmit(&test_packet)
        .expect("VDBA Self-Test: network transmit failed");

    let mut rx_buf = [0u8; 64];
    let rx_len = net_dev
        .receive(&mut rx_buf)
        .expect("VDBA Self-Test: network receive failed");
    if rx_len != test_packet.len() || rx_buf[..rx_len] != test_packet {
        panic!("VDBA Self-Test Failed: network loopback data mismatch");
    }

    // Test no packet pending
    if net_dev.receive(&mut rx_buf) != Err(VdbaNetError::NoPacket) {
        panic!("VDBA Self-Test Failed: receive on empty queue did not return NoPacket");
    }

    crate::serial_write(b"[VDBA] All self-tests passed successfully (6/6)!\r\n");
}
