use crate::port::{inb, outb};

pub const SCREEN_W: usize = 320;
pub const SCREEN_H: usize = 200;
const FB_ADDR: usize = 0xA0000;

static mut GOP_BACKEND: bool = false;
static mut GFX_BUFFER: [u8; SCREEN_W * SCREEN_H] = [0; SCREEN_W * SCREEN_H];

const PALETTE_16: [(u8, u8, u8); 16] = [
    (0x00, 0x00, 0x00),
    (0x00, 0x00, 0xAA),
    (0x00, 0xAA, 0x00),
    (0x00, 0xAA, 0xAA),
    (0xAA, 0x00, 0x00),
    (0xAA, 0x00, 0xAA),
    (0xAA, 0x55, 0x00),
    (0xAA, 0xAA, 0xAA),
    (0x55, 0x55, 0x55),
    (0x55, 0x55, 0xFF),
    (0x55, 0xFF, 0x55),
    (0x55, 0xFF, 0xFF),
    (0xFF, 0x55, 0x55),
    (0xFF, 0x55, 0xFF),
    (0xFF, 0xFF, 0x55),
    (0xFF, 0xFF, 0xFF),
];

// VGA Mode 13h palette (standard 256-color)
// First 16 match CGA colors, rest are grayscale + color ramps

// Font backup buffer: 256 chars × 32 bytes per slot = 8192 bytes
static mut FONT_BACKUP: [u8; 8192] = [0; 8192];

/// Switch to VGA Mode 13h (320x200, 256 colors)
pub fn enter_mode13h() {
    if gop_info().is_some() {
        unsafe {
            GOP_BACKEND = true;
        }
        return;
    }

    unsafe {
        GOP_BACKEND = false;
    }
    unsafe {
        save_vga_font();
        set_mode_13h_registers();
    }
}

/// Switch back to VGA text mode (80x25)
pub fn enter_text_mode() {
    if unsafe { GOP_BACKEND } {
        unsafe {
            GOP_BACKEND = false;
        }
        return;
    }

    unsafe {
        set_text_mode_registers();
        restore_vga_font();
    }
}

static mut GFX_FB_INFO: crate::boot_info::FramebufferInfo =
    crate::boot_info::FramebufferInfo::empty();

pub fn init(fb_info: &crate::boot_info::FramebufferInfo, mapped_base: Option<u64>) {
    unsafe {
        GFX_FB_INFO = *fb_info;
        // Reuse the validated cache-disabled mapping created by G0. Keep the
        // physical boot address out of later graphics drawing paths.
        if let Some(mapped) = mapped_base {
            GFX_FB_INFO.base = mapped;
        } else {
            GFX_FB_INFO = crate::boot_info::FramebufferInfo::empty();
        }
    }
}

fn gop_info() -> Option<(u64, usize, usize, usize, u32)> {
    let fb_info = unsafe { GFX_FB_INFO };
    if !fb_info.is_gop() {
        return None;
    }

    let width = fb_info.width as usize;
    let height = fb_info.height as usize;
    let stride = fb_info.stride as usize;
    let pf = fb_info.pixel_format;

    if width == 0 || height == 0 || stride == 0 {
        None
    } else {
        Some((fb_info.base, width, height, stride, pf))
    }
}

fn gop_scale(width: usize, height: usize) -> usize {
    let sx = width / SCREEN_W;
    let sy = height / SCREEN_H;
    sx.min(sy).max(1)
}

fn palette_pixel(color: u8, pf: u32) -> u32 {
    let (r, g, b) = if (color as usize) < PALETTE_16.len() {
        PALETTE_16[color as usize]
    } else {
        let v = color;
        (v, v, v)
    };

    if pf == 1 {
        ((r as u32) << 16) | ((g as u32) << 8) | b as u32
    } else {
        ((b as u32) << 16) | ((g as u32) << 8) | r as u32
    }
}

