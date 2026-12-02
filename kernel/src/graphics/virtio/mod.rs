//! Modern VirtIO PCI 2D display backend.
//!
//! The driver deliberately uses a single split control queue and bounded
//! polling. All device-visible memory remains owned by `VirtioGpu` until the
//! device has been reset. The guest x86 platform is DMA coherent; compiler and
//! CPU fences still order descriptor publication and completion reads.

pub mod protocol;

use crate::drivers::pci;
use crate::graphics::FramebufferLayout;
use crate::paging::{self, MmioRegion, PhysAddr};
use crate::vdba::dma::DmaBuffer;
use crate::vdba::pci::{self as vdba_pci, PciAddress, PciBar};
use core::mem::ManuallyDrop;
use core::ptr;
use core::sync::atomic::{compiler_fence, fence, AtomicBool, AtomicU64, Ordering};
use protocol::transport::{
    checked_command, feature_set_supported, validate_used_completion, ChannelState, CommandError,
    CompletionLatch, ControlTransport, ResetResult, TransportFault, MAX_CONTROL_BYTES,
};
use protocol::{
    classify_display_change, parse_display_info, DisplayChange, DisplayMode, Rect,
    SplitQueueLayout, GPU_CMD_GET_DISPLAY_INFO, GPU_CMD_RESOURCE_ATTACH_BACKING,
    GPU_CMD_RESOURCE_CREATE_2D, GPU_CMD_RESOURCE_DETACH_BACKING, GPU_CMD_RESOURCE_FLUSH,
    GPU_CMD_RESOURCE_UNREF, GPU_CMD_SET_SCANOUT, GPU_CMD_TRANSFER_TO_HOST_2D,
    GPU_FORMAT_B8G8R8X8_UNORM, GPU_RESPONSE_HEADER_LEN, GPU_RESP_OK_DISPLAY_INFO,
    GPU_RESP_OK_NODATA,
};

const VIRTIO_VENDOR_ID: u16 = 0x1AF4;
const VIRTIO_GPU_MODERN_DEVICE_ID: u16 = 0x1050;
const PCI_CAP_VENDOR: u8 = 0x09;
const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;
const VIRTIO_PCI_CAP_ISR_CFG: u8 = 3;
const VIRTIO_PCI_CAP_DEVICE_CFG: u8 = 4;
const VIRTIO_F_VERSION_1: u32 = 1;
const VIRTIO_STATUS_ACKNOWLEDGE: u8 = 1;
const VIRTIO_STATUS_DRIVER: u8 = 2;
const VIRTIO_STATUS_DRIVER_OK: u8 = 4;
const VIRTIO_STATUS_FEATURES_OK: u8 = 8;
const VIRTIO_STATUS_FAILED: u8 = 128;
const QUEUE_INDEX: u16 = 0;
const QUEUE_DESCRIPTORS: usize = 0;
const QUEUE_AVAIL: usize = 128;
const COMMAND_OFFSET: usize = 8192;
const RESPONSE_OFFSET: usize = 8448;
const COMMAND_CAPACITY: usize = 512;
const RESOURCE_ID: u32 = 1;
const QUEUE_POLL_LIMIT: usize = 2_000_000;
const GPU_IRQ_VECTOR: u8 = 0x41;
const VIRTIO_NO_VECTOR: u16 = u16::MAX;
const COMMON_CONFIG_MSIX_VECTOR: usize = 16;
const COMMON_QUEUE_MSIX_VECTOR: usize = 26;
const MSIX_ENABLE: u16 = 1 << 15;
const MSIX_FUNCTION_MASK: u16 = 1 << 14;
const MSIX_VECTOR_MASKED: u32 = 1;
const GPU_IRQ_WAIT_TICKS: u64 = 50;

const COMMON_DEVICE_FEATURE_SELECT: usize = 0;
const COMMON_DEVICE_FEATURE: usize = 4;
const COMMON_DRIVER_FEATURE_SELECT: usize = 8;
const COMMON_DRIVER_FEATURE: usize = 12;
const COMMON_DEVICE_STATUS: usize = 20;
const COMMON_QUEUE_SELECT: usize = 22;
const COMMON_QUEUE_SIZE: usize = 24;
const COMMON_QUEUE_ENABLE: usize = 28;
const COMMON_QUEUE_NOTIFY_OFF: usize = 30;
const COMMON_QUEUE_DESC: usize = 32;
const COMMON_QUEUE_DRIVER: usize = 40;
const COMMON_QUEUE_DEVICE: usize = 48;
const CONFIG_EVENTS_READ: usize = 0;
const CONFIG_EVENTS_CLEAR: usize = 4;
const CONFIG_NUM_SCANOUTS: usize = 8;

const MSI_TABLE_ADDR_LOW: usize = 0;
const MSI_TABLE_ADDR_HIGH: usize = 4;
const MSI_TABLE_DATA: usize = 8;
const MSI_TABLE_VECTOR_CONTROL: usize = 12;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

#[derive(Clone, Copy, Debug)]
pub struct DisplaySurfaceInfo {
    pub layout: FramebufferLayout,
    pub mapped: *mut u32,
    pub scanout_id: u32,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum ConfigurationRefresh {
    NoEvent,
    Unchanged,
    Surface(DisplaySurfaceInfo),
    Disabled,
}

#[derive(Clone, Copy, Debug)]
pub struct BenchmarkReport {
    pub completion_mode: &'static str,
    pub tsc_frequency_hz: u64,
    pub init_us: Option<u64>,
    pub full_frame_mean_us: u64,
    pub full_frame_min_us: u64,
    pub full_frame_max_us: u64,
    pub small_region_mean_us: u64,
    pub small_region_min_us: u64,
    pub small_region_max_us: u64,
    pub command_mean_us: u64,
    pub command_min_us: u64,
    pub command_max_us: u64,
    pub full_samples: u32,
    pub small_samples: u32,
    pub command_samples: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct IrqDiagnostics {
    pub mode: &'static str,
    pub irq_received: u64,
    pub queue_interrupts: u64,
    pub configuration_interrupts: u64,
    pub completed_requests: u64,
    pub irq_completions: u64,
    pub scheduler_wakeups: u64,
    pub waiter_resumes: u64,
    pub used_ring_advances: u64,
    pub polling_completions: u64,
    pub spurious_interrupts: u64,
    pub timeouts: u64,
    pub resets: u64,
    pub stale_generations: u64,
}

pub fn irq_diagnostics() -> IrqDiagnostics {
    IrqDiagnostics {
        mode: if GPU_IRQ_MODE.load(Ordering::Acquire) {
            "MSI-X"
        } else {
            "polling"
        },
        irq_received: GPU_IRQ_COUNT.load(Ordering::Relaxed),
        queue_interrupts: GPU_QUEUE_IRQ_COUNT.load(Ordering::Relaxed),
        configuration_interrupts: GPU_CONFIG_IRQ_COUNT.load(Ordering::Relaxed),
        completed_requests: GPU_IRQ_COMPLETION_COUNT.load(Ordering::Relaxed)
            + GPU_POLL_COMPLETION_COUNT.load(Ordering::Relaxed),
        irq_completions: GPU_IRQ_COMPLETION_COUNT.load(Ordering::Relaxed),
        scheduler_wakeups: GPU_IRQ_SCHEDULER_WAKEUPS.load(Ordering::Relaxed),
        waiter_resumes: GPU_IRQ_WAITER_RESUMES.load(Ordering::Relaxed),
        used_ring_advances: GPU_IRQ_USED_ADVANCES.load(Ordering::Relaxed),
        polling_completions: GPU_POLL_COMPLETION_COUNT.load(Ordering::Relaxed),
        spurious_interrupts: GPU_SPURIOUS_IRQ_COUNT.load(Ordering::Relaxed),
        timeouts: GPU_TIMEOUT_COUNT.load(Ordering::Relaxed),
        resets: GPU_RESET_COUNT.load(Ordering::Relaxed),
        stale_generations: GPU_STALE_IRQ_COUNT.load(Ordering::Relaxed),
    }
}

/// Enable MSI-X queue completion only after LAPIC, scheduler, IDT and the
/// active-device ISR state are ready. On any setup failure caller retains
/// bounded polling.
pub fn enable_irq_mode() -> Result<(), &'static str> {
    if GPU_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err("VirtIO-GPU is busy");
    }
    let result = unsafe {
        match ACTIVE_GPU.as_mut() {
            Some(gpu) => gpu.enable_msix(),
            None => Err("VirtIO-GPU is not initialized"),
        }
    };
    GPU_BUSY.store(false, Ordering::Release);
    result
}

/// Force bounded polling. Mask the MSI-X vector before detaching queue routing.
pub fn force_polling() -> Result<(), &'static str> {
    if GPU_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err("VirtIO-GPU is busy");
    }
    let result = unsafe {
        match ACTIVE_GPU.as_mut() {
            Some(gpu) => gpu.disable_msix(),
            None => Err("VirtIO-GPU is not initialized"),
        }
    };
    GPU_BUSY.store(false, Ordering::Release);
    result
}

