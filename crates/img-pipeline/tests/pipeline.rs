use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use img_codecs::png::PngCodec;
use img_codecs::{
    AnimationData, CodecError, CodecRegistry, DecodeOptions, DecodedImage, EncodeInput,
    EncodeOptions, FormatCodec, Frame, ImageMetadata, InputFormat, ProbeInfo,
};
use img_core::{
    FitMode, ImageProcessor, Job, JobError, OptimizeConfig, OutputFormat, Parallelism, Position,
    ResizeSpec,
};
use img_pipeline::{PipelineProcessor, parse_color};
use tempfile::TempDir;

fn repo_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn solid_rgba(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let mut buf = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        buf.extend_from_slice(&color);
    }
    buf
}

fn write_png(
    dir: &Path,
    name: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
    meta: &ImageMetadata,
) -> PathBuf {
    let registry = CodecRegistry::new();
    let bytes = registry
        .encode(
            OutputFormat::Png,
            &EncodeInput {
                width,
                height,
                rgba,
                has_alpha: true,
                metadata: meta,
                animation: None,
            },
            &EncodeOptions {
                preserve_metadata: !meta.is_empty(),
                ..EncodeOptions::default()
            },
        )
        .expect("encode fixture png");
    let path = dir.join(name);
    fs::write(&path, bytes).expect("write fixture png");
    path
}

fn sample_exif_orientation(orientation: u16) -> Vec<u8> {
    let mut exif = Vec::new();
    exif.extend_from_slice(b"II");
    exif.extend_from_slice(&42u16.to_le_bytes());
    exif.extend_from_slice(&8u32.to_le_bytes());
    exif.extend_from_slice(&1u16.to_le_bytes());
    exif.extend_from_slice(&0x0112u16.to_le_bytes());
    exif.extend_from_slice(&3u16.to_le_bytes());
    exif.extend_from_slice(&1u32.to_le_bytes());
    exif.extend_from_slice(&orientation.to_le_bytes());
    exif.extend_from_slice(&0u16.to_le_bytes());
    exif.extend_from_slice(&0u32.to_le_bytes());
    exif
}

#[test]
fn parse_color_handles_hex_named_and_rejects_invalid() {
    assert_eq!(parse_color("#fff").unwrap(), [255, 255, 255, 255]);
    assert_eq!(parse_color("#0f8a").unwrap(), [0, 255, 136, 170]);
    assert_eq!(parse_color("#112233").unwrap(), [0x11, 0x22, 0x33, 255]);
    assert_eq!(parse_color("#11223344").unwrap(), [0x11, 0x22, 0x33, 0x44]);
    assert_eq!(parse_color("white").unwrap(), [255, 255, 255, 255]);
    assert_eq!(parse_color("black").unwrap(), [0, 0, 0, 255]);
    assert_eq!(parse_color("transparent").unwrap(), [0, 0, 0, 0]);
    assert!(parse_color("not-a-color").is_err());
}

#[test]
fn fit_modes_produce_expected_dimensions_and_padding() {
    let dir = TempDir::new().unwrap();
    // 200x100 opaque blue image.
    let rgba = solid_rgba(200, 100, [0, 0, 255, 255]);
    let src = write_png(
        dir.path(),
        "src.png",
        200,
        100,
        &rgba,
        &ImageMetadata::default(),
    );
    let processor = PipelineProcessor::new();

    let cases = [
        (FitMode::Inside, (100, 100), (100, 50)),
        (FitMode::Outside, (100, 100), (200, 100)),
        (FitMode::Fill, (80, 90), (80, 90)),
        (FitMode::Cover, (100, 100), (100, 100)),
        (FitMode::Contain, (100, 100), (100, 100)),
    ];

    for (fit, (tw, th), (exp_w, exp_h)) in cases {
        let mut config = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
        config.format = Some(OutputFormat::Png);
        config.width = tw;
        config.height = th;
        config.fit = fit;
        config.background = "#ff0000".to_owned();

        let job = Job {
            source: src.clone(),
            output: dir.path().join("out/res.png"),
            archive: None,
            format: OutputFormat::Png,
            resize: ResizeSpec::Configured,
        };
        let info = processor.validate_input(&job, &config).unwrap();
        let bytes = processor.encode(&job, &config, &info).unwrap();
        let dec = processor
            .registry()
            .decode(&bytes, None, &DecodeOptions::default())
            .unwrap();
        assert_eq!((dec.width, dec.height), (exp_w, exp_h), "fit {fit:?}");

        if fit == FitMode::Contain {
            // Top-left pixel (0, 0) should be red padding; center (50, 50) should be blue.
            assert_eq!(&dec.rgba[0..4], &[255, 0, 0, 255]);
            let center_idx = ((50 * 100) + 50) * 4;
            assert_eq!(&dec.rgba[center_idx..center_idx + 4], &[0, 0, 255, 255]);
        }
    }
}

