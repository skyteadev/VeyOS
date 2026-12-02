use core::sync::atomic::{AtomicBool, Ordering};
use crate::terminal::scrollback::{Scrollback, HISTORY_COLS, HISTORY_LINES};
use font8x8::legacy::BASIC_LEGACY;

const VGA_BUFFER_ADDR: usize = 0xB8000;
const VGA_WIDTH: usize = 80;
const VGA_HEIGHT: usize = 25;

const GLYPH_W: usize = 12;
const GLYPH_H: usize = 24;
const CURSOR_H: usize = 2;
const CURSOR_PIXELS: usize = 14 * CURSOR_H;
const HEADER_H: usize = 88;
const VIEW_TOP: usize = 104;
const DEFAULT_PADDING: usize = 24;

const VGA_PALETTE: [(u8, u8, u8); 16] = [
    (0x08, 0x13, 0x21), // black: dark navy console ground
    (0x12, 0x2A, 0x45), // blue / VeyOS accent
    (0x24, 0x6A, 0x4D), // green
    (0x25, 0x77, 0x8E), // cyan
    (0xB8, 0x4A, 0x4A), // red
    (0x84, 0x5A, 0x9E), // magenta
    (0xC0, 0x88, 0x46), // brown / yellow
    (0xB5, 0xC2, 0xD1), // light gray
    (0x5F, 0x73, 0x89), // dark gray
    (0x6E, 0xB7, 0xFF), // light blue
    (0x6D, 0xD6, 0xA2), // light green
    (0x66, 0xD5, 0xE8), // light cyan
    (0xFF, 0x8A, 0x8A), // light red
    (0xC2, 0x9B, 0xF0), // pink
    (0xF4, 0xC9, 0x76), // yellow
    (0xF2, 0xF5, 0xFA), // white
];

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum Color {
    Black = 0,
    Blue = 1,
    Green = 2,
    Cyan = 3,
    Red = 4,
    Magenta = 5,
    Brown = 6,
    LightGray = 7,
    DarkGray = 8,
    LightBlue = 9,
    LightGreen = 10,
    LightCyan = 11,
    LightRed = 12,
    Pink = 13,
    Yellow = 14,
    White = 15,
}

#[derive(Debug, Clone, Copy)]
pub struct ColorCode(pub u8);

impl ColorCode {
    pub const fn new(foreground: Color, background: Color) -> ColorCode {
        ColorCode((background as u8) << 4 | (foreground as u8))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleStyle {
    pub padding_x: usize,
    pub padding_y: usize,
    pub cell_width: usize,
    pub character_spacing: usize,
    pub line_height: usize,
    pub header_height: usize,
}

impl ConsoleStyle {
    pub const DEFAULT: Self = Self {
        padding_x: DEFAULT_PADDING,
        padding_y: 16,
        cell_width: 12,
        character_spacing: 2,
        line_height: 32,
        header_height: HEADER_H,
    };
}

const ANSI_RESET: ColorCode = ColorCode(0x07);
static CONSOLE_LOCKED: AtomicBool = AtomicBool::new(false);

/// BSP-safe try-lock. Interrupts are disabled before acquisition; a recursive
/// panic/fault writer skips graphics output and remains visible on serial.
struct ConsoleGuard(u64);

impl ConsoleGuard {
    fn try_lock() -> Option<Self> {
        let flags: u64;
        unsafe {
            core::arch::asm!("pushfq", "pop {}", "cli", out(reg) flags);
        }
        if CONSOLE_LOCKED
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(Self(flags))
        } else {
            if flags & 0x200 != 0 {
                unsafe {
                    core::arch::asm!("sti");
                }
            }
            None
        }
    }
}

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        CONSOLE_LOCKED.store(false, Ordering::Release);
        if self.0 & 0x200 != 0 {
            unsafe {
                core::arch::asm!("sti");
            }
        }
        crate::graphics::flush_pending();
    }
}

pub struct Vga {
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    color: ColorCode,
    style: ConsoleStyle,
    parser: crate::terminal::ansi::AnsiParser,
    bold: bool,
    inverse: bool,
    cursor_drawn: bool,
    batch_render: bool,
    cursor_saved: [crate::graphics::Color; CURSOR_PIXELS],

    // Framebuffer is mapped only after the kernel page tables are active.
    fb: Option<crate::graphics::FramebufferSurface>,
    display_mode: &'static [u8],

    // BIOS VGA text mode (fb == null)
    vga_buf: *mut u8,
}

/// Generic terminal name for future recovery-TTY integrations. `Vga` remains
/// as the existing shell API for compatibility.
pub type RecoveryTty = Vga;

static mut SAVED_FB_LAYOUT: Option<crate::graphics::FramebufferLayout> = None;
static mut SAVED_FB_MAPPED: usize = 0;
static mut SAVED_DISPLAY_MODE: &'static [u8] = b"x86_64  |  UEFI GOP";
static mut SAVED_GOP_LAYOUT: Option<crate::graphics::FramebufferLayout> = None;
static mut SAVED_GOP_MAPPED: usize = 0;
static mut CONSOLE_TEST_PIXELS: [u32; 160 * 208] = [0; 160 * 208];
static mut CONSOLE_HISTORY: Scrollback<HISTORY_LINES, HISTORY_COLS> = Scrollback::new();