/// Bounded in-guest benchmark. TSC samples are converted only with the
/// calibrated timer frequency and only after VDBA timer initialization.
pub fn run_benchmarks() -> Result<BenchmarkReport, &'static str> {
    let frequency = crate::vdba::timer::tsc_frequency_hz();
    if frequency == 0 {
        return Err("calibrated TSC frequency unavailable; run after timer init");
    }
    if GPU_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err("VirtIO-GPU is busy; retry benchmark");
    }
    let result = unsafe {
        (|| -> Result<BenchmarkReport, &'static str> {
            match ACTIVE_GPU.as_mut() {
                None => Err("VirtIO-GPU is not initialized"),
                Some(gpu) if gpu.failed => Err("VirtIO-GPU is disabled"),
                Some(gpu) => {
                    let mut full_ticks = 0u64;
                    let mut full_min = u64::MAX;
                    let mut full_max = 0u64;
                    let full_samples = 3;
                    for _ in 0..full_samples {
                        let start = read_tsc();
                        gpu.present_rect(Rect {
                            x: 0,
                            y: 0,
                            width: gpu.mode.width,
                            height: gpu.mode.height,
                        })?;
                        let elapsed = read_tsc().wrapping_sub(start);
                        full_ticks = full_ticks.saturating_add(elapsed);
                        full_min = full_min.min(elapsed);
                        full_max = full_max.max(elapsed);
                    }
                    let mut small_ticks = 0u64;
                    let mut small_min = u64::MAX;
                    let mut small_max = 0u64;
                    let small_samples = 32;
                    for _ in 0..small_samples {
                        let width = gpu.mode.width.min(32);
                        let height = gpu.mode.height.min(32);
                        let start = read_tsc();
                        gpu.present_rect(Rect {
                            x: 0,
                            y: 0,
                            width,
                            height,
                        })?;
                        let elapsed = read_tsc().wrapping_sub(start);
                        small_ticks = small_ticks.saturating_add(elapsed);
                        small_min = small_min.min(elapsed);
                        small_max = small_max.max(elapsed);
                    }
                    let mut command_ticks = 0u64;
                    let mut command_min = u64::MAX;
                    let mut command_max = 0u64;
                    let command_samples = 32;
                    for _ in 0..command_samples {
                        let start = read_tsc();
                        gpu.get_display_mode()?;
                        let elapsed = read_tsc().wrapping_sub(start);
                        command_ticks = command_ticks.saturating_add(elapsed);
                        command_min = command_min.min(elapsed);
                        command_max = command_max.max(elapsed);
                    }
                    let to_us = |ticks: u64| -> u64 {
                        ((ticks as u128).saturating_mul(1_000_000) / frequency as u128)
                            .min(u64::MAX as u128) as u64
                    };
                    let init_us = INIT_CYCLES.load(Ordering::Relaxed);
                    Ok(BenchmarkReport {
                        completion_mode: if GPU_IRQ_MODE.load(Ordering::Acquire) {
                            "MSI-X"
                        } else {
                            "polling"
                        },
                        tsc_frequency_hz: frequency,
                        init_us: (init_us != 0).then(|| to_us(init_us)),
                        full_frame_mean_us: to_us(full_ticks / full_samples as u64),
                        full_frame_min_us: to_us(full_min),
                        full_frame_max_us: to_us(full_max),
                        small_region_mean_us: to_us(small_ticks / small_samples as u64),
                        small_region_min_us: to_us(small_min),
                        small_region_max_us: to_us(small_max),
                        command_mean_us: to_us(command_ticks / command_samples as u64),
                        command_min_us: to_us(command_min),
                        command_max_us: to_us(command_max),
                        full_samples,
                        small_samples,
                        command_samples,
                    })
                }
            }
        })()
    };
    if result.is_err() && unsafe { ACTIVE_GPU.as_ref().is_some_and(|gpu| gpu.failed) } {
        GPU_FALLBACK_REQUESTED.store(true, Ordering::Release);
    }
    GPU_BUSY.store(false, Ordering::Release);
    result
}

#[derive(Clone, Copy)]
struct VirtioPciCapability {
    bar: u8,
    offset: u32,
    length: u32,
    notify_multiplier: u32,
}

#[derive(Clone, Copy)]
struct MsixCapability {
    offset: u8,
    table_size: u16,
    table_bir: u8,
    table_offset: u32,
}

struct VirtioGpu {
    pci_address: PciAddress,
    common: MmioRegion,
    notify: MmioRegion,
    config: MmioRegion,
    isr: MmioRegion,
    msix: Option<MsixCapability>,
    msix_table: Option<MmioRegion>,
    notify_multiplier: u32,
    notify_length: usize,
    config_length: usize,
    queue: ManuallyDrop<DmaBuffer>,
    frame: ManuallyDrop<DmaBuffer>,
    retired_frame: Option<ManuallyDrop<DmaBuffer>>,
    queue_size: u16,
    queue_layout: SplitQueueLayout,
    avail_index: u16,
    used_index: u16,
    mode: DisplayMode,
    layout: FramebufferLayout,
    resource_created: bool,
    backing_attached: bool,
    scanout_set: bool,
    failed: bool,
    channel_state: ChannelState,
    outstanding: bool,
    generation: u64,
    surface_handoff_pending: bool,
    resource_id: u32,
}

static GPU_BUSY: AtomicBool = AtomicBool::new(false);
static GPU_FALLBACK_REQUESTED: AtomicBool = AtomicBool::new(false);
static mut ACTIVE_GPU: Option<VirtioGpu> = None;
static INIT_CYCLES: AtomicU64 = AtomicU64::new(0);
static FULL_PRESENT_CYCLES: AtomicU64 = AtomicU64::new(0);
static DIRTY_PRESENT_CYCLES: AtomicU64 = AtomicU64::new(0);
static DIRTY_PRESENT_COUNT: AtomicU64 = AtomicU64::new(0);
static DIRTY_METRIC_REPORTED: AtomicBool = AtomicBool::new(false);
static SURFACE_GENERATION: AtomicU64 = AtomicU64::new(1);
static GPU_IRQ_MODE: AtomicBool = AtomicBool::new(false);
static GPU_IRQ_COMPLETION: CompletionLatch = CompletionLatch::new();
static GPU_IRQ_GENERATION: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_WAITING_TID: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_QUEUE_VIRT: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_USED_OFFSET: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_QUEUE_SIZE: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_EXPECTED_USED: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_QUEUE_IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_CONFIG_IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_COMPLETION_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_SCHEDULER_WAKEUPS: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_WAITER_RESUMES: AtomicU64 = AtomicU64::new(0);
static GPU_IRQ_USED_ADVANCES: AtomicU64 = AtomicU64::new(0);
static GPU_POLL_COMPLETION_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_SPURIOUS_IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_TIMEOUT_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_RESET_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_STALE_IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
static mut GPU_IRQ_ISR: Option<MmioRegion> = None;

/// Discover and initialize only the modern VirtIO-GPU PCI function (1af4:1050).
/// A failure is reported to serial and leaves the caller free to select GOP or
/// the legacy VGA text backend.
pub fn initialize() -> Result<DisplaySurfaceInfo, &'static str> {
    let result = initialize_inner();
    match result {
        Ok((gpu, info)) => {
            let queue_size = gpu.queue_size;
            let dma_bytes = gpu.queue.size() + gpu.frame.size();
            unsafe { ACTIVE_GPU = Some(gpu) };
            crate::graphics::set_present_hook(
                Some(present_dirty),
                info.layout.width as u32,
                info.layout.height as u32,
            );
            crate::serial_write(b"[G1] VirtIO-GPU 2D initialized: scanout=");
            crate::serial_dec(info.scanout_id as u64);
            crate::serial_write(b" mode=");
            crate::serial_dec(info.layout.width as u64);
            crate::serial_putb(b'x');
            crate::serial_dec(info.layout.height as u64);
            crate::serial_write(b" format=B8G8R8X8_UNORM queue=control/polling\r\n");
            crate::serial_write(b"[G1] negotiated feature=VIRTIO_F_VERSION_1 queue_size=");
            crate::serial_dec(queue_size as u64);
            crate::serial_write(b" DMA_bytes=");
            crate::serial_dec(dma_bytes as u64);
            crate::serial_write(b"\r\n");
            crate::serial_write(b"[G1-METRIC] init_tsc=");
            crate::serial_dec(INIT_CYCLES.load(Ordering::Relaxed));
            crate::serial_write(b" full_transfer_tsc=");
            crate::serial_dec(FULL_PRESENT_CYCLES.load(Ordering::Relaxed));
            crate::serial_write(b"\r\n");
            Ok(info)
        }
        Err(reason) => {
            crate::serial_write(b"[G1] VirtIO-GPU unavailable: ");
            crate::serial_write(reason.as_bytes());
            crate::serial_write(b"; display fallback retained\r\n");
            Err(reason)
        }
    }
}

