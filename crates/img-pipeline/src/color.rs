use img_core::CoreError;

/// Parses a CSS hex or basic named color into straight RGBA8 `[r, g, b, a]`.
/// Supports `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, named colors (`white`, `black`,
/// `transparent`, etc.), and `rgb(r,g,b)` / `rgba(r,g,b,a)`.
pub fn parse_color(input: &str) -> Result<[u8; 4], CoreError> {
    let trimmed = input.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex(hex, input);
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(rgba) = parse_named(&lower) {
        return Ok(rgba);
    }
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return parse_rgb_fn(inner, false, input);
    }
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return parse_rgb_fn(inner, true, input);
    }

    Err(CoreError::InvalidConfig(format!(
        "Invalid --background color '{input}'. Expected #rgb, #rrggbb, #rrggbbaa, or a CSS color name."
    )))
}

fn parse_hex(hex: &str, original: &str) -> Result<[u8; 4], CoreError> {
    parse_hex_opt(hex).ok_or_else(|| {
        CoreError::InvalidConfig(format!(
            "Invalid hex --background color '{original}'. Expected #rgb, #rgba, #rrggbb, or #rrggbbaa."
        ))
    })
}

fn parse_hex_opt(hex: &str) -> Option<[u8; 4]> {
    let bytes = hex.as_bytes();
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let pair = |hi: u8, lo: u8| -> Option<u8> { Some((nibble(hi)? << 4) | nibble(lo)?) };
    let dup = |b: u8| -> Option<u8> {
        let n = nibble(b)?;
        Some((n << 4) | n)
    };

    match bytes.len() {
        3 => Some([dup(bytes[0])?, dup(bytes[1])?, dup(bytes[2])?, 255]),
        4 => Some([
            dup(bytes[0])?,
            dup(bytes[1])?,
            dup(bytes[2])?,
            dup(bytes[3])?,
        ]),
        6 => Some([
            pair(bytes[0], bytes[1])?,
            pair(bytes[2], bytes[3])?,
            pair(bytes[4], bytes[5])?,
            255,
        ]),
        8 => Some([
            pair(bytes[0], bytes[1])?,
            pair(bytes[2], bytes[3])?,
            pair(bytes[4], bytes[5])?,
            pair(bytes[6], bytes[7])?,
        ]),
        _ => None,
    }
}

fn parse_named(name: &str) -> Option<[u8; 4]> {
    match name {
        "transparent" => Some([0, 0, 0, 0]),
        "black" => Some([0, 0, 0, 255]),
        "white" => Some([255, 255, 255, 255]),
        "red" => Some([255, 0, 0, 255]),
        "green" => Some([0, 128, 0, 255]),
        "lime" => Some([0, 255, 0, 255]),
        "blue" => Some([0, 0, 255, 255]),
        "yellow" => Some([255, 255, 0, 255]),
        "cyan" | "aqua" => Some([0, 255, 255, 255]),
        "magenta" | "fuchsia" => Some([255, 0, 255, 255]),
        "gray" | "grey" => Some([128, 128, 128, 255]),
        "silver" => Some([192, 192, 192, 255]),
        "maroon" => Some([128, 0, 0, 255]),
        "olive" => Some([128, 128, 0, 255]),
        "navy" => Some([0, 0, 128, 255]),
        "teal" => Some([0, 128, 128, 255]),
        "purple" => Some([128, 0, 128, 255]),
        "orange" => Some([255, 165, 0, 255]),
        "pink" => Some([255, 192, 203, 255]),
        _ => None,
    }
}

fn parse_rgb_fn(inner: &str, expect_alpha: bool, original: &str) -> Result<[u8; 4], CoreError> {
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    let expected_len = if expect_alpha { 4 } else { 3 };
    if parts.len() != expected_len {
        return Err(CoreError::InvalidConfig(format!(
            "Invalid --background color '{original}'."
        )));
    }
    let parse_chan = |s: &str| -> Result<u8, CoreError> {
        s.parse::<u8>().map_err(|_| {
            CoreError::InvalidConfig(format!("Invalid channel '{s}' in '{original}'."))
        })
    };
    let r = parse_chan(parts[0])?;
    let g = parse_chan(parts[1])?;
    let b = parse_chan(parts[2])?;
    let a = if expect_alpha {
        let f = parts[3].parse::<f32>().map_err(|_| {
            CoreError::InvalidConfig(format!("Invalid alpha '{}' in '{original}'.", parts[3]))
        })?;
        if !f.is_finite() || !(0.0..=1.0).contains(&f) {
            return Err(CoreError::InvalidConfig(format!(
                "Alpha value in '{original}' must be between 0.0 and 1.0."
            )));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            (f * 255.0).round() as u8
        }
    } else {
        255
    };
    Ok([r, g, b, a])
}
