use std::io::Cursor;

use tiff::ColorType;
use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::encoder::colortype::{RGB8, RGBA8};
use tiff::encoder::compression::DeflateLevel;
use tiff::encoder::{Compression, TiffEncoder};
use tiff::tags::Tag;

use crate::error::CodecError;
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, ImageMetadata, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_rgba,
};

const TAG_XMP: u16 = 700;
const TAG_ICC_PROFILE: u16 = 34_675;

#[derive(Debug, Default, Clone, Copy)]
pub struct TiffCodec;

fn read_tiff_metadata(decoder: &mut Decoder<Cursor<&[u8]>>) -> ImageMetadata {
    let orientation = decoder
        .get_tag_u32(Tag::Orientation)
        .ok()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| (1..=8).contains(&v))
        .unwrap_or(1);

    let icc = decoder
        .get_tag_u8_vec(Tag::Unknown(TAG_ICC_PROFILE))
        .ok()
        .filter(|v| !v.is_empty());
    let xmp = decoder
        .get_tag_u8_vec(Tag::Unknown(TAG_XMP))
        .ok()
        .filter(|v| !v.is_empty());

    ImageMetadata {
        icc,
        exif: None,
        xmp,
        orientation,
    }
}

fn samples_to_u8(result: DecodingResult) -> Result<Vec<u8>, CodecError> {
    match result {
        DecodingResult::U8(v) => Ok(v),
        DecodingResult::U16(v) => Ok(v.into_iter().map(|x| (x >> 8) as u8).collect()),
        DecodingResult::U32(v) => Ok(v.into_iter().map(|x| (x >> 24) as u8).collect()),
        DecodingResult::F32(v) => Ok(v
            .into_iter()
            .map(|x| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    (x.clamp(0.0, 1.0) * 255.0).round() as u8
                }
            })
            .collect()),
        DecodingResult::F64(v) => Ok(v
            .into_iter()
            .map(|x| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    (x.clamp(0.0, 1.0) * 255.0).round() as u8
                }
            })
            .collect()),
        other => Err(CodecError::Decode {
            format: "tiff",
            message: format!("Unsupported TIFF sample format: {other:?}"),
        }),
    }
}

fn decode_tiff_samples(
    color_type: ColorType,
    samples: &[u8],
    rgba: &mut [u8],
) -> Result<bool, CodecError> {
    let has_alpha = match color_type {
        ColorType::RGBA(_) => {
            if samples.len() != rgba.len() {
                return Err(CodecError::Decode {
                    format: "tiff",
                    message: "Decoded RGBA TIFF buffer size mismatch.".to_owned(),
                });
            }
            rgba.copy_from_slice(samples);
            true
        }
        ColorType::RGB(_) => {
            for (src, dst) in samples
                .as_chunks::<3>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
                dst[3] = 255;
            }
            false
        }
        ColorType::Gray(_) => {
            for (&g, dst) in samples.iter().zip(rgba.as_chunks_mut::<4>().0.iter_mut()) {
                dst[0] = g;
                dst[1] = g;
                dst[2] = g;
                dst[3] = 255;
            }
            false
        }
        ColorType::GrayA(_) => {
            for (src, dst) in samples
                .as_chunks::<2>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[0];
                dst[1] = src[0];
                dst[2] = src[0];
                dst[3] = src[1];
            }
            true
        }
        ColorType::CMYK(_) => {
            for (src, dst) in samples
                .as_chunks::<4>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
            {
                let c = f32::from(src[0]) / 255.0;
                let m = f32::from(src[1]) / 255.0;
                let y = f32::from(src[2]) / 255.0;
                let k = f32::from(src[3]) / 255.0;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    dst[0] = ((1.0 - c) * (1.0 - k) * 255.0).round() as u8;
                    dst[1] = ((1.0 - m) * (1.0 - k) * 255.0).round() as u8;
                    dst[2] = ((1.0 - y) * (1.0 - k) * 255.0).round() as u8;
                }
                dst[3] = 255;
            }
            false
        }
        ColorType::YCbCr(_) => {
            for (src, dst) in samples
                .as_chunks::<3>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
            {
                let y = f32::from(src[0]);
                let cb = f32::from(src[1]) - 128.0;
                let cr = f32::from(src[2]) - 128.0;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    dst[0] = (y + 1.402 * cr).clamp(0.0, 255.0).round() as u8;
                    dst[1] = (y - 0.344_136 * cb - 0.714_136 * cr)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[2] = (y + 1.772 * cb).clamp(0.0, 255.0).round() as u8;
                }
                dst[3] = 255;
            }
            false
        }
        other => {
            return Err(CodecError::Decode {
                format: "tiff",
                message: format!("Unsupported TIFF color type: {other:?}"),
            });
        }
    };

    Ok(has_alpha)
}

