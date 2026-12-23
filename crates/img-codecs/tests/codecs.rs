use img_codecs::{
    AnimationData, CodecError, CodecRegistry, DecodeOptions, EncodeInput, EncodeOptions, Frame,
    ImageMetadata, InputFormat, MAX_INPUT_PIXELS, check_pixel_limit, normalize_exif_orientation,
    parse_exif_orientation,
};
use img_core::{OutputFormat, Parallelism};

fn gradient_rgba(width: u32, height: u32, with_alpha: bool) -> Vec<u8> {
    let mut buf = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = u8::try_from((x * 255) / width.max(1)).unwrap_or(255);
            let g = u8::try_from((y * 255) / height.max(1)).unwrap_or(255);
            let b = u8::try_from(((x + y) * 127) / (width + height).max(1)).unwrap_or(255);
            let a = if with_alpha && x < width / 2 {
                128
            } else {
                255
            };
            buf.extend_from_slice(&[r, g, b, a]);
        }
    }
    buf
}

/// Builds a minimal valid little-endian TIFF EXIF blob with Orientation set to `orientation`.
fn sample_exif_with_orientation(orientation: u16) -> Vec<u8> {
    let mut exif = Vec::new();
    exif.extend_from_slice(b"II"); // Little endian
    exif.extend_from_slice(&42u16.to_le_bytes());
    exif.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
    exif.extend_from_slice(&1u16.to_le_bytes()); // 1 IFD entry
    exif.extend_from_slice(&0x0112u16.to_le_bytes()); // Tag: Orientation
    exif.extend_from_slice(&3u16.to_le_bytes()); // Type: SHORT
    exif.extend_from_slice(&1u32.to_le_bytes()); // Count: 1
    exif.extend_from_slice(&orientation.to_le_bytes());
    exif.extend_from_slice(&0u16.to_le_bytes()); // Padding
    exif.extend_from_slice(&0u32.to_le_bytes()); // Next IFD offset = 0
    exif
}

#[test]
fn webp_lossy_and_lossless_roundtrip() {
    let registry = CodecRegistry::new();
    let rgba = gradient_rgba(32, 24, true);
    let meta = ImageMetadata::default();
    let input = EncodeInput {
        width: 32,
        height: 24,
        rgba: &rgba,
        has_alpha: true,
        metadata: &meta,
        animation: None,
    };

    // Lossless WebP must preserve pixels identically.
    let lossless_bytes = registry
        .encode(
            OutputFormat::Webp,
            &input,
            &EncodeOptions {
                lossless: true,
                effort: 2,
                ..EncodeOptions::default()
            },
        )
        .expect("lossless webp encode");
    let decoded = registry
        .decode(&lossless_bytes, None, &DecodeOptions::default())
        .expect("lossless webp decode");
    assert_eq!((decoded.width, decoded.height), (32, 24));
    assert!(decoded.has_alpha);
    assert_eq!(decoded.rgba, rgba);

    // Lossy WebP round-trips with matching dimensions.
    let lossy_bytes = registry
        .encode(
            OutputFormat::Webp,
            &input,
            &EncodeOptions {
                quality: 80,
                effort: 2,
                lossless: false,
                ..EncodeOptions::default()
            },
        )
        .expect("lossy webp encode");
    let probe = registry
        .probe(&lossy_bytes, None, &DecodeOptions::default())
        .expect("lossy webp probe");
    assert_eq!(probe.format, InputFormat::Webp);
    assert_eq!((probe.width, probe.height), (32, 24));
    assert!(!probe.animated);
    let lossy_decoded = registry
        .decode(&lossy_bytes, None, &DecodeOptions::default())
        .expect("lossy webp decode");
    assert_eq!((lossy_decoded.width, lossy_decoded.height), (32, 24));
}