/// Manually poll the VirtIO-GPU device-config event flags. The control path is
/// bounded and is intended for an explicit shell refresh command, not a redraw
/// loop. A successful mode change returns a new surface; the caller must bind
/// that surface before acknowledging its generation.
pub fn refresh_configuration() -> Result<ConfigurationRefresh, &'static str> {
    if GPU_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err("VirtIO-GPU is busy; retry display refresh");
    }
    let result = unsafe {
        match ACTIVE_GPU.as_mut() {
            None => Ok(ConfigurationRefresh::NoEvent),
            Some(gpu) if gpu.failed => Ok(ConfigurationRefresh::Disabled),
            Some(gpu) => gpu.refresh_configuration(),
        }
    };
    GPU_BUSY.store(false, Ordering::Release);
    result
}

/// Called by the shell loop outside the display callback after a backend
/// failure. This keeps fallback switching out of the GPU and console locks.
pub fn take_fallback_request() -> bool {
    GPU_FALLBACK_REQUESTED.swap(false, Ordering::AcqRel)
}

pub fn request_fallback() {
    GPU_FALLBACK_REQUESTED.store(true, Ordering::Release);
}

/// MSI-X ISR dispatch. It only acknowledges device status, validates the
/// published used-ring element, updates atomics and wakes one blocked thread.
#[no_mangle]
pub extern "C" fn dispatch_gpu_interrupt() {
    GPU_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    let status = unsafe {
        GPU_IRQ_ISR
            .as_ref()
            .map(|region| region.read8(0))
            .unwrap_or(0)
    };
    if status == 0 {
        GPU_SPURIOUS_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
        crate::vdba::interrupts::lapic_send_eoi();
        return;
    }
    if status & 0x02 != 0 {
        GPU_CONFIG_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    if status & 0x01 == 0 {
        GPU_SPURIOUS_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
        crate::vdba::interrupts::lapic_send_eoi();
        return;
    }
    GPU_QUEUE_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);

    let generation = GPU_IRQ_GENERATION.load(Ordering::Acquire);
    let base = GPU_IRQ_QUEUE_VIRT.load(Ordering::Acquire) as *mut u8;
    let used_offset = GPU_IRQ_USED_OFFSET.load(Ordering::Acquire) as usize;
    let queue_size = GPU_IRQ_QUEUE_SIZE.load(Ordering::Acquire) as u16;
    let expected = GPU_IRQ_EXPECTED_USED.load(Ordering::Acquire) as u16;
    if generation == 0 || base.is_null() || queue_size < 2 {
        GPU_STALE_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
        crate::vdba::interrupts::lapic_send_eoi();
        return;
    }
    fence(Ordering::Acquire);
    let observed = unsafe { ptr::read_volatile(base.add(used_offset + 2).cast::<u16>()) };
    if observed.wrapping_sub(expected) != 1 {
        GPU_STALE_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
        crate::vdba::interrupts::lapic_send_eoi();
        return;
    }
    let element = used_offset + 4 + (expected as usize % queue_size as usize) * 8;
    let (head, length) = unsafe {
        (
            ptr::read_volatile(base.add(element).cast::<u32>()),
            ptr::read_volatile(base.add(element + 4).cast::<u32>()),
        )
    };
    if !validate_used_completion(
        expected,
        observed,
        head,
        length,
        queue_size,
        COMMAND_CAPACITY as u32,
    ) {
        GPU_STALE_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
        crate::vdba::interrupts::lapic_send_eoi();
        return;
    }
    if GPU_IRQ_COMPLETION.signal(generation) {
        GPU_IRQ_COMPLETION_COUNT.fetch_add(1, Ordering::Relaxed);
        GPU_IRQ_USED_ADVANCES.fetch_add(1, Ordering::Relaxed);
        let waiter = GPU_IRQ_WAITING_TID.swap(0, Ordering::AcqRel);
        if waiter != 0 {
            if crate::vcl::scheduler::wake_thread(crate::vcl::thread::ThreadId::new(waiter)) {
                GPU_IRQ_SCHEDULER_WAKEUPS.fetch_add(1, Ordering::Relaxed);
            }
        }
    } else {
        GPU_SPURIOUS_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    crate::vdba::interrupts::lapic_send_eoi();
}

/// Release a previous surface only after the console has switched to the new
/// one. A failed or delayed handoff keeps the old framebuffer allocation pinned.
pub fn complete_surface_activation(generation: u64) {
    if GPU_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    unsafe {
        if let Some(gpu) = ACTIVE_GPU.as_mut() {
            if gpu.surface_handoff_pending && gpu.generation == generation {
                if let Some(mut old) = gpu.retired_frame.take() {
                    ManuallyDrop::drop(&mut old);
                }
                gpu.surface_handoff_pending = false;
            }
        }
    }
    GPU_BUSY.store(false, Ordering::Release);
}

fn initialize_inner() -> Result<(VirtioGpu, DisplaySurfaceInfo), &'static str> {
    let start_tsc = read_tsc();
    let location = pci::scan()
        .virtio_gpu
        .ok_or("modern PCI function 1af4:1050 not found")?;
    crate::serial_write(b"[G1] modern PCI function at ");
    crate::serial_dec(location.bus as u64);
    crate::serial_putb(b':');
    crate::serial_dec(location.device as u64);
    crate::serial_putb(b'.');
    crate::serial_dec(location.function as u64);
    crate::serial_write(b"\r\n");

    let address = PciAddress::new(location.bus, location.device, location.function)
        .ok_or("invalid PCI address")?;
    if vdba_pci::read_u16(address, vdba_pci::PCI_REG_VENDOR_ID) != VIRTIO_VENDOR_ID
        || vdba_pci::read_u16(address, vdba_pci::PCI_REG_DEVICE_ID) != VIRTIO_GPU_MODERN_DEVICE_ID
    {
        return Err("PCI identity changed after discovery");
    }
    let bars = vdba_pci::read_bars(address, 0x03);
    let capabilities = read_virtio_capabilities(address)?;
    let common_cap = capabilities
        .0
        .ok_or("modern common-config capability missing")?;
    let notify_cap = capabilities.1.ok_or("modern notify capability missing")?;
    let config_cap = capabilities
        .2
        .ok_or("modern device-config capability missing")?;
    let isr_cap = capabilities.3.ok_or("modern ISR capability missing")?;
    let msix = find_msix_capability(address);
    if common_cap.length < 56
        || notify_cap.length < 2
        || notify_cap.notify_multiplier == 0
        || config_cap.length < 12
        || isr_cap.length < 1
    {
        return Err("VirtIO PCI capability length/multiplier invalid");
    }
    let common = map_capability(&bars, common_cap)?;
    let notify = map_capability(&bars, notify_cap)?;
    let config = map_capability(&bars, config_cap)?;
    let isr = map_capability(&bars, isr_cap)?;
    let msix_table = match msix {
        Some(cap) => Some(map_bar_range(
            &bars,
            cap.table_bir,
            cap.table_offset as u64,
            (cap.table_size as usize)
                .checked_mul(16)
                .ok_or("MSI-X table size overflow")?,
        )?),
        None => None,
    };

    let queue =
        DmaBuffer::alloc_zeroed(3 * 4096).map_err(|_| "control queue DMA allocation failed")?;
    let initial_frame =
        DmaBuffer::alloc_zeroed(4096).map_err(|_| "initial framebuffer DMA allocation failed")?;
    let mut gpu = VirtioGpu {
        pci_address: address,
        common,
        notify,
        config,
        isr,
        msix,
        msix_table,
        notify_multiplier: notify_cap.notify_multiplier,
        notify_length: notify_cap.length as usize,
        config_length: config_cap.length as usize,
        queue: ManuallyDrop::new(queue),
        frame: ManuallyDrop::new(initial_frame),
        retired_frame: None,
        queue_size: 0,
        queue_layout: SplitQueueLayout::new(8).ok_or("invalid internal queue layout")?,
        avail_index: 0,
        used_index: 0,
        mode: DisplayMode {
            scanout_id: 0,
            width: 0,
            height: 0,
        },
        layout: FramebufferLayout::new(0x1000, 1, 1, 1, 4, 1)
            .ok_or("invalid placeholder framebuffer")?,
        resource_created: false,
        backing_attached: false,
        scanout_set: false,
        failed: false,
        channel_state: ChannelState::Ready,
        outstanding: false,
        generation: SURFACE_GENERATION.load(Ordering::Relaxed),
        surface_handoff_pending: false,
        resource_id: RESOURCE_ID,
    };

    // Turn on memory decoding and bus mastering only after all capability
    // mappings and the owned DMA arenas are ready.
    let command = vdba_pci::read_u16(address, vdba_pci::PCI_REG_COMMAND);
    vdba_pci::write_u16(
        address,
        vdba_pci::PCI_REG_COMMAND,
        command | vdba_pci::PCI_CMD_MEMORY_SPACE | vdba_pci::PCI_CMD_BUS_MASTER,
    );
    gpu.reset_and_negotiate()?;
    gpu.configure_control_queue()?;
    gpu.mode = gpu.get_display_mode()?;
    let pixel_bytes = (gpu.mode.width as usize)
        .checked_mul(gpu.mode.height as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|n| *n <= 64 * 1024 * 1024)
        .ok_or("display mode exceeds 64 MiB resource limit")?;
    let new_frame =
        DmaBuffer::alloc_zeroed(pixel_bytes).map_err(|_| "framebuffer DMA allocation failed")?;
    let mut old_frame = core::mem::replace(&mut gpu.frame, ManuallyDrop::new(new_frame));
    unsafe {
        ManuallyDrop::drop(&mut old_frame);
    }
    gpu.layout = FramebufferLayout::new(
        gpu.frame.phys_addr().as_u64(),
        gpu.mode.width,
        gpu.mode.height,
        gpu.mode.width,
        gpu.frame.size() as u64,
        1,
    )
    .ok_or("VirtIO framebuffer layout rejected")?;
    gpu.create_resource()?;
    gpu.attach_backing(pixel_bytes)?;
    gpu.set_scanout()?;
    gpu.present_rect(Rect {
        x: 0,
        y: 0,
        width: gpu.mode.width,
        height: gpu.mode.height,
    })?;
    INIT_CYCLES.store(read_tsc().wrapping_sub(start_tsc), Ordering::Relaxed);

    gpu.generation = SURFACE_GENERATION.fetch_add(1, Ordering::Relaxed);
    let info = DisplaySurfaceInfo {
        layout: gpu.layout,
        mapped: gpu.frame.virt_ptr().cast::<u32>(),
        scanout_id: gpu.mode.scanout_id,
        generation: gpu.generation,
    };
    Ok((gpu, info))
}

