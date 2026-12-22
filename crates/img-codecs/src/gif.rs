use std::io::Cursor;

use gif::{
    ColorOutput, DecodeOptions as GifDecodeOptions, DisposalMethod, Encoder, Frame as GifFrame,
    Repeat,
};

use crate::error::CodecError;
use crate::registry::FormatCodec;
use crate::types::{
    AnimationData, DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, Frame, ImageMetadata,
    InputFormat, ProbeInfo, check_pixel_limit, rgba_has_transparency, try_alloc_rgba,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct GifCodec;

const GIF_XMP_APP_HEADER: &[u8] = b"\x21\xff\x0bXMP DataXMP";

const fn repeat_to_loop_count(repeat: Repeat) -> u32 {
    match repeat {
        Repeat::Infinite => 0,
        // GIF NETSCAPE2.0 stores repetitions after the first play (0 = play once, N = play N + 1 times).
        Repeat::Finite(count) => count as u32 + 1,
    }
}

fn loop_count_to_repeat(loop_count: u32) -> Result<Repeat, CodecError> {
    match loop_count {
        0 => Ok(Repeat::Infinite),
        1..=65_535 => {
            let repeats = u16::try_from(loop_count - 1).unwrap_or(u16::MAX);
            Ok(Repeat::Finite(repeats))
        }
        other => Err(CodecError::Encode {
            format: "gif",
            message: format!(
                "Cannot preserve animation loop count {other}. Encoding requires a loop count between 0 and 65535."
            ),
        }),
    }
}

fn extract_gif_xmp_orientation(bytes: &[u8]) -> (bool, u16) {
    let Some(pos) = bytes
        .windows(GIF_XMP_APP_HEADER.len())
        .position(|w| w == GIF_XMP_APP_HEADER)
    else {
        return (false, 1);
    };

    let after = &bytes[pos + GIF_XMP_APP_HEADER.len()..];
    // GIF XMP packet ends before the magic trailer (0x01, 0xFF, 0xFE, ...).
    let end = after
        .windows(3)
        .position(|w| w == [0x01, 0xFF, 0xFE])
        .unwrap_or(after.len());
    let text = String::from_utf8_lossy(&after[..end]);

    let orientation = parse_xmp_orientation(&text).unwrap_or(1);
    (true, orientation)
}

fn parse_xmp_orientation(xmp: &str) -> Option<u16> {
    let patterns = [
        "tiff:Orientation=\"",
        "tiff:Orientation='",
        "<tiff:Orientation>",
    ];
    for pat in patterns {
        if let Some(idx) = xmp.find(pat) {
            let rest = &xmp[idx + pat.len()..];
            let digit = rest.trim_start().as_bytes().first().copied()?;
            if (b'1'..=b'8').contains(&digit) {
                return Some(u16::from(digit - b'0'));
            }
        }
    }
    None
}

const fn effort_to_gif_speed(effort: u8) -> i32 {
    match effort {
        0 => 30,
        1 => 25,
        2 => 20,
        3 => 15,
        4 => 10,
        5 => 5,
        _ => 1,
    }
}

fn composite_gif_frame(canvas: &mut [u8], canvas_w: usize, canvas_h: usize, frame: &GifFrame<'_>) {
    let fw = usize::from(frame.width);
    let fh = usize::from(frame.height);
    let fl = usize::from(frame.left);
    let ft = usize::from(frame.top);

    for y in 0..fh {
        let dst_y = ft + y;
        if dst_y >= canvas_h {
            break;
        }
        for x in 0..fw {
            let dst_x = fl + x;
            if dst_x >= canvas_w {
                break;
            }
            let src_idx = (y * fw + x) * 4;
            let dst_idx = (dst_y * canvas_w + dst_x) * 4;
            if src_idx + 4 <= frame.buffer.len()
                && dst_idx + 4 <= canvas.len()
                && frame.buffer[src_idx + 3] > 0
            {
                canvas[dst_idx..dst_idx + 4].copy_from_slice(&frame.buffer[src_idx..src_idx + 4]);
            }
        }
    }
}

fn clear_gif_rect(canvas: &mut [u8], canvas_w: usize, canvas_h: usize, frame: &GifFrame<'_>) {
    let fw = usize::from(frame.width);
    let fh = usize::from(frame.height);
    let fl = usize::from(frame.left);
    let ft = usize::from(frame.top);

    for y in 0..fh {
        let dst_y = ft + y;
        if dst_y >= canvas_h {
            break;
        }
        for x in 0..fw {
            let dst_x = fl + x;
            if dst_x >= canvas_w {
                break;
            }
            let dst_idx = (dst_y * canvas_w + dst_x) * 4;
            if dst_idx + 4 <= canvas.len() {
                canvas[dst_idx..dst_idx + 4].fill(0);
            }
        }
    }
}

/// Without the pixels, an error in the compressed data of a frame goes unnoticed.
fn probe_gif(
    bytes: &[u8],
    options: &DecodeOptions,
    skip_pixels: bool,
) -> Result<ProbeInfo, CodecError> {
    let mut decode_opts = GifDecodeOptions::new();
    decode_opts.set_color_output(ColorOutput::Indexed);
    decode_opts.skip_frame_decoding(skip_pixels);
    let mut decoder =
        decode_opts
            .read_info(Cursor::new(bytes))
            .map_err(|err| CodecError::Decode {
                format: "gif",
                message: err.to_string(),
            })?;

    let width = u32::from(decoder.width());
    let height = u32::from(decoder.height());
    check_pixel_limit(width, height, options.max_pixels)?;
    let loop_count = repeat_to_loop_count(decoder.repeat());

    let mut frame_delays_ms = Vec::new();
    let mut has_alpha = false;
    while let Some(frame) = decoder
        .read_next_frame()
        .map_err(|err| CodecError::Decode {
            format: "gif",
            message: err.to_string(),
        })?
    {
        if frame.transparent.is_some() {
            has_alpha = true;
        }
        frame_delays_ms.push(u32::from(frame.delay) * 10);
    }

    if frame_delays_ms.is_empty() {
        return Err(CodecError::Decode {
            format: "gif",
            message: "GIF contains no image frames.".to_owned(),
        });
    }

    let frame_count = u32::try_from(frame_delays_ms.len()).unwrap_or(u32::MAX);
    let animated = frame_count > 1;
    let (has_xmp, orientation) = extract_gif_xmp_orientation(bytes);

    Ok(ProbeInfo {
        format: InputFormat::Gif,
        width,
        height,
        has_alpha,
        orientation,
        animated,
        frame_count,
        frame_delays_ms: if animated {
            frame_delays_ms
        } else {
            Vec::new()
        },
        loop_count,
        has_exif: false,
        has_icc: false,
        has_xmp,
    })
}

/// A frame that only needs to be put into the file.
fn encode_frame(
    frame: &Frame,
    has_alpha: bool,
    speed: i32,
) -> Result<GifFrame<'static>, CodecError> {
    if frame.delay_ms < 10 || frame.delay_ms > 65_530 || !frame.delay_ms.is_multiple_of(10) {
        return Err(CodecError::Encode {
            format: "gif",
            message: format!(
                "GIF frame delay {}ms must be between 10 and 65530 milliseconds in steps of 10.",
                frame.delay_ms
            ),
        });
    }
    let width = u16::try_from(frame.width).map_err(|_| CodecError::Encode {
        format: "gif",
        message: format!("GIF frame width {} exceeds maximum 65535.", frame.width),
    })?;
    let height = u16::try_from(frame.height).map_err(|_| CodecError::Encode {
        format: "gif",
        message: format!("GIF frame height {} exceeds maximum 65535.", frame.height),
    })?;
    let mut pixels = frame.rgba.clone();
    let mut encoded = GifFrame::from_rgba_speed(width, height, &mut pixels, speed);
    encoded.delay = u16::try_from(frame.delay_ms / 10).unwrap_or(u16::MAX);
    encoded.dispose = if has_alpha {
        DisposalMethod::Background
    } else {
        DisposalMethod::Keep
    };
    encoded.make_lzw_pre_encoded();
    Ok(encoded)
}

