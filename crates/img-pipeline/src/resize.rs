use std::borrow::Cow;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, MulDiv, PixelType, ResizeAlg, ResizeOptions, Resizer};
use img_codecs::{CodecError, MAX_INPUT_PIXELS, try_alloc_rgba};
use img_core::{FitMode, OptimizeConfig, Position, ResizeSpec};

use crate::smart_crop::smart_crop_offset;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformPlan {
    Keep,
    ResizeOnly {
        width: u32,
        height: u32,
    },
    Cover {
        scaled_width: u32,
        scaled_height: u32,
        crop_width: u32,
        crop_height: u32,
        position: Position,
    },
    Contain {
        fitted_width: u32,
        fitted_height: u32,
        canvas_width: u32,
        canvas_height: u32,
        position: Position,
    },
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn scale_dim(dim: u32, scale: f64) -> u32 {
    ((f64::from(dim) * scale).round() as u32).max(1)
}

const fn resize_or_keep(src_w: u32, src_h: u32, out_w: u32, out_h: u32) -> TransformPlan {
    if out_w == src_w && out_h == src_h {
        TransformPlan::Keep
    } else {
        TransformPlan::ResizeOnly {
            width: out_w,
            height: out_h,
        }
    }
}

fn single_axis_plan(
    src_w: u32,
    src_h: u32,
    target_w: u32,
    target_h: u32,
    upscale: bool,
) -> TransformPlan {
    if target_w > 0 {
        if !upscale && target_w >= src_w {
            return TransformPlan::Keep;
        }
        let out_h = scale_dim(src_h, f64::from(target_w) / f64::from(src_w));
        return resize_or_keep(src_w, src_h, target_w, out_h);
    }

    if !upscale && target_h >= src_h {
        return TransformPlan::Keep;
    }
    let out_w = scale_dim(src_w, f64::from(target_h) / f64::from(src_h));
    resize_or_keep(src_w, src_h, out_w, target_h)
}

pub fn compute_transform_plan(
    src_w: u32,
    src_h: u32,
    resize: ResizeSpec,
    config: &OptimizeConfig,
) -> TransformPlan {
    let (target_w, target_h, fit, position) = match resize {
        ResizeSpec::Width { width } => (width, 0, FitMode::Inside, Position::Centre),
        ResizeSpec::Configured => (config.width, config.height, config.fit, config.position),
    };

    if target_w == 0 && target_h == 0 {
        return TransformPlan::Keep;
    }
    if target_w == 0 || target_h == 0 {
        return single_axis_plan(src_w, src_h, target_w, target_h, config.upscale);
    }

    let sx = f64::from(target_w) / f64::from(src_w);
    let sy = f64::from(target_h) / f64::from(src_h);
    let cap = |s: f64| if config.upscale { s } else { s.min(1.0) };

    match fit {
        FitMode::Inside => {
            let scale = cap(sx.min(sy));
            let out_w = scale_dim(src_w, scale).min(target_w);
            let out_h = scale_dim(src_h, scale).min(target_h);
            resize_or_keep(src_w, src_h, out_w, out_h)
        }
        FitMode::Outside => {
            let scale = cap(sx.max(sy));
            resize_or_keep(
                src_w,
                src_h,
                scale_dim(src_w, scale),
                scale_dim(src_h, scale),
            )
        }
        FitMode::Fill => {
            let out_w = if config.upscale {
                target_w
            } else {
                target_w.min(src_w)
            };
            let out_h = if config.upscale {
                target_h
            } else {
                target_h.min(src_h)
            };
            resize_or_keep(src_w, src_h, out_w, out_h)
        }
        FitMode::Cover => {
            let scale = cap(sx.max(sy));
            let scaled_width = scale_dim(src_w, scale);
            let scaled_height = scale_dim(src_h, scale);
            let crop_width = target_w.min(scaled_width);
            let crop_height = target_h.min(scaled_height);
            if scaled_width == src_w
                && scaled_height == src_h
                && crop_width == src_w
                && crop_height == src_h
            {
                TransformPlan::Keep
            } else {
                TransformPlan::Cover {
                    scaled_width,
                    scaled_height,
                    crop_width,
                    crop_height,
                    position,
                }
            }
        }
        FitMode::Contain => {
            let scale = cap(sx.min(sy));
            let fitted_width = scale_dim(src_w, scale).min(target_w);
            let fitted_height = scale_dim(src_h, scale).min(target_h);
            if fitted_width == src_w
                && fitted_height == src_h
                && target_w == src_w
                && target_h == src_h
            {
                TransformPlan::Keep
            } else {
                TransformPlan::Contain {
                    fitted_width,
                    fitted_height,
                    canvas_width: target_w,
                    canvas_height: target_h,
                    position,
                }
            }
        }
    }
}

/// Explains an output that is smaller than requested because `--upscale` is off.
pub fn not_enlarged_notice(
    src_w: u32,
    src_h: u32,
    resize: ResizeSpec,
    config: &OptimizeConfig,
) -> Option<String> {
    if config.upscale || resize != ResizeSpec::Configured {
        return None;
    }
    let plan = compute_transform_plan(src_w, src_h, resize, config);
    let enlarging = OptimizeConfig {
        upscale: true,
        ..config.clone()
    };
    if plan == compute_transform_plan(src_w, src_h, resize, &enlarging) {
        return None;
    }

    let requested = match (config.width, config.height) {
        (width, 0) => format!("width {width}"),
        (0, height) => format!("height {height}"),
        (width, height) => format!("{width}x{height}"),
    };
    let result = match plan {
        TransformPlan::Keep => format!("output is {src_w}x{src_h}"),
        TransformPlan::ResizeOnly { width, height } => format!("output is {width}x{height}"),
        TransformPlan::Cover {
            crop_width,
            crop_height,
            ..
        } => format!("output is {crop_width}x{crop_height}"),
        TransformPlan::Contain {
            fitted_width,
            fitted_height,
            ..
        } => format!("image stays {fitted_width}x{fitted_height} inside the padding"),
    };
    Some(format!(
        "{result} because the source is too small for the requested {requested}; use --upscale to enlarge it"
    ))
}

pub const fn compass_offset(
    outer_w: u32,
    outer_h: u32,
    inner_w: u32,
    inner_h: u32,
    position: Position,
) -> (u32, u32) {
    let dx = outer_w.saturating_sub(inner_w);
    let dy = outer_h.saturating_sub(inner_h);

    let x = match position {
        Position::West | Position::Northwest | Position::Southwest => 0,
        Position::East | Position::Northeast | Position::Southeast => dx,
        Position::Centre
        | Position::North
        | Position::South
        | Position::Entropy
        | Position::Attention => dx / 2,
    };

    let y = match position {
        Position::North | Position::Northeast | Position::Northwest => 0,
        Position::South | Position::Southeast | Position::Southwest => dy,
        Position::Centre
        | Position::East
        | Position::West
        | Position::Entropy
        | Position::Attention => dy / 2,
    };

    (x, y)
}

pub fn resize_rgba_simd(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    has_alpha: bool,
) -> Result<Vec<u8>, CodecError> {
    if src_w == dst_w && src_h == dst_h {
        let mut copy = try_alloc_rgba(dst_w, dst_h, MAX_INPUT_PIXELS)?;
        copy.copy_from_slice(src);
        return Ok(copy);
    }

    let dst_buf = try_alloc_rgba(dst_w, dst_h, MAX_INPUT_PIXELS)?;
    let mut dst_image =
        Image::from_vec_u8(dst_w, dst_h, dst_buf, PixelType::U8x4).map_err(|err| {
            CodecError::Encode {
                format: "resize",
                message: err.to_string(),
            }
        })?;

    let mut resizer = Resizer::new();
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3))
        .use_alpha(false);

    if has_alpha {
        let mul_div = MulDiv::default();
        let mut premul_src = try_alloc_rgba(src_w, src_h, MAX_INPUT_PIXELS)?;
        premul_src.copy_from_slice(src);
        let mut src_image =
            Image::from_vec_u8(src_w, src_h, premul_src, PixelType::U8x4).map_err(|err| {
                CodecError::Encode {
                    format: "resize",
                    message: err.to_string(),
                }
            })?;
        mul_div
            .multiply_alpha_inplace(&mut src_image)
            .map_err(|err| CodecError::Encode {
                format: "resize",
                message: err.to_string(),
            })?;
        resizer
            .resize(&src_image, &mut dst_image, Some(&options))
            .map_err(|err| CodecError::Encode {
                format: "resize",
                message: err.to_string(),
            })?;
        mul_div
            .divide_alpha_inplace(&mut dst_image)
            .map_err(|err| CodecError::Encode {
                format: "resize",
                message: err.to_string(),
            })?;
    } else {
        let src_image = ImageRef::new(src_w, src_h, src, PixelType::U8x4).map_err(|err| {
            CodecError::Encode {
                format: "resize",
                message: err.to_string(),
            }
        })?;
        resizer
            .resize(&src_image, &mut dst_image, Some(&options))
            .map_err(|err| CodecError::Encode {
                format: "resize",
                message: err.to_string(),
            })?;
    }

    Ok(dst_image.into_vec())
}