fn put_gop_pixel(x: usize, y: usize, color: u8) {
    let Some((fb_base, width, height, stride, pf)) = gop_info() else {
        return;
    };

    let scale = gop_scale(width, height);
    let x0 = (width - SCREEN_W * scale) / 2 + x * scale;
    let y0 = (height - SCREEN_H * scale) / 2 + y * scale;
    let pixel = palette_pixel(color, pf);
    let fb = fb_base as *mut u32;

    for dy in 0..scale {
        let py = y0 + dy;
        if py >= height {
            continue;
        }
        for dx in 0..scale {
            let px = x0 + dx;
            if px < width {
                unsafe {
                    *fb.add(py * stride + px) = pixel;
                }
            }
        }
    }
}

/// Save VGA font from plane 2 before entering graphics mode
unsafe fn save_vga_font() {
    // Temporarily set up for reading plane 2
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x06); // Seq: sequential (disable chain-4/odd-even)
    outb(0x3CE, 0x04);
    outb(0x3CF, 0x02); // GC read map: plane 2
    outb(0x3CE, 0x05);
    outb(0x3CF, 0x00); // GC mode: read mode 0
    outb(0x3CE, 0x06);
    outb(0x3CF, 0x04); // GC misc: A000-AFFF, no odd/even

    let src = 0xA0000 as *const u8;
    for (i, slot) in FONT_BACKUP.iter_mut().enumerate() {
        *slot = *src.add(i);
    }

    // Restore text mode sequencer/GC settings
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x02);
    outb(0x3CE, 0x04);
    outb(0x3CF, 0x00);
    outb(0x3CE, 0x05);
    outb(0x3CF, 0x10);
    outb(0x3CE, 0x06);
    outb(0x3CF, 0x0E);
}

/// Restore VGA font to plane 2 after leaving graphics mode
unsafe fn restore_vga_font() {
    // Set up for writing to plane 2 only
    outb(0x3C4, 0x02);
    outb(0x3C5, 0x04); // Seq map mask: plane 2 only
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x06); // Seq: sequential mode
    outb(0x3CE, 0x04);
    outb(0x3CF, 0x02); // GC read map: plane 2
    outb(0x3CE, 0x05);
    outb(0x3CF, 0x00); // GC mode: write mode 0
    outb(0x3CE, 0x06);
    outb(0x3CF, 0x04); // GC misc: A000-AFFF, no odd/even

    let dst = 0xA0000 as *mut u8;
    for (i, &byte) in FONT_BACKUP.iter().enumerate() {
        *dst.add(i) = byte;
    }

    // Restore normal text mode access
    outb(0x3C4, 0x02);
    outb(0x3C5, 0x03);
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x02);
    outb(0x3CE, 0x04);
    outb(0x3CF, 0x00);
    outb(0x3CE, 0x05);
    outb(0x3CF, 0x10);
    outb(0x3CE, 0x06);
    outb(0x3CF, 0x0E);
}

/// Clear screen with a color
pub fn clear(color: u8) {
    unsafe {
        for pixel in GFX_BUFFER.iter_mut() {
            *pixel = color;
        }
    }

    if unsafe { GOP_BACKEND } {
        if color == 0 {
            if let Some((fb_base, _width, height, stride, pf)) = gop_info() {
                let pixel = palette_pixel(0, pf);
                let fb = fb_base as *mut u32;
                for y in 0..height {
                    for x in 0..stride {
                        unsafe {
                            *fb.add(y * stride + x) = pixel;
                        }
                    }
                }
            }
        } else {
            for y in 0..SCREEN_H {
                for x in 0..SCREEN_W {
                    put_gop_pixel(x, y, color);
                }
            }
        }
        return;
    }

    let fb = FB_ADDR as *mut u8;
    for i in 0..(SCREEN_W * SCREEN_H) {
        unsafe {
            *fb.add(i) = color;
        }
    }
}