#[test]
fn animated_webp_is_rejected() {
    let registry = CodecRegistry::new();
    // Minimal RIFF WEBP container with VP8X animation flag (0x02) + ANIM chunk.
    let mut riff = Vec::new();
    let mut payload = Vec::new();
    payload.extend_from_slice(b"WEBP");
    // VP8X chunk (10 bytes): flags=0x02 (ANIM), canvas 16x16 (stored as 15, 15)
    payload.extend_from_slice(b"VP8X");
    payload.extend_from_slice(&10u32.to_le_bytes());
    payload.extend_from_slice(&[0x02, 0, 0, 0, 15, 0, 0, 15, 0, 0]);
    // ANIM chunk (6 bytes)
    payload.extend_from_slice(b"ANIM");
    payload.extend_from_slice(&6u32.to_le_bytes());
    payload.extend_from_slice(&[0, 0, 0, 0, 0, 0]);

    riff.extend_from_slice(b"RIFF");
    riff.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
    riff.extend_from_slice(&payload);

    let probe = registry
        .probe(&riff, None, &DecodeOptions::default())
        .expect("probe animated webp");
    assert!(probe.animated);
    assert_eq!((probe.width, probe.height), (16, 16));

    let err = registry
        .decode(&riff, None, &DecodeOptions::default())
        .expect_err("decode must reject animated webp");
    assert!(matches!(err, CodecError::UnsupportedAnimatedWebp));
}

#[test]
fn jpeg_normal_progressive_and_rejects_lossless() {
    let registry = CodecRegistry::new();
    let rgba = gradient_rgba(40, 30, false);
    let meta = ImageMetadata::default();
    let input = EncodeInput {
        width: 40,
        height: 30,
        rgba: &rgba,
        has_alpha: false,
        metadata: &meta,
        animation: None,
    };

    let baseline = registry
        .encode(
            OutputFormat::Jpeg,
            &input,
            &EncodeOptions {
                quality: 85,
                progressive: false,
                ..EncodeOptions::default()
            },
        )
        .expect("baseline jpeg encode");
    let progressive = registry
        .encode(
            OutputFormat::Jpeg,
            &input,
            &EncodeOptions {
                quality: 85,
                progressive: true,
                ..EncodeOptions::default()
            },
        )
        .expect("progressive jpeg encode");

    // Progressive JPEGs contain SOF2 marker (0xFF, 0xC2).
    assert!(progressive.windows(2).any(|w| w == [0xFF, 0xC2]));
    assert!(!baseline.windows(2).any(|w| w == [0xFF, 0xC2]));

    let dec_base = registry
        .decode(&baseline, None, &DecodeOptions::default())
        .expect("decode baseline jpeg");
    let dec_prog = registry
        .decode(&progressive, None, &DecodeOptions::default())
        .expect("decode progressive jpeg");
    assert_eq!((dec_base.width, dec_base.height), (40, 30));
    assert_eq!((dec_prog.width, dec_prog.height), (40, 30));

    let err = registry
        .encode(
            OutputFormat::Jpeg,
            &input,
            &EncodeOptions {
                lossless: true,
                ..EncodeOptions::default()
            },
        )
        .expect_err("jpeg must reject lossless");
    assert!(matches!(err, CodecError::UnsupportedOption(_)));
}

#[test]
fn png_lossless_and_palette_roundtrip() {
    let registry = CodecRegistry::new();
    let rgba = gradient_rgba(48, 36, true);
    let meta = ImageMetadata::default();
    let input = EncodeInput {
        width: 48,
        height: 36,
        rgba: &rgba,
        has_alpha: true,
        metadata: &meta,
        animation: None,
    };

    let lossless = registry
        .encode(
            OutputFormat::Png,
            &input,
            &EncodeOptions {
                compression: 6,
                palette: false,
                ..EncodeOptions::default()
            },
        )
        .expect("png lossless encode");
    let dec = registry
        .decode(&lossless, None, &DecodeOptions::default())
        .expect("png decode");
    assert_eq!(dec.rgba, rgba);

    let paletted = registry
        .encode(
            OutputFormat::Png,
            &input,
            &EncodeOptions {
                quality: 80,
                compression: 6,
                palette: true,
                ..EncodeOptions::default()
            },
        )
        .expect("png palette encode");
    // Indexed PNG contains a PLTE chunk.
    assert!(paletted.windows(4).any(|w| w == b"PLTE"));
    let dec_pal = registry
        .decode(&paletted, None, &DecodeOptions::default())
        .expect("paletted png decode");
    assert_eq!((dec_pal.width, dec_pal.height), (48, 36));
    assert!(dec_pal.has_alpha);
}