impl Vga {
    pub fn new(_fb_info: &crate::boot_info::FramebufferInfo) -> Self {
        Self::empty(VGA_BUFFER_ADDR as *mut u8)
    }

    fn empty(vga_buf: *mut u8) -> Self {
        Self {
            col: 0,
            row: 0,
            cols: VGA_WIDTH,
            rows: VGA_HEIGHT,
            color: ColorCode::new(Color::LightGray, Color::Black),
            style: ConsoleStyle::DEFAULT,
            parser: crate::terminal::ansi::AnsiParser::new(),
            bold: false,
            inverse: false,
            cursor_drawn: false,
            batch_render: false,
            cursor_saved: [crate::graphics::Color::rgb(8, 19, 33); CURSOR_PIXELS],
            fb: None,
            display_mode: b"x86_64  |  UEFI GOP",
            vga_buf,
        }
    }

    /// Construct a Vga instance from saved boot info (used by panic/exception handlers)
    pub fn current() -> Self {
        let saved = unsafe { (SAVED_FB_LAYOUT, SAVED_FB_MAPPED, SAVED_DISPLAY_MODE) };
        if let (Some(layout), mapped, mode) = saved {
            if mapped != 0 {
                let surface = unsafe {
                    crate::graphics::FramebufferSurface::from_mapped(
                        layout,
                        mapped as *mut u32,
                        false,
                    )
                };
                if let Some(surface) = surface {
                    let mut console = Self::empty(core::ptr::null_mut());
                    console.fb = Some(surface);
                    console.display_mode = mode;
                    console.recompute_geometry(layout.width, layout.height);
                    return console;
                }
            }
        }
        Self::empty(VGA_BUFFER_ADDR as *mut u8)
    }

