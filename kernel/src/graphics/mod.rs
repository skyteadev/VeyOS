//! Small software framebuffer renderer.  Hardware access is isolated in
//! `FramebufferSurface`; raster operations can also be tested against memory.

mod raster;
pub mod virtio;

pub use raster::{Canvas, Color, FramebufferLayout, PixelFormat};

use alloc::vec::Vec;
use core::ptr::{self, NonNull};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use virtio::protocol::Rect as PresentRect;

type PresentHook = fn(PresentRect) -> bool;
static PRESENT_HOOK: AtomicUsize = AtomicUsize::new(0);
static PRESENT_WIDTH: AtomicU32 = AtomicU32::new(0);
static PRESENT_HEIGHT: AtomicU32 = AtomicU32::new(0);
static PRESENT_PENDING_LOCK: AtomicBool = AtomicBool::new(false);
static PRESENT_PENDING_FULL: AtomicBool = AtomicBool::new(false);
static mut PRESENT_PENDING_RECT: Option<PresentRect> = None;
static mut FALLBACK_SURFACE: Option<(FramebufferLayout, usize)> = None;

/// Install a backend presentation callback. The callback runs after the console
/// lock has been released and interrupts have been restored.
pub fn set_present_hook(hook: Option<PresentHook>, width: u32, height: u32) {
    PRESENT_WIDTH.store(width, Ordering::Relaxed);
    PRESENT_HEIGHT.store(height, Ordering::Relaxed);
    PRESENT_HOOK.store(hook.map_or(0, |f| f as usize), Ordering::Release);
}

pub fn set_fallback_surface(layout: FramebufferLayout, mapped: *mut u32) {
    unsafe {
        FALLBACK_SURFACE = Some((layout, mapped as usize));
    }
}

/// Copy a failed external display update into the previously activated GOP
/// surface, converting RGB/BGR byte order. Returns false when no GOP fallback
/// was available (the BIOS VGA text fallback remains independently active).
///
/// # Safety
/// `source` must be readable for every pixel addressed by `source_layout` and
/// `rect`. The registered fallback surface must remain mapped and writable for
/// the destination pixels covered by `rect` for the duration of this call.
pub unsafe fn present_to_fallback(
    source_layout: FramebufferLayout,
    source: *const u32,
    rect: PresentRect,
) -> bool {
    let Some((destination_layout, destination)) = (unsafe { FALLBACK_SURFACE }) else {
        return false;
    };
    let Some(rect) = rect.validate(
        source_layout.width.min(destination_layout.width) as u32,
        source_layout.height.min(destination_layout.height) as u32,
    ) else {
        return false;
    };
    if source.is_null() || destination == 0 {
        return false;
    }
    for y in rect.y as usize..(rect.y + rect.height) as usize {
        for x in rect.x as usize..(rect.x + rect.width) as usize {
            let Some(src_index) = y
                .checked_mul(source_layout.stride)
                .and_then(|v| v.checked_add(x))
            else {
                return false;
            };
            let Some(dst_index) = y
                .checked_mul(destination_layout.stride)
                .and_then(|v| v.checked_add(x))
            else {
                return false;
            };
            let pixel = unsafe { ptr::read_volatile(source.add(src_index)) };
            let color = source_layout.format.unpack(pixel);
            let packed = destination_layout.format.pack(color);
            unsafe {
                ptr::write_volatile((destination as *mut u32).add(dst_index), packed);
            }
        }
    }
    true
}

fn queue_present(rect: PresentRect) {
    let width = PRESENT_WIDTH.load(Ordering::Relaxed);
    let height = PRESENT_HEIGHT.load(Ordering::Relaxed);
    let Some(rect) = rect.validate(width, height) else {
        return;
    };
    if PRESENT_PENDING_LOCK
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        PRESENT_PENDING_FULL.store(true, Ordering::Release);
        return;
    }
    unsafe {
        PRESENT_PENDING_RECT = Some(match PRESENT_PENDING_RECT {
            Some(old) => old.merge_dirty(rect, width, height).unwrap_or(PresentRect {
                x: 0,
                y: 0,
                width,
                height,
            }),
            None => rect,
        });
    }
    PRESENT_PENDING_LOCK.store(false, Ordering::Release);
}