impl VirtioGpu {
    fn enable_msix(&mut self) -> Result<(), &'static str> {
        if !crate::vdba::interrupts::lapic_is_initialized() {
            return Err("LAPIC is not initialized");
        }
        let cap = self.msix.ok_or("PCI MSI-X capability unavailable")?;
        let table = self
            .msix_table
            .as_ref()
            .ok_or("MSI-X table mapping unavailable")?;
        if cap.table_size == 0 || table.size() < 16 {
            return Err("MSI-X table has no usable vector");
        }

        // Keep MSI-X masked while all target state and queue metadata are set.
        let ctrl_offset = cap.offset + 2;
        let mut control = vdba_pci::read_u16(self.pci_address, ctrl_offset);
        control |= MSIX_ENABLE | MSIX_FUNCTION_MASK;
        vdba_pci::write_u16(self.pci_address, ctrl_offset, control);
        table.write32(MSI_TABLE_VECTOR_CONTROL, MSIX_VECTOR_MASKED);

        self.common
            .write16(COMMON_CONFIG_MSIX_VECTOR, VIRTIO_NO_VECTOR);
        self.common.write16(COMMON_QUEUE_SELECT, QUEUE_INDEX);
        self.common.write16(COMMON_QUEUE_MSIX_VECTOR, 0);
        if self.common.read16(COMMON_QUEUE_MSIX_VECTOR) != 0 {
            self.common
                .write16(COMMON_QUEUE_MSIX_VECTOR, VIRTIO_NO_VECTOR);
            vdba_pci::write_u16(self.pci_address, ctrl_offset, control & !MSIX_ENABLE);
            return Err("VirtIO device rejected control-queue MSI-X vector");
        }

        let apic_id = crate::vdba::interrupts::lapic_get_id();
        let msi_address = 0xFEE0_0000u32 | ((apic_id as u32) << 12);
        table.write32(MSI_TABLE_ADDR_LOW, msi_address);
        table.write32(MSI_TABLE_ADDR_HIGH, 0);
        table.write32(MSI_TABLE_DATA, GPU_IRQ_VECTOR as u32);