#[test]
fn cover_compass_and_smart_crop_select_expected_regions() {
    let dir = TempDir::new().unwrap();
    // 200x100 image: left half solid dark gray, right half bright high-contrast checkerboard.
    let mut rgba = vec![0u8; 200 * 100 * 4];
    for y in 0..100usize {
        for x in 0..200usize {
            let idx = (y * 200 + x) * 4;
            if x < 100 {
                rgba[idx..idx + 4].copy_from_slice(&[40, 40, 40, 255]);
            } else if ((x / 4) + (y / 4)) % 2 == 0 {
                rgba[idx..idx + 4].copy_from_slice(&[240, 140, 80, 255]);
            } else {
                rgba[idx..idx + 4].copy_from_slice(&[20, 200, 240, 255]);
            }
        }
    }
    let src = write_png(
        dir.path(),
        "crop.png",
        200,
        100,
        &rgba,
        &ImageMetadata::default(),
    );
    let processor = PipelineProcessor::new();

    let run_crop = |position: Position| -> Vec<u8> {
        let mut config = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
        config.format = Some(OutputFormat::Png);
        config.width = 100;
        config.height = 100;
        config.fit = FitMode::Cover;
        config.position = position;
        let job = Job {
            source: src.clone(),
            output: dir.path().join("out/crop.png"),
            archive: None,
            format: OutputFormat::Png,
            resize: ResizeSpec::Configured,
        };
        let info = processor.validate_input(&job, &config).unwrap();
        let bytes = processor.encode(&job, &config, &info).unwrap();
        let dec = processor
            .registry()
            .decode(&bytes, None, &DecodeOptions::default())
            .unwrap();
        assert_eq!((dec.width, dec.height), (100, 100));
        dec.rgba
    };

    let west = run_crop(Position::West);
    // West crop is entirely solid dark gray.
    assert_eq!(&west[0..4], &[40, 40, 40, 255]);

    let east = run_crop(Position::East);
    // East crop lands on the bright right half.
    assert_ne!(&east[0..4], &[40, 40, 40, 255]);

    for mode in [Position::Entropy, Position::Attention] {
        let smart = run_crop(mode);
        // Smart crop should pick the textured/colorful right side instead of flat gray!
        let avg_luma: f64 = smart
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| f64::from(px[0]) + f64::from(px[1]) + f64::from(px[2]))
            .sum::<f64>()
            / f64::from(100 * 100 * 3);
        assert!(
            avg_luma > 100.0,
            "{mode:?} should crop onto high-energy right side, got avg_luma={avg_luma}"
        );
    }
}

#[test]
fn flatten_composites_alpha_onto_background() {
    let dir = TempDir::new().unwrap();
    // Semi-transparent black (50% alpha) over white -> medium gray (~128).
    let rgba = solid_rgba(16, 16, [0, 0, 0, 128]);
    let src = write_png(
        dir.path(),
        "alpha.png",
        16,
        16,
        &rgba,
        &ImageMetadata::default(),
    );
    let processor = PipelineProcessor::new();

    let mut config = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
    config.format = Some(OutputFormat::Png);
    config.flatten = true;
    config.background = "#ffffff".to_owned();

    let job = Job {
        source: src,
        output: dir.path().join("out/flat.png"),
        archive: None,
        format: OutputFormat::Png,
        resize: ResizeSpec::Configured,
    };
    let info = processor.validate_input(&job, &config).unwrap();
    let bytes = processor.encode(&job, &config, &info).unwrap();
    let dec = processor
        .registry()
        .decode(&bytes, None, &DecodeOptions::default())
        .unwrap();
    assert!(!dec.has_alpha);
    assert_eq!(dec.rgba[3], 255);
    assert!((125..=130).contains(&dec.rgba[0]));
}

