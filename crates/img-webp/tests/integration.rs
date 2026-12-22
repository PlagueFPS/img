use std::path::PathBuf;

use img_webp::{
    Compression, DecodedWebpMetadata, Error, WebpInfo, WebpMetadata, decode, encode,
    encode_with_threads, probe,
};

const MAX_PIXELS: u64 = 100_000_000;

fn make_opaque_rgba(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = u8::try_from((x * 255) / width.max(1)).unwrap();
            let g = u8::try_from((y * 255) / height.max(1)).unwrap();
            let b = (((x ^ y) * 3) & 0xff) as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    rgba
}

fn make_alpha_rgba(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = ((x * 7 + y * 3) & 0xff) as u8;
            let g = ((y * 11 + x * 2) & 0xff) as u8;
            let b = (((x + y) * 5) & 0xff) as u8;
            // Mix of transparent, semi-transparent, and opaque pixels.
            let a = match (x + y) % 5 {
                0 => 0,
                1 => 64,
                2 => 160,
                _ => 255,
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    rgba
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
        .sum();
    #[allow(clippy::cast_precision_loss)]
    {
        sum as f64 / a.len() as f64
    }
}

fn parse_riff_chunks(webp: &[u8]) -> Vec<([u8; 4], usize)> {
    assert!(webp.len() >= 12);
    assert_eq!(&webp[0..4], b"RIFF");
    assert_eq!(&webp[8..12], b"WEBP");
    let riff_len = u32::from_le_bytes(webp[4..8].try_into().unwrap()) as usize;
    assert_eq!(riff_len + 8, webp.len());

    let mut chunks = Vec::new();
    let mut offset = 12;
    while offset < webp.len() {
        let tag: [u8; 4] = webp[offset..offset + 4].try_into().unwrap();
        let len = u32::from_le_bytes(webp[offset + 4..offset + 8].try_into().unwrap()) as usize;
        chunks.push((tag, len));
        let padded = len + (len & 1);
        offset += 8 + padded;
    }
    assert_eq!(offset, webp.len());
    chunks
}

fn build_animated_webp(width: u32, height: u32, set_anim_flag: bool) -> Vec<u8> {
    let flags: u8 = if set_anim_flag { 0x02 } else { 0x00 };
    let w = (width - 1).to_le_bytes();
    let h = (height - 1).to_le_bytes();
    let vp8x = [flags, 0, 0, 0, w[0], w[1], w[2], h[0], h[1], h[2]];
    let anim = [0u8; 6]; // background color (4) + loop count (2)

    let riff_len = 4 + (8 + vp8x.len()) + (8 + anim.len());
    let mut out = Vec::with_capacity(8 + riff_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&u32::try_from(riff_len).unwrap().to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8X");
    out.extend_from_slice(&u32::try_from(vp8x.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&vp8x);
    out.extend_from_slice(b"ANIM");
    out.extend_from_slice(&u32::try_from(anim.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&anim);
    out
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[test]
fn lossless_roundtrip_opaque_and_alpha() {
    for (width, height, opaque) in [
        (64, 48, true),
        (63, 47, false),
        (1, 1, true),
        (17, 19, false),
    ] {
        let input = if opaque {
            make_opaque_rgba(width, height)
        } else {
            make_alpha_rgba(width, height)
        };
        let encoded = encode(
            &input,
            width,
            height,
            Compression::Lossless,
            WebpMetadata::default(),
        )
        .expect("lossless encode");
        let decoded = decode(&encoded, MAX_PIXELS).expect("lossless decode");

        assert_eq!(decoded.width, width);
        assert_eq!(decoded.height, height);
        assert_eq!(decoded.has_alpha, !opaque);
        assert_eq!(decoded.metadata, DecodedWebpMetadata::default());

        // Lossless WebP preserves every visible pixel exactly; fully transparent pixels
        // may have their RGB cleared to 0 for better compression.
        for (src, dst) in input
            .as_chunks::<4>()
            .0
            .iter()
            .zip(decoded.rgba.as_chunks::<4>().0.iter())
        {
            assert_eq!(src[3], dst[3], "alpha mismatch");
            if src[3] != 0 {
                assert_eq!(src, dst, "visible pixel mismatch");
            }
        }
    }
}

#[test]
fn lossy_roundtrip_qualities_50_80_95_opaque_and_alpha() {
    let width = 96;
    let height = 72;
    let opaque_input = make_opaque_rgba(width, height);
    let alpha_input = make_alpha_rgba(width, height);

    for quality in [50u8, 80, 95] {
        // Opaque
        let encoded = encode(
            &opaque_input,
            width,
            height,
            Compression::Lossy { quality },
            WebpMetadata::default(),
        )
        .expect("lossy opaque encode");
        let decoded = decode(&encoded, MAX_PIXELS).expect("lossy opaque decode");
        assert_eq!((decoded.width, decoded.height), (width, height));
        assert!(!decoded.has_alpha);
        let diff = mean_abs_diff(&opaque_input, &decoded.rgba);
        assert!(
            diff < 12.0,
            "opaque lossy q={quality} diff too high: {diff}"
        );

        // Transparent (lossy RGB + lossless ALPH)
        let encoded_a = encode(
            &alpha_input,
            width,
            height,
            Compression::Lossy { quality },
            WebpMetadata::default(),
        )
        .expect("lossy alpha encode");
        let decoded_a = decode(&encoded_a, MAX_PIXELS).expect("lossy alpha decode");
        assert_eq!((decoded_a.width, decoded_a.height), (width, height));
        assert!(decoded_a.has_alpha);
        for (src, dst) in alpha_input
            .as_chunks::<4>()
            .0
            .iter()
            .zip(decoded_a.rgba.as_chunks::<4>().0.iter())
        {
            assert_eq!(src[3], dst[3], "lossy alpha channel must remain lossless");
        }
    }
}

#[test]
fn metadata_iccp_exif_xmp_roundtrip_flags_and_canonical_order() {
    // Use odd-length payloads for all three to exercise RIFF even-byte padding.
    let icc = b"ICC_PROFILE_ODD_123"; // 19 bytes
    let exif = b"Exif\0\0II*\0\x08\0\0\0\x01"; // 15 bytes
    let xmp = b"<x:xmpmeta>odd!</x:xmpmeta>"; // 27 bytes
    let meta = WebpMetadata {
        icc: Some(icc),
        exif: Some(exif),
        xmp: Some(xmp),
    };

    for (compression, has_alpha) in [
        (Compression::Lossless, false),
        (Compression::Lossless, true),
        (Compression::Lossy { quality: 80 }, false),
        (Compression::Lossy { quality: 80 }, true),
    ] {
        let (w, h) = (32, 24);
        let rgba = if has_alpha {
            make_alpha_rgba(w, h)
        } else {
            make_opaque_rgba(w, h)
        };
        let encoded = encode(&rgba, w, h, compression, meta).expect("encode with metadata");

        // Verify canonical RIFF chunk order and VP8X flags.
        let chunks = parse_riff_chunks(&encoded);
        let tags: Vec<[u8; 4]> = chunks.iter().map(|&(tag, _)| tag).collect();
        let expected_tags: Vec<[u8; 4]> = match (compression, has_alpha) {
            (Compression::Lossless, _) => {
                vec![*b"VP8X", *b"ICCP", *b"VP8L", *b"EXIF", *b"XMP "]
            }
            (Compression::Lossy { .. }, false) => {
                vec![*b"VP8X", *b"ICCP", *b"VP8 ", *b"EXIF", *b"XMP "]
            }
            (Compression::Lossy { .. }, true) => {
                vec![*b"VP8X", *b"ICCP", *b"ALPH", *b"VP8 ", *b"EXIF", *b"XMP "]
            }
        };
        assert_eq!(tags, expected_tags);

        // VP8X flags byte is at offset 20 (RIFF(12) + VP8X header(8)).
        let expected_flags: u8 = 0x20 | 0x08 | 0x04 | if has_alpha { 0x10 } else { 0x00 };
        assert_eq!(encoded[20], expected_flags);

        // Verify probe() reports all flags accurately.
        let info = probe(&encoded).expect("probe with metadata");
        assert_eq!(
            info,
            WebpInfo {
                width: w,
                height: h,
                has_alpha,
                animated: false,
                has_icc: true,
                has_exif: true,
                has_xmp: true,
            }
        );

        // Verify decode() preserves exact metadata bytes.
        let decoded = decode(&encoded, MAX_PIXELS).expect("decode with metadata");
        assert_eq!(decoded.metadata.icc.as_deref(), Some(icc.as_slice()));
        assert_eq!(decoded.metadata.exif.as_deref(), Some(exif.as_slice()));
        assert_eq!(decoded.metadata.xmp.as_deref(), Some(xmp.as_slice()));
    }

    // Empty metadata slices are normalized away (no VP8X written for simple opaque image).
    let rgba = make_opaque_rgba(16, 16);
    let with_empty = encode(
        &rgba,
        16,
        16,
        Compression::Lossless,
        WebpMetadata {
            icc: Some(&[]),
            exif: Some(&[]),
            xmp: Some(&[]),
        },
    )
    .expect("encode empty metadata");
    let without_meta = encode(
        &rgba,
        16,
        16,
        Compression::Lossless,
        WebpMetadata::default(),
    )
    .expect("encode no metadata");
    assert_eq!(with_empty, without_meta);
}

#[test]
fn animated_webp_rejected_by_decode_and_reported_by_probe() {
    for set_flag in [true, false] {
        let anim = build_animated_webp(320, 240, set_flag);
        let info = probe(&anim).expect("probe animated");
        assert_eq!(info.width, 320);
        assert_eq!(info.height, 240);
        assert!(info.animated);

        assert_eq!(decode(&anim, MAX_PIXELS), Err(Error::AnimatedNotSupported));
    }
}

#[test]
fn probe_handles_simple_extended_and_prefix_buffers() {
    let opaque = make_opaque_rgba(40, 30);
    let alpha = make_alpha_rgba(40, 30);

    let simple_lossy = encode(
        &opaque,
        40,
        30,
        Compression::Lossy { quality: 80 },
        WebpMetadata::default(),
    )
    .unwrap();
    assert_eq!(
        probe(&simple_lossy).unwrap(),
        WebpInfo {
            width: 40,
            height: 30,
            has_alpha: false,
            animated: false,
            has_icc: false,
            has_exif: false,
            has_xmp: false,
        }
    );
    // Header-only 30-byte prefix works without the full payload.
    assert_eq!(
        probe(&simple_lossy[..30]).unwrap(),
        probe(&simple_lossy).unwrap()
    );

    let simple_lossless_alpha = encode(
        &alpha,
        40,
        30,
        Compression::Lossless,
        WebpMetadata::default(),
    )
    .unwrap();
    assert_eq!(
        probe(&simple_lossless_alpha).unwrap(),
        WebpInfo {
            width: 40,
            height: 30,
            has_alpha: true,
            animated: false,
            has_icc: false,
            has_exif: false,
            has_xmp: false,
        }
    );

    let exif_only = encode(
        &opaque,
        40,
        30,
        Compression::Lossy { quality: 80 },
        WebpMetadata {
            exif: Some(b"ExifData"),
            ..WebpMetadata::default()
        },
    )
    .unwrap();
    assert_eq!(
        probe(&exif_only[..30]).unwrap(),
        WebpInfo {
            width: 40,
            height: 30,
            has_alpha: false,
            animated: false,
            has_icc: false,
            has_exif: true,
            has_xmp: false,
        }
    );
}

#[test]
fn max_pixels_rejects_decompression_bombs_before_allocation() {
    // Minimal 30-byte VP8X declaring a 16383x16383 canvas (~268M pixels, >1 GiB RGBA).
    let w = (16383u32 - 1).to_le_bytes();
    let h = (16383u32 - 1).to_le_bytes();
    let vp8x = [0u8, 0, 0, 0, w[0], w[1], w[2], h[0], h[1], h[2]];
    let riff_len: u32 = 4 + 8 + 10;
    let mut bomb = Vec::new();
    bomb.extend_from_slice(b"RIFF");
    bomb.extend_from_slice(&riff_len.to_le_bytes());
    bomb.extend_from_slice(b"WEBP");
    bomb.extend_from_slice(b"VP8X");
    bomb.extend_from_slice(&10u32.to_le_bytes());
    bomb.extend_from_slice(&vp8x);

    assert_eq!(
        decode(&bomb, 1_000_000),
        Err(Error::TooManyPixels {
            width: 16383,
            height: 16383,
            max_pixels: 1_000_000,
        })
    );

    // Exact boundary check on a real image.
    let rgba = make_opaque_rgba(20, 15);
    let webp = encode(
        &rgba,
        20,
        15,
        Compression::Lossless,
        WebpMetadata::default(),
    )
    .unwrap();
    assert_eq!(
        decode(&webp, 299),
        Err(Error::TooManyPixels {
            width: 20,
            height: 15,
            max_pixels: 299,
        })
    );
    assert!(decode(&webp, 300).is_ok());
}

#[test]
fn cross_decode_with_libwebp_synthetic_and_fixtures() {
    // 1. Synthetic opaque + alpha: img-webp -> libwebp AND libwebp -> img-webp.
    for (width, height, has_alpha) in [(80, 60, false), (75, 53, true)] {
        let rgba = if has_alpha {
            make_alpha_rgba(width, height)
        } else {
            make_opaque_rgba(width, height)
        };
        let meta = WebpMetadata {
            icc: Some(b"test-icc"),
            exif: Some(b"test-exif"),
            xmp: Some(b"<xmp/>"),
        };

        for compression in [
            Compression::Lossless,
            Compression::Lossy { quality: 50 },
            Compression::Lossy { quality: 80 },
            Compression::Lossy { quality: 95 },
        ] {
            let encoded = encode(&rgba, width, height, compression, meta).unwrap();
            let our_dec = decode(&encoded, MAX_PIXELS).unwrap();

            let libwebp_dec = webp::Decoder::new(&encoded)
                .decode()
                .expect("libwebp must decode img-webp output");
            assert_eq!(libwebp_dec.width(), width);
            assert_eq!(libwebp_dec.height(), height);

            let libwebp_rgba = libwebp_dec.to_image().to_rgba8().into_raw();
            let diff = mean_abs_diff(&our_dec.rgba, &libwebp_rgba);
            if matches!(compression, Compression::Lossless) {
                assert_eq!(
                    our_dec.rgba, libwebp_rgba,
                    "lossless cross-decode mismatch against libwebp"
                );
            } else {
                // YUV->RGBA rounding can differ by at most ~1 LSB across decoders.
                assert!(
                    diff < 1.0,
                    "lossy cross-decode diff vs libwebp too high: {diff}"
                );
            }
        }

        // Reverse direction: libwebp encode -> img-webp decode.
        let libwebp_lossless = webp::Encoder::from_rgba(&rgba, width, height).encode_lossless();
        let our_from_libwebp_ll = decode(&libwebp_lossless, MAX_PIXELS).unwrap();
        let ref_ll = webp::Decoder::new(&libwebp_lossless)
            .decode()
            .unwrap()
            .to_image()
            .to_rgba8()
            .into_raw();
        assert_eq!(our_from_libwebp_ll.rgba, ref_ll);

        let libwebp_lossy = webp::Encoder::from_rgba(&rgba, width, height).encode(80.0);
        let our_from_libwebp_lossy = decode(&libwebp_lossy, MAX_PIXELS).unwrap();
        let ref_lossy = webp::Decoder::new(&libwebp_lossy)
            .decode()
            .unwrap()
            .to_image()
            .to_rgba8()
            .into_raw();
        let diff = mean_abs_diff(&our_from_libwebp_lossy.rgba, &ref_lossy);
        assert!(
            diff < 1.0,
            "decoding libwebp lossy output diff too high: {diff}"
        );
    }

    // 2. Real fixture PNG with alpha (tests/fixtures/test2.png, 567x324).
    let png_path = fixture_path("test2.png");
    let img = image::open(&png_path)
        .expect("open test2.png fixture")
        .to_rgba8();
    let (w, h) = img.dimensions();
    let raw = img.into_raw();

    for compression in [Compression::Lossless, Compression::Lossy { quality: 80 }] {
        let encoded = encode(&raw, w, h, compression, WebpMetadata::default()).unwrap();
        let ours = decode(&encoded, MAX_PIXELS).unwrap();
        let libwebp_img = webp::Decoder::new(&encoded)
            .decode()
            .expect("libwebp decode test2.png webp")
            .to_image()
            .to_rgba8()
            .into_raw();
        assert_eq!((ours.width, ours.height), (w, h));
        if matches!(compression, Compression::Lossless) {
            assert_eq!(ours.rgba, libwebp_img);
        } else {
            assert!(mean_abs_diff(&ours.rgba, &libwebp_img) < 1.0);
        }
    }
}

#[test]
fn several_threads_make_the_same_file_as_one() {
    let grain = |rgba: Vec<u8>| -> Vec<u8> {
        let grain = |(i, byte): (usize, u8)| match i % 4 {
            3 => byte,
            _ => byte.wrapping_add((i.wrapping_mul(2_654_435_761) >> 13 & 15) as u8),
        };
        rgba.into_iter().enumerate().map(grain).collect()
    };
    for (width, height) in [(1, 1), (16, 700), (17, 33), (601, 733)] {
        for rgba in [make_opaque_rgba, make_alpha_rgba].map(|make| grain(make(width, height))) {
            for quality in [10, 80, 100] {
                let encode = |threads| {
                    encode_with_threads(
                        &rgba,
                        width,
                        height,
                        Compression::Lossy { quality },
                        WebpMetadata::default(),
                        threads,
                    )
                    .unwrap()
                };
                let one = encode(1);
                for threads in [2, 16] {
                    assert!(
                        one == encode(threads),
                        "{width}x{height} q{quality} on {threads} threads"
                    );
                }
            }
        }
    }
}
