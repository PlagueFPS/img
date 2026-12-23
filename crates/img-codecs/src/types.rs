use std::path::Path;

use img_core::Parallelism;

use crate::error::CodecError;

pub const MAX_INPUT_PIXELS: u64 = 268_402_689;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputFormat {
    Webp,
    Avif,
    Jpeg,
    Png,
    Gif,
    Tiff,
    Svg,
}

impl InputFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Gif => "gif",
            Self::Tiff => "tiff",
            Self::Svg => "svg",
        }
    }

    pub fn detect(bytes: &[u8], path: Option<&Path>) -> Option<Self> {
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Some(Self::Webp);
        }
        if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
            return Some(Self::Png);
        }
        if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
            return Some(Self::Jpeg);
        }
        if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
            return Some(Self::Gif);
        }
        if bytes.len() >= 4
            && (&bytes[0..4] == b"II*\x00"
                || &bytes[0..4] == b"MM\x00*"
                || &bytes[0..4] == b"II+\x00"
                || &bytes[0..4] == b"MM\x00+")
        {
            return Some(Self::Tiff);
        }
        if is_avif_magic(bytes) {
            return Some(Self::Avif);
        }
        if is_svg_content(bytes, path) {
            return Some(Self::Svg);
        }
        None
    }
}

fn is_avif_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = if box_size == 0 || box_size > bytes.len() {
        bytes.len().min(64)
    } else {
        box_size.min(bytes.len())
    };
    if end < 12 {
        return false;
    }
    let major = &bytes[8..12];
    if matches!(major, b"avif" | b"avis") {
        return true;
    }
    if end >= 16 {
        let mut offset = 16;
        while offset + 4 <= end {
            let brand = &bytes[offset..offset + 4];
            if matches!(brand, b"avif" | b"avis") {
                return true;
            }
            offset += 4;
        }
    }
    false
}

fn is_svg_content(bytes: &[u8], path: Option<&Path>) -> bool {
    let has_svg_ext = path
        .and_then(Path::extension)
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("svgz"));

    // Gzipped SVGZ magic bytes when extension is .svgz or .svg.
    if has_svg_ext && bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        return true;
    }

    let prefix_len = bytes.len().min(1024);
    let Ok(prefix) = std::str::from_utf8(&bytes[..prefix_len]) else {
        return false;
    };
    let trimmed = prefix.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with("<svg") {
        return true;
    }
    if (trimmed.starts_with("<?xml")
        || trimmed.starts_with("<!--")
        || trimmed.starts_with("<!DOCTYPE"))
        && (prefix.contains("<svg") || has_svg_ext)
    {
        return true;
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMetadata {
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
    pub orientation: u16,
}

impl Default for ImageMetadata {
    fn default() -> Self {
        Self {
            icc: None,
            exif: None,
            xmp: None,
            orientation: 1,
        }
    }
}

impl ImageMetadata {
    pub const fn has_exif(&self) -> bool {
        self.exif.is_some()
    }

    pub const fn has_icc(&self) -> bool {
        self.icc.is_some()
    }

    pub const fn has_xmp(&self) -> bool {
        self.xmp.is_some()
    }

    pub const fn is_empty(&self) -> bool {
        self.icc.is_none() && self.exif.is_none() && self.xmp.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationData {
    pub frames: Vec<Frame>,
    pub loop_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub has_alpha: bool,
    pub metadata: ImageMetadata,
    pub animation: Option<AnimationData>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeInfo {
    pub format: InputFormat,
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub orientation: u16,
    pub animated: bool,
    pub frame_count: u32,
    pub frame_delays_ms: Vec<u32>,
    pub loop_count: u32,
    pub has_exif: bool,
    pub has_icc: bool,
    pub has_xmp: bool,
}

impl ProbeInfo {
    pub const fn auto_oriented_dimensions(&self) -> (u32, u32) {
        if matches!(self.orientation, 5..=8) {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodeOptions {
    pub density: f32,
    pub target_width: Option<u32>,
    pub target_height: Option<u32>,
    pub max_pixels: u64,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            density: 72.0,
            target_width: None,
            target_height: None,
            max_pixels: MAX_INPUT_PIXELS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeOptions {
    pub quality: u8,
    pub effort: u8,
    pub compression: u8,
    pub lossless: bool,
    pub palette: bool,
    pub progressive: bool,
    pub preserve_metadata: bool,
    /// Does not change the output.
    pub parallelism: Parallelism,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            quality: 80,
            effort: 4,
            compression: 9,
            lossless: false,
            palette: false,
            progressive: false,
            preserve_metadata: false,
            parallelism: Parallelism::default(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EncodeInput<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
    pub has_alpha: bool,
    pub metadata: &'a ImageMetadata,
    pub animation: Option<&'a AnimationData>,
}

impl EncodeInput<'_> {
    /// For encoders that rely on `rgba` having all pixels of a still image, and no more.
    pub(crate) fn check_size(&self, format: &'static str) -> Result<(), CodecError> {
        let (width, height) = (self.width, self.height);
        if width == 0 || height == 0 {
            return Err(CodecError::InvalidDimensions { width, height });
        }
        let expected = u128::from(width) * u128::from(height) * 4;
        if self.rgba.len() as u128 != expected {
            return Err(CodecError::Encode {
                format,
                message: format!(
                    "{width}x{height} takes {expected} bytes of RGBA, but there are {}",
                    self.rgba.len()
                ),
            });
        }
        Ok(())
    }
}

pub fn check_pixel_limit(width: u32, height: u32, max_pixels: u64) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidDimensions { width, height });
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > max_pixels {
        return Err(CodecError::ImageTooLarge {
            width,
            height,
            pixels,
            max_pixels,
        });
    }
    Ok(pixels)
}

pub fn try_alloc_bytes(byte_len: usize) -> Result<Vec<u8>, CodecError> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(byte_len)
        .map_err(|err| CodecError::AllocationFailed {
            bytes: byte_len,
            reason: err.to_string(),
        })?;
    buf.resize(byte_len, 0);
    Ok(buf)
}

pub fn try_alloc_rgba(width: u32, height: u32, max_pixels: u64) -> Result<Vec<u8>, CodecError> {
    let pixels = check_pixel_limit(width, height, max_pixels)?;
    let byte_len = pixels
        .checked_mul(4)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(CodecError::ImageTooLarge {
            width,
            height,
            pixels,
            max_pixels,
        })?;
    try_alloc_bytes(byte_len)
}

pub fn rgba_has_transparency(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().any(|px| px[3] < 255)
}
