use std::io::Cursor;

use crate::error::CodecError;
use crate::metadata::{extract_png_metadata, inject_png_metadata};
use crate::png_stream::{self, Layout};
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_bytes, try_alloc_rgba,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct PngCodec;

const MAX_CHUNK_LEN: usize = 1 << 30;

const fn map_png_compression(level: u8) -> png::Compression {
    match level {
        0 => png::Compression::NoCompression,
        1..=2 => png::Compression::Fastest,
        3..=5 => png::Compression::Fast,
        6..=7 => png::Compression::Balanced,
        _ => png::Compression::High,
    }
}

/// The deflate level behind `map_png_compression`, unless a faster method than deflate does the job.
const fn deflate_level(level: u8) -> Option<u32> {
    match level {
        0..=5 => None,
        6..=7 => Some(6),
        _ => Some(9),
    }
}

/// Writes an image of `SAMPLES` bytes per pixel, whose first ones are those in `pixels`.
fn write_pixels<const SAMPLES: usize, const STORED: usize>(
    encoder: png::Encoder<'_, &mut Vec<u8>>,
    pixels: &[[u8; STORED]],
    (width, height): (u32, u32),
    options: &EncodeOptions,
) -> Result<(), CodecError> {
    let to_error = |err: png::EncodingError| CodecError::Encode {
        format: "png",
        message: err.to_string(),
    };
    let copy = |from: &[[u8; STORED]], to: &mut [u8]| {
        for (from, to) in from.iter().zip(to.as_chunks_mut::<SAMPLES>().0) {
            to.copy_from_slice(&from[..SAMPLES]);
        }
    };

    let mut writer = encoder.write_header().map_err(to_error)?;
    if let Some(level) = deflate_level(options.compression) {
        let width = width as usize;
        let layout = Layout {
            row_len: width * SAMPLES,
            height: height as usize,
            bytes_per_pixel: SAMPLES,
        };
        let read_row = |y: usize, to: &mut [u8]| copy(&pixels[y * width..(y + 1) * width], to);
        let data = png_stream::compress(read_row, layout, level, options.parallelism)?;
        for data in data.chunks(MAX_CHUNK_LEN) {
            writer
                .write_chunk(png::chunk::IDAT, data)
                .map_err(to_error)?;
        }
    } else {
        let mut samples = try_alloc_bytes(pixels.len() * SAMPLES)?;
        copy(pixels, &mut samples);
        writer.write_image_data(&samples).map_err(to_error)?;
    }
    writer.finish().map_err(to_error)
}

fn png_info_has_alpha(info: &png::Info<'_>) -> bool {
    matches!(
        info.color_type,
        png::ColorType::Rgba | png::ColorType::GrayscaleAlpha
    ) || info.trns.is_some()
}

impl FormatCodec for PngCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        let decoder = png::Decoder::new(Cursor::new(bytes));
        let reader = decoder.read_info().map_err(|err| CodecError::Decode {
            format: "png",
            message: err.to_string(),
        })?;
        let info = reader.info();
        check_pixel_limit(info.width, info.height, options.max_pixels)?;
        let has_alpha = png_info_has_alpha(info);
        let animated = info.animation_control().is_some_and(|ac| ac.num_frames > 1);
        let frame_count = info
            .animation_control()
            .map_or(1, |ac| ac.num_frames.max(1));
        let metadata = extract_png_metadata(bytes);

        Ok(ProbeInfo {
            format: InputFormat::Png,
            width: info.width,
            height: info.height,
            has_alpha,
            orientation: metadata.orientation,
            animated,
            frame_count,
            frame_delays_ms: Vec::new(),
            loop_count: 0,
            has_exif: metadata.has_exif(),
            has_icc: metadata.has_icc(),
            has_xmp: metadata.has_xmp(),
        })
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|err| CodecError::Decode {
            format: "png",
            message: err.to_string(),
        })?;

        let (width, height, source_alpha) = {
            let info = reader.info();
            (info.width, info.height, png_info_has_alpha(info))
        };
        check_pixel_limit(width, height, options.max_pixels)?;

        let out_size = reader
            .output_buffer_size()
            .ok_or_else(|| CodecError::Decode {
                format: "png",
                message: "PNG output buffer size overflow.".to_owned(),
            })?;
        let mut raw = try_alloc_bytes(out_size)?;
        let output_info = reader
            .next_frame(&mut raw)
            .map_err(|err| CodecError::Decode {
                format: "png",
                message: err.to_string(),
            })?;
        let frame_bytes = &raw[..output_info.buffer_size()];
        let mut rgba = try_alloc_rgba(width, height, options.max_pixels)?;

        match output_info.color_type {
            png::ColorType::Rgba => {
                if frame_bytes.len() != rgba.len() {
                    return Err(CodecError::Decode {
                        format: "png",
                        message: "Decoded RGBA PNG buffer size mismatch.".to_owned(),
                    });
                }
                rgba.copy_from_slice(frame_bytes);
            }
            png::ColorType::Rgb => {
                for (src, dst) in frame_bytes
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
            }
            png::ColorType::GrayscaleAlpha => {
                for (src, dst) in frame_bytes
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
            }
            png::ColorType::Grayscale => {
                for (&gray, dst) in frame_bytes
                    .iter()
                    .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
                {
                    dst[0] = gray;
                    dst[1] = gray;
                    dst[2] = gray;
                    dst[3] = 255;
                }
            }
            png::ColorType::Indexed => {
                return Err(CodecError::Decode {
                    format: "png",
                    message: "Indexed PNG was not expanded as expected.".to_owned(),
                });
            }
        }

        let metadata = extract_png_metadata(bytes);

        Ok(DecodedImage {
            width,
            height,
            rgba,
            has_alpha: source_alpha
                || matches!(
                    output_info.color_type,
                    png::ColorType::Rgba | png::ColorType::GrayscaleAlpha
                ),
            metadata,
            animation: None,
        })
    }

    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        image.check_size("png")?;
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(map_png_compression(options.compression));

            let size = (image.width, image.height);
            let pixels = image.rgba.as_chunks::<4>().0;
            if options.palette {
                encode_paletted_png(encoder, image, options)?;
            } else if image.has_alpha {
                encoder.set_color(png::ColorType::Rgba);
                write_pixels::<4, 4>(encoder, pixels, size, options)?;
            } else {
                encoder.set_color(png::ColorType::Rgb);
                write_pixels::<3, 4>(encoder, pixels, size, options)?;
            }
        }

        if options.preserve_metadata {
            Ok(inject_png_metadata(out, image.metadata))
        } else {
            Ok(out)
        }
    }
}