pub fn crop_rgba(
    src: &[u8],
    src_w: u32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
) -> Result<Vec<u8>, CodecError> {
    let mut dst = try_alloc_rgba(crop_w, crop_h, MAX_INPUT_PIXELS)?;
    let sw = src_w as usize;
    let cx = crop_x as usize;
    let cy = crop_y as usize;
    let cw = crop_w as usize;
    let ch = crop_h as usize;

    for row in 0..ch {
        let src_start = ((cy + row) * sw + cx) * 4;
        let dst_start = (row * cw) * 4;
        dst[dst_start..dst_start + cw * 4].copy_from_slice(&src[src_start..src_start + cw * 4]);
    }
    Ok(dst)
}

pub fn pad_rgba_onto_canvas(
    src: &[u8],
    src_dims: (u32, u32),
    canvas_dims: (u32, u32),
    offset: (u32, u32),
    background: [u8; 4],
) -> Result<Vec<u8>, CodecError> {
    let (src_w, src_h) = src_dims;
    let (canvas_w, canvas_h) = canvas_dims;
    let (offset_x, offset_y) = offset;
    let mut canvas = try_alloc_rgba(canvas_w, canvas_h, MAX_INPUT_PIXELS)?;
    for px in canvas.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&background);
    }

    let sw = src_w as usize;
    let sh = src_h as usize;
    let cw = canvas_w as usize;
    let ox = offset_x as usize;
    let oy = offset_y as usize;

    for row in 0..sh {
        let src_row_start = row * sw * 4;
        let dst_row_start = ((oy + row) * cw + ox) * 4;
        for col in 0..sw {
            let s = &src[src_row_start + col * 4..src_row_start + col * 4 + 4];
            let d = &mut canvas[dst_row_start + col * 4..dst_row_start + col * 4 + 4];
            blend_over_bg(s, d);
        }
    }

    Ok(canvas)
}

