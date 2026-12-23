//! Colours. Stored as linear RGB floats; constructors take the sRGB values artists use.

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

impl Color {
    pub const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0 };
    pub const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0 };

    /// Linear RGB, each 0..1 (or above for bright lights).
    pub const fn linear(r: f32, g: f32, b: f32) -> Color {
        Color { r, g, b }
    }

    /// sRGB bytes, as in an image editor.
    pub fn rgb8(r: u8, g: u8, b: u8) -> Color {
        Color { r: to_linear(r as f32 / 255.0), g: to_linear(g as f32 / 255.0), b: to_linear(b as f32 / 255.0) }
    }

    /// `0xRRGGBB`.
    pub fn hex(v: u32) -> Color {
        Color::rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    pub fn to_rgb8(self) -> [u8; 3] {
        let f = |c: f32| (to_srgb(c.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8;
        [f(self.r), f(self.g), f(self.b)]
    }

    pub fn scale(self, s: f32) -> Color {
        Color { r: self.r * s, g: self.g * s, b: self.b * s }
    }

    /// How bright the colour is to the eye: its relative luminance (Rec. 709 weights on the
    /// linear values), 1 for white, and above 1 for bright light.
    pub fn luma(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }

    pub fn lerp(self, o: Color, t: f32) -> Color {
        Color { r: self.r + (o.r - self.r) * t, g: self.g + (o.g - self.g) * t, b: self.b + (o.b - self.b) * t }
    }

    /// OKLab coordinates, used to measure how different two colours look.
    pub fn oklab(self) -> [f32; 3] {
        let l = 0.412_221_46 * self.r + 0.536_332_55 * self.g + 0.051_445_995 * self.b;
        let m = 0.211_903_5 * self.r + 0.680_699_5 * self.g + 0.107_396_96 * self.b;
        let s = 0.088_302_46 * self.r + 0.281_718_85 * self.g + 0.629_978_7 * self.b;
        let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
        [
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        ]
    }
}
