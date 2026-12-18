use std::io::Cursor;

use crate::error::CodecError;
use crate::metadata::{extract_png_metadata, inject_png_metadata};
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_bytes, try_alloc_rgba,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct PngCodec;

const fn map_png_compression(level: u8) -> png::Compression {
    match level {
        0 => png::Compression::NoCompression,
        1..=2 => png::Compression::Fastest,
        3..=5 => png::Compression::Fast,
        6..=7 => png::Compression::Balanced,
        _ => png::Compression::High,
    }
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
        let frame_count = info.animation_control().map_or(1, |ac| ac.num_frames.max(1));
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

        let out_size = reader.output_buffer_size().ok_or_else(|| CodecError::Decode {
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
                for (src, dst) in frame_bytes.chunks_exact(3).zip(rgba.chunks_exact_mut(4)) {
                    dst[0] = src[0];
                    dst[1] = src[1];
                    dst[2] = src[2];
                    dst[3] = 255;
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for (src, dst) in frame_bytes.chunks_exact(2).zip(rgba.chunks_exact_mut(4)) {
                    dst[0] = src[0];
                    dst[1] = src[0];
                    dst[2] = src[0];
                    dst[3] = src[1];
                }
            }
            png::ColorType::Grayscale => {
                for (&gray, dst) in frame_bytes.iter().zip(rgba.chunks_exact_mut(4)) {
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
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(map_png_compression(options.compression));

            if options.palette {
                encode_paletted_png(encoder, image, options.quality)?;
            } else if image.has_alpha {
                encoder.set_color(png::ColorType::Rgba);
                let mut writer = encoder.write_header().map_err(|err| CodecError::Encode {
                    format: "png",
                    message: err.to_string(),
                })?;
                writer
                    .write_image_data(image.rgba)
                    .map_err(|err| CodecError::Encode {
                        format: "png",
                        message: err.to_string(),
                    })?;
            } else {
                encoder.set_color(png::ColorType::Rgb);
                let mut rgb = Vec::with_capacity((image.rgba.len() / 4) * 3);
                for px in image.rgba.chunks_exact(4) {
                    rgb.push(px[0]);
                    rgb.push(px[1]);
                    rgb.push(px[2]);
                }
                let mut writer = encoder.write_header().map_err(|err| CodecError::Encode {
                    format: "png",
                    message: err.to_string(),
                })?;
                writer
                    .write_image_data(&rgb)
                    .map_err(|err| CodecError::Encode {
                        format: "png",
                        message: err.to_string(),
                    })?;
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
    quality: u8,
) -> Result<(), CodecError> {
    let width = usize::try_from(image.width).map_err(|_| CodecError::Encode {
        format: "png",
        message: "Image width exceeds usize.".to_owned(),
    })?;
    let height = usize::try_from(image.height).map_err(|_| CodecError::Encode {
        format: "png",
        message: "Image height exceeds usize.".to_owned(),
    })?;

    let pixels: Vec<imagequant::RGBA> = image
        .rgba
        .chunks_exact(4)
        .map(|px| imagequant::RGBA::new(px[0], px[1], px[2], px[3]))
        .collect();

    let mut liq = imagequant::new();
    liq.set_quality(0, quality.clamp(1, 100))
        .map_err(|err| CodecError::Encode {
            format: "png",
            message: format!("imagequant quality setup failed: {err}"),
        })?;
    let mut img = liq
        .new_image_borrowed(&pixels, width, height, 0.0)
        .map_err(|err| CodecError::Encode {
            format: "png",
            message: format!("imagequant image creation failed: {err}"),
        })?;
    let mut res = liq.quantize(&mut img).map_err(|err| CodecError::Encode {
        format: "png",
        message: format!("imagequant quantization failed: {err}"),
    })?;
    let (palette, indices) = res.remapped(&mut img).map_err(|err| CodecError::Encode {
        format: "png",
        message: format!("imagequant remapping failed: {err}"),
    })?;

    let mut plte = Vec::with_capacity(palette.len() * 3);
    let mut trns = Vec::with_capacity(palette.len());
    let mut has_trns = false;
    for entry in &palette {
        plte.push(entry.r);
        plte.push(entry.g);
        plte.push(entry.b);
        trns.push(entry.a);
        if entry.a < 255 {
            has_trns = true;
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

    let mut writer = encoder.write_header().map_err(|err| CodecError::Encode {
        format: "png",
        message: err.to_string(),
    })?;
    writer
        .write_image_data(&indices)
        .map_err(|err| CodecError::Encode {
            format: "png",
            message: err.to_string(),
        })?;
    Ok(())
}