/// Set a single pixel
#[inline]
pub fn put_pixel(x: usize, y: usize, color: u8) {
    if x < SCREEN_W && y < SCREEN_H {
        unsafe {
            GFX_BUFFER[y * SCREEN_W + x] = color;
        }
        if unsafe { GOP_BACKEND } {
            put_gop_pixel(x, y, color);
            return;
        }

        unsafe {
            let fb = FB_ADDR as *mut u8;
            *fb.add(y * SCREEN_W + x) = color;
        }
    }
}

/// Get a pixel color
#[inline]
pub fn get_pixel(x: usize, y: usize) -> u8 {
    if x < SCREEN_W && y < SCREEN_H {
        unsafe { GFX_BUFFER[y * SCREEN_W + x] }
    } else {
        0
    }
}

/// Draw horizontal line
pub fn hline(x: usize, y: usize, len: usize, color: u8) {
    for i in 0..len {
        put_pixel(x + i, y, color);
    }
}

/// Draw vertical line
pub fn vline(x: usize, y: usize, len: usize, color: u8) {
    for i in 0..len {
        put_pixel(x, y + i, color);
    }
}

/// Draw line using Bresenham's algorithm
pub fn line(x0: isize, y0: isize, x1: isize, y1: isize, color: u8) {
    let mut x = x0;
    let mut y = y0;
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;

    loop {
        if x >= 0 && y >= 0 {
            put_pixel(x as usize, y as usize, color);
        }
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            if x == x1 {
                break;
            }
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            if y == y1 {
                break;
            }
            err += dx;
            y += sy;
        }
    }
}

/// Draw rectangle outline
pub fn rect(x: usize, y: usize, w: usize, h: usize, color: u8) {
    hline(x, y, w, color);
    hline(x, y + h - 1, w, color);
    vline(x, y, h, color);
    vline(x + w - 1, y, h, color);
}

/// Draw filled rectangle
pub fn fill_rect(x: usize, y: usize, w: usize, h: usize, color: u8) {
    for row in 0..h {
        hline(x, y + row, w, color);
    }
}

/// Draw circle outline (Midpoint algorithm)
pub fn circle(cx: isize, cy: isize, r: isize, color: u8) {
    let mut x = r;
    let mut y: isize = 0;
    let mut err = 1 - r;

    while x >= y {
        put_pixel_signed(cx + x, cy + y, color);
        put_pixel_signed(cx - x, cy + y, color);
        put_pixel_signed(cx + x, cy - y, color);
        put_pixel_signed(cx - x, cy - y, color);
        put_pixel_signed(cx + y, cy + x, color);
        put_pixel_signed(cx - y, cy + x, color);
        put_pixel_signed(cx + y, cy - x, color);
        put_pixel_signed(cx - y, cy - x, color);

        y += 1;
        if err < 0 {
            err += 2 * y + 1;
        } else {
            x -= 1;
            err += 2 * (y - x) + 1;
        }
    }
}

/// Draw filled circle
pub fn fill_circle(cx: isize, cy: isize, r: isize, color: u8) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                put_pixel_signed(cx + dx, cy + dy, color);
            }
        }
    }
}

/// Helper: put pixel with signed coords (clipped)
fn put_pixel_signed(x: isize, y: isize, color: u8) {
    if x >= 0 && y >= 0 && (x as usize) < SCREEN_W && (y as usize) < SCREEN_H {
        put_pixel(x as usize, y as usize, color);
    }
}

/// Draw a character using built-in 8x8 font
pub fn draw_char(x: usize, y: usize, ch: u8, color: u8) {
    let mut c = ch;
    // Map lowercase to uppercase (we only have glyphs for 32-95)
    if c.is_ascii_lowercase() {
        c -= 32; // a->A, b->B, etc.
    }
    if !(32..=95).contains(&c) {
        return;
    }
    let idx = (c - 32) as usize;
    let glyph = &FONT_8X8[idx * 8..idx * 8 + 8];
    for (row, &bits) in glyph.iter().enumerate().take(8) {
        for col in 0..8 {
            if bits & (0x80 >> col) != 0 {
                put_pixel(x + col, y + row, color);
            }
        }
    }
}

