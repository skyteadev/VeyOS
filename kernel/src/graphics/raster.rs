#[cfg(test)]
mod tests {
    use super::{Canvas, Color, FramebufferLayout, PixelFormat};

    #[test]
    fn clips_pixels_and_respects_padded_pitch() {
        let mut pixels = [0xdead_beefu32; 18];
        let mut canvas = Canvas::new(&mut pixels, 4, 3, 6, PixelFormat::Rgbx).unwrap();
        assert!(canvas.set_pixel(3, 2, Color::rgb(1, 2, 3)));
        assert!(!canvas.set_pixel(4, 2, Color::rgb(7, 8, 9)));
        assert!(!canvas.set_pixel(0, 3, Color::rgb(7, 8, 9)));
        assert_eq!(canvas.pixels()[15], 0x0003_0201);
        drop(canvas);
        assert_eq!(pixels[4], 0xdead_beef);
        assert_eq!(pixels[5], 0xdead_beef);
        assert_eq!(pixels[11], 0xdead_beef);
    }

    #[test]
    fn converts_rgb_and_bgr_memory_order() {
        let mut rgb = [0u32; 1];
        let mut bgr = [0u32; 1];
        Canvas::new(&mut rgb, 1, 1, 1, PixelFormat::Rgbx)
            .unwrap()
            .set_pixel(0, 0, Color::rgb(0x12, 0x34, 0x56));
        Canvas::new(&mut bgr, 1, 1, 1, PixelFormat::Bgrx)
            .unwrap()
            .set_pixel(0, 0, Color::rgb(0x12, 0x34, 0x56));
        assert_eq!(rgb[0], 0x0056_3412);
        assert_eq!(bgr[0], 0x0012_3456);
    }

    #[test]
    fn rectangle_clips_at_each_screen_edge() {
        let mut pixels = [0u32; 20];
        let mut canvas = Canvas::new(&mut pixels, 5, 4, 5, PixelFormat::Rgbx).unwrap();
        canvas.fill_rect(-2, -1, 5, 4, Color::rgb(9, 8, 7));
        assert_eq!(canvas.get_pixel(0, 0), Some(Color::rgb(9, 8, 7)));
        assert_eq!(canvas.get_pixel(2, 2), Some(Color::rgb(9, 8, 7)));
        assert_eq!(canvas.get_pixel(3, 2), Some(Color::rgb(0, 0, 0)));
        assert_eq!(canvas.get_pixel(0, 3), Some(Color::rgb(0, 0, 0)));
    }

    #[test]
    fn validates_framebuffer_size_and_physical_bounds() {
        let ok = FramebufferLayout::new(0x8000_0000, 1280, 800, 1296, 4_147_200, 1);
        assert_eq!(ok.unwrap().byte_len, 4_147_200);
        assert!(FramebufferLayout::new(0, 640, 480, 640, 1_228_800, 0).is_none());
        assert!(FramebufferLayout::new(0x8000_0000, 1280, 800, 1280, 1, 1).is_none());
        assert!(
            FramebufferLayout::new(0xFFFF_FFFF_FFFF_F000, 640, 480, 640, u64::MAX, 0).is_none()
        );
        assert!(FramebufferLayout::new(0x1000, 640, 480, 640, 1_228_800, 3).is_none());
    }

    #[test]
    fn lines_and_outline_clip_without_writing_padding() {
        let mut pixels = [0xaaaa_aaaau32; 24];
        let mut canvas = Canvas::new(&mut pixels, 4, 4, 6, PixelFormat::Rgbx).unwrap();
        let red = Color::rgb(255, 0, 0);
        canvas.hline(-2, 0, 4, red);
        canvas.vline(3, 1, 8, red);
        canvas.rect(1, 1, 2, 2, Color::rgb(0, 255, 0));
        assert_eq!(canvas.get_pixel(0, 0), Some(red));
        assert_eq!(canvas.get_pixel(3, 3), Some(red));
        assert_eq!(canvas.get_pixel(1, 1), Some(Color::rgb(0, 255, 0)));
        drop(canvas);
        for row in 0..4 {
            assert_eq!(pixels[row * 6 + 4], 0xaaaa_aaaa);
        }
    }

    #[test]
    fn alpha_blend_uses_source_alpha() {
        let mut pixels = [0u32; 1];
        let mut canvas = Canvas::new(&mut pixels, 1, 1, 1, PixelFormat::Rgbx).unwrap();
        canvas.set_pixel(0, 0, Color::rgb(0, 0, 200));
        canvas.blend_pixel(0, 0, Color::rgba(200, 100, 0, 128));
        assert_eq!(canvas.get_pixel(0, 0), Some(Color::rgb(100, 50, 100)));
    }

