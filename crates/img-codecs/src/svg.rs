use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

use crate::error::CodecError;
use crate::registry::FormatCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, ImageMetadata, InputFormat, ProbeInfo,
    check_pixel_limit, try_alloc_rgba,
};

const BASE_DPI: f32 = 72.0;

#[derive(Debug, Default, Clone, Copy)]
pub struct SvgCodec;

fn parse_svg_tree(bytes: &[u8]) -> Result<usvg::Tree, CodecError> {
    let opts = usvg::Options {
        dpi: BASE_DPI,
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers::default();
    usvg::Tree::from_data(bytes, &opts, &resolvers).map_err(|err| CodecError::Decode {
        format: "svg",
        message: err.to_string(),
    })
}

fn scaled_dimensions(tree: &usvg::Tree, density: f32) -> Result<(u32, u32, f32), CodecError> {
    if !density.is_finite() || density <= 0.0 {
        return Err(CodecError::UnsupportedOption(format!(
            "Invalid SVG density: {density}"
        )));
    }
    let scale = density / BASE_DPI;
    let size = tree.size();
    let scaled_w = (size.width() * scale).round();
    let scaled_h = (size.height() * scale).round();
    if !scaled_w.is_finite() || !scaled_h.is_finite() || scaled_w < 1.0 || scaled_h < 1.0 {
        return Err(CodecError::InvalidDimensions {
            width: 0,
            height: 0,
        });
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let width = scaled_w as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let height = scaled_h as u32;
    Ok((width, height, scale))
}

impl FormatCodec for SvgCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        let tree = parse_svg_tree(bytes)?;
        let (width, height, _) = scaled_dimensions(&tree, options.density)?;
        check_pixel_limit(width, height, options.max_pixels)?;

        Ok(ProbeInfo {
            format: InputFormat::Svg,
            width,
            height,
            has_alpha: true,
            orientation: 1,
            animated: false,
            frame_count: 1,
            frame_delays_ms: Vec::new(),
            loop_count: 0,
            has_exif: false,
            has_icc: false,
            has_xmp: false,
        })
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        let tree = parse_svg_tree(bytes)?;
        let (width, height, scale) = scaled_dimensions(&tree, options.density)?;
        check_pixel_limit(width, height, options.max_pixels)?;

        let mut pixmap = Pixmap::new(width, height).ok_or_else(|| CodecError::Decode {
            format: "svg",
            message: format!("Failed to allocate SVG rasterization surface {width}x{height}."),
        })?;
        resvg::render(
            &tree,
            Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );

        // tiny-skia renders premultiplied RGBA; convert back to straight RGBA8.
        let mut rgba = try_alloc_rgba(width, height, options.max_pixels)?;
        for (src, dst) in pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
        {
            let a = src[3];
            if a == 0 {
                dst.fill(0);
            } else if a == 255 {
                dst.copy_from_slice(src);
            } else {
                let alpha = u16::from(a);
                let unpremul = |c: u8| -> u8 {
                    let v = (u16::from(c) * 255 + alpha / 2) / alpha;
                    u8::try_from(v.min(255)).unwrap_or(255)
                };
                dst[0] = unpremul(src[0]);
                dst[1] = unpremul(src[1]);
                dst[2] = unpremul(src[2]);
                dst[3] = a;
            }
        }

        Ok(DecodedImage {
            width,
            height,
            rgba,
            has_alpha: true,
            metadata: ImageMetadata::default(),
            animation: None,
        })
    }

    fn encode(
        &self,
        _image: &EncodeInput<'_>,
        _options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        Err(CodecError::UnsupportedEncode("svg"))
    }
}