/// Composites straight RGBA `src` over `dst` (straight RGBA) in-place.
fn blend_over_bg(src: &[u8], dst: &mut [u8]) {
    let sa = u32::from(src[3]);
    if sa == 255 {
        dst.copy_from_slice(src);
        return;
    }
    if sa == 0 {
        return;
    }
    let da = u32::from(dst[3]);
    if da == 255 {
        let inv = 255 - sa;
        dst[0] = u8::try_from((u32::from(src[0]) * sa + u32::from(dst[0]) * inv + 127) / 255)
            .unwrap_or(255);
        dst[1] = u8::try_from((u32::from(src[1]) * sa + u32::from(dst[1]) * inv + 127) / 255)
            .unwrap_or(255);
        dst[2] = u8::try_from((u32::from(src[2]) * sa + u32::from(dst[2]) * inv + 127) / 255)
            .unwrap_or(255);
        dst[3] = 255;
        return;
    }
    let out_a = sa + (da * (255 - sa) + 127) / 255;
    if out_a == 0 {
        dst.fill(0);
        return;
    }
    let inv = 255 - sa;
    for i in 0..3 {
        let num = u32::from(src[i]) * sa * 255 + u32::from(dst[i]) * da * inv;
        let denom = out_a * 255;
        dst[i] = u8::try_from((num + denom / 2) / denom).unwrap_or(255);
    }
    dst[3] = u8::try_from(out_a.min(255)).unwrap_or(255);
}