#[test]
fn oversized_variant_error_without_upscale_and_succeeds_with_upscale() {
    let dir = TempDir::new().unwrap();
    let rgba = solid_rgba(64, 48, [10, 20, 30, 255]);
    let src = write_png(
        dir.path(),
        "small.png",
        64,
        48,
        &rgba,
        &ImageMetadata::default(),
    );
    let processor = PipelineProcessor::new();

    let mut config = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
    config.format = Some(OutputFormat::Webp);
    config.upscale = false;

    let job = Job {
        source: src,
        output: dir.path().join("out/small-128.webp"),
        archive: None,
        format: OutputFormat::Webp,
        resize: ResizeSpec::Width { width: 128 },
    };

    let err = processor
        .validate_input(&job, &config)
        .expect_err("must reject oversized variant");
    assert!(matches!(err, JobError::OversizedVariant(_)));

    config.upscale = true;
    let info = processor.validate_input(&job, &config).unwrap();
    let bytes = processor.encode(&job, &config, &info).unwrap();
    let probe = processor
        .registry()
        .probe(&bytes, None, &DecodeOptions::default())
        .unwrap();
    assert_eq!((probe.width, probe.height), (128, 96));
}

#[test]
fn exif_auto_orientation_and_metadata_preservation() {
    let dir = TempDir::new().unwrap();
    // Raw 40x20 image with EXIF orientation 6 (90° CW) -> auto-oriented should be 20x40!
    // Paint top row (y=0) bright red; after 90° CW rotation, top row becomes rightmost column (x=19).
    let mut rgba = solid_rgba(40, 20, [0, 0, 255, 255]);
    for x in 0..40usize {
        let idx = x * 4;
        rgba[idx..idx + 4].copy_from_slice(&[255, 0, 0, 255]);
    }

    let meta = ImageMetadata {
        icc: Some(b"TEST_ICC".to_vec()),
        exif: Some(sample_exif_orientation(6)),
        xmp: Some(b"<x:xmpmeta>ok</x:xmpmeta>".to_vec()),
        orientation: 6,
    };
    let src = write_png(dir.path(), "oriented.png", 40, 20, &rgba, &meta);
    let processor = PipelineProcessor::new();

    // Preserving metadata: pixels rotated to 20x40, metadata kept, EXIF orientation normalized to 1.
    let mut config = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
    config.format = Some(OutputFormat::Png);
    config.metadata = true;
    let job = Job {
        source: src.clone(),
        output: dir.path().join("out/oriented.png"),
        archive: None,
        format: OutputFormat::Png,
        resize: ResizeSpec::Configured,
    };
    let info = processor.validate_input(&job, &config).unwrap();
    assert_eq!((info.width, info.height), (20, 40));
    let bytes = processor.encode(&job, &config, &info).unwrap();
    let probe = processor
        .registry()
        .probe(&bytes, None, &DecodeOptions::default())
        .unwrap();
    assert_eq!((probe.width, probe.height), (20, 40));
    assert!(probe.has_exif);
    assert!(probe.has_icc);
    assert!(probe.has_xmp);
    assert_eq!(probe.orientation, 1);

    let dec = processor
        .registry()
        .decode(&bytes, None, &DecodeOptions::default())
        .unwrap();
    // Top-right pixel (x=19, y=0) should be red after 90° CW rotation.
    let tr_idx = 19 * 4;
    assert_eq!(&dec.rgba[tr_idx..tr_idx + 4], &[255, 0, 0, 255]);

    // Stripping metadata: metadata absent.
    config.metadata = false;
    let stripped = processor.encode(&job, &config, &info).unwrap();
    let stripped_probe = processor
        .registry()
        .probe(&stripped, None, &DecodeOptions::default())
        .unwrap();
    assert!(!stripped_probe.has_exif);
    assert!(!stripped_probe.has_icc);
    assert!(!stripped_probe.has_xmp);
}

