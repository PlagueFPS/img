use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::error::CodecError;
use crate::metadata::{extract_jpeg_metadata, has_whole_jpeg_header, inject_jpeg_metadata};
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_rgba,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct JpegCodec;

fn build_decoder_options(max_pixels: u64) -> DecoderOptions {
    let max_dim = usize::try_from(max_pixels.min(usize::MAX as u64)).unwrap_or(usize::MAX);
    DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_strict_mode(true)
        .set_max_width(max_dim)
        .set_max_height(max_dim)
}

impl FormatCodec for JpegCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        let mut decoder = JpegDecoder::new_with_options(
            ZCursor::new(bytes),
            build_decoder_options(options.max_pixels),
        );
        decoder.decode_headers().map_err(|err| CodecError::Decode {
            format: "jpeg",
            message: err.to_string(),
        })?;
        let (width_usize, height_usize) =
            decoder.dimensions().ok_or_else(|| CodecError::Decode {
                format: "jpeg",
                message: "JPEG headers did not report image dimensions.".to_owned(),
            })?;
        let width = u32::try_from(width_usize).map_err(|_| CodecError::Decode {
            format: "jpeg",
            message: format!("JPEG width {width_usize} overflows u32."),
        })?;
        let height = u32::try_from(height_usize).map_err(|_| CodecError::Decode {
            format: "jpeg",
            message: format!("JPEG height {height_usize} overflows u32."),
        })?;
        check_pixel_limit(width, height, options.max_pixels)?;

        let metadata = extract_jpeg_metadata(bytes);

        Ok(ProbeInfo {
            format: InputFormat::Jpeg,
            width,
            height,
            has_alpha: false,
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

    fn probe_head(&self, head: &[u8], options: &DecodeOptions) -> Option<ProbeInfo> {
        // An error may be due to the missing rest, so the whole file has to confirm it.
        has_whole_jpeg_header(head)
            .then(|| self.probe(head, options).ok())
            .flatten()
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        let mut decoder = JpegDecoder::new_with_options(
            ZCursor::new(bytes),
            build_decoder_options(options.max_pixels),
        );
        decoder.decode_headers().map_err(|err| CodecError::Decode {
            format: "jpeg",
            message: err.to_string(),
        })?;
        let (width_usize, height_usize) =
            decoder.dimensions().ok_or_else(|| CodecError::Decode {
                format: "jpeg",
                message: "JPEG headers did not report image dimensions.".to_owned(),
            })?;
        let width = u32::try_from(width_usize).map_err(|_| CodecError::Decode {
            format: "jpeg",
            message: format!("JPEG width {width_usize} overflows u32."),
        })?;
        let height = u32::try_from(height_usize).map_err(|_| CodecError::Decode {
            format: "jpeg",
            message: format!("JPEG height {height_usize} overflows u32."),
        })?;
        let mut rgba = try_alloc_rgba(width, height, options.max_pixels)?;

        decoder
            .decode_into(&mut rgba)
            .map_err(|err| CodecError::Decode {
                format: "jpeg",
                message: err.to_string(),
            })?;

        let metadata = extract_jpeg_metadata(bytes);

        Ok(DecodedImage {
            width,
            height,
            rgba,
            has_alpha: false,
            metadata,
            animation: None,
        })
    }

    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        if options.lossless {
            return Err(CodecError::UnsupportedOption(
                "JPEG does not support lossless encoding of arbitrary source pixels.".to_owned(),
            ));
        }

        let width = u16::try_from(image.width).map_err(|_| CodecError::Encode {
            format: "jpeg",
            message: format!("JPEG width {} exceeds maximum 65535.", image.width),
        })?;
        let height = u16::try_from(image.height).map_err(|_| CodecError::Encode {
            format: "jpeg",
            message: format!("JPEG height {} exceeds maximum 65535.", image.height),
        })?;

        let mut out = Vec::new();
        let mut encoder = Encoder::new(&mut out, options.quality);
        encoder.set_progressive(options.progressive);
        encoder
            .encode(image.rgba, width, height, ColorType::Rgba)
            .map_err(|err| CodecError::Encode {
                format: "jpeg",
                message: err.to_string(),
            })?;

        if options.preserve_metadata {
            Ok(inject_jpeg_metadata(out, image.metadata))
        } else {
            Ok(out)
        }
    }
}