#[test]
fn gif_still_animated_and_rejects_lossless() {
    let registry = CodecRegistry::new();
    let frame1 = gradient_rgba(24, 16, false);
    let mut frame2 = frame1.clone();
    for px in frame2.as_chunks_mut::<4>().0 {
        px[0] = 255 - px[0];
    }

    let anim = AnimationData {
        frames: vec![
            Frame {
                width: 24,
                height: 16,
                rgba: frame1.clone(),
                delay_ms: 100,
            },
            Frame {
                width: 24,
                height: 16,
                rgba: frame2,
                delay_ms: 200,
            },
        ],
        loop_count: 3,
    };
    let meta = ImageMetadata::default();

    let encoded = registry
        .encode(
            OutputFormat::Gif,
            &EncodeInput {
                width: 24,
                height: 16,
                rgba: &[],
                has_alpha: false,
                metadata: &meta,
                animation: Some(&anim),
            },
            &EncodeOptions::default(),
        )
        .expect("animated gif encode");

    let probe = registry
        .probe(&encoded, None, &DecodeOptions::default())
        .expect("animated gif probe");
    assert!(probe.animated);
    assert_eq!(probe.frame_count, 2);
    assert_eq!(probe.frame_delays_ms, vec![100, 200]);
    assert_eq!(probe.loop_count, 3);

    let decoded = registry
        .decode(&encoded, None, &DecodeOptions::default())
        .expect("animated gif decode");
    let dec_anim = decoded.animation.expect("animation present");
    assert_eq!(dec_anim.frames.len(), 2);
    assert_eq!(dec_anim.loop_count, 3);
    assert_eq!(dec_anim.frames[0].delay_ms, 100);
    assert_eq!(dec_anim.frames[1].delay_ms, 200);

    // Still GIF also round-trips cleanly.
    let still = registry
        .encode(
            OutputFormat::Gif,
            &EncodeInput {
                width: 24,
                height: 16,
                rgba: &frame1,
                has_alpha: false,
                metadata: &meta,
                animation: None,
            },
            &EncodeOptions::default(),
        )
        .expect("still gif encode");
    let still_probe = registry
        .probe(&still, None, &DecodeOptions::default())
        .expect("still gif probe");
    assert!(!still_probe.animated);
    assert_eq!(still_probe.frame_count, 1);

    let err = registry
        .encode(
            OutputFormat::Gif,
            &EncodeInput {
                width: 24,
                height: 16,
                rgba: &frame1,
                has_alpha: false,
                metadata: &meta,
                animation: None,
            },
            &EncodeOptions {
                lossless: true,
                ..EncodeOptions::default()
            },
        )
        .expect_err("gif must reject lossless");
    assert!(matches!(err, CodecError::UnsupportedOption(_)));
}

#[test]
fn tiff_lzw_and_deflate_roundtrip() {
    let registry = CodecRegistry::new();
    let rgba = gradient_rgba(20, 14, true);
    let meta = ImageMetadata::default();
    let input = EncodeInput {
        width: 20,
        height: 14,
        rgba: &rgba,
        has_alpha: true,
        metadata: &meta,
        animation: None,
    };

    for lossless in [true, false] {
        let encoded = registry
            .encode(
                OutputFormat::Tiff,
                &input,
                &EncodeOptions {
                    lossless,
                    ..EncodeOptions::default()
                },
            )
            .expect("tiff encode");
        let decoded = registry
            .decode(&encoded, None, &DecodeOptions::default())
            .expect("tiff decode");
        assert_eq!((decoded.width, decoded.height), (20, 14));
        assert!(decoded.has_alpha);
        assert_eq!(decoded.rgba, rgba);
    }
}