impl FormatCodec for GifCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        probe_gif(bytes, options, false)
    }

    fn probe_structure(
        &self,
        bytes: &[u8],
        options: &DecodeOptions,
    ) -> Result<ProbeInfo, CodecError> {
        probe_gif(bytes, options, true)
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        let mut decode_opts = GifDecodeOptions::new();
        decode_opts.set_color_output(ColorOutput::RGBA);
        let mut decoder =
            decode_opts
                .read_info(Cursor::new(bytes))
                .map_err(|err| CodecError::Decode {
                    format: "gif",
                    message: err.to_string(),
                })?;

        let width = u32::from(decoder.width());
        let height = u32::from(decoder.height());
        check_pixel_limit(width, height, options.max_pixels)?;
        let loop_count = repeat_to_loop_count(decoder.repeat());

        let mut canvas = try_alloc_rgba(width, height, options.max_pixels)?;
        let mut frames = Vec::new();
        let mut any_alpha = false;

        let cw = width as usize;
        let ch = height as usize;

        while let Some(frame) = decoder
            .read_next_frame()
            .map_err(|err| CodecError::Decode {
                format: "gif",
                message: err.to_string(),
            })?
        {
            let prev_canvas = if frame.dispose == DisposalMethod::Previous {
                Some(canvas.clone())
            } else {
                None
            };

            composite_gif_frame(&mut canvas, cw, ch, frame);

            if !any_alpha && rgba_has_transparency(&canvas) {
                any_alpha = true;
            }

            let mut snapshot = try_alloc_rgba(width, height, options.max_pixels)?;
            snapshot.copy_from_slice(&canvas);
            frames.push(Frame {
                width,
                height,
                rgba: snapshot,
                delay_ms: u32::from(frame.delay) * 10,
            });

            match frame.dispose {
                DisposalMethod::Background => clear_gif_rect(&mut canvas, cw, ch, frame),
                DisposalMethod::Previous => {
                    if let Some(prev) = prev_canvas {
                        canvas = prev;
                    }
                }
                DisposalMethod::Any | DisposalMethod::Keep => {}
            }
        }

        if frames.is_empty() {
            return Err(CodecError::Decode {
                format: "gif",
                message: "GIF contains no image frames.".to_owned(),
            });
        }

        if frames.len() == 1 {
            let first = frames.remove(0);
            Ok(DecodedImage {
                width,
                height,
                rgba: first.rgba,
                has_alpha: any_alpha,
                metadata: ImageMetadata::default(),
                animation: None,
            })
        } else {
            Ok(DecodedImage {
                width,
                height,
                rgba: Vec::new(),
                has_alpha: any_alpha,
                metadata: ImageMetadata::default(),
                animation: Some(AnimationData { frames, loop_count }),
            })
        }
    }

    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        if options.lossless {
            return Err(CodecError::UnsupportedOption(
                "GIF does not support lossless encoding of arbitrary source pixels.".to_owned(),
            ));
        }

        let width = u16::try_from(image.width).map_err(|_| CodecError::Encode {
            format: "gif",
            message: format!("GIF width {} exceeds maximum 65535.", image.width),
        })?;
        let height = u16::try_from(image.height).map_err(|_| CodecError::Encode {
            format: "gif",
            message: format!("GIF height {} exceeds maximum 65535.", image.height),
        })?;

        let speed = effort_to_gif_speed(options.effort);
        let mut out = Vec::new();
        {
            let mut encoder =
                Encoder::new(&mut out, width, height, &[]).map_err(|err| CodecError::Encode {
                    format: "gif",
                    message: err.to_string(),
                })?;

            if let Some(anim) = image.animation {
                let repeat = loop_count_to_repeat(anim.loop_count)?;
                encoder
                    .set_repeat(repeat)
                    .map_err(|err| CodecError::Encode {
                        format: "gif",
                        message: err.to_string(),
                    })?;

                let frames = options.parallelism.map(anim.frames.len(), |index| {
                    encode_frame(&anim.frames[index], image.has_alpha, speed)
                });
                for frame in frames {
                    encoder
                        .write_lzw_pre_encoded_frame(&frame?)
                        .map_err(|err| CodecError::Encode {
                            format: "gif",
                            message: err.to_string(),
                        })?;
                }
            } else {
                let mut pixels = image.rgba.to_vec();
                let gif_frame = GifFrame::from_rgba_speed(width, height, &mut pixels, speed);
                encoder
                    .write_frame(&gif_frame)
                    .map_err(|err| CodecError::Encode {
                        format: "gif",
                        message: err.to_string(),
                    })?;
            }
        }

        Ok(out)
    }
}