pub fn flatten_rgba(rgba: &mut [u8], background: [u8; 4]) {
    let bg_r = u32::from(background[0]);
    let bg_g = u32::from(background[1]);
    let bg_b = u32::from(background[2]);
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a < 255 {
            let inv = 255 - a;
            px[0] = u8::try_from((u32::from(px[0]) * a + bg_r * inv + 127) / 255).unwrap_or(255);
            px[1] = u8::try_from((u32::from(px[1]) * a + bg_g * inv + 127) / 255).unwrap_or(255);
            px[2] = u8::try_from((u32::from(px[2]) * a + bg_b * inv + 127) / 255).unwrap_or(255);
            px[3] = 255;
        }
    }
}

/// Width, height, pixels, and whether any of them are translucent.
type Transformed<'a> = (u32, u32, Cow<'a, [u8]>, bool);

/// Drops `rgba` as soon as it is not needed any more, if it is owned.
pub fn apply_transform(
    rgba: Cow<'_, [u8]>,
    src_w: u32,
    src_h: u32,
    has_alpha: bool,
    plan: TransformPlan,
    background: [u8; 4],
) -> Result<Transformed<'_>, CodecError> {
    match plan {
        TransformPlan::Keep => Ok((src_w, src_h, rgba, has_alpha)),
        TransformPlan::ResizeOnly { width, height } => {
            let resized = resize_rgba_simd(&rgba, src_w, src_h, width, height, has_alpha)?;
            Ok((width, height, resized.into(), has_alpha))
        }
        TransformPlan::Cover {
            scaled_width,
            scaled_height,
            crop_width,
            crop_height,
            position,
        } => {
            let scaled = if scaled_width == src_w && scaled_height == src_h {
                rgba
            } else {
                resize_rgba_simd(&rgba, src_w, src_h, scaled_width, scaled_height, has_alpha)?
                    .into()
            };
            let (cx, cy) = match position {
                Position::Entropy | Position::Attention => smart_crop_offset(
                    &scaled,
                    scaled_width,
                    scaled_height,
                    crop_width,
                    crop_height,
                    position,
                ),
                other => {
                    compass_offset(scaled_width, scaled_height, crop_width, crop_height, other)
                }
            };
            let cropped = crop_rgba(&scaled, scaled_width, cx, cy, crop_width, crop_height)?;
            Ok((crop_width, crop_height, cropped.into(), has_alpha))
        }
        TransformPlan::Contain {
            fitted_width,
            fitted_height,
            canvas_width,
            canvas_height,
            position,
        } => {
            let fitted = if fitted_width == src_w && fitted_height == src_h {
                rgba
            } else {
                resize_rgba_simd(&rgba, src_w, src_h, fitted_width, fitted_height, has_alpha)?
                    .into()
            };
            let (ox, oy) = compass_offset(
                canvas_width,
                canvas_height,
                fitted_width,
                fitted_height,
                position,
            );
            let padded = pad_rgba_onto_canvas(
                &fitted,
                (fitted_width, fitted_height),
                (canvas_width, canvas_height),
                (ox, oy),
                background,
            )?;
            let out_alpha = has_alpha || background[3] < 255;
            Ok((canvas_width, canvas_height, padded.into(), out_alpha))
        }
    }
}
