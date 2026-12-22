//! 8-bit RGBA to WebP, with the settings of libwebp's `WebPEncodeRGBA()` and `WebPEncodeLosslessRGBA()`.

use crate::error::{Error, Result};
use crate::riff::{self, Bitstream};
use crate::threads::Threads;
use crate::{alpha, lossless, lossy, slice};

// https://github.com/webmproject/libwebp/blob/4fa21912338357f89e4fd51cf2368325b59e9bd9/src/webp/encode.h#L298
const MAX_DIMENSION: u32 = 16383;

/// Optional container metadata chunks to embed when encoding WebP.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebpMetadata<'a> {
    pub icc: Option<&'a [u8]>,
    pub exif: Option<&'a [u8]>,
    pub xmp: Option<&'a [u8]>,
}

/// WebP compression mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// Keeps every pixel except the color of fully transparent ones.
    Lossless,
    /// `quality` is 0 to 100. The alpha channel stays lossless.
    Lossy { quality: u8 },
}

/// Encode 8-bit RGBA pixels into a WebP container with optional `ICCP`, `EXIF`,
/// and `XMP ` metadata chunks.
pub fn encode(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: Compression,
    metadata: WebpMetadata<'_>,
) -> Result<Vec<u8>> {
    encode_with_threads(rgba, width, height, compression, metadata, 1)
}

/// The same as `encode`, on up to `threads` threads of the current rayon pool. Their number does
/// not change the output. Only lossy compression makes use of more than one.
pub fn encode_with_threads(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: Compression,
    metadata: WebpMetadata<'_>,
    threads: usize,
) -> Result<Vec<u8>> {
    if !(1..=MAX_DIMENSION).contains(&width) || !(1..=MAX_DIMENSION).contains(&height) {
        return Err(Error::InvalidDimensions);
    }
    let (width, height) = (width as usize, height as usize);
    let (pixels, rest) = rgba.as_chunks::<4>();
    if pixels.len() != width * height || !rest.is_empty() {
        return Err(Error::InvalidBufferSize);
    }
    let has_alpha = pixels.chunks(256).any(|run| {
        let all = run.iter().map(|&it| u32::from_le_bytes(it));
        all.fold(u32::MAX, |all, it| all & it) >> 24 != 255
    });
    let metadata = WebpMetadata {
        icc: metadata.icc.filter(|data| !data.is_empty()),
        exif: metadata.exif.filter(|data| !data.is_empty()),
        xmp: metadata.xmp.filter(|data| !data.is_empty()),
    };
    slice::checked(|| match compression {
        Compression::Lossless => {
            let image = lossless::encoder::encode(pixels, width, height, has_alpha)?;
            let bitstream = Bitstream::Lossless { image: &image };
            riff::write(width, height, has_alpha, bitstream, metadata)
        }
        Compression::Lossy { quality } => {
            let macroblocks = width.div_ceil(16) * height.div_ceil(16);
            let threads = Threads::worthwhile(threads, macroblocks);
            let quality = quality.min(100);
            let image = lossy::encoder::encode(pixels, width, height, has_alpha, quality, threads)?;
            let alpha = has_alpha
                .then(|| alpha::encoder::encode(pixels, width, height))
                .transpose()?;
            let bitstream = Bitstream::Lossy {
                image: &image,
                alpha: alpha.as_deref(),
            };
            riff::write(width, height, has_alpha, bitstream, metadata)
        }
    })
}
