use img_parts::Bytes;
use img_parts::riff::RiffContent;
use img_parts::webp::WebP;

use crate::error::CodecError;
use crate::metadata::{extract_webp_metadata, inject_webp_metadata};
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_rgba,
};

const CHUNK_VP8X: [u8; 4] = *b"VP8X";
const CHUNK_ANIM: [u8; 4] = *b"ANIM";
const CHUNK_ANMF: [u8; 4] = *b"ANMF";
const CHUNK_ALPH: [u8; 4] = *b"ALPH";
const CHUNK_VP8L: [u8; 4] = *b"VP8L";

#[derive(Debug, Default, Clone, Copy)]
pub struct LibWebpCodec;

fn parse_webp_container(bytes: &[u8]) -> Result<WebP, CodecError> {
    WebP::from_bytes(Bytes::copy_from_slice(bytes)).map_err(|err| CodecError::Decode {
        format: "webp",
        message: err.to_string(),
    })
}

fn is_animated_webp(webp: &WebP) -> bool {
    if webp.has_chunk(CHUNK_ANIM) || webp.has_chunk(CHUNK_ANMF) {
        return true;
    }
    if let Some(vp8x) = webp.chunk_by_id(CHUNK_VP8X)
        && let RiffContent::Data(data) = vp8x.content()
        && !data.is_empty()
        && (data[0] & 0x02) != 0
    {
        return true;
    }
    false
}

fn webp_has_alpha(webp: &WebP) -> bool {
    if webp.has_chunk(CHUNK_ALPH) {
        return true;
    }
    if let Some(vp8x) = webp.chunk_by_id(CHUNK_VP8X)
        && let RiffContent::Data(data) = vp8x.content()
        && !data.is_empty()
        && (data[0] & 0x10) != 0
    {
        return true;
    }
    if let Some(vp8l) = webp.chunk_by_id(CHUNK_VP8L)
        && let RiffContent::Data(data) = vp8l.content()
        && data.len() >= 5
        && (data[4] & 0x10) != 0
    {
        return true;
    }
    false
}

impl FormatCodec for LibWebpCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        let webp = parse_webp_container(bytes)?;
        let (width, height) = webp.dimensions().ok_or_else(|| CodecError::Decode {
            format: "webp",
            message: "Unable to read WebP dimensions from bitstream header.".to_owned(),
        })?;
        check_pixel_limit(width, height, options.max_pixels)?;

        let animated = is_animated_webp(&webp);
        let anmf_count = u32::try_from(webp.chunks_by_id(CHUNK_ANMF).count()).unwrap_or(u32::MAX);
        let frame_count = if animated { anmf_count.max(2) } else { 1 };
        let metadata = extract_webp_metadata(&webp);

        Ok(ProbeInfo {
            format: InputFormat::Webp,
            width,
            height,
            has_alpha: webp_has_alpha(&webp),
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
        let webp = parse_webp_container(bytes)?;
        if is_animated_webp(&webp) {
            return Err(CodecError::UnsupportedAnimatedWebp);
        }

        let (width, height) = webp.dimensions().ok_or_else(|| CodecError::Decode {
            format: "webp",
            message: "Unable to read WebP dimensions from bitstream header.".to_owned(),
        })?;
        check_pixel_limit(width, height, options.max_pixels)?;
        let metadata = extract_webp_metadata(&webp);
        let container_alpha = webp_has_alpha(&webp);

        let decoded = webp::Decoder::new(bytes)
            .decode()
            .ok_or_else(|| CodecError::Decode {
                format: "webp",
                message: "libwebp failed to decode WebP image.".to_owned(),
            })?;

        let dec_w = decoded.width();
        let dec_h = decoded.height();
        let mut rgba = try_alloc_rgba(dec_w, dec_h, options.max_pixels)?;
        let raw = &*decoded;

        if decoded.is_alpha() {
            if raw.len() != rgba.len() {
                return Err(CodecError::Decode {
                    format: "webp",
                    message: format!(
                        "Decoded RGBA buffer length {} does not match {}x{} ({} bytes).",
                        raw.len(),
                        dec_w,
                        dec_h,
                        rgba.len()
                    ),
                });
            }
            rgba.copy_from_slice(raw);
        } else {
            for (src, dst) in raw.chunks_exact(3).zip(rgba.chunks_exact_mut(4)) {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
                dst[3] = 255;
            }
        }

        Ok(DecodedImage {
            width: dec_w,
            height: dec_h,
            rgba,
            has_alpha: container_alpha || decoded.is_alpha(),
            metadata,
            animation: None,
        })
    }

    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        if image.animation.is_some() {
            return Err(CodecError::UnsupportedOption(
                "Animated WebP output is not supported. Use --format gif for animated inputs."
                    .to_owned(),
            ));
        }

        let mut config = webp::WebPConfig::new().map_err(|()| CodecError::Encode {
            format: "webp",
            message: "Failed to initialize libwebp WebPConfig.".to_owned(),
        })?;
        config.quality = f32::from(options.quality);
        config.method = i32::from(options.effort.min(6));
        config.lossless = i32::from(options.lossless);
        config.alpha_compression = i32::from(!options.lossless);
        config.thread_level = 1;

        let encoded = if image.has_alpha {
            let encoder = webp::Encoder::from_rgba(image.rgba, image.width, image.height);
            encoder
                .encode_advanced(&config)
                .map_err(|err| CodecError::Encode {
                    format: "webp",
                    message: format!("libwebp encode failed: {err:?}"),
                })?
        } else {
            let mut rgb = Vec::with_capacity((image.rgba.len() / 4) * 3);
            for px in image.rgba.chunks_exact(4) {
                rgb.push(px[0]);
                rgb.push(px[1]);
                rgb.push(px[2]);
            }
            let encoder = webp::Encoder::from_rgb(&rgb, image.width, image.height);
            encoder
                .encode_advanced(&config)
                .map_err(|err| CodecError::Encode {
                    format: "webp",
                    message: format!("libwebp encode failed: {err:?}"),
                })?
        };

        let out = encoded.to_vec();
        if options.preserve_metadata {
            Ok(inject_webp_metadata(out, image.metadata))
        } else {
            Ok(out)
        }
    }
}