/// Draw a string
pub fn draw_string(x: usize, y: usize, s: &[u8], color: u8) {
    let mut cx = x;
    for &ch in s {
        if ch == b'\n' {
            // Not handled in graphics mode for simplicity
            continue;
        }
        draw_char(cx, y, ch, color);
        cx += 8;
        if cx + 8 > SCREEN_W {
            break;
        }
    }
}

unsafe fn set_mode_13h_registers() {
    // Full Mode 13h register dump from real VGA BIOS
    // Misc Output
    outb(0x3C2, 0x63);

    // Sequencer: reset, then program
    outb(0x3C4, 0x00);
    outb(0x3C5, 0x01); // Sync reset
    outb(0x3C4, 0x01);
    outb(0x3C5, 0x01); // 8 dot clock
    outb(0x3C4, 0x02);
    outb(0x3C5, 0x0F); // All planes
    outb(0x3C4, 0x03);
    outb(0x3C5, 0x00); // No char map
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x0E); // Chain-4 mode
    outb(0x3C4, 0x00);
    outb(0x3C5, 0x03); // End reset

    // Unlock CRTC
    outb(0x3D4, 0x11);
    let v = inb(0x3D5);
    outb(0x3D5, v & 0x7F);

    // CRTC registers - exact Mode 13h values
    let crtc: [u8; 25] = [
        0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x41, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x9C, 0x0E, 0x8F, 0x28, 0x40, 0x96, 0xB9, 0xA3, 0xFF,
    ];
    for (i, val) in crtc.iter().enumerate() {
        outb(0x3D4, i as u8);
        outb(0x3D5, *val);
    }

    // Graphics Controller
    let gc: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x05, 0x0F, 0xFF];
    for (i, val) in gc.iter().enumerate() {
        outb(0x3CE, i as u8);
        outb(0x3CF, *val);
    }

    // Attribute Controller
    let _ = inb(0x3DA); // Reset AC flip-flop
    let ac: [u8; 21] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E,
        0x0F, 0x41, 0x00, 0x0F, 0x00, 0x00,
    ];
    for (i, val) in ac.iter().enumerate() {
        let _ = inb(0x3DA); // Reset flip-flop each time
        outb(0x3C0, i as u8);
        outb(0x3C0, *val);
    }
    let _ = inb(0x3DA);
    outb(0x3C0, 0x20); // Enable video

    // Set default palette
    set_default_palette();
}