#[test]
fn animated_gif_resize_and_format_guard() {
    let dir = TempDir::new().unwrap();
    let registry = CodecRegistry::new();
    let anim = AnimationData {
        frames: vec![
            Frame {
                width: 40,
                height: 20,
                rgba: solid_rgba(40, 20, [255, 0, 0, 255]),
                delay_ms: 80,
            },
            Frame {
                width: 40,
                height: 20,
                rgba: solid_rgba(40, 20, [0, 255, 0, 255]),
                delay_ms: 120,
            },
        ],
        loop_count: 2,
    };
    let gif_bytes = registry
        .encode(
            OutputFormat::Gif,
            &EncodeInput {
                width: 40,
                height: 20,
                rgba: &[],
                has_alpha: false,
                metadata: &ImageMetadata::default(),
                animation: Some(&anim),
            },
            &EncodeOptions::default(),
        )
        .unwrap();
    let src = dir.path().join("anim.gif");
    fs::write(&src, gif_bytes).unwrap();

    let processor = PipelineProcessor::new();

    // Animated GIF -> WebP must be rejected.
    let mut webp_cfg = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
    webp_cfg.format = Some(OutputFormat::Webp);
    let job_webp = Job {
        source: src.clone(),
        output: dir.path().join("out/anim.webp"),
        archive: None,
        format: OutputFormat::Webp,
        resize: ResizeSpec::Configured,
    };
    assert!(processor.validate_input(&job_webp, &webp_cfg).is_err());

    // Animated GIF -> GIF resized to width 20 preserves frames, delays, loop count.
    let mut gif_cfg = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
    gif_cfg.format = Some(OutputFormat::Gif);
    gif_cfg.width = 20;
    let job_gif = Job {
        source: src,
        output: dir.path().join("out/anim.gif"),
        archive: None,
        format: OutputFormat::Gif,
        resize: ResizeSpec::Configured,
    };
    let info = processor.validate_input(&job_gif, &gif_cfg).unwrap();
    assert!(info.animated);
    let out_bytes = processor.encode(&job_gif, &gif_cfg, &info).unwrap();
    let out_probe = registry
        .probe(&out_bytes, None, &DecodeOptions::default())
        .unwrap();
    assert!(out_probe.animated);
    assert_eq!((out_probe.width, out_probe.height), (20, 10));
    assert_eq!(out_probe.frame_count, 2);
    assert_eq!(out_probe.frame_delays_ms, vec![80, 120]);
    assert_eq!(out_probe.loop_count, 2);
}

#[test]
fn inspect_repo_fixtures() {
    let processor = PipelineProcessor::new();

    let jpg_info = processor.inspect(&repo_fixture("test.jpg")).unwrap();
    assert_eq!(jpg_info.format, "jpeg");
    assert!(jpg_info.width > 0 && jpg_info.height > 0);
    assert!(jpg_info.bytes > 0);
    assert!(!jpg_info.has_alpha);
    assert!(!jpg_info.animated);
    assert_eq!(jpg_info.frame_count, 1);

    let png_info = processor.inspect(&repo_fixture("test2.png")).unwrap();
    assert_eq!(png_info.format, "png");
    assert!(png_info.width > 0 && png_info.height > 0);
    assert!(png_info.bytes > 0);
    assert!(!png_info.animated);
    assert_eq!(png_info.frame_count, 1);
}