        // Publish handler-visible state before unmasking the device vector.
        unsafe {
            GPU_IRQ_ISR = Some(MmioRegion::new(
                self.isr.phys_addr(),
                self.isr.virt_addr(),
                self.isr.size(),
                self.isr.page_count(),
            ));
        }
        GPU_IRQ_QUEUE_VIRT.store(self.queue.virt_ptr() as u64, Ordering::Release);
        GPU_IRQ_USED_OFFSET.store(self.queue_layout.used_offset as u64, Ordering::Release);
        GPU_IRQ_QUEUE_SIZE.store(self.queue_size as u64, Ordering::Release);
        GPU_IRQ_EXPECTED_USED.store(self.used_index as u64, Ordering::Release);
        GPU_IRQ_COMPLETION.reset();
        let pci_command = vdba_pci::read_u16(self.pci_address, vdba_pci::PCI_REG_COMMAND);
        vdba_pci::write_u16(
            self.pci_address,
            vdba_pci::PCI_REG_COMMAND,
            pci_command | vdba_pci::PCI_CMD_INTERRUPT_DISABLE,
        );
        GPU_IRQ_MODE.store(true, Ordering::Release);
        table.write32(MSI_TABLE_VECTOR_CONTROL, 0);
        control &= !MSIX_FUNCTION_MASK;
        vdba_pci::write_u16(self.pci_address, ctrl_offset, control);
        if vdba_pci::read_u16(self.pci_address, ctrl_offset) & MSIX_ENABLE == 0 {
            GPU_IRQ_MODE.store(false, Ordering::Release);
            table.write32(MSI_TABLE_VECTOR_CONTROL, MSIX_VECTOR_MASKED);
            return Err("PCI MSI-X enable did not stick");
        }
        crate::serial_write(b"[G31] VirtIO-GPU MSI-X enabled vector=0x41 destination=");
        crate::serial_dec(apic_id as u64);
        crate::serial_write(b" queue=0\r\n");
        Ok(())
    }

    fn disable_msix(&mut self) -> Result<(), &'static str> {
        GPU_IRQ_MODE.store(false, Ordering::Release);
        let Some(cap) = self.msix else {
            return Ok(());
        };
        if let Some(table) = self.msix_table.as_ref() {
            table.write32(MSI_TABLE_VECTOR_CONTROL, MSIX_VECTOR_MASKED);
        }
        self.common.write16(COMMON_QUEUE_SELECT, QUEUE_INDEX);
        self.common
            .write16(COMMON_QUEUE_MSIX_VECTOR, VIRTIO_NO_VECTOR);
        let offset = cap.offset + 2;
        let control = vdba_pci::read_u16(self.pci_address, offset) & !MSIX_ENABLE;
        vdba_pci::write_u16(self.pci_address, offset, control);
        GPU_IRQ_WAITING_TID.store(0, Ordering::Release);
        GPU_IRQ_COMPLETION.reset();
        crate::serial_write(b"[G31] VirtIO-GPU MSI-X masked; bounded polling active\r\n");
        Ok(())
    }

    fn reset_and_negotiate(&mut self) -> Result<(), &'static str> {
        self.common.write8(COMMON_DEVICE_STATUS, 0);
        if !wait_status(&self.common, 0) {
            return Err("device reset did not complete");
        }
        self.common
            .write8(COMMON_DEVICE_STATUS, VIRTIO_STATUS_ACKNOWLEDGE);
        self.common.write8(
            COMMON_DEVICE_STATUS,
            VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER,
        );

        self.common.write32(COMMON_DEVICE_FEATURE_SELECT, 0);
        let low = self.common.read32(COMMON_DEVICE_FEATURE);
        self.common.write32(COMMON_DEVICE_FEATURE_SELECT, 1);
        let high = self.common.read32(COMMON_DEVICE_FEATURE);
        let offered = (low as u64) | ((high as u64) << 32);
        let required = (VIRTIO_F_VERSION_1 as u64) << 32;
        if !feature_set_supported(offered, required) {
            self.common
                .write8(COMMON_DEVICE_STATUS, VIRTIO_STATUS_FAILED);
            return Err("device does not offer VIRTIO_F_VERSION_1");
        }
        // No optional device feature is required for synchronous 2D control work.
        self.common.write32(COMMON_DRIVER_FEATURE_SELECT, 0);
        self.common.write32(COMMON_DRIVER_FEATURE, 0);
        self.common.write32(COMMON_DRIVER_FEATURE_SELECT, 1);
        self.common
            .write32(COMMON_DRIVER_FEATURE, VIRTIO_F_VERSION_1);
        self.common.write8(
            COMMON_DEVICE_STATUS,
            VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER | VIRTIO_STATUS_FEATURES_OK,
        );
        if self.common.read8(COMMON_DEVICE_STATUS) & VIRTIO_STATUS_FEATURES_OK == 0 {
            self.common
                .write8(COMMON_DEVICE_STATUS, VIRTIO_STATUS_FAILED);
            return Err("device rejected negotiated features");
        }
        Ok(())
    }

    fn configure_control_queue(&mut self) -> Result<(), &'static str> {
        self.common.write16(COMMON_QUEUE_SELECT, QUEUE_INDEX);
        if self.common.read16(COMMON_QUEUE_ENABLE) != 0 {
            return Err("control queue unexpectedly enabled");
        }
        let maximum = self.common.read16(COMMON_QUEUE_SIZE);
        if maximum < 2 {
            return Err("control queue has fewer than two descriptors");
        }
        let bounded = core::cmp::min(maximum, 8);
        self.queue_size = 1u16 << (15 - bounded.leading_zeros());
        if self.queue_size < 2 {
            return Err("no valid split queue size");
        }
        self.queue_layout = SplitQueueLayout::new(self.queue_size).ok_or("invalid queue layout")?;
        if self.queue_layout.total_size > COMMAND_OFFSET {
            return Err("split queue exceeds reserved DMA arena");
        }
        self.queue.zero();
        let queue_phys = self.queue.phys_addr().as_u64();
        self.common.write16(COMMON_QUEUE_SIZE, self.queue_size);
        self.common
            .write64(COMMON_QUEUE_DESC, queue_phys + QUEUE_DESCRIPTORS as u64);
        self.common
            .write64(COMMON_QUEUE_DRIVER, queue_phys + QUEUE_AVAIL as u64);
        self.common.write64(
            COMMON_QUEUE_DEVICE,
            queue_phys + self.queue_layout.used_offset as u64,
        );
        self.common.write16(COMMON_QUEUE_ENABLE, 1);
        if self.common.read16(COMMON_QUEUE_ENABLE) != 1 {
            return Err("device did not enable control queue");
        }
        let status = self.common.read8(COMMON_DEVICE_STATUS) | VIRTIO_STATUS_DRIVER_OK;
        self.common.write8(COMMON_DEVICE_STATUS, status);
        if self.common.read8(COMMON_DEVICE_STATUS) & VIRTIO_STATUS_FAILED != 0 {
            return Err("device entered FAILED state during queue setup");
        }
        Ok(())
    }

    fn get_display_mode(&mut self) -> Result<DisplayMode, &'static str> {
        let (response, received) = self.get_display_info_response()?;
        parse_display_info(&response[..received])
            .ok_or("no valid enabled VirtIO scanout in display-info response")
    }

    fn get_display_info_response(
        &mut self,
    ) -> Result<([u8; protocol::GPU_DISPLAY_INFO_LEN], usize), &'static str> {
        let mut request = [0u8; GPU_RESPONSE_HEADER_LEN];
        put_u32(&mut request, 0, GPU_CMD_GET_DISPLAY_INFO);
        let mut response = [0u8; protocol::GPU_DISPLAY_INFO_LEN];
        let received = self.submit(
            &request,
            GPU_RESP_OK_DISPLAY_INFO,
            protocol::GPU_DISPLAY_INFO_LEN,
            &mut response,
        )?;
        Ok((response, received))
    }

    fn current_surface(&self) -> DisplaySurfaceInfo {
        DisplaySurfaceInfo {
            layout: self.layout,
            mapped: self.frame.virt_ptr().cast::<u32>(),
            scanout_id: self.mode.scanout_id,
            generation: self.generation,
        }
    }

    fn refresh_configuration(&mut self) -> Result<ConfigurationRefresh, &'static str> {
        if self.config_length < 12 || self.config.size() < self.config_length {
            return Err("VirtIO-GPU device-config mapping is too short");
        }
        if self.surface_handoff_pending {
            return Ok(ConfigurationRefresh::Surface(self.current_surface()));
        }
        let events = self.config.read32(CONFIG_EVENTS_READ);
        let scanouts = self.config.read32(CONFIG_NUM_SCANOUTS);
        if events == 0 {
            return Ok(ConfigurationRefresh::NoEvent);
        }
        self.config.write32(CONFIG_EVENTS_CLEAR, events);
        if events & protocol::GPU_EVENT_DISPLAY == 0 {
            return Ok(ConfigurationRefresh::Unchanged);
        }

        let (response, received) = match self.get_display_info_response() {
            Ok(response) => response,
            Err(_) => {
                self.failed = true;
                crate::serial_write(b"[G2] display event has no enabled valid scanout\r\n");
                return Ok(ConfigurationRefresh::Disabled);
            }
        };
        let mode = match classify_display_change(events, scanouts, self.mode, &response[..received])
        {
            DisplayChange::NoEvent | DisplayChange::Unchanged => {
                return Ok(ConfigurationRefresh::Unchanged)
            }
            DisplayChange::Disabled => {
                self.failed = true;
                crate::serial_write(b"[G2] display event has invalid scanout configuration\r\n");
                return Ok(ConfigurationRefresh::Disabled);
            }
            DisplayChange::Reconfigure(mode) => mode,
        };

        match self.reconfigure(mode) {
            Ok(surface) => Ok(ConfigurationRefresh::Surface(surface)),
            Err(reason) => {
                self.failed = true;
                crate::serial_write(b"[G2] mode reconfiguration failed: ");
                crate::serial_write(reason.as_bytes());
                crate::serial_write(b"; using display fallback\r\n");
                Err(reason)
            }
        }
    }

    fn reconfigure(&mut self, mode: DisplayMode) -> Result<DisplaySurfaceInfo, &'static str> {
        if self.retired_frame.is_some() {
            return Err("previous surface handoff has not completed");
        }
        let pixel_bytes = (mode.width as usize)
            .checked_mul(mode.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|bytes| *bytes <= 64 * 1024 * 1024)
            .ok_or("display mode exceeds the 64 MiB surface limit")?;
        let new_frame = DmaBuffer::alloc_zeroed(pixel_bytes)
            .map_err(|_| "new mode framebuffer allocation failed")?;

        // Build the replacement while the current resource and backing remain
        // live. The device switches scanout only after create/attach succeed.
        let old_resource_id = self.resource_id;
        let next_resource_id = old_resource_id
            .checked_add(1)
            .filter(|id| *id != 0)
            .ok_or("VirtIO-GPU resource ID exhausted")?;
        let new_layout = FramebufferLayout::new(
            new_frame.phys_addr().as_u64(),
            mode.width,
            mode.height,
            mode.width,
            new_frame.size() as u64,
            1,
        )
        .ok_or("new mode framebuffer layout rejected")?;
        let old_created = self.resource_created;
        let old_attached = self.backing_attached;
        let old = core::mem::replace(&mut self.frame, ManuallyDrop::new(new_frame));
        self.retired_frame = Some(old);
        self.resource_id = next_resource_id;
        self.mode = mode;
        self.layout = new_layout;
        self.resource_created = false;
        self.backing_attached = false;
        self.scanout_set = false;
        self.create_resource()?;
        self.attach_backing(pixel_bytes)?;
        self.set_scanout()?;
        self.present_rect(Rect {
            x: 0,
            y: 0,
            width: mode.width,
            height: mode.height,
        })?;
        self.generation = SURFACE_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.surface_handoff_pending = true;
        self.failed = false;
        // New scanout is live and presented. Retire the old resource only
        // after that point; retain its frame until its device references end.
        self.retire_resource(old_resource_id, old_created, old_attached)?;
        Ok(self.current_surface())
    }

    fn retire_resource(
        &mut self,
        resource_id: u32,
        created: bool,
        attached: bool,
    ) -> Result<(), &'static str> {
        if attached {
            let mut request = [0u8; 32];
            put_u32(&mut request, 0, GPU_CMD_RESOURCE_DETACH_BACKING);
            put_u32(&mut request, 24, resource_id);
            let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
            self.submit(
                &request,
                GPU_RESP_OK_NODATA,
                GPU_RESPONSE_HEADER_LEN,
                &mut response,
            )?;
        }
        if created {
            let mut request = [0u8; 28];
            put_u32(&mut request, 0, GPU_CMD_RESOURCE_UNREF);
            put_u32(&mut request, 24, resource_id);
            let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
            self.submit(
                &request,
                GPU_RESP_OK_NODATA,
                GPU_RESPONSE_HEADER_LEN,
                &mut response,
            )?;
        }
        Ok(())
    }

    fn create_resource(&mut self) -> Result<(), &'static str> {
        let mut request = [0u8; 40];
        put_u32(&mut request, 0, GPU_CMD_RESOURCE_CREATE_2D);
        put_u32(&mut request, 24, self.resource_id);
        put_u32(&mut request, 28, GPU_FORMAT_B8G8R8X8_UNORM);
        put_u32(&mut request, 32, self.mode.width);
        put_u32(&mut request, 36, self.mode.height);
        let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
        self.submit(
            &request,
            GPU_RESP_OK_NODATA,
            GPU_RESPONSE_HEADER_LEN,
            &mut response,
        )?;
        self.resource_created = true;
        Ok(())
    }

    fn attach_backing(&mut self, pixel_bytes: usize) -> Result<(), &'static str> {
        let bytes =
            u32::try_from(pixel_bytes).map_err(|_| "framebuffer backing exceeds protocol size")?;
        let mut request = [0u8; 48];
        put_u32(&mut request, 0, GPU_CMD_RESOURCE_ATTACH_BACKING);
        put_u32(&mut request, 24, self.resource_id);
        put_u32(&mut request, 28, 1);
        put_u64(&mut request, 32, self.frame.phys_addr().as_u64());
        put_u32(&mut request, 40, bytes);
        let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
        self.submit(
            &request,
            GPU_RESP_OK_NODATA,
            GPU_RESPONSE_HEADER_LEN,
            &mut response,
        )?;
        self.backing_attached = true;
        Ok(())
    }

    fn set_scanout(&mut self) -> Result<(), &'static str> {
        let mut request = [0u8; 48];
        put_u32(&mut request, 0, GPU_CMD_SET_SCANOUT);
        put_u32(&mut request, 24, 0);
        put_u32(&mut request, 28, 0);
        put_u32(&mut request, 32, self.mode.width);
        put_u32(&mut request, 36, self.mode.height);
        put_u32(&mut request, 40, self.mode.scanout_id);
        put_u32(&mut request, 44, self.resource_id);
        let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
        self.submit(
            &request,
            GPU_RESP_OK_NODATA,
            GPU_RESPONSE_HEADER_LEN,
            &mut response,
        )?;
        self.scanout_set = true;
        Ok(())
    }

    fn present_rect(&mut self, rect: Rect) -> Result<(), &'static str> {
        if self.failed {
            return Err("VirtIO-GPU presentation disabled after an earlier failure");
        }
        let rect = rect
            .validate(self.mode.width, self.mode.height)
            .ok_or("dirty rectangle outside active scanout")?;
        let start_tsc = read_tsc();
        compiler_fence(Ordering::Release);
        fence(Ordering::Release);

        let mut transfer = [0u8; 56];
        put_u32(&mut transfer, 0, GPU_CMD_TRANSFER_TO_HOST_2D);
        encode_rect(&mut transfer, 24, rect);
        let row_offset = (rect.y as u64)
            .checked_mul(self.mode.width as u64)
            .and_then(|n| n.checked_mul(4))
            .ok_or("transfer offset overflow")?;
        let column_offset = (rect.x as u64)
            .checked_mul(4)
            .ok_or("transfer offset overflow")?;
        put_u64(
            &mut transfer,
            40,
            row_offset
                .checked_add(column_offset)
                .ok_or("transfer offset overflow")?,
        );
        put_u32(&mut transfer, 48, self.resource_id);
        let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
        self.submit(
            &transfer,
            GPU_RESP_OK_NODATA,
            GPU_RESPONSE_HEADER_LEN,
            &mut response,
        )?;

        let mut flush = [0u8; 48];
        put_u32(&mut flush, 0, GPU_CMD_RESOURCE_FLUSH);
        encode_rect(&mut flush, 24, rect);
        put_u32(&mut flush, 40, self.resource_id);
        self.submit(
            &flush,
            GPU_RESP_OK_NODATA,
            GPU_RESPONSE_HEADER_LEN,
            &mut response,
        )?;
        let elapsed = read_tsc().wrapping_sub(start_tsc);
        if rect.x == 0
            && rect.y == 0
            && rect.width == self.mode.width
            && rect.height == self.mode.height
        {
            FULL_PRESENT_CYCLES.store(elapsed, Ordering::Relaxed);
        } else {
            DIRTY_PRESENT_CYCLES.fetch_add(elapsed, Ordering::Relaxed);
            DIRTY_PRESENT_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn submit(
        &mut self,
        request: &[u8],
        expected_response: u32,
        minimum_response_len: usize,
        response: &mut [u8],
    ) -> Result<usize, &'static str> {
        let mut state = self.channel_state;
        let result = checked_command(
            self,
            &mut state,
            request,
            response,
            expected_response,
            minimum_response_len,
            QUEUE_POLL_LIMIT as u32,
        );
        self.channel_state = state;
        if result.is_err() {
            self.failed = true;
        }
        result.map_err(command_error_text)
    }

    fn rollback_resource(&mut self) {
        if self.scanout_set {
            let mut request = [0u8; 48];
            put_u32(&mut request, 0, GPU_CMD_SET_SCANOUT);
            put_u32(&mut request, 40, self.mode.scanout_id);
            put_u32(&mut request, 44, 0);
            let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
            let _ = self.submit(
                &request,
                GPU_RESP_OK_NODATA,
                GPU_RESPONSE_HEADER_LEN,
                &mut response,
            );
            self.scanout_set = false;
        }
        if self.backing_attached {
            let mut request = [0u8; 32];
            put_u32(&mut request, 0, GPU_CMD_RESOURCE_DETACH_BACKING);
            put_u32(&mut request, 24, self.resource_id);
            let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
            let _ = self.submit(
                &request,
                GPU_RESP_OK_NODATA,
                GPU_RESPONSE_HEADER_LEN,
                &mut response,
            );
            self.backing_attached = false;
        }
        if self.resource_created {
            let mut request = [0u8; 28];
            put_u32(&mut request, 0, GPU_CMD_RESOURCE_UNREF);
            put_u32(&mut request, 24, self.resource_id);
            let mut response = [0u8; GPU_RESPONSE_HEADER_LEN];
            let _ = self.submit(
                &request,
                GPU_RESP_OK_NODATA,
                GPU_RESPONSE_HEADER_LEN,
                &mut response,
            );
            self.resource_created = false;
        }
    }
}