/// Drain deferred display work without holding the console's state lock.
/// A false callback result requeues the rectangle for a later console update.
pub fn flush_pending() {
    let flags: u64;
    unsafe {
        core::arch::asm!("pushfq", "pop {}", out(reg) flags, options(nomem, preserves_flags));
    }
    if flags & 0x200 == 0 {
        return;
    }
    let raw = PRESENT_HOOK.load(Ordering::Acquire);
    if raw == 0
        || PRESENT_PENDING_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let full = PRESENT_PENDING_FULL.swap(false, Ordering::AcqRel);
    let pending = unsafe { PRESENT_PENDING_RECT.take() };
    PRESENT_PENDING_LOCK.store(false, Ordering::Release);
    let rect = if full {
        PresentRect {
            x: 0,
            y: 0,
            width: PRESENT_WIDTH.load(Ordering::Relaxed),
            height: PRESENT_HEIGHT.load(Ordering::Relaxed),
        }
    } else if let Some(rect) = pending {
        rect
    } else {
        return;
    };
    let hook: PresentHook = unsafe { core::mem::transmute(raw) };
    if !hook(rect) {
        queue_present(rect);
    }
}

#[derive(Clone, Copy)]
struct DirtyRect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

/// A checked framebuffer mapping with an optional heap-backed shadow buffer.
pub struct FramebufferSurface {
    layout: FramebufferLayout,
    mapped: NonNull<u32>,
    shadow: Option<Vec<u32>>,
    dirty: Option<DirtyRect>,
}

static mut SURFACE_TEST_PIXELS: [u32; 18] = [0xdead_beef; 18];

/// Test both queued presentation and immediate volatile output on RAM buffers.
pub fn run_selftests() {
    let layout =
        FramebufferLayout::new(0x1000, 4, 3, 6, 72, 0).expect("GFX test layout validation failed");
    let test_ptr = core::ptr::addr_of_mut!(SURFACE_TEST_PIXELS).cast::<u32>();
    for index in 0..18 {
        unsafe { core::ptr::write(test_ptr.add(index), 0xEFEF_EFEF) };
    }

    let mut buffered = unsafe {
        FramebufferSurface::from_mapped(layout, test_ptr, true)
            .expect("GFX test shadow surface construction failed")
    };
    assert!(buffered.is_buffered());
    assert!(buffered.set_pixel(3, 2, Color::rgb(1, 2, 3)));
    assert!(!buffered.set_pixel(4, 2, Color::rgb(9, 9, 9)));
    assert_eq!(unsafe { core::ptr::read(test_ptr.add(15)) }, 0xEFEF_EFEF);
    buffered.present();
    assert_eq!(unsafe { core::ptr::read(test_ptr.add(15)) }, 0x0003_0201);
    assert_eq!(unsafe { core::ptr::read(test_ptr.add(17)) }, 0xEFEF_EFEF);
    drop(buffered);

    let mut direct = unsafe {
        FramebufferSurface::from_mapped(layout, test_ptr, false)
            .expect("GFX test direct surface construction failed")
    };
    assert!(!direct.is_buffered());
    assert!(direct.set_pixel(0, 0, Color::rgb(0x12, 0x34, 0x56)));
    assert_eq!(unsafe { core::ptr::read_volatile(test_ptr) }, 0x0056_3412);
    assert!(!direct.set_pixel(4, 0, Color::rgb(0, 0, 0)));
    direct.set_pixel(0, 1, Color::rgb(255, 0, 0));
    direct.set_pixel(0, 2, Color::rgb(0, 255, 0));
    direct.scroll_region_up(1, 3, 1, Color::rgb(0, 0, 0));
    assert_eq!(direct.get_pixel(0, 0), Some(Color::rgb(0x12, 0x34, 0x56)));
    assert_eq!(direct.get_pixel(0, 1), Some(Color::rgb(0, 255, 0)));
    assert_eq!(direct.get_pixel(0, 2), Some(Color::rgb(0, 0, 0)));
    drop(direct);
    crate::serial_write(b"[GFX-TEST] pitch/clipping/shadow/direct/viewport-scroll PASS\r\n");
}

impl FramebufferSurface {
    /// `mapped` must point at `layout.byte_len` writable framebuffer bytes.
    pub unsafe fn from_mapped(
        layout: FramebufferLayout,
        mapped: *mut u32,
        use_shadow: bool,
    ) -> Option<Self> {
        let mapped = NonNull::new(mapped)?;
        let mut shadow = None;
        if use_shadow {
            let len = layout.width.checked_mul(layout.height)?;
            let mut pixels = Vec::new();
            if pixels.try_reserve_exact(len).is_ok() {
                pixels.resize(len, layout.format.pack(Color::rgb(0, 0, 0)));
                shadow = Some(pixels);
            }
        }
        Some(Self {
            layout,
            mapped,
            shadow,
            dirty: None,
        })
    }

    pub fn layout(&self) -> FramebufferLayout {
        self.layout
    }

    pub fn mapped_address(&self) -> usize {
        self.mapped.as_ptr() as usize
    }

    pub fn is_buffered(&self) -> bool {
        self.shadow.is_some()
    }