#[test]
fn notice_explains_only_outputs_limited_by_missing_upscale() {
    let dir = TempDir::new().unwrap();
    let src = write_png(
        dir.path(),
        "small.png",
        80,
        40,
        &solid_rgba(80, 40, [1, 2, 3, 255]),
        &ImageMetadata::default(),
    );

    let notice = |width, height, fit, upscale| {
        let mut config = OptimizeConfig::new(vec![src.clone()], dir.path().join("out"));
        config.width = width;
        config.height = height;
        config.fit = fit;
        config.upscale = upscale;
        let job = Job {
            source: src.clone(),
            output: dir.path().join("out/small.webp"),
            archive: None,
            format: OutputFormat::Webp,
            resize: ResizeSpec::Configured,
        };
        PipelineProcessor::new()
            .validate_input(&job, &config)
            .unwrap()
            .notice
    };

    for (width, height, fit, expected) in [
        (
            200,
            0,
            FitMode::Inside,
            "output is 80x40 because the source is too small for the requested width 200;",
        ),
        (
            0,
            90,
            FitMode::Inside,
            "output is 80x40 because the source is too small for the requested height 90;",
        ),
        (200, 200, FitMode::Inside, "output is 80x40"),
        (200, 20, FitMode::Cover, "output is 80x20"),
        (200, 20, FitMode::Fill, "output is 80x20"),
        (
            200,
            200,
            FitMode::Contain,
            "image stays 80x40 inside the padding",
        ),
    ] {
        let text = notice(width, height, fit, false).unwrap();
        assert!(text.starts_with(expected), "{text}");
        assert_eq!(notice(width, height, fit, true), None);
    }

    assert_eq!(notice(0, 0, FitMode::Inside, false), None);
    assert_eq!(notice(80, 0, FitMode::Inside, false), None);
    assert_eq!(notice(40, 0, FitMode::Inside, false), None);
    assert_eq!(notice(200, 20, FitMode::Inside, false), None);
}

#[test]
fn encoding_all_sizes_at_once_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let (width, height) = (300, 200);
    let mut rgba = solid_rgba(width, height, [10, 20, 30, 255]);
    for (index, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        px[0] = (index % 251) as u8;
        px[1] = (index / 300) as u8;
        px[3] = if index % 300 < 90 { 100 } else { 255 };
    }
    let rotated = ImageMetadata {
        exif: Some(sample_exif_orientation(6)),
        ..ImageMetadata::default()
    };
    let png = write_png(dir.path(), "rotated.png", width, height, &rgba, &rotated);
    let svg = dir.path().join("drawing.svg");
    fs::write(
        &svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><circle cx="150" cy="100" r="90" fill="#c40"/></svg>"##,
    )
    .unwrap();

    let processor = PipelineProcessor::new();
    for source in [png, svg, repo_fixture("test2.png")] {
        for (format, metadata, flatten) in [
            (OutputFormat::Webp, false, false),
            (OutputFormat::Png, true, false),
            (OutputFormat::Jpeg, true, false),
            (OutputFormat::Tiff, false, true),
        ] {
            let mut config = OptimizeConfig::new(vec![source.clone()], dir.path().join("out"));
            config.format = Some(format);
            config.metadata = metadata;
            config.flatten = flatten;
            let mut jobs = Vec::new();
            for resize in [
                ResizeSpec::Configured,
                ResizeSpec::Width { width: 64 },
                ResizeSpec::Width { width: 120 },
            ] {
                jobs.push(Job {
                    source: source.clone(),
                    output: dir.path().join("out/unused"),
                    archive: None,
                    format,
                    resize,
                });
            }
            let infos: Vec<_> = jobs
                .iter()
                .map(|job| processor.validate_input(job, &config).unwrap())
                .collect();
            let pairs: Vec<_> = jobs.iter().zip(&infos).collect();
            let expected: Vec<_> = pairs
                .iter()
                .map(|(job, info)| processor.encode(job, &config, info).unwrap())
                .collect();
            for parallelism in [Parallelism::AcrossImages, Parallelism::WithinImage] {
                let encoded = Mutex::new(vec![Vec::new(); jobs.len()]);
                processor.encode_all(&pairs, &config, parallelism, &|index, result| {
                    encoded.lock().unwrap()[index] = result.unwrap();
                });
                assert!(
                    encoded.into_inner().unwrap() == expected,
                    "{format} from {} {parallelism:?}",
                    source.display()
                );
            }
        }
    }
}