impl ControlTransport for VirtioGpu {
    fn submit_raw(
        &mut self,
        request: &[u8],
        response: &mut [u8],
        poll_budget: u32,
    ) -> Result<usize, TransportFault> {
        if request.is_empty()
            || request.len() > COMMAND_CAPACITY
            || response.len() < 4
            || response.len() > MAX_CONTROL_BYTES
            || poll_budget == 0
        {
            return Err(TransportFault::MalformedCompletion);
        }
        if self.queue_size < 2
            || self.common.read8(COMMON_DEVICE_STATUS) & VIRTIO_STATUS_DRIVER_OK == 0
        {
            return Err(TransportFault::DeviceFailed);
        }
        if self.outstanding {
            return Err(TransportFault::DeviceFailed);
        }
        let notify_offset = self.common.read16(COMMON_QUEUE_NOTIFY_OFF) as usize;
        let notify_byte_offset = notify_offset
            .checked_mul(self.notify_multiplier as usize)
            .ok_or(TransportFault::MalformedCompletion)?;
        let notify_end = notify_byte_offset
            .checked_add(2)
            .ok_or(TransportFault::MalformedCompletion)?;
        if notify_end > self.notify_length || notify_end > self.notify.size() {
            return Err(TransportFault::DeviceFailed);
        }

        unsafe {
            let base = self.queue.virt_ptr();
            ptr::write_bytes(base.add(COMMAND_OFFSET), 0, COMMAND_CAPACITY);
            ptr::write_bytes(base.add(RESPONSE_OFFSET), 0, COMMAND_CAPACITY);
            ptr::copy_nonoverlapping(request.as_ptr(), base.add(COMMAND_OFFSET), request.len());
            write_descriptor(
                base,
                0,
                self.queue.phys_addr().as_u64() + COMMAND_OFFSET as u64,
                request.len() as u32,
                DESC_F_NEXT,
                1,
            );
            write_descriptor(
                base,
                1,
                self.queue.phys_addr().as_u64() + RESPONSE_OFFSET as u64,
                COMMAND_CAPACITY as u32,
                DESC_F_WRITE,
                0,
            );
            let avail_slot =
                QUEUE_AVAIL + 4 + (self.avail_index as usize % self.queue_size as usize) * 2;
            ptr::write_volatile(base.add(avail_slot).cast::<u16>(), 0);
            compiler_fence(Ordering::Release);
            fence(Ordering::Release);
            self.outstanding = true;
            self.avail_index = self.avail_index.wrapping_add(1);
            ptr::write_volatile(base.add(QUEUE_AVAIL + 2).cast::<u16>(), self.avail_index);
        }

        let mut irq_wait = None;
        if GPU_IRQ_MODE.load(Ordering::Acquire) && crate::vcl::is_initialized() {
            let flags: u64;
            unsafe {
                core::arch::asm!("pushfq", "pop {}", "cli", out(reg) flags, options(nomem));
            }
            if flags & (1 << 9) != 0 {
                let generation = GPU_IRQ_GENERATION
                    .fetch_add(1, Ordering::AcqRel)
                    .wrapping_add(1);
                GPU_IRQ_EXPECTED_USED.store(self.used_index as u64, Ordering::Release);
                GPU_IRQ_COMPLETION.arm(generation);
                let tid = crate::vcl::thread::get_current_tid().as_u64();
                GPU_IRQ_WAITING_TID.store(tid, Ordering::Release);
                irq_wait = Some((generation, flags, tid));
            }
        }

        fence(Ordering::Release);
        self.notify.write16(notify_byte_offset, QUEUE_INDEX);
        let base = self.queue.virt_ptr();
        let used_idx_ptr = unsafe { base.add(self.queue_layout.used_offset + 2).cast::<u16>() };
        let mut irq_completed = false;
        if let Some((generation, flags, tid)) = irq_wait {
            if !GPU_IRQ_COMPLETION.is_complete(generation) {
                crate::vcl::scheduler::sleep_current(GPU_IRQ_WAIT_TICKS);
            }
            let _ =
                GPU_IRQ_WAITING_TID.compare_exchange(tid, 0, Ordering::AcqRel, Ordering::Acquire);
            if flags & (1 << 9) != 0 {
                unsafe {
                    core::arch::asm!("sti", options(nostack, preserves_flags));
                }
            }
            irq_completed = GPU_IRQ_COMPLETION.cancel(generation);
            if irq_completed {
                GPU_IRQ_WAITER_RESUMES.fetch_add(1, Ordering::Relaxed);
            } else {
                let _ = GPU_IRQ_GENERATION.compare_exchange(
                    generation,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        }
        let mut completed_index = None;
        if irq_completed {
            fence(Ordering::Acquire);
            let observed = unsafe { ptr::read_volatile(used_idx_ptr) };
            completed_index = Some(observed);
        } else {
            // Lost/unavailable interrupt fallback remains bounded. This path
            // is also used when the command runs before scheduler/STI startup.
            for _ in 0..poll_budget {
                fence(Ordering::Acquire);
                let observed = unsafe { ptr::read_volatile(used_idx_ptr) };
                if observed != self.used_index {
                    completed_index = Some(observed);
                    break;
                }
                core::hint::spin_loop();
            }
        }
        let observed = match completed_index {
            Some(index) => index,
            None => {
                GPU_TIMEOUT_COUNT.fetch_add(1, Ordering::Relaxed);
                return Err(TransportFault::Timeout);
            }
        };
        fence(Ordering::Acquire);
        let elem_slot = self.queue_layout.used_offset
            + 4
            + (self.used_index as usize % self.queue_size as usize) * 8;
        let (head, response_len) = unsafe {
            (
                ptr::read_volatile(base.add(elem_slot).cast::<u32>()),
                ptr::read_volatile(base.add(elem_slot + 4).cast::<u32>()),
            )
        };
        if !validate_used_completion(
            self.used_index,
            observed,
            head,
            response_len,
            self.queue_size,
            COMMAND_CAPACITY as u32,
        ) {
            return Err(TransportFault::MalformedCompletion);
        }
        if irq_completed {
            // The interrupt handler validated this used-ring entry and signaled
            // the waiting task; no polling loop serviced its completion.
        } else {
            GPU_POLL_COMPLETION_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        self.used_index = observed;
        self.outstanding = false;
        if response_len as usize > response.len() {
            return Err(TransportFault::MalformedCompletion);
        }
        unsafe {
            ptr::copy_nonoverlapping(
                base.add(RESPONSE_OFFSET),
                response.as_mut_ptr(),
                response_len as usize,
            );
        }
        Ok(response_len as usize)
    }

    fn reset(&mut self, _poll_budget: u32) -> ResetResult {
        GPU_IRQ_MODE.store(false, Ordering::Release);
        GPU_IRQ_COMPLETION.reset();
        GPU_IRQ_GENERATION.fetch_add(1, Ordering::AcqRel);
        GPU_IRQ_WAITING_TID.store(0, Ordering::Release);
        GPU_IRQ_QUEUE_VIRT.store(0, Ordering::Release);
        GPU_IRQ_QUEUE_SIZE.store(0, Ordering::Release);
        GPU_IRQ_USED_OFFSET.store(0, Ordering::Release);
        GPU_RESET_COUNT.fetch_add(1, Ordering::Relaxed);
        if let Some(cap) = self.msix {
            if let Some(table) = self.msix_table.as_ref() {
                table.write32(MSI_TABLE_VECTOR_CONTROL, MSIX_VECTOR_MASKED);
            }
            let offset = cap.offset + 2;
            let control = vdba_pci::read_u16(self.pci_address, offset) & !MSIX_ENABLE;
            vdba_pci::write_u16(self.pci_address, offset, control);
        }
        self.common.write8(COMMON_DEVICE_STATUS, 0);
        if !wait_status(&self.common, 0) {
            return ResetResult::TimedOut;
        }
        // Reset acknowledgement ends every device-visible queue/resource use.
        self.queue.zero();
        self.avail_index = 0;
        self.used_index = 0;
        self.outstanding = false;
        self.resource_created = false;
        self.backing_attached = false;
        self.scanout_set = false;
        ResetResult::Quiesced
    }
}

impl Drop for VirtioGpu {
    fn drop(&mut self) {
        let _ = self.disable_msix();
        if self.common.size() > COMMON_DEVICE_STATUS {
            if !self.failed
                && !self.outstanding
                && self.common.read8(COMMON_DEVICE_STATUS) & VIRTIO_STATUS_DRIVER_OK != 0
            {
                self.rollback_resource();
            }
            self.common.write8(COMMON_DEVICE_STATUS, 0);
            if wait_status(&self.common, 0) {
                unsafe {
                    ManuallyDrop::drop(&mut self.queue);
                    ManuallyDrop::drop(&mut self.frame);
                    if let Some(mut old) = self.retired_frame.take() {
                        ManuallyDrop::drop(&mut old);
                    }
                }
            } else {
                // A non-acknowledging reset cannot prove DMA has stopped. Leak
                // the pinned pages instead of returning them to the allocator.
                crate::serial_write(b"[G1] reset timeout; leaking pinned DMA pages for safety\r\n");
            }
        }
    }
}

fn command_error_text(error: CommandError) -> &'static str {
    match error {
        CommandError::InvalidBuffer => "invalid bounded VirtIO-GPU command buffer",
        CommandError::QueueFull => "VirtIO-GPU control queue has no free descriptor chain",
        CommandError::TimeoutQuiesced => {
            "VirtIO-GPU command timed out; device reset and DMA quiesced"
        }
        CommandError::TimeoutQuarantined => {
            "VirtIO-GPU command timed out; reset unconfirmed, DMA quarantined"
        }
        CommandError::StaleCompletionQuiesced => "stale VirtIO-GPU completion; device reset",
        CommandError::StaleCompletionQuarantined => {
            "stale VirtIO-GPU completion; reset unconfirmed, DMA quarantined"
        }
        CommandError::MalformedCompletionQuiesced => {
            "malformed VirtIO-GPU completion; device reset"
        }
        CommandError::MalformedCompletionQuarantined => {
            "malformed VirtIO-GPU completion; reset unconfirmed, DMA quarantined"
        }
        CommandError::DeviceFailureQuiesced => "VirtIO-GPU device failed; reset and DMA quiesced",
        CommandError::DeviceFailureQuarantined => {
            "VirtIO-GPU device failed; reset unconfirmed, DMA quarantined"
        }
        CommandError::ShortResponse => "truncated VirtIO-GPU response",
        CommandError::OversizedResponse => "VirtIO-GPU response exceeds bounded response buffer",
        CommandError::UnexpectedResponse(_) => "unexpected VirtIO-GPU response type",
        CommandError::DeviceResponse(response) => response_error(response),
        CommandError::ChannelUnavailable => "VirtIO-GPU command channel is disabled",
    }
}

fn present_dirty(rect: Rect) -> bool {
    if GPU_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return false;
    }
    let (result, failed_now) = unsafe {
        match ACTIVE_GPU.as_mut() {
            Some(gpu) if gpu.failed => {
                let _ = crate::graphics::present_to_fallback(
                    gpu.layout,
                    gpu.frame.virt_ptr().cast::<u32>().cast_const(),
                    rect,
                );
                (true, false)
            }
            Some(gpu) => match gpu.present_rect(rect) {
                Ok(()) => (true, false),
                Err(_) => {
                    gpu.failed = true;
                    let _ = crate::graphics::present_to_fallback(
                        gpu.layout,
                        gpu.frame.virt_ptr().cast::<u32>().cast_const(),
                        rect,
                    );
                    (true, true)
                }
            },
            None => (false, false),
        }
    };
    GPU_BUSY.store(false, Ordering::Release);
    if failed_now {
        GPU_FALLBACK_REQUESTED.store(true, Ordering::Release);
        crate::serial_write(
            b"[G1] device presentation failed; copied to GOP fallback when available\r\n",
        );
    }
    if result
        && DIRTY_PRESENT_COUNT.load(Ordering::Relaxed) >= 32
        && !DIRTY_METRIC_REPORTED.swap(true, Ordering::AcqRel)
    {
        let count = DIRTY_PRESENT_COUNT.load(Ordering::Relaxed);
        let cycles = DIRTY_PRESENT_CYCLES.load(Ordering::Relaxed);
        crate::serial_write(b"[G1-METRIC] dirty_updates=");
        crate::serial_dec(count);
        crate::serial_write(b" avg_transfer_tsc=");
        crate::serial_dec(cycles / count.max(1));
        crate::serial_write(b"\r\n");
    }
    if !result {
        crate::serial_write(b"[G1] bounded VirtIO-GPU dirty presentation failed\r\n");
    }
    result
}

fn read_virtio_capabilities(
    address: PciAddress,
) -> Result<
    (
        Option<VirtioPciCapability>,
        Option<VirtioPciCapability>,
        Option<VirtioPciCapability>,
        Option<VirtioPciCapability>,
    ),
    &'static str,
> {
    if vdba_pci::read_u16(address, vdba_pci::PCI_REG_STATUS) & vdba_pci::PCI_STATUS_CAP_LIST == 0 {
        return Err("PCI function has no capabilities list");
    }
    let mut offset = vdba_pci::read_u8(address, vdba_pci::PCI_REG_CAPABILITIES_PTR) & 0xFC;
    let mut visited = [false; 64];
    let mut common = None;
    let mut notify = None;
    let mut config = None;
    let mut isr = None;
    for _ in 0..48 {
        if !(0x40..=0xFC).contains(&offset) {
            break;
        }
        let slot = (offset as usize) / 4;
        if visited[slot] {
            return Err("cyclic PCI capability list");
        }
        visited[slot] = true;
        let id = vdba_pci::read_u8(address, offset);
        let next = vdba_pci::read_u8(address, offset + 1) & 0xFC;
        if id == PCI_CAP_VENDOR {
            let cap_len = vdba_pci::read_u8(address, offset + 2);
            let cap_type = vdba_pci::read_u8(address, offset + 3);
            if cap_len < 16 || (offset as u16 + cap_len as u16) > 256 {
                return Err("truncated VirtIO PCI vendor capability");
            }
            let bar = vdba_pci::read_u8(address, offset + 4);
            let region_offset = vdba_pci::read_u32(address, offset + 8);
            let region_length = vdba_pci::read_u32(address, offset + 12);
            let multiplier = if cap_type == VIRTIO_PCI_CAP_NOTIFY_CFG {
                if cap_len < 20 {
                    return Err("short VirtIO notify capability");
                }
                vdba_pci::read_u32(address, offset + 16)
            } else {
                0
            };
            let cap = VirtioPciCapability {
                bar,
                offset: region_offset,
                length: region_length,
                notify_multiplier: multiplier,
            };
            match cap_type {
                VIRTIO_PCI_CAP_COMMON_CFG => common = Some(cap),
                VIRTIO_PCI_CAP_NOTIFY_CFG => notify = Some(cap),
                VIRTIO_PCI_CAP_ISR_CFG => isr = Some(cap),
                VIRTIO_PCI_CAP_DEVICE_CFG => config = Some(cap),
                _ => {}
            }
        }
        if next == 0 {
            break;
        }
        offset = next;
    }
    Ok((common, notify, config, isr))
}

fn find_msix_capability(address: PciAddress) -> Option<MsixCapability> {
    let status = vdba_pci::read_u16(address, vdba_pci::PCI_REG_STATUS);
    let (caps, count) = vdba_pci::read_capabilities(address, status);
    caps[..count].iter().flatten().find_map(|cap| match *cap {
        vdba_pci::PciCapability::Msix {
            offset,
            table_size,
            table_bir,
            table_offset,
            ..
        } => Some(MsixCapability {
            offset,
            table_size,
            table_bir,
            table_offset,
        }),
        _ => None,
    })
}

fn map_bar_range(
    bars: &[Option<PciBar>; 6],
    bir: u8,
    offset: u64,
    length: usize,
) -> Result<MmioRegion, &'static str> {
    let bar = bars
        .get(bir as usize)
        .and_then(|bar| *bar)
        .ok_or("MSI-X table references an absent BAR")?;
    let (base, size) = match bar {
        PciBar::Memory32 { base, size, .. } => (base as u64, size as u64),
        PciBar::Memory64 { base, size, .. } => (base, size),
        PciBar::Io { .. } => return Err("MSI-X table BAR is not memory mapped"),
    };
    let end = offset
        .checked_add(length as u64)
        .ok_or("MSI-X table range overflow")?;
    let physical = base
        .checked_add(offset)
        .ok_or("MSI-X table address overflow")?;
    if base == 0
        || length == 0
        || end > size
        || physical
            .checked_add(length as u64)
            .is_none_or(|x| x > (1u64 << 52))
    {
        return Err("MSI-X table range outside validated BAR");
    }
    let flags = if crate::nx_active() {
        paging::PageTableFlags::NO_EXECUTE
    } else {
        paging::PageTableFlags::empty()
    };
    paging::map_mmio(PhysAddr(physical), length, flags)
        .map_err(|_| "MSI-X table MMIO mapping failed")
}