    pub fn set_pixel(&mut self, x: usize, y: usize, color: Color) -> bool {
        if x >= self.layout.width || y >= self.layout.height {
            return false;
        }
        let pixel = self.layout.format.pack(color);
        if let Some(shadow) = self.shadow.as_mut() {
            let Some(index) = y
                .checked_mul(self.layout.width)
                .and_then(|r| r.checked_add(x))
            else {
                return false;
            };
            let Some(dst) = shadow.get_mut(index) else {
                return false;
            };
            *dst = pixel;
            self.mark_dirty(x, y, x + 1, y + 1);
        } else {
            let index = y * self.layout.stride + x;
            unsafe { ptr::write_volatile(self.mapped.as_ptr().add(index), pixel) };
            self.mark_dirty(x, y, x + 1, y + 1);
        }
        true
    }

    pub fn get_pixel(&self, x: usize, y: usize) -> Option<Color> {
        if x >= self.layout.width || y >= self.layout.height {
            return None;
        }
        let pixel = if let Some(shadow) = self.shadow.as_ref() {
            *shadow.get(y.checked_mul(self.layout.width)?.checked_add(x)?)?
        } else {
            unsafe { ptr::read_volatile(self.mapped.as_ptr().add(y * self.layout.stride + x)) }
        };
        Some(self.layout.format.unpack(pixel))
    }

    pub fn clear(&mut self, color: Color) {
        let packed = self.layout.format.pack(color);
        if let Some(shadow) = self.shadow.as_mut() {
            shadow.fill(packed);
        } else {
            for y in 0..self.layout.height {
                let row = y * self.layout.stride;
                for x in 0..self.layout.width {
                    unsafe { ptr::write_volatile(self.mapped.as_ptr().add(row + x), packed) };
                }
            }
        }
        self.mark_dirty(0, 0, self.layout.width, self.layout.height);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, width: u32, height: u32, color: Color) {
        let x0 = (x as i64).max(0) as usize;
        let y0 = (y as i64).max(0) as usize;
        let x1 = ((x as i64) + width as i64).clamp(0, self.layout.width as i64) as usize;
        let y1 = ((y as i64) + height as i64).clamp(0, self.layout.height as i64) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if let Some(shadow) = self.shadow.as_mut() {
            let packed = self.layout.format.pack(color);
            for row in y0..y1 {
                let start = row * self.layout.width + x0;
                shadow[start..start + x1 - x0].fill(packed);
            }
        } else {
            for py in y0..y1 {
                let row = py * self.layout.stride;
                for px in x0..x1 {
                    unsafe {
                        ptr::write_volatile(
                            self.mapped.as_ptr().add(row + px),
                            self.layout.format.pack(color),
                        )
                    };
                }
            }
        }
        self.mark_dirty(x0, y0, x1, y1);
    }

    pub fn hline(&mut self, x: i32, y: i32, length: u32, color: Color) {
        self.fill_rect(x, y, length, 1, color);
    }

    pub fn vline(&mut self, x: i32, y: i32, length: u32, color: Color) {
        self.fill_rect(x, y, 1, length, color);
    }

    pub fn outline_rect(&mut self, x: i32, y: i32, width: u32, height: u32, color: Color) {
        if width == 0 || height == 0 {
            return;
        }
        self.hline(x, y, width, color);
        if height > 1 {
            self.hline(
                x,
                y.saturating_add((height - 1).min(i32::MAX as u32) as i32),
                width,
                color,
            );
        }
        self.vline(x, y, height, color);
        if width > 1 {
            self.vline(
                x.saturating_add((width - 1).min(i32::MAX as u32) as i32),
                y,
                height,
                color,
            );
        }
    }

    pub fn blend_pixel(&mut self, x: usize, y: usize, source: Color) -> bool {
        let Some(dst) = self.get_pixel(x, y) else {
            return false;
        };
        let a = source.a as u32;
        let ia = 255 - a;
        let blend = |s: u8, d: u8| ((s as u32 * a + d as u32 * ia + 127) / 255) as u8;
        self.set_pixel(
            x,
            y,
            Color::rgb(
                blend(source.r, dst.r),
                blend(source.g, dst.g),
                blend(source.b, dst.b),
            ),
        )
    }

    /// Move visible pixels upward; direct MMIO mode uses volatile accesses.
    pub fn scroll_up(&mut self, pixels: usize, background: Color) {
        self.scroll_region_up(0, self.layout.height, pixels, background);
    }