#[test]
fn damaged_frames_are_reported_alike_by_a_dry_run_and_a_real_one() {
    let dir = TempDir::new().unwrap();
    let frame = |seed: u32| Frame {
        width: 64,
        height: 64,
        rgba: (0..64 * 64 * 4_u32)
            .map(|i| {
                if i % 4 == 3 {
                    255
                } else {
                    (i * i % seed) as u8
                }
            })
            .collect(),
        delay_ms: 100,
    };
    let animation = AnimationData {
        frames: vec![frame(199), frame(193)],
        loop_count: 0,
    };
    let encode = |animation| {
        let input = EncodeInput {
            width: 64,
            height: 64,
            rgba: &frame(199).rgba,
            has_alpha: false,
            metadata: &ImageMetadata::default(),
            animation,
        };
        CodecRegistry::new()
            .encode(OutputFormat::Gif, &input, &EncodeOptions::default())
            .unwrap()
    };

    let processor = PipelineProcessor::new();
    for (name, mut gif) in [
        ("still", encode(None)),
        ("moving", encode(Some(&animation))),
    ] {
        // Ends the data of the last frame early, then the file as usual.
        let block = gif
            .windows(2)
            .rposition(|two| two[0] == 0xFF && two[1] != 0xFF)
            .unwrap();
        gif.truncate(block);
        gif.extend_from_slice(&[0x00, 0x3B]);
        let source = dir.path().join(format!("{name}.gif"));
        fs::write(&source, gif).unwrap();
        assert!(processor.inspect(&source).is_err());

        for format in [OutputFormat::Gif, OutputFormat::Webp] {
            for resize in [ResizeSpec::Configured, ResizeSpec::Width { width: 5000 }] {
                let job = Job {
                    source: source.clone(),
                    output: dir.path().join("out/unused"),
                    archive: None,
                    format,
                    resize,
                };
                let mut config = OptimizeConfig::new(vec![source.clone()], dir.path().join("out"));
                config.format = Some(format);
                config.dry_run = true;
                let Err(JobError::Failed(planned)) = processor.validate_input(&job, &config) else {
                    panic!("the dry run accepted {name} as {format}");
                };
                assert!(planned.starts_with("Cannot read "), "{planned}");

                config.dry_run = false;
                let real = processor
                    .validate_input(&job, &config)
                    .and_then(|info| processor.encode(&job, &config, &info));
                let Err(JobError::Failed(real)) = real else {
                    panic!("the real run took {name} as {format} for something else");
                };
                assert_eq!(real, planned);
            }
        }
    }
}

/// Counts how often a source is probed, and changes nothing.
struct CountingCodec {
    codec: Arc<dyn FormatCodec>,
    probes: Arc<AtomicUsize>,
}

impl FormatCodec for CountingCodec {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError> {
        self.probes.fetch_add(1, Ordering::Relaxed);
        self.codec.probe(bytes, options)
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError> {
        self.codec.decode(bytes, options)
    }

    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        self.codec.encode(image, options)
    }
}

#[test]
fn an_oversized_variant_is_probed_only_once() {
    let dir = TempDir::new().unwrap();
    let probes = Arc::new(AtomicUsize::new(0));
    let codec = CountingCodec {
        codec: Arc::new(PngCodec),
        probes: Arc::clone(&probes),
    };
    let registry = CodecRegistry::new().with_codec(InputFormat::Png, Arc::new(codec));
    let processor = PipelineProcessor::with_registry(registry);

    let source = repo_fixture("test2.png");
    let job = Job {
        source: source.clone(),
        output: dir.path().join("unused"),
        archive: None,
        format: OutputFormat::Webp,
        resize: ResizeSpec::Width { width: 5000 },
    };
    let config = OptimizeConfig::new(vec![source], dir.path().join("out"));
    let result = processor.validate_input(&job, &config);
    assert!(matches!(result, Err(JobError::OversizedVariant(_))));
    assert_eq!(probes.load(Ordering::Relaxed), 1);
}