#[test]
fn svg_rasterization_respects_density() {
    let registry = CodecRegistry::new();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="rgba(255,0,0,0.5)"/></svg>"#;

    let dec_72 = registry
        .decode(
            svg,
            None,
            &DecodeOptions {
                density: 72.0,
                ..DecodeOptions::default()
            },
        )
        .expect("svg decode 72 dpi");
    assert_eq!((dec_72.width, dec_72.height), (100, 50));

    let dec_144 = registry
        .decode(
            svg,
            None,
            &DecodeOptions {
                density: 144.0,
                ..DecodeOptions::default()
            },
        )
        .expect("svg decode 144 dpi");
    assert_eq!((dec_144.width, dec_144.height), (200, 100));
    // Verify un-premultiplied red pixel (R ~ 255, G ~ 0, B ~ 0, A ~ 128).
    let px = &dec_144.rgba[0..4];
    assert!(px[0] > 240, "expected red channel near 255, got {}", px[0]);
    assert!(px[1] < 5);
    assert!(px[2] < 5);
    assert!(
        (120..=135).contains(&px[3]),
        "expected ~50% alpha, got {}",
        px[3]
    );
}

#[test]
fn avif_encode_and_decode_roundtrip() {
    let registry = CodecRegistry::new();
    let rgba = gradient_rgba(32, 24, true);
    let meta = ImageMetadata::default();
    let input = EncodeInput {
        width: 32,
        height: 24,
        rgba: &rgba,
        has_alpha: true,
        metadata: &meta,
        animation: None,
    };

    let encoded = registry
        .encode(
            OutputFormat::Avif,
            &input,
            &EncodeOptions {
                quality: 80,
                effort: 0,
                ..EncodeOptions::default()
            },
        )
        .expect("avif encode");

    let probe = registry
        .probe(&encoded, None, &DecodeOptions::default())
        .expect("avif probe");
    assert_eq!(probe.format, InputFormat::Avif);
    assert_eq!((probe.width, probe.height), (32, 24));
    assert!(probe.has_alpha);

    let decoded = registry
        .decode(&encoded, None, &DecodeOptions::default())
        .expect("avif decode");
    assert_eq!((decoded.width, decoded.height), (32, 24));
    assert!(decoded.has_alpha);
    assert_eq!(decoded.rgba.len(), (32 * 24 * 4) as usize);
}

#[test]
fn metadata_preservation_and_orientation_normalization_across_formats() {
    let registry = CodecRegistry::new();
    let rgba = gradient_rgba(16, 16, false);
    let exif = sample_exif_with_orientation(6);
    assert_eq!(parse_exif_orientation(&exif), 6);
    let normalized = normalize_exif_orientation(&exif);
    assert_eq!(parse_exif_orientation(&normalized), 1);

    let meta = ImageMetadata {
        icc: Some(b"FAKE_ICC_PROFILE".to_vec()),
        exif: Some(exif),
        xmp: Some(b"<x:xmpmeta>hello</x:xmpmeta>".to_vec()),
        orientation: 6,
    };

    let input = EncodeInput {
        width: 16,
        height: 16,
        rgba: &rgba,
        has_alpha: false,
        metadata: &meta,
        animation: None,
    };

    for format in [OutputFormat::Webp, OutputFormat::Jpeg, OutputFormat::Png] {
        let with_meta = registry
            .encode(
                format,
                &input,
                &EncodeOptions {
                    preserve_metadata: true,
                    ..EncodeOptions::default()
                },
            )
            .expect("encode with metadata");
        let probe = registry
            .probe(&with_meta, None, &DecodeOptions::default())
            .expect("probe with metadata");
        assert!(probe.has_icc, "{format} should preserve ICC");
        assert!(probe.has_exif, "{format} should preserve EXIF");
        assert!(probe.has_xmp, "{format} should preserve XMP");
        assert_eq!(
            probe.orientation, 6,
            "{format} should read EXIF orientation 6"
        );

        let stripped = registry
            .encode(
                format,
                &input,
                &EncodeOptions {
                    preserve_metadata: false,
                    ..EncodeOptions::default()
                },
            )
            .expect("encode without metadata");
        let stripped_probe = registry
            .probe(&stripped, None, &DecodeOptions::default())
            .expect("probe without metadata");
        assert!(!stripped_probe.has_icc);
        assert!(!stripped_probe.has_exif);
        assert!(!stripped_probe.has_xmp);
    }
}