unsafe fn set_text_mode_registers() {
    // Miscellaneous Output
    outb(0x3C2, 0x67);

    // Sequencer
    let seq_data: [(u8, u8); 5] = [
        (0x00, 0x03),
        (0x01, 0x00),
        (0x02, 0x03),
        (0x03, 0x00),
        (0x04, 0x02),
    ];
    for (idx, val) in seq_data.iter() {
        outb(0x3C4, *idx);
        outb(0x3C5, *val);
    }

    // Unlock CRTC
    outb(0x3D4, 0x03);
    let val = inb(0x3D5);
    outb(0x3D5, val | 0x80);
    outb(0x3D4, 0x11);
    let val = inb(0x3D5);
    outb(0x3D5, val & !0x80);

    // CRTC for 80x25 text
    let crtc_data: [(u8, u8); 25] = [
        (0x00, 0x5F),
        (0x01, 0x4F),
        (0x02, 0x50),
        (0x03, 0x82),
        (0x04, 0x55),
        (0x05, 0x81),
        (0x06, 0xBF),
        (0x07, 0x1F),
        (0x08, 0x00),
        (0x09, 0x4F),
        (0x0A, 0x0D),
        (0x0B, 0x0E),
        (0x0C, 0x00),
        (0x0D, 0x00),
        (0x0E, 0x00),
        (0x0F, 0x00),
        (0x10, 0x9C),
        (0x11, 0x8E),
        (0x12, 0x8F),
        (0x13, 0x28),
        (0x14, 0x1F),
        (0x15, 0x96),
        (0x16, 0xB9),
        (0x17, 0xA3),
        (0x18, 0xFF),
    ];
    for (idx, val) in crtc_data.iter() {
        outb(0x3D4, *idx);
        outb(0x3D5, *val);
    }

    // Graphics Controller
    let gc_data: [(u8, u8); 9] = [
        (0x00, 0x00),
        (0x01, 0x00),
        (0x02, 0x00),
        (0x03, 0x00),
        (0x04, 0x00),
        (0x05, 0x10),
        (0x06, 0x0E),
        (0x07, 0x00),
        (0x08, 0xFF),
    ];
    for (idx, val) in gc_data.iter() {
        outb(0x3CE, *idx);
        outb(0x3CF, *val);
    }

    // Attribute Controller
    let _ = inb(0x3DA);
    let ac_data: [u8; 21] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E,
        0x3F, 0x0C, 0x00, 0x0F, 0x08, 0x00,
    ];
    for (i, val) in ac_data.iter().enumerate() {
        let _ = inb(0x3DA);
        outb(0x3C0, i as u8);
        outb(0x3C0, *val);
    }
    let _ = inb(0x3DA);
    outb(0x3C0, 0x20);

    // Restore VGA font by reloading text mode font
    // (The font data in plane 2 should still be intact)
    outb(0x3C4, 0x02);
    outb(0x3C5, 0x04); // Map mask = plane 2
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x06); // Memory mode
    outb(0x3CE, 0x04);
    outb(0x3CF, 0x02); // Read map = plane 2
    outb(0x3CE, 0x05);
    outb(0x3CF, 0x00); // Mode register
    outb(0x3CE, 0x06);
    outb(0x3CF, 0x0C); // Misc register

    // Reset to normal text mode access
    outb(0x3C4, 0x02);
    outb(0x3C5, 0x03);
    outb(0x3C4, 0x04);
    outb(0x3C5, 0x02);
    outb(0x3CE, 0x04);
    outb(0x3CF, 0x00);
    outb(0x3CE, 0x05);
    outb(0x3CF, 0x10);
    outb(0x3CE, 0x06);
    outb(0x3CF, 0x0E);
}

/// Set default 16-color palette (CGA compatible)
unsafe fn set_default_palette() {
    outb(0x3C8, 0); // Start at color 0

    // Standard 16 CGA colors (R, G, B values 0-63)
    let palette: [(u8, u8, u8); 16] = [
        (0, 0, 0),    // 0  Black
        (0, 0, 42),   // 1  Blue
        (0, 42, 0),   // 2  Green
        (0, 42, 42),  // 3  Cyan
        (42, 0, 0),   // 4  Red
        (42, 0, 42),  // 5  Magenta
        (42, 21, 0),  // 6  Brown
        (42, 42, 42), // 7  Light Gray
        (21, 21, 21), // 8  Dark Gray
        (21, 21, 63), // 9  Light Blue
        (21, 63, 21), // 10 Light Green
        (21, 63, 63), // 11 Light Cyan
        (63, 21, 21), // 12 Light Red
        (63, 21, 63), // 13 Pink
        (63, 63, 21), // 14 Yellow
        (63, 63, 63), // 15 White
    ];

    for (r, g, b) in palette.iter() {
        outb(0x3C9, *r);
        outb(0x3C9, *g);
        outb(0x3C9, *b);
    }

    // Colors 16-255: grayscale ramp + color gradients
    for i in 16u8..=255 {
        let r = ((i as u16 - 16) * 63 / 239) as u8;
        let g = (((255 - i) as u16) * 63 / 239) as u8;
        let b = ((i as u16).wrapping_mul(3) % 64) as u8;
        outb(0x3C9, r);
        outb(0x3C9, g);
        outb(0x3C9, b);
    }
}