impl FormatCodec for TiffCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        let mut decoder = Decoder::new(Cursor::new(bytes)).map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        let (width, height) = decoder.dimensions().map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        check_pixel_limit(width, height, options.max_pixels)?;
        let color_type = decoder.colortype().map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        let has_alpha = matches!(
            color_type,
            ColorType::RGBA(_) | ColorType::GrayA(_) | ColorType::CMYKA(_)
        );
        let metadata = read_tiff_metadata(&mut decoder);

        Ok(ProbeInfo {
            format: InputFormat::Tiff,
            width,
            height,
            has_alpha,
            orientation: metadata.orientation,
            animated: false,
            frame_count: 1,
            frame_delays_ms: Vec::new(),
            loop_count: 0,
            has_exif: metadata.has_exif(),
            has_icc: metadata.has_icc(),
            has_xmp: metadata.has_xmp(),
        })
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        let mut decoder = Decoder::new(Cursor::new(bytes)).map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        let max_bytes =
            usize::try_from(options.max_pixels.saturating_mul(16)).unwrap_or(usize::MAX);
        let mut limits = Limits::default();
        limits.decoding_buffer_size = max_bytes;
        decoder = decoder.with_limits(limits);

        let (width, height) = decoder.dimensions().map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        check_pixel_limit(width, height, options.max_pixels)?;
        let color_type = decoder.colortype().map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        let metadata = read_tiff_metadata(&mut decoder);
        let raw_image = decoder.read_image().map_err(|err| CodecError::Decode {
            format: "tiff",
            message: err.to_string(),
        })?;
        let samples = samples_to_u8(raw_image)?;
        let mut rgba = try_alloc_rgba(width, height, options.max_pixels)?;
        let has_alpha = decode_tiff_samples(color_type, &samples, &mut rgba)?;

        Ok(DecodedImage {
            width,
            height,
            rgba,
            has_alpha,
            metadata,
            animation: None,
        })
    }

    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        let mut cursor = Cursor::new(Vec::new());
        let compression = if options.lossless {
            Compression::Lzw
        } else {
            let level = match options.compression {
                0..=3 => DeflateLevel::Fast,
                4..=6 => DeflateLevel::Balanced,
                _ => DeflateLevel::Best,
            };
            Compression::Deflate(level)
        };

        let mut encoder = TiffEncoder::new(&mut cursor)
            .map_err(|err| CodecError::Encode {
                format: "tiff",
                message: err.to_string(),
            })?
            .with_compression(compression);

        if image.has_alpha {
            encoder
                .write_image::<RGBA8>(image.width, image.height, image.rgba)
                .map_err(|err| CodecError::Encode {
                    format: "tiff",
                    message: err.to_string(),
                })?;
        } else {
            let mut rgb = Vec::with_capacity((image.rgba.len() / 4) * 3);
            for px in image.rgba.as_chunks::<4>().0 {
                rgb.push(px[0]);
                rgb.push(px[1]);
                rgb.push(px[2]);
            }
            encoder
                .write_image::<RGB8>(image.width, image.height, &rgb)
                .map_err(|err| CodecError::Encode {
                    format: "tiff",
                    message: err.to_string(),
                })?;
        }

        Ok(cursor.into_inner())
    }
}
