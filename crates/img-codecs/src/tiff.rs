use std::io::Cursor;

use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::encoder::colortype::{self, RGB8, RGBA8};
use tiff::encoder::compression::{CompressionAlgorithm, Deflate, DeflateLevel, Lzw};
use tiff::encoder::{Rational, TiffEncoder};
use tiff::tags::{CompressionMethod, Predictor, ResolutionUnit, SampleFormat, Tag};
use tiff::{ColorType, TiffResult};

use img_core::Parallelism;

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
        image.check_size("tiff")?;
        let mut cursor = Cursor::new(Vec::new());
        let compression = if options.lossless {
            StripCompression::Lzw
        } else {
            let level = match options.compression {
                0..=3 => DeflateLevel::Fast,
                4..=6 => DeflateLevel::Balanced,
                _ => DeflateLevel::Best,
            };
            StripCompression::Deflate(level)
        };

        if image.has_alpha {
            write_tiff::<RGBA8, 4>(&mut cursor, image, compression, options.parallelism)
        } else {
            write_tiff::<RGB8, 3>(&mut cursor, image, compression, options.parallelism)
        }
        .map_err(|err| CodecError::Encode {
            format: "tiff",
            message: err.to_string(),
        })?;

        Ok(cursor.into_inner())
    }
}

#[derive(Clone, Copy)]
enum StripCompression {
    Lzw,
    Deflate(DeflateLevel),
}

impl StripCompression {
    const fn tag(self) -> CompressionMethod {
        match self {
            Self::Lzw => CompressionMethod::LZW,
            Self::Deflate(_) => CompressionMethod::Deflate,
        }
    }

    fn compress(self, samples: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        match self {
            Self::Lzw => Lzw.write_to(&mut out, samples)?,
            Self::Deflate(level) => Deflate::with_level(level).write_to(&mut out, samples)?,
        };
        Ok(out)
    }
}

/// The same file as from `TiffEncoder::write_image`, which compresses one strip after the other.
fn write_tiff<C: colortype::ColorType, const SAMPLES: usize>(
    out: &mut Cursor<Vec<u8>>,
    image: &EncodeInput<'_>,
    compression: StripCompression,
    parallelism: Parallelism,
) -> TiffResult<()> {
    let row_bytes = image.width as usize * SAMPLES;
    let rows_per_strip = 1_000_000_usize.div_ceil(row_bytes);
    let pixels = image.rgba.as_chunks::<4>().0;
    let strips: Vec<&[[u8; 4]]> = pixels
        .chunks(rows_per_strip * image.width as usize)
        .collect();
    let compressed = parallelism.map(strips.len(), |index| {
        let samples: Vec<u8> = strips[index]
            .iter()
            .flat_map(|px| px.first_chunk::<SAMPLES>().copied().unwrap_or([0; SAMPLES]))
            .collect();
        compression.compress(&samples)
    });

    let mut encoder = TiffEncoder::new(out)?;
    let mut directory = encoder.image_directory()?;
    directory.write_tag(Tag::ImageWidth, image.width)?;
    directory.write_tag(Tag::ImageLength, image.height)?;
    directory.write_tag(Tag::Compression, compression.tag().to_u16())?;
    directory.write_tag(Tag::Predictor, Predictor::None.to_u16())?;
    directory.write_tag(Tag::PhotometricInterpretation, C::TIFF_VALUE.to_u16())?;
    directory.write_tag(Tag::RowsPerStrip, u32::try_from(rows_per_strip)?)?;
    directory.write_tag(Tag::SamplesPerPixel, u16::try_from(SAMPLES)?)?;
    directory.write_tag(Tag::XResolution, Rational { n: 1, d: 1 })?;
    directory.write_tag(Tag::YResolution, Rational { n: 1, d: 1 })?;
    directory.write_tag(Tag::ResolutionUnit, ResolutionUnit::None.to_u16())?;

    let mut offsets = Vec::with_capacity(strips.len());
    let mut byte_counts = Vec::with_capacity(strips.len());
    for strip in compressed {
        let strip = strip?;
        offsets.push(u32::try_from(directory.write_data(strip.as_slice())?)?);
        byte_counts.push(u32::try_from(strip.len())?);
    }

    directory.write_tag(Tag::BitsPerSample, C::BITS_PER_SAMPLE)?;
    let sample_format: Vec<u16> = C::SAMPLE_FORMAT.iter().map(SampleFormat::to_u16).collect();
    directory.write_tag(Tag::SampleFormat, sample_format.as_slice())?;
    directory.write_tag(Tag::StripOffsets, offsets.as_slice())?;
    directory.write_tag(Tag::StripByteCounts, byte_counts.as_slice())?;
    directory.finish()
}

#[cfg(test)]
mod tests {
    use img_core::OutputFormat;

    use super::*;
    use crate::CodecRegistry;
    use crate::types::ImageMetadata;

    /// Several threads must not change the file, so this is about the encoder of the crate.
    #[test]
    fn strips_are_the_same_as_those_of_the_crate() {
        for (width, height, has_alpha) in [(3, 2, true), (1000, 700, false), (1000, 700, true)] {
            let rgba: Vec<u8> = (0..width * height * 4)
                .map(|i| (i / 7 % 251) as u8 ^ (i % 5) as u8)
                .collect();
            let rgb: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[r, g, b, _]| [r, g, b])
                .collect();
            for lossless in [false, true] {
                let compression = if lossless {
                    tiff::encoder::Compression::Lzw
                } else {
                    tiff::encoder::Compression::Deflate(DeflateLevel::Best)
                };
                let mut expected = Cursor::new(Vec::new());
                let mut encoder = TiffEncoder::new(&mut expected)
                    .unwrap()
                    .with_compression(compression);
                if has_alpha {
                    encoder.write_image::<RGBA8>(width, height, &rgba).unwrap();
                } else {
                    encoder.write_image::<RGB8>(width, height, &rgb).unwrap();
                }

                let input = EncodeInput {
                    width,
                    height,
                    rgba: &rgba,
                    has_alpha,
                    metadata: &ImageMetadata::default(),
                    animation: None,
                };
                let options = EncodeOptions {
                    lossless,
                    compression: 9,
                    parallelism: Parallelism::WithinImage,
                    ..EncodeOptions::default()
                };
                let actual = CodecRegistry::new()
                    .encode(OutputFormat::Tiff, &input, &options)
                    .unwrap();
                assert!(actual == expected.into_inner(), "{width} {lossless}");
            }
        }
    }
}
