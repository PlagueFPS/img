use ravif::{ColorModel, Encoder, Img};
use rgb::{RGB8, RGBA8};

use crate::error::CodecError;
use crate::metadata::parse_exif_orientation;
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, ImageMetadata, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_rgba,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct AvifCodec;

/// Maps CLI effort (0..=6) to ravif speed (10 fastest ..= 4 slowest/highest compression).
const fn effort_to_ravif_speed(effort: u8) -> u8 {
    10u8.saturating_sub(if effort > 6 { 6 } else { effort })
}

impl FormatCodec for AvifCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        let info = oxideav_avif::info(bytes).map_err(|err| CodecError::Decode {
            format: "avif",
            message: err.to_string(),
        })?;
        check_pixel_limit(info.width, info.height, options.max_pixels)?;
        let animated = info.is_sequence || info.frames > 1;
        let frame_count = info.frames.max(1);

        Ok(ProbeInfo {
            format: InputFormat::Avif,
            width: info.width,
            height: info.height,
            has_alpha: info.has_alpha,
            // oxideav-avif applies irot/imir transforms during decode and reports oriented extents.
            orientation: 1,
            animated,
            frame_count,
            frame_delays_ms: Vec::new(),
            loop_count: 0,
            has_exif: info.has_exif,
            has_icc: info.has_icc,
            has_xmp: info.has_xmp,
        })
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        let info = oxideav_avif::info(bytes).map_err(|err| CodecError::Decode {
            format: "avif",
            message: err.to_string(),
        })?;
        check_pixel_limit(info.width, info.height, options.max_pixels)?;

        let decoded = oxideav_avif::decode(bytes).map_err(|err| CodecError::Decode {
            format: "avif",
            message: err.to_string(),
        })?;
        let width = decoded.width();
        let height = decoded.height();
        let has_alpha = decoded.has_alpha();
        let raw_rgba = decoded.to_rgba8();
        let mut rgba = try_alloc_rgba(width, height, options.max_pixels)?;
        if raw_rgba.len() != rgba.len() {
            return Err(CodecError::Decode {
                format: "avif",
                message: format!(
                    "Decoded AVIF buffer length {} does not match {}x{}.",
                    raw_rgba.len(),
                    width,
                    height
                ),
            });
        }
        rgba.copy_from_slice(&raw_rgba);

        let src_meta = &decoded.metadata;
        let orientation = src_meta.exif.as_deref().map_or(1, parse_exif_orientation);
        let metadata = ImageMetadata {
            icc: src_meta.icc.clone(),
            exif: src_meta.exif.clone(),
            xmp: src_meta.xmp.clone(),
            orientation,
        };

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
        let width = usize::try_from(image.width).map_err(|_| CodecError::Encode {
            format: "avif",
            message: "Image width exceeds usize.".to_owned(),
        })?;
        let height = usize::try_from(image.height).map_err(|_| CodecError::Encode {
            format: "avif",
            message: "Image height exceeds usize.".to_owned(),
        })?;

        let quality = if options.lossless {
            100.0
        } else {
            f32::from(options.quality)
        };
        let speed = effort_to_ravif_speed(options.effort);
        let color_model = if options.lossless {
            ColorModel::RGB
        } else {
            ColorModel::YCbCr
        };

        let mut encoder = Encoder::new()
            .with_quality(quality)
            .with_alpha_quality(quality)
            .with_speed(speed)
            .with_internal_color_model(color_model);

        if options.preserve_metadata
            && let Some(exif) = &image.metadata.exif
        {
            encoder = encoder.with_exif(exif.as_slice());
        }

        let avif_result = if image.has_alpha {
            let pixels: Vec<RGBA8> = image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| RGBA8::new(px[0], px[1], px[2], px[3]))
                .collect();
            let img = Img::new(pixels.as_slice(), width, height);
            encoder.encode_rgba(img).map_err(|err| CodecError::Encode {
                format: "avif",
                message: err.to_string(),
            })?
        } else {
            let pixels: Vec<RGB8> = image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| RGB8::new(px[0], px[1], px[2]))
                .collect();
            let img = Img::new(pixels.as_slice(), width, height);
            encoder.encode_rgb(img).map_err(|err| CodecError::Encode {
                format: "avif",
                message: err.to_string(),
            })?
        };

        Ok(avif_result.avif_file)
    }
}