    /// Scroll a clipped vertical viewport without touching headers or margins.
    pub fn scroll_region_up(
        &mut self,
        y_start: usize,
        y_end: usize,
        pixels: usize,
        background: Color,
    ) {
        let y0 = y_start.min(self.layout.height);
        let y1 = y_end.min(self.layout.height);
        if y0 >= y1 {
            return;
        }
        let count = pixels.min(y1 - y0);
        if count == 0 {
            return;
        }
        if let Some(shadow) = self.shadow.as_mut() {
            let width = self.layout.width;
            let start = y0 * width;
            let end = y1 * width;
            shadow.copy_within(start + count * width..end, start);
            shadow[end - count * width..end].fill(self.layout.format.pack(background));
        } else {
            for y in y0..y1 - count {
                for x in 0..self.layout.width {
                    let value = unsafe {
                        ptr::read_volatile(
                            self.mapped
                                .as_ptr()
                                .add((y + count) * self.layout.stride + x),
                        )
                    };
                    unsafe {
                        ptr::write_volatile(
                            self.mapped.as_ptr().add(y * self.layout.stride + x),
                            value,
                        )
                    };
                }
            }
            self.fill_rect(
                0,
                (y1 - count) as i32,
                self.layout.width as u32,
                count as u32,
                background,
            );
        }
        self.mark_dirty(0, y0, self.layout.width, y1);
    }

    /// Copy shadow pixels when present, then defer backend work until the
    /// console has dropped its lock.
    pub fn present(&mut self) {
        let Some(rect) = self.dirty.take() else {
            return;
        };
        if let Some(shadow) = self.shadow.as_ref() {
            for y in rect.y0..rect.y1 {
                let src = y * self.layout.width + rect.x0;
                let dst = y * self.layout.stride + rect.x0;
                for x in 0..rect.x1 - rect.x0 {
                    unsafe {
                        ptr::write_volatile(self.mapped.as_ptr().add(dst + x), shadow[src + x])
                    };
                }
            }
        }
        if PRESENT_HOOK.load(Ordering::Acquire) != 0 {
            queue_present(PresentRect {
                x: rect.x0 as u32,
                y: rect.y0 as u32,
                width: (rect.x1 - rect.x0) as u32,
                height: (rect.y1 - rect.y0) as u32,
            });
        }
    }

    /// Re-present the current image without changing its visible contents.
    /// In direct UC mode, explicitly stream-read/write the aperture so the
    /// measured path includes the cost of touching every visible pixel.
    pub fn repaint_full(&mut self) {
        let width = self.layout.width;
        let height = self.layout.height;
        if self.shadow.is_none() {
            for y in 0..height {
                let row = y * self.layout.stride;
                for x in 0..width {
                    let address = unsafe { self.mapped.as_ptr().add(row + x) };
                    let pixel = unsafe { ptr::read_volatile(address) };
                    unsafe { ptr::write_volatile(address, pixel) };
                }
            }
        } else {
            self.mark_dirty(0, 0, width, height);
        }
        self.mark_dirty(0, 0, width, height);
        self.present();
    }

    fn mark_dirty(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        self.dirty = Some(match self.dirty {
            Some(d) => DirtyRect {
                x0: d.x0.min(x0),
                y0: d.y0.min(y0),
                x1: d.x1.max(x1),
                y1: d.y1.max(y1),
            },
            None => DirtyRect { x0, y0, x1, y1 },
        });
    }
}

/// Validate bootloader data and map the device-memory aperture with UC attributes.
pub fn map_boot_framebuffer(
    info: &crate::boot_info::FramebufferInfo,
) -> Option<FramebufferSurface> {
    let layout = FramebufferLayout::new(
        info.base,
        info.width,
        info.height,
        info.stride,
        info.size_bytes,
        info.pixel_format,
    )?;
    if !crate::vmm::is_initialized() {
        return None;
    }
    let mmio_flags = if crate::nx_active() {
        crate::vmm::PageTableFlags::NO_EXECUTE
    } else {
        crate::vmm::PageTableFlags::empty()
    };
    let region = crate::vmm::map_mmio(
        crate::vmm::PhysAddr(layout.base),
        layout.byte_len,
        mmio_flags,
    )
    .ok()?;
    let shadow_bytes = layout.width.checked_mul(layout.height)?.checked_mul(4)?;
    let free_heap = crate::heap::stats().1;
    // GOP framebuffers are UC MMIO, so drawing every glyph directly is very
    // slow. Use a bounded shadow surface whenever the existing heap can fit
    // the entire image plus a conservative reserve; allocation still falls
    // back safely in `from_mapped` if the allocator cannot satisfy it.
    const MAX_SHADOW_BYTES: usize = 4 * 1024 * 1024;
    const HEAP_RESERVE_BYTES: usize = 256 * 1024;
    let use_shadow = shadow_bytes <= MAX_SHADOW_BYTES
        && free_heap >= shadow_bytes.saturating_add(HEAP_RESERVE_BYTES);
    unsafe {
        FramebufferSurface::from_mapped(layout, region.virt_addr().as_mut_ptr::<u32>(), use_shadow)
    }
}