/// Launch interactive graphics mode
pub fn run_interactive() {
    enter_mode13h();
    clear(0); // Black background

    // Draw welcome
    draw_string(80, 8, b"AGfx - VeyOS Graphics", 14);
    draw_string(60, 20, b"Arrows=Move Space=Draw Q=Quit", 7);
    draw_string(88, 30, b"D=Demo M=Moon T=Text", 7);

    let mut cx: usize = 160; // Cursor X
    let mut cy: usize = 100; // Cursor Y
    let mut color: u8 = 15; // Current color (white)
    let mut prev_pixel: u8 = 0;

    // Draw initial cursor
    draw_cursor(cx, cy, color);

    loop {
        // Poll keyboard
        let scancode = poll_key();
        if scancode == 0 {
            continue;
        }

        // Erase cursor
        put_pixel(cx, cy, prev_pixel);

        match scancode {
            0x01 | 0x10 => {
                // ESC or Q
                enter_text_mode();
                return;
            }

            0x48 => {
                if cy > 2 {
                    cy -= 2;
                }
            } // Up
            0x50 => {
                if cy < SCREEN_H - 3 {
                    cy += 2;
                }
            } // Down
            0x4B => {
                if cx > 2 {
                    cx -= 2;
                }
            } // Left
            0x4D => {
                if cx < SCREEN_W - 3 {
                    cx += 2;
                }
            } // Right

            0x39 => {
                // Space - draw pixel
                put_pixel(cx, cy, color);
                // Also draw a small dot for visibility
                put_pixel(cx + 1, cy, color);
                put_pixel(cx, cy + 1, color);
                put_pixel(cx + 1, cy + 1, color);
            }

            // Number keys for color
            0x02 => color = 1,  // 1 = Blue
            0x03 => color = 2,  // 2 = Green
            0x04 => color = 3,  // 3 = Cyan
            0x05 => color = 4,  // 4 = Red
            0x06 => color = 5,  // 5 = Magenta
            0x07 => color = 6,  // 6 = Brown
            0x08 => color = 14, // 7 = Yellow
            0x09 => color = 15, // 8 = White
            0x0A => color = 10, // 9 = Light Green

            0x2E => {
                // C = clear
                clear(0);
                draw_string(4, 4, b"Cleared!", 7);
            }

            0x20 => {
                // D = demo scene
                draw_demo();
            }

            0x32 => {
                // M = moon
                draw_moon();
            }

            0x14 => {
                // T = text demo
                draw_text_demo();
            }

            0x21 => {
                // F = fill demo
                draw_fill_demo();
            }

            _ => {}
        }

        // Save pixel under cursor and draw cursor
        prev_pixel = get_pixel(cx, cy);
        draw_cursor(cx, cy, color);
    }
}

/// Draw cursor crosshair
fn draw_cursor(x: usize, y: usize, color: u8) {
    put_pixel(x, y, color);
    if x > 0 {
        put_pixel(x - 1, y, color);
    }
    if x < SCREEN_W - 1 {
        put_pixel(x + 1, y, color);
    }
    if y > 0 {
        put_pixel(x, y - 1, color);
    }
    if y < SCREEN_H - 1 {
        put_pixel(x, y + 1, color);
    }
}

/// Poll keyboard for a scancode (returns 0 if none)
fn poll_key() -> u8 {
    unsafe {
        let status = inb(0x64);
        if status & 1 != 0 {
            let code = inb(0x60);
            if code & 0x80 == 0 {
                // Key press only
                return code;
            }
        }
    }
    0
}

