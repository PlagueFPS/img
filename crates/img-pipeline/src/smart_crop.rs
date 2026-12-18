use img_core::Position;

const MAX_ANALYSIS_DIM: usize = 160;

/// Computes the top-left `(x, y)` crop offset inside an image of size `(width, height)`
/// for a crop window of size `(crop_w, crop_h)` using either `Entropy` or `Attention`
/// saliency scoring on a lightweight downscaled grid.
pub fn smart_crop_offset(
    rgba: &[u8],
    width: u32,
    height: u32,
    crop_w: u32,
    crop_h: u32,
    mode: Position,
) -> (u32, u32) {
    let src_width = width as usize;
    let src_height = height as usize;
    let cw = (crop_w as usize).min(src_width);
    let ch = (crop_h as usize).min(src_height);
    let max_x = src_width.saturating_sub(cw);
    let max_y = src_height.saturating_sub(ch);

    if max_x == 0 && max_y == 0 {
        return (0, 0);
    }

    let longest = src_width.max(src_height);
    let step = if longest > MAX_ANALYSIS_DIM {
        longest.div_ceil(MAX_ANALYSIS_DIM)
    } else {
        1
    };

    let sw = src_width.div_ceil(step).max(1);
    let sh = src_height.div_ceil(step).max(1);

    // Downsample to luminance + optional saturation/skin features.
    let mut luma = vec![0.0f32; sw * sh];
    let mut extra = vec![0.0f32; sw * sh];
    let is_attention = mode == Position::Attention;

    for sy in 0..sh {
        let src_y = (sy * step).min(src_height - 1);
        for sx in 0..sw {
            let src_x = (sx * step).min(src_width - 1);
            let idx = (src_y * src_width + src_x) * 4;
            let red = f32::from(rgba[idx]) / 255.0;
            let green = f32::from(rgba[idx + 1]) / 255.0;
            let blue = f32::from(rgba[idx + 2]) / 255.0;
            let alpha = f32::from(rgba[idx + 3]) / 255.0;
            let y_val = (0.299 * red + 0.587 * green + 0.114 * blue) * alpha;
            luma[sy * sw + sx] = y_val;

            if is_attention {
                let max_c = red.max(green).max(blue);
                let min_c = red.min(green).min(blue);
                let sat = if max_c > 1e-4 {
                    (max_c - min_c) / max_c
                } else {
                    0.0
                };
                // Mild skin-tone / warm-subject preference (inspired by libvips attention).
                let skin = if red > 0.35
                    && green > 0.15
                    && blue > 0.08
                    && red > green
                    && green > blue
                    && (red - green) > 0.05
                {
                    0.45
                } else {
                    0.0
                };
                extra[sy * sw + sx] = (sat * 0.5 + skin) * alpha;
            }
        }
    }

    // Compute per-pixel energy (Sobel-like gradient magnitude + local variance + attention extras).
    let mut col_scores = vec![0.0f64; sw];
    let mut row_scores = vec![0.0f64; sh];

    for sy in 0..sh {
        let ym = sy.saturating_sub(1);
        let yp = (sy + 1).min(sh - 1);
        for sx in 0..sw {
            let xm = sx.saturating_sub(1);
            let xp = (sx + 1).min(sw - 1);

            let gx = (luma[sy * sw + xp] - luma[sy * sw + xm]).abs();
            let gy = (luma[yp * sw + sx] - luma[ym * sw + sx]).abs();
            let grad = f64::from(gx + gy);

            // Local contrast against 4-neighborhood average (entropy proxy).
            let center = luma[sy * sw + sx];
            let avg = 0.25
                * (luma[sy * sw + xm]
                    + luma[sy * sw + xp]
                    + luma[ym * sw + sx]
                    + luma[yp * sw + sx]);
            let contrast = f64::from((center - avg).abs());

            let score = if is_attention {
                grad * 0.8 + contrast * 0.4 + f64::from(extra[sy * sw + sx])
            } else {
                grad + contrast * 1.5
            };

            col_scores[sx] += score;
            row_scores[sy] += score;
        }
    }

    let best_x = if max_x > 0 {
        let win_w = cw.div_ceil(step).clamp(1, sw);
        let best_sx = best_window_start(&col_scores, win_w, is_attention);
        (best_sx * step).min(max_x)
    } else {
        0
    };

    let best_y = if max_y > 0 {
        let win_h = ch.div_ceil(step).clamp(1, sh);
        let best_sy = best_window_start(&row_scores, win_h, is_attention);
        (best_sy * step).min(max_y)
    } else {
        0
    };

    (
        u32::try_from(best_x).unwrap_or(0),
        u32::try_from(best_y).unwrap_or(0),
    )
}

fn best_window_start(scores: &[f64], window: usize, center_bias: bool) -> usize {
    if scores.len() <= window || window == 0 {
        return 0;
    }

    let mut prefix = Vec::with_capacity(scores.len() + 1);
    prefix.push(0.0f64);
    let mut acc = 0.0f64;
    for &s in scores {
        acc += s;
        prefix.push(acc);
    }

    let max_start = scores.len() - window;
    #[allow(clippy::cast_precision_loss)]
    let center = (max_start as f64) * 0.5;
    let total = acc.max(1e-6);

    let mut best_idx = max_start / 2;
    let mut best_score = f64::NEG_INFINITY;

    for start in 0..=max_start {
        let mut sum = prefix[start + window] - prefix[start];
        if center_bias && max_start > 0 {
            #[allow(clippy::cast_precision_loss)]
            let dist = ((start as f64) - center).abs() / (max_start as f64);
            // Tiny tie-breaking bias towards center when saliency is uniform.
            sum += (1.0 - dist) * total * 0.02;
        }
        if sum > best_score {
            best_score = sum;
            best_idx = start;
        }
    }

    best_idx
}