#[test]
fn pixel_limit_rejects_decompression_bombs() {
    let err = check_pixel_limit(20_000, 20_000, MAX_INPUT_PIXELS).expect_err("must reject bomb");
    assert!(matches!(err, CodecError::ImageTooLarge { .. }));
    assert!(check_pixel_limit(16_383, 16_383, MAX_INPUT_PIXELS).is_ok());
}

/// Something that compresses neither too well nor too badly, and has few enough colors for a palette.
fn textured_rgba(width: u32, height: u32) -> Vec<u8> {
    let mut noise = 1_u32;
    let mut buf = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = noise >> 29;
            let level = |value: u32| ((value + grain) & 0xFF) as u8;
            buf.extend_from_slice(&[level(x / 3), level(y / 2), level((x + y) / 5), 255]);
        }
    }
    buf
}

#[test]
fn several_threads_make_the_same_file_as_one() {
    let registry = CodecRegistry::new();
    let meta = ImageMetadata::default();
    // Large enough for several pieces of every format, with sides that are not round.
    let (width, height) = (1021, 713);
    let rgba = textured_rgba(width, height);
    let mut translucent = rgba.clone();
    for (index, px) in translucent.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        px[3] = (index / 700 % 256) as u8;
    }
    let animation = AnimationData {
        frames: (1..=5_u32)
            .map(|number| Frame {
                width: 60,
                height: 40,
                rgba: textured_rgba(60, 40 * number)[(60 * 40 * 4 * (number as usize - 1))..]
                    .to_vec(),
                delay_ms: number * 10,
            })
            .collect(),
        loop_count: 0,
    };

    // Choosing the colors is slow without optimizations.
    let (small_width, small_height) = (450, 300);
    let small = textured_rgba(small_width, small_height);

    let still = |width, height, rgba, has_alpha| EncodeInput {
        width,
        height,
        rgba,
        has_alpha,
        metadata: &meta,
        animation: None,
    };
    let opaque = || still(width, height, &rgba, false);
    let alpha = || still(width, height, &translucent, true);
    let animated = EncodeInput {
        animation: Some(&animation),
        ..still(60, 40, &[], false)
    };
    let lossless = (6, true, false);
    let cases = [
        (OutputFormat::Png, opaque(), (9, false, false)),
        (OutputFormat::Png, alpha(), (6, false, false)),
        (
            OutputFormat::Png,
            still(small_width, small_height, &small, false),
            (9, false, true),
        ),
        (OutputFormat::Tiff, opaque(), (9, false, false)),
        (OutputFormat::Tiff, alpha(), lossless),
        (OutputFormat::Webp, opaque(), (6, false, false)),
        (OutputFormat::Webp, alpha(), (6, false, false)),
        (OutputFormat::Gif, animated, (6, false, false)),
    ];
    for (format, input, (compression, lossless, palette)) in cases {
        let encode = |parallelism| {
            let options = EncodeOptions {
                compression,
                lossless,
                palette,
                parallelism,
                ..EncodeOptions::default()
            };
            registry.encode(format, &input, &options).expect("encode")
        };
        let one = encode(Parallelism::AcrossImages);
        assert!(
            one == encode(Parallelism::WithinImage),
            "{format} -c {compression} lossless={lossless} palette={palette} alpha={}",
            input.has_alpha
        );
        if format == OutputFormat::Png && !palette {
            let decoded = registry
                .decode(&one, None, &DecodeOptions::default())
                .expect("png decode");
            assert!(decoded.rgba == input.rgba, "png -c {compression}");
        }
    }
}

#[test]
fn png_keeps_every_pixel_of_odd_shapes_at_every_level() {
    let registry = CodecRegistry::new();
    let meta = ImageMetadata::default();
    // Rows that are longer than a piece, and pieces that end in the middle of nowhere.
    for (width, height) in [(1, 1), (1, 300), (300, 1), (60_000, 3), (33, 4000)] {
        let rgba = textured_rgba(width, height);
        for compression in 0..=9 {
            let input = EncodeInput {
                width,
                height,
                rgba: &rgba,
                has_alpha: false,
                metadata: &meta,
                animation: None,
            };
            let options = EncodeOptions {
                compression,
                parallelism: Parallelism::WithinImage,
                ..EncodeOptions::default()
            };
            let encoded = registry
                .encode(OutputFormat::Png, &input, &options)
                .expect("png encode");
            let decoded = registry
                .decode(&encoded, None, &DecodeOptions::default())
                .expect("png decode");
            assert!(decoded.rgba == rgba, "{width}x{height} -c {compression}");
        }
    }
}

