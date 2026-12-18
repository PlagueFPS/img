//! WebP to 8-bit RGBA, plus fast header-only probing.

use crate::error::{Error, Result};
use crate::riff::{Bitstream, Container, ImageChunk};
use crate::{lossless, lossy, slice, vec};

/// Metadata chunks extracted from a decoded WebP container.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecodedWebpMetadata {
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
}

/// Decoded still WebP image in 8-bit RGBA format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedWebp {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows from the top, not premultiplied.
    pub rgba: Vec<u8>,
    pub has_alpha: bool,
    pub metadata: DecodedWebpMetadata,
}

/// Header-only summary returned by [`probe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebpInfo {
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub animated: bool,
    pub has_icc: bool,
    pub has_exif: bool,
    pub has_xmp: bool,
}

enum Frame<'a> {
    Lossy {
        header: lossy::decoder::Header<'a>,
        alpha: Option<&'a [u8]>,
    },
    Lossless(lossless::decoder::Header<'a>),
}

impl<'a> Frame<'a> {
    fn new(chunk: ImageChunk<'a>) -> Result<Self> {
        Ok(match chunk.bitstream {
            Bitstream::Lossy { image, alpha } => Self::Lossy {
                header: lossy::decoder::Header::parse(image, chunk.declared_len)?,
                alpha,
            },
            Bitstream::Lossless { image } => {
                Self::Lossless(lossless::decoder::Header::parse(image)?)
            }
        })
    }

    fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Lossy { header, .. } => (header.width.into(), header.height.into()),
            Self::Lossless(header) => (header.width.into(), header.height.into()),
        }
    }

    const fn has_alpha(&self) -> bool {
        match self {
            Self::Lossy { alpha, .. } => alpha.is_some(),
            Self::Lossless(header) => header.has_alpha,
        }
    }
}

/// Fast header-only probe returning image dimensions and container feature flags
/// without decoding pixel data.
pub fn probe(bytes: &[u8]) -> Result<WebpInfo> {
    let container = Container::new(bytes)?;
    if let Some(canvas) = container.canvas {
        let animated = canvas.is_animated() || container.has_anim_chunk();
        return Ok(WebpInfo {
            width: canvas.width,
            height: canvas.height,
            has_alpha: canvas.has_alpha(),
            animated,
            has_icc: canvas.has_icc(),
            has_exif: canvas.has_exif(),
            has_xmp: canvas.has_xmp(),
        });
    }
    let frame = Frame::new(container.image_chunk()?)?;
    let (width, height) = frame.dimensions();
    Ok(WebpInfo {
        width,
        height,
        has_alpha: frame.has_alpha(),
        animated: false,
        has_icc: false,
        has_exif: false,
        has_xmp: false,
    })
}

/// Decode a still WebP image into 8-bit RGBA pixels and container metadata.
///
/// Rejects animated WebP files with [`Error::AnimatedNotSupported`] and rejects
/// images whose pixel count (`width * height`) exceeds `max_pixels` before
/// allocating output pixel buffers.
pub fn decode(bytes: &[u8], max_pixels: u64) -> Result<DecodedWebp> {
    let container = Container::new(bytes)?;
    let frame = container.image_chunk().and_then(Frame::new);
    let canvas = container.canvas.map(|it| (it.width, it.height));
    let (width, height) = match (&frame, canvas) {
        (Ok(frame), None) => frame.dimensions(),
        (Ok(frame), Some(canvas)) if frame.dimensions() == canvas => canvas,
        (Ok(_), Some(_)) => return Err(Error::InvalidContainer),
        (Err(Error::AnimatedNotSupported), _) => return Err(Error::AnimatedNotSupported),
        (Err(Error::UnexpectedEof), Some(canvas)) => canvas,
        (Err(error), _) => return Err(*error),
    };

    if u64::from(width) * u64::from(height) > max_pixels {
        return Err(Error::TooManyPixels {
            width,
            height,
            max_pixels,
        });
    }

    if !container.is_complete() {
        return Err(Error::UnexpectedEof);
    }

    let frame = frame?;
    let has_alpha = frame.has_alpha();
    let pixels = slice::checked(|| match frame {
        Frame::Lossless(header) => header.decode(),
        Frame::Lossy { header, alpha } => header.decode(alpha),
    })?;

    let expected_pixels = width as usize * height as usize;
    if pixels.len() != expected_pixels {
        return Err(Error::Internal);
    }

    let metadata = DecodedWebpMetadata {
        icc: container.icc_profile().map(vec::copied).transpose()?,
        exif: container.exif().map(vec::copied).transpose()?,
        xmp: container.xmp().map(vec::copied).transpose()?,
    };

    Ok(DecodedWebp {
        width,
        height,
        rgba: pixels.into_flattened(),
        has_alpha,
        metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_input() {
        assert_eq!(probe(&[]), Err(Error::UnexpectedEof));
        assert_eq!(decode(&[], u64::MAX), Err(Error::UnexpectedEof));
    }
}