    /// Activate the validated GOP framebuffer after VMM and heap initialization.
    pub fn activate_framebuffer(&mut self, info: &crate::boot_info::FramebufferInfo) -> bool {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return false;
        };
        let Some(surface) = crate::graphics::map_boot_framebuffer(info) else {
            crate::serial_write(
                b"[GFX] framebuffer unavailable/unsupported; VGA fallback active\r\n",
            );
            return false;
        };
        let layout = surface.layout();
        let mapped = surface_mapped_address(&surface);
        unsafe {
            SAVED_FB_LAYOUT = Some(layout);
            SAVED_FB_MAPPED = mapped;
            SAVED_DISPLAY_MODE = b"x86_64  |  UEFI GOP";
            SAVED_GOP_LAYOUT = Some(layout);
            SAVED_GOP_MAPPED = mapped;
        }
        crate::graphics::set_fallback_surface(layout, mapped as *mut u32);
        self.display_mode = b"x86_64  |  UEFI GOP";
        self.fb = Some(surface);
        self.recompute_geometry(layout.width, layout.height);
        self.col = 0;
        self.row = 0;
        self.vga_buf = core::ptr::null_mut();
        self.clear_inner();
        self.draw_cursor();
        drop(_guard);
        crate::serial_write(b"[GFX] framebuffer active: ");
        crate::serial_dec(layout.width as u64);
        crate::serial_putb(b'x');
        crate::serial_dec(layout.height as u64);
        crate::serial_write(b" stride=");
        crate::serial_dec(layout.stride as u64);
        crate::serial_write(b" format=");
        crate::serial_dec(info.pixel_format as u64);
        crate::serial_write(b" shadow=");
        crate::serial_write(if self.fb.as_ref().is_some_and(|fb| fb.is_buffered()) {
            &b"ram\r\n"[..]
        } else {
            &b"direct\r\n"[..]
        });
        true
    }

    /// Activate an initialized external display surface such as VirtIO-GPU.
    /// The driver owns and pins the backing allocation for this console's life.
    pub fn activate_virtio(&mut self, info: crate::graphics::virtio::DisplaySurfaceInfo) -> bool {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return false;
        };
        let Some(surface) = (unsafe {
            crate::graphics::FramebufferSurface::from_mapped(info.layout, info.mapped, false)
        }) else {
            return false;
        };
        self.display_mode = b"x86_64  |  VirtIO-GPU";
        self.fb = Some(surface);
        self.recompute_geometry(info.layout.width, info.layout.height);
        self.col = 0;
        self.row = 0;
        self.vga_buf = core::ptr::null_mut();
        self.clear_inner();
        self.draw_cursor();
        drop(_guard);
        crate::serial_write(b"[GFX] VirtIO-GPU surface active\r\n");
        crate::graphics::virtio::complete_surface_activation(info.generation);
        true
    }

    /// Switch back to the original GOP surface after a runtime GPU failure.
    /// BIOS systems without GOP retain their legacy VGA text console.
    pub fn activate_display_fallback(&mut self) -> bool {
        let saved = unsafe { (SAVED_GOP_LAYOUT, SAVED_GOP_MAPPED) };
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return false;
        };
        if let (Some(layout), mapped) = saved {
            if mapped != 0 {
                let Some(surface) = (unsafe {
                    crate::graphics::FramebufferSurface::from_mapped(
                        layout,
                        mapped as *mut u32,
                        false,
                    )
                }) else {
                    return false;
                };
                self.fb = Some(surface);
                self.display_mode = b"x86_64  |  GOP fallback";
                self.vga_buf = core::ptr::null_mut();
                self.recompute_geometry(layout.width, layout.height);
            } else {
                return false;
            }
        } else {
            self.fb = None;
            self.display_mode = b"BIOS VGA text";
            self.vga_buf = VGA_BUFFER_ADDR as *mut u8;
            self.recompute_geometry(VGA_WIDTH, VGA_HEIGHT);
        }
        // Detach the failed backend before clearing/redrawing the fallback.
        crate::graphics::set_present_hook(None, 0, 0);
        self.col = 0;
        self.row = 0;
        self.clear_inner();
        self.draw_cursor();
        drop(_guard);
        crate::serial_write(b"[GFX] display fallback activated\r\n");
        true
    }

    pub fn framebuffer_mapped_base(&self) -> Option<u64> {
        self.fb
            .as_ref()
            .map(|surface| surface_mapped_address(surface) as u64)
    }

    pub fn set_color(&mut self, color: ColorCode) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.remove_cursor();
        self.color = color;
        self.bold = false;
        self.inverse = false;
        self.draw_cursor();
    }

    #[allow(dead_code)]
    pub fn get_pos(&self) -> (usize, usize) {
        (self.col, self.row)
    }

    pub fn text_size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn pixel_size(&self) -> (usize, usize) {
        if self.fb.is_none() {
            (VGA_WIDTH * 8, VGA_HEIGHT * 16)
        } else {
            let layout = self.fb.as_ref().unwrap().layout();
            (layout.width, layout.height)
        }
    }

    pub fn is_gop(&self) -> bool {
        self.fb.is_some()
    }

    #[allow(dead_code)]
    pub fn set_pos(&mut self, col: usize, row: usize) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.remove_cursor();
        self.col = col.min(self.cols - 1);
        self.row = row.min(self.rows - 1);
        self.draw_cursor();
    }

    /// Set margins and spacing. Values are clamped to the glyph's visible size.
    pub fn set_style(&mut self, mut style: ConsoleStyle) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.remove_cursor();
        style.padding_x = style.padding_x.min(256);
        style.padding_y = style.padding_y.min(256);
        style.cell_width = style.cell_width.clamp(GLYPH_W, 64);
        style.line_height = style.line_height.clamp(GLYPH_H, 96);
        style.header_height = style.header_height.clamp(48, 192);
        self.style = style;
        if let Some(layout) = self.fb.as_ref().map(|fb| fb.layout()) {
            self.recompute_geometry(layout.width, layout.height);
            self.clear_inner();
        }
        self.draw_cursor();
    }

    fn recompute_geometry(&mut self, width: usize, height: usize) {
        if self.fb.is_none() {
            return;
        }
        self.style.padding_x = self.style.padding_x.min(width.saturating_sub(GLYPH_W) / 2);
        self.style.padding_y = self.style.padding_y.min(height.saturating_sub(GLYPH_H) / 2);
        self.style.header_height = self.style.header_height.min((height / 3).max(48));
        let advance = self
            .style
            .cell_width
            .saturating_add(self.style.character_spacing)
            .max(1);
        let available_width = width.saturating_sub(self.style.padding_x.saturating_mul(2));
        let top = self
            .style
            .header_height
            .saturating_add(self.style.padding_y)
            .max(VIEW_TOP);
        let bottom = height.saturating_sub(self.style.padding_y);
        self.cols = (available_width.saturating_add(self.style.character_spacing) / advance).max(1);
        self.rows = (bottom.saturating_sub(top) / self.style.line_height.max(1)).max(1);
    }

    pub fn clear(&mut self) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        unsafe { CONSOLE_HISTORY = Scrollback::new(); }
        self.remove_cursor();
        self.clear_inner();
        self.draw_cursor();
    }

    fn clear_inner(&mut self) {
        self.col = 0;
        self.row = 0;
        self.parser.reset();
        self.color = ANSI_RESET;
        self.bold = false;
        self.inverse = false;
        if let Some(fb) = self.fb.as_mut() {
            fb.clear(Self::palette_color(0));
        }
        if self.fb.is_some() {
            self.draw_header();
            let y = self.viewport_y();
            let height = self.fb.as_ref().unwrap().layout().height;
            let width = self.fb.as_ref().unwrap().layout().width;
            let bottom = height.saturating_sub(self.style.padding_y);
            if bottom > y {
                self.fb.as_mut().unwrap().fill_rect(
                    0,
                    y as i32,
                    width as u32,
                    (bottom - y) as u32,
                    Self::palette_color(0),
                );
            }
            self.fb.as_mut().unwrap().present();
        } else {
            let blank = ColorCode::new(Color::LightGray, Color::Black);
            for row in 0..VGA_HEIGHT {
                for col in 0..VGA_WIDTH {
                    let off = (row * VGA_WIDTH + col) * 2;
                    unsafe {
                        *self.vga_buf.add(off) = b' ';
                        *self.vga_buf.add(off + 1) = blank.0;
                    }
                }
            }
        }
    }

    pub fn write_at(&mut self, col: usize, row: usize, ch: u8) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.remove_cursor();
        if col < self.cols && row < self.rows {
            self.draw_cell(col, row, ch);
        }
        self.draw_cursor();
    }

    pub fn write_string_at(&mut self, col: usize, row: usize, s: &str) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.remove_cursor();
        let (old_col, old_row) = (self.col, self.row);
        self.col = col.min(self.cols - 1);
        self.row = row.min(self.rows - 1);
        self.write_string_inner(s);
        self.col = old_col;
        self.row = old_row;
        self.draw_cursor();
    }

    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, ch: u8) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.remove_cursor();
        let y_end = y.saturating_add(h).min(self.rows);
        let x_end = x.saturating_add(w).min(self.cols);
        for row in y.min(self.rows)..y_end {
            for col in x.min(self.cols)..x_end {
                self.draw_cell(col, row, ch);
            }
        }
        self.draw_cursor();
    }

    pub fn hline(&mut self, x: usize, y: usize, len: usize, ch: u8) {
        self.fill_rect(x, y, len, 1, ch);
    }

    pub fn write_byte(&mut self, byte: u8) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.batch_render = true;
        self.remove_cursor();
        self.feed_byte(byte);
        self.draw_cursor();
        self.finish_batch();
    }

    pub fn write_string(&mut self, s: &str) {
        let Some(_guard) = ConsoleGuard::try_lock() else {
            return;
        };
        self.batch_render = true;
        self.remove_cursor();
        self.write_string_inner(s);
        self.draw_cursor();
        self.finish_batch();
    }

    /// Move the display through retained console output. New writes keep the
    /// selected historical anchor until End returns the view to live output.
    pub fn scrollback_page(&mut self, direction: i8) {
        let Some(_guard) = ConsoleGuard::try_lock() else { return; };
        self.batch_render = true;
        self.remove_cursor();
        let changed = unsafe {
            match direction {
                -1 => CONSOLE_HISTORY.page_up(self.rows),
                1 => CONSOLE_HISTORY.page_down(self.rows),
                0 => CONSOLE_HISTORY.end(),
                _ => false,
            }
        };
        if changed { self.redraw_history(); }
        if unsafe { CONSOLE_HISTORY.is_live() } { self.draw_cursor(); }
        self.finish_batch();
    }

    fn finish_batch(&mut self) {
        self.batch_render = false;
        if let Some(fb) = self.fb.as_mut() { fb.present(); }
    }

    fn redraw_history(&mut self) {
        let old_color = self.color;
        self.col = self.col.min(self.cols.saturating_sub(1));
        let top = self.viewport_y();
        if let Some(fb) = self.fb.as_mut() {
            let bottom = fb.layout().height.saturating_sub(self.style.padding_y);
            if bottom > top {
                fb.fill_rect(0, top as i32, fb.layout().width as u32,
                    (bottom - top) as u32, Self::palette_color(0));
            }
        } else if !self.vga_buf.is_null() {
            for row in 0..VGA_HEIGHT { for col in 0..VGA_WIDTH {
                let off = (row * VGA_WIDTH + col) * 2;
                unsafe { *self.vga_buf.add(off) = b' '; *self.vga_buf.add(off + 1) = 0x07; }
            }}
        }
        for row in 0..self.rows {
            let line_copy = unsafe { CONSOLE_HISTORY.visible_line(row, self.rows).map(|(l, n)| (*l, n)) };
            let Some((line, len)) = line_copy else { continue; };
            for col in 0..len.min(self.cols).min(HISTORY_COLS) {
                let packed = line[col];
                let byte = packed as u8;
                if byte == 0 { continue; }
                self.color = ColorCode((packed >> 8) as u8);
                self.draw_cell(col, row, byte);
            }
        }
        self.color = old_color;
        if let Some(fb) = self.fb.as_mut() { fb.present(); }
    }

    fn write_string_inner(&mut self, s: &str) {
        for byte in s.bytes() {
            self.feed_byte(byte);
        }
    }

    fn feed_byte(&mut self, byte: u8) {
        match self.parser.feed(byte) {
            Some(crate::terminal::ansi::AnsiEvent::Byte(byte)) => self.put_terminal_byte(byte),
            Some(crate::terminal::ansi::AnsiEvent::Csi {
                params,
                count,
                final_byte,
            }) => {
                self.handle_csi(&params, count as usize, final_byte);
            }
            None => {}
        }
    }

    fn put_terminal_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.col = 0,
            0x08 | 0x7f => self.col = self.col.saturating_sub(1),
            b'\t' => {
                let target = (self.col.saturating_add(4)) & !3;
                while self.col < target {
                    self.put_char(b' ');
                }
            }
            0x20..=0x7e => self.put_char(byte),
            0x00..=0x1f => {}
            _ => self.put_char(b'?'),
        }
    }

    fn handle_csi(&mut self, params: &[u16; 8], count: usize, final_byte: u8) {
        let param = |index: usize, default: usize| -> usize {
            if index >= count || params[index] == 0 {
                default
            } else {
                params[index] as usize
            }
        };
        match final_byte {
            b'm' => self.apply_sgr(params, count),
            b'H' | b'f' => {
                self.row = param(0, 1).saturating_sub(1).min(self.rows - 1);
                self.col = param(1, 1).saturating_sub(1).min(self.cols - 1);
            }
            b'A' => self.row = self.row.saturating_sub(param(0, 1)),
            b'B' => self.row = self.row.saturating_add(param(0, 1)).min(self.rows - 1),
            b'C' => self.col = self.col.saturating_add(param(0, 1)).min(self.cols - 1),
            b'D' => self.col = self.col.saturating_sub(param(0, 1)),
            b'J' => self.erase_display(param(0, 0)),
            b'K' => self.erase_line(param(0, 0)),
            _ => {}
        }
    }

    fn apply_sgr(&mut self, params: &[u16; 8], count: usize) {
        if count == 0 {
            self.color = ANSI_RESET;
            self.bold = false;
            self.inverse = false;
            return;
        }
        for &p in &params[..count] {
            let visible_fg = self.color.0 & 0x0f;
            let visible_bg = (self.color.0 >> 4) & 0x0f;
            let (mut fg, mut bg) = if self.inverse {
                (visible_bg, visible_fg)
            } else {
                (visible_fg, visible_bg)
            };
            match p {
                0 => {
                    self.color = ANSI_RESET;
                    self.bold = false;
                    self.inverse = false;
                }
                1 if !self.bold => {
                    fg = ansi_brighten_vga(fg);
                    self.bold = true;
                }
                22 if self.bold => {
                    fg = ansi_normalize_vga(fg);
                    self.bold = false;
                }
                7 if !self.inverse => {
                    self.inverse = true;
                }
                27 if self.inverse => {
                    self.inverse = false;
                }
                30..=37 => {
                    fg = if self.bold {
                        ansi_bright_color((p - 30) as u8)
                    } else {
                        ansi_normal_color((p - 30) as u8)
                    }
                }
                39 => fg = Color::LightGray as u8,
                40..=47 => bg = ansi_normal_color((p - 40) as u8),
                90..=97 => fg = ansi_bright_color((p - 90) as u8),
                100..=107 => bg = ansi_bright_color((p - 100) as u8),
                49 => bg = Color::Black as u8,
                _ => {}
            }
            if p != 0 {
                self.color = if self.inverse {
                    ColorCode((fg << 4) | bg)
                } else {
                    ColorCode((bg << 4) | fg)
                };
            }
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let bg = Self::palette_color((self.color.0 >> 4) & 0xf);
        match mode {
            2 => {
                let (col, row, color, bold, inverse) =
                    (self.col, self.row, self.color, self.bold, self.inverse);
                self.clear_inner();
                self.col = col.min(self.cols - 1);
                self.row = row.min(self.rows - 1);
                self.color = color;
                self.bold = bold;
                self.inverse = inverse;
            }
            0 => {
                for row in self.row..self.rows {
                    let start = if row == self.row { self.col } else { 0 };
                    for col in start..self.cols {
                        self.draw_cell_with_bg(col, row, b' ', bg);
                    }
                }
            }
            1 => {
                for row in 0..=self.row {
                    let end = if row == self.row {
                        self.col.saturating_add(1)
                    } else {
                        self.cols
                    };
                    for col in 0..end {
                        self.draw_cell_with_bg(col, row, b' ', bg);
                    }
                }
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let bg = Self::palette_color((self.color.0 >> 4) & 0xf);
        let range = match mode {
            0 => self.col..self.cols,
            1 => 0..self.col.saturating_add(1).min(self.cols),
            2 => 0..self.cols,
            _ => return,
        };
        for col in range {
            self.draw_cell_with_bg(col, self.row, b' ', bg);
        }
    }

    fn put_char(&mut self, byte: u8) {
        if self.col >= self.cols {
            self.newline();
        }
        unsafe { CONSOLE_HISTORY.put(self.col.min(HISTORY_COLS - 1), byte, self.color.0); }
        if unsafe { CONSOLE_HISTORY.is_live() } {
            self.draw_cell(self.col, self.row, byte);
        }
        self.col += 1;
    }

    fn newline(&mut self) {
        unsafe { CONSOLE_HISTORY.newline(); }
        self.col = 0;
        if !unsafe { CONSOLE_HISTORY.is_live() } {
            return;
        }
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.scroll();
            self.row = self.rows.saturating_sub(1);
        }
    }

    fn scroll(&mut self) {
        let y0 = self.viewport_y();
        if let Some(fb) = self.fb.as_mut() {
            let y1 = fb.layout().height.saturating_sub(self.style.padding_y);
            fb.scroll_region_up(y0, y1, self.style.line_height, Self::palette_color(0));
            if !self.batch_render { fb.present(); }
        } else {
            for row in 1..VGA_HEIGHT {
                for col in 0..VGA_WIDTH {
                    let src = (row * VGA_WIDTH + col) * 2;
                    let dst = ((row - 1) * VGA_WIDTH + col) * 2;
                    unsafe {
                        *self.vga_buf.add(dst) = *self.vga_buf.add(src);
                        *self.vga_buf.add(dst + 1) = *self.vga_buf.add(src + 1);
                    }
                }
            }
            let blank = ColorCode::new(Color::LightGray, Color::Black);
            for col in 0..VGA_WIDTH {
                let off = ((VGA_HEIGHT - 1) * VGA_WIDTH + col) * 2;
                unsafe {
                    *self.vga_buf.add(off) = b' ';
                    *self.vga_buf.add(off + 1) = blank.0;
                }
            }
        }
    }

    fn draw_cell(&mut self, col: usize, row: usize, byte: u8) {
        if self.fb.is_none() {
            if col >= VGA_WIDTH || row >= VGA_HEIGHT {
                return;
            }
            let off = (row * VGA_WIDTH + col) * 2;
            unsafe {
                *self.vga_buf.add(off) = byte;
                *self.vga_buf.add(off + 1) = self.color.0;
            }
            return;
        }
        let advance = self.style.cell_width + self.style.character_spacing;
        let x = self
            .style
            .padding_x
            .saturating_add(col.saturating_mul(advance));
        let y = self
            .viewport_y()
            .saturating_add(row.saturating_mul(self.style.line_height));
        let fg = Self::palette_color(self.color.0 & 0xf);
        let bg = Self::palette_color((self.color.0 >> 4) & 0xf);
        let idx = if byte.is_ascii() {
            byte as usize
        } else {
            b'?' as usize
        };
        let glyph = BASIC_LEGACY[idx];
        let glyph_x = x.saturating_add((self.style.cell_width - GLYPH_W) / 2);
        let glyph_y = y.saturating_add((self.style.line_height - GLYPH_H) / 2);
        if let Some(fb) = self.fb.as_mut() {
            fb.fill_rect(
                x as i32,
                y as i32,
                advance as u32,
                self.style.line_height as u32,
                bg,
            );
            for gy in 0..GLYPH_H {
                let source_y = gy / 3;
                let bits = glyph[source_y];
                for gx in 0..GLYPH_W {
                    let source_x = gx * 8 / GLYPH_W;
                    let color = if bits & (1 << source_x) != 0 { fg } else { bg };
                    fb.set_pixel(glyph_x + gx, glyph_y + gy, color);
                }
            }
            if !self.batch_render { fb.present(); }
        }
    }

    fn draw_cell_with_bg(&mut self, col: usize, row: usize, byte: u8, bg: crate::graphics::Color) {
        let old = self.color;
        self.color = ColorCode(((old.0 & 0xf) | (Self::color_index(bg) << 4)) as u8);
        self.draw_cell(col, row, byte);
        self.color = old;
    }

    fn color_index(color: crate::graphics::Color) -> u8 {
        VGA_PALETTE
            .iter()
            .position(|&(r, g, b)| r == color.r && g == color.g && b == color.b)
            .unwrap_or(0) as u8
    }

    fn viewport_y(&self) -> usize {
        self.style
            .header_height
            .saturating_add(self.style.padding_y)
            .max(VIEW_TOP)
    }

    fn draw_cursor(&mut self) {
        if self.fb.is_none() {
            if !self.vga_buf.is_null() {
                let col = self.col.min(VGA_WIDTH - 1);
                let row = self.row.min(VGA_HEIGHT - 1);
                let position = (row * VGA_WIDTH + col) as u16;
                unsafe {
                    crate::port::outb(0x3D4, 0x0F);
                    crate::port::outb(0x3D5, position as u8);
                    crate::port::outb(0x3D4, 0x0E);
                    crate::port::outb(0x3D5, (position >> 8) as u8);
                    crate::port::outb(0x3D4, 0x0A);
                    let cursor_shape = crate::port::inb(0x3D5) & !0x20;
                    crate::port::outb(0x3D4, 0x0A);
                    crate::port::outb(0x3D5, cursor_shape);
                }
            }
            return;
        }
        if !unsafe { CONSOLE_HISTORY.is_live() }
            || self.cursor_drawn || self.col >= self.cols || self.row >= self.rows {
            return;
        }
        let x = self.style.padding_x.saturating_add(
            self.col
                .saturating_mul(self.style.cell_width + self.style.character_spacing),
        );
        let y = self
            .viewport_y()
            .saturating_add(self.row.saturating_mul(self.style.line_height))
            .saturating_add(self.style.line_height - CURSOR_H);
        let width = (self.style.cell_width + self.style.character_spacing).min(14);
        let Some(fb) = self.fb.as_mut() else {
            return;
        };
        for dy in 0..CURSOR_H {
            for dx in 0..width {
                let index = dy * 14 + dx;
                self.cursor_saved[index] = fb
                    .get_pixel(x + dx, y + dy)
                    .unwrap_or(Self::palette_color(0));
                fb.set_pixel(x + dx, y + dy, Self::palette_color(15));
            }
        }
        if !self.batch_render { fb.present(); }
        self.cursor_drawn = true;
    }

    fn remove_cursor(&mut self) {
        if !self.cursor_drawn {
            return;
        }
        let x = self.style.padding_x.saturating_add(
            self.col
                .saturating_mul(self.style.cell_width + self.style.character_spacing),
        );
        let y = self
            .viewport_y()
            .saturating_add(self.row.saturating_mul(self.style.line_height))
            .saturating_add(self.style.line_height - CURSOR_H);
        let width = (self.style.cell_width + self.style.character_spacing).min(14);
        if let Some(fb) = self.fb.as_mut() {
            for dy in 0..CURSOR_H {
                for dx in 0..width {
                    fb.set_pixel(x + dx, y + dy, self.cursor_saved[dy * 14 + dx]);
                }
            }
            if !self.batch_render { fb.present(); }
        }
        self.cursor_drawn = false;
    }

    fn draw_header(&mut self) {
        let Some(fb) = self.fb.as_mut() else {
            return;
        };
        let width = fb.layout().width;
        let height = self.style.header_height;
        fb.fill_rect(
            0,
            0,
            width as u32,
            height as u32,
            Self::palette_color(Color::Blue as u8),
        );
        fb.hline(0, height as i32 - 2, width as u32, Self::palette_color(9));
        let compact = height < HEADER_H;
        let (title_y, title_sy, version_y, mode_y, mode_sy) = if compact {
            (4, 2, 6, height.saturating_sub(22), 1)
        } else {
            (12, 3, 16, 54, 2)
        };
        draw_bitmap_text(
            fb,
            self.style.padding_x,
            title_y,
            b"VEYOS",
            Self::palette_color(15),
            Self::palette_color(1),
            2,
            title_sy,
        );
        draw_bitmap_text(
            fb,
            self.style.padding_x + 100,
            version_y,
            b"v0.1.0",
            Self::palette_color(11),
            Self::palette_color(1),
            1,
            if compact { 1 } else { 2 },
        );
        draw_bitmap_text(
            fb,
            self.style.padding_x,
            mode_y,
            self.display_mode,
            Self::palette_color(7),
            Self::palette_color(1),
            1,
            mode_sy,
        );
        fb.present();
    }

    pub fn gfx_properties(&self) -> Option<(usize, usize, usize, u64, u8, bool)> {
        self.fb.as_ref().map(|fb| {
            let layout = fb.layout();
            let format = match layout.format {
                crate::graphics::PixelFormat::Rgbx => 0,
                crate::graphics::PixelFormat::Bgrx => 1,
            };
            (layout.width, layout.height, layout.stride, layout.base, format, fb.is_buffered())
        })
    }

    /// Measure bounded dirty and full-frame presentation paths. The patch is
    /// restored immediately; time uses VDBA's selected clocksource.
    pub fn gfx_benchmark(&mut self) -> Option<(u64, u64, u64, u64, usize, usize, bool)> {
        let fb = self.fb.as_mut()?;
        let layout = fb.layout();
        let width = 32usize.min(layout.width);
        let height = 24usize.min(layout.height);
        let x = layout.width.checked_sub(width)?;
        let y = layout.height.checked_sub(height)?;
        let buffered = fb.is_buffered();
        let mut saved = [0u32; 32 * 24];
        for py in 0..height { for px in 0..width {
            let color = fb.get_pixel(x + px, y + py)?;
            saved[py * width + px] = layout.format.pack(color);
        }}
        let mut total = 0u64;
        let mut min = u64::MAX;
        let mut max = 0u64;
        for sample in 0..5u8 {
            let start = crate::vdba::timer::now_us();
            fb.fill_rect(x as i32, y as i32, width as u32, height as u32,
                crate::graphics::Color::rgb(64 + sample * 24, 183, 255));
            fb.present();
            let elapsed = crate::vdba::timer::now_us().saturating_sub(start);
            total = total.saturating_add(elapsed);
            min = min.min(elapsed);
            max = max.max(elapsed);
        }
        for py in 0..height { for px in 0..width {
            fb.set_pixel(x + px, y + py, layout.format.unpack(saved[py * width + px]));
        }}
        fb.present();
        let full_start = crate::vdba::timer::now_us();
        fb.repaint_full();
        let full_us = crate::vdba::timer::now_us().saturating_sub(full_start);
        for py in 0..height { for px in 0..width {
            fb.set_pixel(x + px, y + py, layout.format.unpack(saved[py * width + px]));
        }}
        fb.present();
        Some((total / 5, min, max, full_us,
            width.saturating_mul(height).saturating_mul(4),
            layout.width.saturating_mul(layout.height).saturating_mul(4), buffered))
    }

    fn palette_color(idx: u8) -> crate::graphics::Color {
        let (r, g, b) = VGA_PALETTE[idx as usize & 0xF];
        crate::graphics::Color::rgb(r, g, b)
    }
}

fn draw_bitmap_text(
    fb: &mut crate::graphics::FramebufferSurface,
    x: usize,
    y: usize,
    text: &[u8],
    fg: crate::graphics::Color,
    bg: crate::graphics::Color,
    scale_x: usize,
    scale_y: usize,
) {
    let mut pen_x = x;
    for &byte in text {
        let glyph = BASIC_LEGACY[if byte.is_ascii() {
            byte as usize
        } else {
            b'?' as usize
        }];
        fb.fill_rect(
            pen_x as i32,
            y as i32,
            (8 * scale_x) as u32,
            (8 * scale_y) as u32,
            bg,
        );
        for gy in 0..8 {
            for gx in 0..8 {
                let c = if glyph[gy] & (1 << gx) != 0 { fg } else { bg };
                for sy in 0..scale_y {
                    for sx in 0..scale_x {
                        fb.set_pixel(pen_x + gx * scale_x + sx, y + gy * scale_y + sy, c);
                    }
                }
            }
        }
        pen_x = pen_x.saturating_add(8 * scale_x + scale_x);
        if pen_x >= fb.layout().width {
            break;
        }
    }
}

const fn ansi_normal_color(index: u8) -> u8 {
    [
        Color::Black as u8,
        Color::Red as u8,
        Color::Green as u8,
        Color::Brown as u8,
        Color::Blue as u8,
        Color::Magenta as u8,
        Color::Cyan as u8,
        Color::LightGray as u8,
    ][index as usize & 7]
}

const fn ansi_bright_color(index: u8) -> u8 {
    [
        Color::DarkGray as u8,
        Color::LightRed as u8,
        Color::LightGreen as u8,
        Color::Yellow as u8,
        Color::LightBlue as u8,
        Color::Pink as u8,
        Color::LightCyan as u8,
        Color::White as u8,
    ][index as usize & 7]
}

const fn ansi_brighten_vga(index: u8) -> u8 {
    match index {
        0 => Color::DarkGray as u8,
        4 => Color::LightRed as u8,
        2 => Color::LightGreen as u8,
        6 => Color::Yellow as u8,
        1 => Color::LightBlue as u8,
        5 => Color::Pink as u8,
        3 => Color::LightCyan as u8,
        7 => Color::White as u8,
        _ => index,
    }
}

const fn ansi_normalize_vga(index: u8) -> u8 {
    match index {
        8 => Color::Black as u8,
        12 => Color::Red as u8,
        10 => Color::Green as u8,
        14 => Color::Brown as u8,
        9 => Color::Blue as u8,
        13 => Color::Magenta as u8,
        11 => Color::Cyan as u8,
        15 => Color::LightGray as u8,
        _ => index,
    }
}

/// Exercise text wrapping, newline/CR, backspace, tab stops and scrolling on a
/// tiny RAM-backed surface before attaching the real firmware framebuffer.
pub fn run_console_selftests() {
    let layout = crate::graphics::FramebufferLayout::new(0x1000, 160, 208, 160, 160 * 208 * 4, 0)
        .expect("GFX console test layout failed");
    let pixels = core::ptr::addr_of_mut!(CONSOLE_TEST_PIXELS).cast::<u32>();
    for index in 0..160 * 208 {
        unsafe { core::ptr::write(pixels.add(index), 0) };
    }
    let surface = unsafe {
        crate::graphics::FramebufferSurface::from_mapped(layout, pixels, false)
            .expect("GFX console test surface failed")
    };
    let mut console = Vga::empty(core::ptr::null_mut());
    console.fb = Some(surface);
    console.recompute_geometry(160, 208);
    console.cols = 8;
    console.rows = 2;
    console.clear_inner();
    console.cursor_drawn = false;

    console.write_string("ABCDEFGHI");
    assert_eq!(console.get_pos(), (1, 1));
    assert!(console.cursor_drawn);
    console.write_byte(b'\r');
    assert_eq!(console.get_pos(), (0, 1));
    console.write_byte(b'A');
    console.write_byte(0x08);
    assert_eq!(console.get_pos(), (0, 1));
    console.write_byte(b'\t');
    assert_eq!(console.get_pos(), (4, 1));
    console.write_byte(b'\n');
    assert_eq!(console.get_pos(), (0, 1));
    console.write_string("\x1b[31mR");
    assert_eq!(console.color.0 & 0x0f, Color::Red as u8);
    console.write_string("\x1b[1;44mB");
    assert_eq!(console.color.0 & 0x0f, Color::LightRed as u8);
    assert_eq!((console.color.0 >> 4) & 0x0f, Color::Blue as u8);
    console.write_string("\x1b[2K");
    assert_eq!((console.color.0 >> 4) & 0x0f, Color::Blue as u8);
    console.write_string("\x1b[?25hX");
    assert_eq!(console.get_pos().0, 3);
    console.write_string("\x1b[0m\x1b[31");
    console.write_string("mY");
    assert_eq!(console.color.0 & 0x0f, Color::Red as u8);
    for ansi in 0..8u16 {
        let mut params = [0u16; 8];
        params[0] = 30 + ansi;
        console.apply_sgr(&params, 1);
        assert_eq!(console.color.0 & 0x0f, ansi_normal_color(ansi as u8));
        params[0] = 90 + ansi;
        console.apply_sgr(&params, 1);
        assert_eq!(console.color.0 & 0x0f, ansi_bright_color(ansi as u8));
        params[0] = 40 + ansi;
        console.apply_sgr(&params, 1);
        assert_eq!((console.color.0 >> 4) & 0x0f, ansi_normal_color(ansi as u8));
        params[0] = 100 + ansi;
        console.apply_sgr(&params, 1);
        assert_eq!((console.color.0 >> 4) & 0x0f, ansi_bright_color(ansi as u8));
    }
    console.apply_sgr(&[7, 0, 0, 0, 0, 0, 0, 0], 1);
    assert!(console.inverse);
    console.apply_sgr(&[27, 0, 0, 0, 0, 0, 0, 0], 1);
    assert!(!console.inverse);
    console.apply_sgr(&[0, 0, 0, 0, 0, 0, 0, 0], 1);
    let header = unsafe { core::ptr::read(pixels.add(0)) };
    console.write_string("\n\n\n\n\n");
    assert_eq!(unsafe { core::ptr::read(pixels.add(0)) }, header);
    console.clear();
    assert_eq!(unsafe { core::ptr::read(pixels.add(0)) }, header);
    let cursor_x = console.style.padding_x;
    let cursor_y = console.viewport_y() + console.style.line_height - CURSOR_H;
    assert_eq!(
        console.fb.as_ref().unwrap().get_pixel(cursor_x, cursor_y),
        Some(Vga::palette_color(15))
    );
    console.write_byte(b'A');
    assert_eq!(
        console.fb.as_ref().unwrap().get_pixel(cursor_x, cursor_y),
        Some(Vga::palette_color(0))
    );
    assert_eq!(
        console.fb.as_ref().unwrap().get_pixel(
            cursor_x + console.style.cell_width + console.style.character_spacing,
            cursor_y
        ),
        Some(Vga::palette_color(15))
    );
    crate::serial_write(b"[GFX-TEST] 12x24/ANSI/cursor/viewport/scroll PASS\r\n");
}

fn surface_mapped_address(surface: &crate::graphics::FramebufferSurface) -> usize {
    // The graphics mapper owns the mapping; the Vga handle only retains its stable VA.
    surface.mapped_address()
}

impl core::fmt::Write for Vga {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_string(s);
        Ok(())
    }
}