/// Draw a demo scene showing off graphics primitives
fn draw_demo() {
    clear(0);

    // Title
    draw_string(84, 4, b"AGfx Demo Scene", 14);

    // Filled rectangles
    fill_rect(10, 25, 60, 40, 1); // Blue
    fill_rect(20, 35, 60, 40, 9); // Light blue
    fill_rect(30, 45, 60, 40, 3); // Cyan

    // Outlined rectangles
    rect(110, 25, 80, 60, 4);
    rect(115, 30, 70, 50, 12);
    rect(120, 35, 60, 40, 14);

    // Circles
    fill_circle(260, 55, 30, 2); // Green filled
    circle(260, 55, 35, 10); // Light green outline
    circle(260, 55, 40, 7); // Gray outline

    // Lines - star pattern
    for i in 0..12 {
        let angle_x = [0isize, 13, 24, 30, 24, 13, 0, -13, -24, -30, -24, -13];
        let angle_y = [-30isize, -24, -13, 0, 13, 24, 30, 24, 13, 0, -13, -24];
        let color = (i as u8 % 15) + 1;
        line(160, 150, 160 + angle_x[i] * 2, 150 + angle_y[i] * 2, color);
    }

    // Gradient bar
    for x in 0..256 {
        vline(32 + x, 110, 15, x as u8);
    }
    draw_string(120, 130, b"256 Colors", 15);

    // Info
    draw_string(4, 190, b"320x200 Mode 13h - Press any key", 8);
}

/// Draw the moon!
fn draw_moon() {
    clear(0);

    // Starfield
    let mut seed: u32 = 12345;
    for _ in 0..80 {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        let x = (seed >> 16) % SCREEN_W as u32;
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        let y = (seed >> 16) % SCREEN_H as u32;
        let brightness = ((seed >> 8) % 3) as u8 + 7;
        put_pixel(x as usize, y as usize, brightness);
    }

    // Moon - large filled circle
    fill_circle(160, 90, 50, 14); // Yellow moon

    // Craters (darker circles on the moon)
    fill_circle(145, 75, 8, 6); // Brown crater
    fill_circle(175, 85, 6, 6);
    fill_circle(155, 100, 10, 6);
    fill_circle(170, 70, 4, 6);

    // Crater highlights
    circle(145, 75, 8, 14);
    circle(175, 85, 6, 14);
    circle(155, 100, 10, 14);

    // Glow around moon
    circle(160, 90, 55, 6);
    circle(160, 90, 58, 8);

    // Text
    draw_string(96, 160, b"The moon rises.", 14);
    draw_string(76, 175, b"VeyOS Graphics Mode", 7);
    draw_string(108, 190, b"Press any key", 8);
}

/// Text rendering demo
fn draw_text_demo() {
    clear(0);

    draw_string(60, 10, b"AGfx Text Rendering", 14);
    draw_string(8, 30, b"ABCDEFGHIJKLMNOPQRSTUVWXYZ", 15);
    draw_string(8, 42, b"abcdefghijklmnopqrstuvwxyz", 7);
    draw_string(8, 54, b"0123456789 !@#$%^&*()", 10);

    // Color showcase
    for i in 0..16u8 {
        let x = 8 + (i as usize) * 18;
        fill_rect(x, 75, 16, 16, i);
        draw_char(x + 4, 95, b'0' + (i % 10), 15);
    }

    draw_string(8, 115, b"VeyOS v0.1.0", 11);
    draw_string(8, 130, b"VeyOS Bare-Metal Kernel", 13);
    draw_string(8, 145, b"ATask System Monitor", 9);
    draw_string(8, 160, b"AGfx Graphics Engine", 14);

    draw_string(76, 185, b"VeyOS 64-bit System.", 14);
}

/// Fill rectangle demo
fn draw_fill_demo() {
    clear(0);

    // Overlapping transparent-like rectangles
    for i in 0..15u8 {
        let x = 10 + (i as usize) * 18;
        let y = 10 + (i as usize) * 10;
        fill_rect(x, y, 60, 40, i + 1);
    }

    draw_string(100, 185, b"Fill Demo", 14);
}