#[test]
fn damaged_gif_frames_pass_only_the_check_of_the_structure() {
    let registry = CodecRegistry::new();
    let (width, height) = (64, 64);
    let rgba = textured_rgba(width, height);
    let input = EncodeInput {
        width,
        height,
        rgba: &rgba,
        has_alpha: false,
        metadata: &ImageMetadata::default(),
        animation: None,
    };
    let whole = registry
        .encode(OutputFormat::Gif, &input, &EncodeOptions::default())
        .expect("gif encode");
    let options = DecodeOptions::default();
    assert!(registry.probe(&whole, None, &options).is_ok());

    // Ends the data of the frame after its first block.
    let first_block = whole
        .windows(2)
        .rposition(|two| two == [0xFF, two[1]] && two[1] != 0xFF)
        .expect("a full block");
    let mut damaged = whole[..first_block].to_vec();
    damaged.extend_from_slice(&[0x00, 0x3B]);
    let structure = registry
        .probe_structure(&damaged, None, &options)
        .expect("the structure is fine");
    assert_eq!((structure.width, structure.height), (width, height));
    assert!(registry.probe(&damaged, None, &options).is_err());
    assert!(registry.decode(&damaged, None, &options).is_err());
}

#[test]
fn the_head_of_a_jpeg_tells_as_much_as_all_of_it() {
    let registry = CodecRegistry::new();
    let options = DecodeOptions::default();
    let rgba = textured_rgba(400, 300);
    for profile_len in [0, 3000, 200_000] {
        let meta = ImageMetadata {
            exif: Some(sample_exif_with_orientation(6)),
            icc: (profile_len > 0).then(|| vec![7; profile_len]),
            ..ImageMetadata::default()
        };
        let input = EncodeInput {
            width: 400,
            height: 300,
            rgba: &rgba,
            has_alpha: false,
            metadata: &meta,
            animation: None,
        };
        let encode_options = EncodeOptions {
            preserve_metadata: true,
            ..EncodeOptions::default()
        };
        let bytes = registry
            .encode(OutputFormat::Jpeg, &input, &encode_options)
            .expect("jpeg encode");
        let whole = format!(
            "{:?}",
            registry.probe(&bytes, None, &options).expect("probe")
        );
        let mut was_enough = false;
        for len in (0..bytes.len()).step_by(499) {
            match registry.probe_head(&bytes[..len], None, &options) {
                Some(info) => {
                    was_enough = true;
                    assert_eq!(format!("{info:?}"), whole, "{len} of {}", bytes.len());
                }
                None => assert!(!was_enough, "{len} bytes are not enough, but fewer are"),
            }
        }
        assert!(was_enough);
    }
}

#[test]
fn a_buffer_that_does_not_fit_the_image_is_an_error() {
    let registry = CodecRegistry::new();
    let meta = ImageMetadata::default();
    let rgba = textured_rgba(20, 10);
    let mut too_long = rgba.clone();
    too_long.extend_from_slice(&[0; 4]);
    for (width, height, rgba) in [
        (0, 0, &[][..]),
        (0, 10, &[]),
        (20, 0, &[]),
        (20, 10, &rgba[..40]),
        (20, 10, &rgba[..rgba.len() - 1]),
        (20, 10, &too_long),
        (u32::MAX, u32::MAX, &rgba),
    ] {
        for format in [OutputFormat::Png, OutputFormat::Tiff, OutputFormat::Webp] {
            for (compression, palette) in [(9, false), (2, false), (9, true)] {
                let input = EncodeInput {
                    width,
                    height,
                    rgba,
                    has_alpha: true,
                    metadata: &meta,
                    animation: None,
                };
                let options = EncodeOptions {
                    compression,
                    palette,
                    ..EncodeOptions::default()
                };
                let result = registry.encode(format, &input, &options);
                assert!(result.is_err(), "{format} {width}x{height} {}", rgba.len());
            }
        }
    }
}