fn map_capability(
    bars: &[Option<PciBar>; 6],
    capability: VirtioPciCapability,
) -> Result<MmioRegion, &'static str> {
    let bar = bars
        .get(capability.bar as usize)
        .and_then(|b| *b)
        .ok_or("VirtIO capability references absent BAR")?;
    let (base, bar_size) = match bar {
        PciBar::Memory32 { base, size, .. } => (base as u64, size as u64),
        PciBar::Memory64 { base, size, .. } => (base, size),
        PciBar::Io { .. } => return Err("legacy I/O BAR transport is unsupported"),
    };
    let end = (capability.offset as u64)
        .checked_add(capability.length as u64)
        .ok_or("VirtIO BAR range overflow")?;
    let physical = base
        .checked_add(capability.offset as u64)
        .ok_or("VirtIO BAR address overflow")?;
    if base == 0
        || bar_size == 0
        || end > bar_size
        || physical
            .checked_add(capability.length as u64)
            .is_none_or(|e| e > (1u64 << 52))
    {
        return Err("VirtIO capability range outside validated MMIO BAR");
    }
    let mmio_flags = if crate::nx_active() {
        paging::PageTableFlags::NO_EXECUTE
    } else {
        paging::PageTableFlags::empty()
    };
    paging::map_mmio(PhysAddr(physical), capability.length as usize, mmio_flags)
        .map_err(|_| "VirtIO MMIO capability mapping failed")
}