    #[test]
    fn rejects_invalid_dimensions_pitch_and_overflow() {
        let mut pixels = [0u32; 4];
        assert!(Canvas::new(&mut pixels, 0, 1, 1, PixelFormat::Rgbx).is_none());
        assert!(Canvas::new(&mut pixels, 2, 2, 1, PixelFormat::Rgbx).is_none());
        assert!(Canvas::new(&mut pixels, 3, 2, 3, PixelFormat::Rgbx).is_none());
        assert!(Canvas::new(&mut pixels, usize::MAX, 2, usize::MAX, PixelFormat::Rgbx).is_none());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramebufferLayout {
    pub base: u64,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub byte_len: usize,
    pub format: PixelFormat,
}

impl FramebufferLayout {
    pub fn new(
        base: u64,
        width: u32,
        height: u32,
        stride: u32,
        framebuffer_size: u64,
        pixel_format: u32,
    ) -> Option<Self> {
        let format = PixelFormat::from_uefi(pixel_format)?;
        let width = width as usize;
        let height = height as usize;
        let stride = stride as usize;
        if base == 0
            || width == 0
            || height == 0
            || base & 3 != 0
            || width > 16_384
            || height > 16_384
            || stride < width
        {
            return None;
        }
        let byte_len = stride
            .checked_mul(height)?
            .checked_mul(core::mem::size_of::<u32>())?;
        if byte_len > 64 * 1024 * 1024 || (byte_len as u64) > framebuffer_size {
            return None;
        }
        let end = base.checked_add(byte_len as u64)?;
        if end > (1u64 << 52) {
            return None;
        }
        Some(Self {
            base,
            width,
            height,
            stride,
            byte_len,
            format,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// Memory byte order R, G, B, reserved (UEFI format 0).
    Rgbx,
    /// Memory byte order B, G, R, reserved (UEFI format 1).
    Bgrx,
}

impl PixelFormat {
    pub const fn from_uefi(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Rgbx),
            1 => Some(Self::Bgrx),
            _ => None,
        }
    }

    pub(crate) fn pack(self, color: Color) -> u32 {
        match self {
            Self::Rgbx => ((color.b as u32) << 16) | ((color.g as u32) << 8) | color.r as u32,
            Self::Bgrx => ((color.r as u32) << 16) | ((color.g as u32) << 8) | color.b as u32,
        }
    }

    pub(crate) fn unpack(self, pixel: u32) -> Color {
        match self {
            Self::Rgbx => Color::rgb(pixel as u8, (pixel >> 8) as u8, (pixel >> 16) as u8),
            Self::Bgrx => Color::rgb((pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    stride: usize,
    format: PixelFormat,
}

impl<'a> Canvas<'a> {
    pub fn new(
        pixels: &'a mut [u32],
        width: usize,
        height: usize,
        stride: usize,
        format: PixelFormat,
    ) -> Option<Self> {
        if width == 0 || height == 0 || stride < width {
            return None;
        }
        let len = stride.checked_mul(height)?;
        if len > pixels.len() {
            return None;
        }
        Some(Self {
            pixels,
            width,
            height,
            stride,
            format,
        })
    }

    pub fn dimensions(&self) -> (usize, usize, usize) {
        (self.width, self.height, self.stride)
    }

    pub fn pixels(&self) -> &[u32] {
        self.pixels
    }

    pub fn set_pixel(&mut self, x: usize, y: usize, color: Color) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let Some(index) = y
            .checked_mul(self.stride)
            .and_then(|row| row.checked_add(x))
        else {
            return false;
        };
        if index >= self.pixels.len() {
            return false;
        }
        self.pixels[index] = self.format.pack(color);
        true
    }

    pub fn get_pixel(&self, x: usize, y: usize) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = y.checked_mul(self.stride)?.checked_add(x)?;
        self.pixels
            .get(index)
            .copied()
            .map(|p| self.format.unpack(p))
    }

    pub fn clear(&mut self, color: Color) {
        let pixel = self.format.pack(color);
        for y in 0..self.height {
            let row = y * self.stride;
            self.pixels[row..row + self.width].fill(pixel);
        }
    }

    pub fn hline(&mut self, x: i32, y: i32, length: u32, color: Color) {
        self.fill_rect(x, y, length, 1, color);
    }

    pub fn vline(&mut self, x: i32, y: i32, length: u32, color: Color) {
        self.fill_rect(x, y, 1, length, color);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, width: u32, height: u32, color: Color) {
        let x0 = (x as i64).max(0) as usize;
        let y0 = (y as i64).max(0) as usize;
        let x1 = ((x as i64) + (width as i64)).clamp(0, self.width as i64) as usize;
        let y1 = ((y as i64) + (height as i64)).clamp(0, self.height as i64) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let pixel = self.format.pack(color);
        for row in y0..y1 {
            let start = row * self.stride + x0;
            self.pixels[start..start + (x1 - x0)].fill(pixel);
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, width: u32, height: u32, color: Color) {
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
        let Some(destination) = self.get_pixel(x, y) else {
            return false;
        };
        let alpha = source.a as u32;
        let inverse = 255 - alpha;
        let blend =
            |src: u8, dst: u8| ((src as u32 * alpha + dst as u32 * inverse + 127) / 255) as u8;
        self.set_pixel(
            x,
            y,
            Color::rgb(
                blend(source.r, destination.r),
                blend(source.g, destination.g),
                blend(source.b, destination.b),
            ),
        )
    }
}
