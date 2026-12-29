#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_bgra(bytes: [u8; 4]) -> Self {
        Self {
            r: bytes[2],
            g: bytes[1],
            b: bytes[0],
            a: bytes[3],
        }
    }

    pub fn to_hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// 配置序列化用：不透明时输出 6 位，带透明度时输出 8 位。
    pub fn to_hex_with_alpha(&self) -> String {
        if self.a == 255 {
            self.to_hex()
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// 解析以 `#` 开头的 3 / 6 / 8 位十六进制颜色。
    pub fn parse_hex(s: &str) -> Option<Self> {
        let hex = s.trim().strip_prefix('#')?;
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Self::new(r, g, b, 255))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::new(r, g, b, 255))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Self::new(r, g, b, a))
            }
            _ => None,
        }
    }

    pub fn to_rgb_string(&self) -> String {
        format!("rgb({}, {}, {})", self.r, self.g, self.b)
    }
}

/// 将 IEEE-754 半精度浮点 (FP16) 解码为 f32，用于解析 HDR 帧缓冲。
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = ((bits >> 10) & 0x1F) as u32;
    let mant = (bits & 0x03FF) as u32;

    match exp {
        0 => {
            if mant == 0 {
                f32::from_bits(sign)
            } else {
                let value = (mant as f32) * (1.0 / 16_777_216.0);
                if sign != 0 {
                    -value
                } else {
                    value
                }
            }
        }
        31 => 0.0,
        _ => f32::from_bits(sign | ((exp + 112) << 23) | (mant << 13)),
    }
}

/// 使用 Narkowicz ACES 电影级色调映射将线性 HDR (scRGB) 亮度压缩到标准 sRGB。
pub fn linear_hdr_to_srgb_u8(linear: f32) -> u8 {
    let x = linear.max(0.0);
    let mapped = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
    let clamped = mapped.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

pub fn f16_hdr_to_srgb_u8(bits: u16) -> u8 {
    linear_hdr_to_srgb_u8(f16_to_f32(bits))
}

#[cfg(test)]
mod tests {
    use super::Rgba;

    #[test]
    fn parse_hex_supports_short_rgb_and_rgba() {
        assert_eq!(
            Rgba::parse_hex(" #abc "),
            Some(Rgba::new(0xAA, 0xBB, 0xCC, 255))
        );
        assert_eq!(
            Rgba::parse_hex("#112233"),
            Some(Rgba::new(0x11, 0x22, 0x33, 255))
        );
        assert_eq!(
            Rgba::parse_hex("#11223344"),
            Some(Rgba::new(0x11, 0x22, 0x33, 0x44))
        );
        assert_eq!(Rgba::parse_hex("112233"), None);
        assert_eq!(Rgba::parse_hex("#12345"), None);
    }

    #[test]
    fn to_hex_with_alpha_omits_opaque_alpha() {
        assert_eq!(
            Rgba::new(0x11, 0x22, 0x33, 255).to_hex_with_alpha(),
            "#112233"
        );
        assert_eq!(
            Rgba::new(0x11, 0x22, 0x33, 0x44).to_hex_with_alpha(),
            "#11223344"
        );
    }
}