// Built-in 8x8 font (ASCII 32-127): 8 bytes per character, 1 byte per row (MSB = left)
#[rustfmt::skip]
static FONT_8X8: [u8; 512] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00,
    0x6C, 0x6C, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x6C, 0x6C, 0xFE, 0x6C, 0xFE, 0x6C, 0x6C, 0x00,
    0x18, 0x7E, 0xC0, 0x7C, 0x06, 0xFC, 0x18, 0x00,
    0x00, 0xC6, 0xCC, 0x18, 0x30, 0x66, 0xC6, 0x00,
    0x38, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0x76, 0x00,
    0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00,
    0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00,
    0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00,
    0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30,
    0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00,
    0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x80, 0x00,
    0x7C, 0xC6, 0xCE, 0xDE, 0xF6, 0xE6, 0x7C, 0x00,
    0x18, 0x38, 0x78, 0x18, 0x18, 0x18, 0x7E, 0x00,
    0x7C, 0xC6, 0x06, 0x1C, 0x70, 0xC6, 0xFE, 0x00,
    0x7C, 0xC6, 0x06, 0x3C, 0x06, 0xC6, 0x7C, 0x00,
    0x1C, 0x3C, 0x6C, 0xCC, 0xFE, 0x0C, 0x1E, 0x00,
    0xFE, 0xC0, 0xFC, 0x06, 0x06, 0xC6, 0x7C, 0x00,
    0x38, 0x60, 0xC0, 0xFC, 0xC6, 0xC6, 0x7C, 0x00,
    0xFE, 0xC6, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x00,
    0x7C, 0xC6, 0xC6, 0x7C, 0xC6, 0xC6, 0x7C, 0x00,
    0x7C, 0xC6, 0xC6, 0x7E, 0x06, 0x0C, 0x78, 0x00,
    0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x00,
    0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x30,
    0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00,
    0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00,
    0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00,
    0x7C, 0xC6, 0x0C, 0x18, 0x18, 0x00, 0x18, 0x00,
    0x7C, 0xC6, 0xDE, 0xDE, 0xDC, 0xC0, 0x7C, 0x00,
    0x38, 0x6C, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0x00,
    0xFC, 0x66, 0x66, 0x7C, 0x66, 0x66, 0xFC, 0x00,
    0x3C, 0x66, 0xC0, 0xC0, 0xC0, 0x66, 0x3C, 0x00,
    0xF8, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0xF8, 0x00,
    0xFE, 0x62, 0x68, 0x78, 0x68, 0x62, 0xFE, 0x00,
    0xFE, 0x62, 0x68, 0x78, 0x68, 0x60, 0xF0, 0x00,
    0x3C, 0x66, 0xC0, 0xCE, 0xC6, 0x66, 0x3E, 0x00,
    0xC6, 0xC6, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0x00,
    0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00,
    0x1E, 0x0C, 0x0C, 0x0C, 0xCC, 0xCC, 0x78, 0x00,
    0xE6, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0xE6, 0x00,
    0xF0, 0x60, 0x60, 0x60, 0x62, 0x66, 0xFE, 0x00,
    0xC6, 0xEE, 0xFE, 0xD6, 0xC6, 0xC6, 0xC6, 0x00,
    0xC6, 0xE6, 0xF6, 0xDE, 0xCE, 0xC6, 0xC6, 0x00,
    0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00,
    0xFC, 0x66, 0x66, 0x7C, 0x60, 0x60, 0xF0, 0x00,
    0x7C, 0xC6, 0xC6, 0xC6, 0xD6, 0xDE, 0x7C, 0x06,
    0xFC, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0xE6, 0x00,
    0x7C, 0xC6, 0x60, 0x38, 0x0C, 0xC6, 0x7C, 0x00,
    0x7E, 0x5A, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00,
    0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00,
    0xC6, 0xC6, 0xC6, 0xC6, 0x6C, 0x38, 0x10, 0x00,
    0xC6, 0xC6, 0xC6, 0xD6, 0xFE, 0xEE, 0xC6, 0x00,
    0xC6, 0x6C, 0x38, 0x38, 0x6C, 0xC6, 0xC6, 0x00,
    0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x00,
    0xFE, 0xC6, 0x8C, 0x18, 0x32, 0x66, 0xFE, 0x00,
    0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00,
    0xC0, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x02, 0x00,
    0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00,
    0x10, 0x38, 0x6C, 0xC6, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF,
];