fn wait_status(common: &MmioRegion, expected: u8) -> bool {
    for _ in 0..100_000 {
        if common.read8(COMMON_DEVICE_STATUS) == expected {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn response_error(response: u32) -> &'static str {
    match response {
        0x1200 => "VirtIO-GPU response: unspecified device error",
        0x1201 => "VirtIO-GPU response: out of memory",
        0x1202 => "VirtIO-GPU response: invalid scanout ID",
        0x1203 => "VirtIO-GPU response: invalid resource ID",
        0x1204 => "VirtIO-GPU response: invalid context ID",
        0x1205 => "VirtIO-GPU response: invalid parameter",
        _ => "VirtIO-GPU response type mismatch",
    }
}

#[inline]
fn read_tsc() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!("lfence", "rdtsc", out("eax") low, out("edx") high, options(nomem, nostack));
    }
    ((high as u64) << 32) | low as u64
}

unsafe fn write_descriptor(
    base: *mut u8,
    index: usize,
    address: u64,
    length: u32,
    flags: u16,
    next: u16,
) {
    let desc = base.add(QUEUE_DESCRIPTORS + index * 16);
    ptr::write(desc.cast::<u64>(), address);
    ptr::write(desc.add(8).cast::<u32>(), length);
    ptr::write(desc.add(12).cast::<u16>(), flags);
    ptr::write(desc.add(14).cast::<u16>(), next);
}

fn put_u32(out: &mut [u8], offset: usize, value: u32) {
    out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn encode_rect(out: &mut [u8], offset: usize, rect: Rect) {
    put_u32(out, offset, rect.x);
    put_u32(out, offset + 4, rect.y);
    put_u32(out, offset + 8, rect.width);
    put_u32(out, offset + 12, rect.height);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_wire_layout_sizes_are_expected() {
        assert_eq!(GPU_RESPONSE_HEADER_LEN, 24);
        assert_eq!(COMMAND_CAPACITY, 512);
        let layout = SplitQueueLayout::new(8).unwrap();
        assert!(layout.total_size <= COMMAND_OFFSET);
    }
}