fn encode_paletted_png(
    mut encoder: png::Encoder<'_, &mut Vec<u8>>,
    image: &EncodeInput<'_>,
    options: &EncodeOptions,
) -> Result<(), CodecError> {
    use quantette::deps::palette::Srgb;
    use quantette::{ImageRef, PaletteSize, Pipeline, QuantizeMethod};

    let quality = options.quality;
    let has_transparent = image.rgba.as_chunks::<4>().0.iter().any(|px| px[3] == 0);
    let max_colors: u16 = if has_transparent { 255 } else { 256 };
    // Map quality 1..=100 into 16..=max_colors (clamped so quality 80..=100 uses full palette).
    let target_colors = if quality >= 80 {
        max_colors
    } else {
        let scaled = 16 + (u16::from(quality) * (max_colors - 16)) / 80;
        scaled.clamp(2, max_colors)
    };
    let palette_size = PaletteSize::try_from(target_colors).map_err(|err| CodecError::Encode {
        format: "png",
        message: format!("invalid palette size: {err}"),
    })?;

    let srgb_pixels: Vec<Srgb<u8>> = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| Srgb::new(px[0], px[1], px[2]))
        .collect();

    let img_ref = ImageRef::new(image.width, image.height, &srgb_pixels).map_err(|err| {
        CodecError::Encode {
            format: "png",
            message: format!("quantette image setup failed: {err}"),
        }
    })?;

    let indexed = Pipeline::new()
        .palette_size(palette_size)
        .quantize_method(QuantizeMethod::kmeans())
        .input_image(img_ref)
        .output_srgb8_indexed_image();

    let (rgb_palette, mut indices) = indexed.into_parts();

    let mut plte = Vec::with_capacity((rgb_palette.len() + usize::from(has_transparent)) * 3);
    let mut trns = Vec::with_capacity(rgb_palette.len() + usize::from(has_transparent));

    if has_transparent {
        // Reserve index 0 for fully transparent pixels; shift quantized indices by +1.
        plte.extend_from_slice(&[0, 0, 0]);
        trns.push(0);
        for (idx, px) in indices.iter_mut().zip(image.rgba.as_chunks::<4>().0.iter()) {
            if px[3] == 0 {
                *idx = 0;
            } else {
                *idx = idx.saturating_add(1);
            }
        }
    }

    for color in &rgb_palette {
        plte.push(color.red);
        plte.push(color.green);
        plte.push(color.blue);
    }

    let mut has_trns = has_transparent;
    if image.has_alpha {
        let palette_len = rgb_palette.len() + usize::from(has_transparent);
        let mut alpha_sums = vec![0u64; palette_len];
        let mut alpha_counts = vec![0u64; palette_len];

        for (&idx, px) in indices.iter().zip(image.rgba.as_chunks::<4>().0.iter()) {
            let slot = usize::from(idx);
            if slot < palette_len {
                alpha_sums[slot] += u64::from(px[3]);
                alpha_counts[slot] += 1;
            }
        }

        let start = usize::from(has_transparent);
        for slot in start..palette_len {
            let count = alpha_counts[slot];
            let mean_alpha = (alpha_sums[slot] + count / 2)
                .checked_div(count)
                .and_then(|v| u8::try_from(v).ok())
                .unwrap_or(255);
            if mean_alpha < 255 {
                has_trns = true;
            }
            trns.push(mean_alpha);
        }
    }

    encoder.set_color(png::ColorType::Indexed);
    encoder.set_palette(plte);
    if has_trns {
        while trns.last() == Some(&255) {
            trns.pop();
        }
        if !trns.is_empty() {
            encoder.set_trns(trns);
        }
    }

    let size = (image.width, image.height);
    write_pixels::<1, 1>(encoder, indices.as_chunks::<1>().0, size, options)
}
