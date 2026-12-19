//! Release-mode microbenchmark comparing `img-webp` (Highway SIMD) vs `libwebp` (`webp` crate).
//!
//! Run with:
//! `cargo test --release -p img-webp --test bench -- --ignored --nocapture`

use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use img_webp::{Compression, WebpMetadata, decode, encode};

const TRIALS: usize = 7;
const MAX_PIXELS: u64 = 100_000_000;

struct Stats {
    median: f64,
    min: f64,
    max: f64,
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn summarize(mut samples: Vec<Duration>) -> Stats {
    samples.sort();
    Stats {
        median: samples[samples.len() / 2].as_secs_f64() * 1000.0,
        min: samples[0].as_secs_f64() * 1000.0,
        max: samples[samples.len() - 1].as_secs_f64() * 1000.0,
    }
}

fn run_interleaved<F, G>(mut ours: F, mut reference: G) -> (Stats, Stats)
where
    F: FnMut(),
    G: FnMut(),
{
    let mut our_times = Vec::with_capacity(TRIALS);
    let mut ref_times = Vec::with_capacity(TRIALS);
    for _ in 0..TRIALS {
        let t0 = Instant::now();
        ours();
        our_times.push(t0.elapsed());

        let t1 = Instant::now();
        reference();
        ref_times.push(t1.elapsed());
    }
    (summarize(our_times), summarize(ref_times))
}

fn print_row(label: &str, ours: &Stats, reference: &Stats, sizes: Option<(usize, usize)>) {
    let ratio = reference.median / ours.median;
    match sizes {
        Some((our_bytes, ref_bytes)) => println!(
            "  {label:<24} img-webp {:6.2} ms ({:.2}..{:.2}, {our_bytes} B) | libwebp {:6.2} ms ({:.2}..{:.2}, {ref_bytes} B) | ratio {ratio:.2}x",
            ours.median, ours.min, ours.max, reference.median, reference.min, reference.max,
        ),
        None => println!(
            "  {label:<24} img-webp {:6.2} ms ({:.2}..{:.2}) | libwebp {:6.2} ms ({:.2}..{:.2}) | ratio {ratio:.2}x",
            ours.median, ours.min, ours.max, reference.median, reference.min, reference.max,
        ),
    }
}

fn bench_lossy(rgba: &[u8], width: u32, height: u32, quality: u8) {
    let img_lossy = encode(
        rgba,
        width,
        height,
        Compression::Lossy { quality },
        WebpMetadata::default(),
    )
    .expect("img-webp lossy warmup");
    let lib_lossy = webp::Encoder::from_rgba(rgba, width, height)
        .encode(f32::from(quality))
        .to_vec();
    assert_eq!(decode(&img_lossy, MAX_PIXELS).unwrap().width, width);
    assert_eq!(
        webp::Decoder::new(&lib_lossy).decode().unwrap().width(),
        width
    );

    let (ours, reference) = run_interleaved(
        || {
            let out = encode(
                black_box(rgba),
                width,
                height,
                Compression::Lossy { quality },
                WebpMetadata::default(),
            )
            .unwrap();
            assert_eq!(black_box(out.len()), img_lossy.len());
        },
        || {
            let out =
                webp::Encoder::from_rgba(black_box(rgba), width, height).encode(f32::from(quality));
            assert_eq!(black_box(out.len()), lib_lossy.len());
        },
    );
    print_row(
        &format!("Lossy encode (q={quality}):"),
        &ours,
        &reference,
        Some((img_lossy.len(), lib_lossy.len())),
    );

    let (ours, reference) = run_interleaved(
        || {
            let dec = decode(black_box(&img_lossy), MAX_PIXELS).unwrap();
            assert_eq!(black_box(dec.rgba.len()), rgba.len());
        },
        || {
            let dec = webp::Decoder::new(black_box(&img_lossy)).decode().unwrap();
            assert_eq!(black_box(dec.width()), width);
        },
    );
    print_row(
        &format!("Lossy decode (q={quality}):"),
        &ours,
        &reference,
        None,
    );
}

fn bench_lossless(rgba: &[u8], width: u32, height: u32) {
    let img_lossless = encode(
        rgba,
        width,
        height,
        Compression::Lossless,
        WebpMetadata::default(),
    )
    .expect("img-webp lossless warmup");
    let lib_lossless = webp::Encoder::from_rgba(rgba, width, height)
        .encode_lossless()
        .to_vec();
    assert_eq!(decode(&img_lossless, MAX_PIXELS).unwrap().width, width);
    assert_eq!(
        webp::Decoder::new(&lib_lossless).decode().unwrap().width(),
        width
    );

    let (ours, reference) = run_interleaved(
        || {
            let out = encode(
                black_box(rgba),
                width,
                height,
                Compression::Lossless,
                WebpMetadata::default(),
            )
            .unwrap();
            assert_eq!(black_box(out.len()), img_lossless.len());
        },
        || {
            let out = webp::Encoder::from_rgba(black_box(rgba), width, height).encode_lossless();
            assert_eq!(black_box(out.len()), lib_lossless.len());
        },
    );
    print_row(
        "Lossless encode:",
        &ours,
        &reference,
        Some((img_lossless.len(), lib_lossless.len())),
    );

    let (ours, reference) = run_interleaved(
        || {
            let dec = decode(black_box(&img_lossless), MAX_PIXELS).unwrap();
            assert_eq!(black_box(dec.rgba.len()), rgba.len());
        },
        || {
            let dec = webp::Decoder::new(black_box(&img_lossless))
                .decode()
                .unwrap();
            assert_eq!(black_box(dec.width()), width);
        },
    );
    print_row("Lossless decode:", &ours, &reference, None);
}

fn bench_workload(name: &str, rgba: &[u8], width: u32, height: u32, quality: u8) {
    println!("\n=== {name} ({width}x{height}, quality={quality}, {TRIALS} interleaved trials) ===");
    bench_lossy(rgba, width, height, quality);
    bench_lossless(rgba, width, height);
}

#[test]
#[ignore = "release-mode benchmark; run with cargo test --release -p img-webp --test bench -- --ignored --nocapture"]
fn benchmark_img_webp_vs_libwebp() {
    // 1. 1280x854 real photo resized from tests/fixtures/test.jpg
    let jpg = image::open(fixture_path("test.jpg")).expect("open test.jpg");
    let photo_1280 = jpg
        .resize_exact(1280, 854, image::imageops::FilterType::Triangle)
        .to_rgba8();
    bench_workload("test.jpg resized", photo_1280.as_raw(), 1280, 854, 80);

    // 2. 567x324 real alpha PNG (tests/fixtures/test2.png)
    let png = image::open(fixture_path("test2.png"))
        .expect("open test2.png")
        .to_rgba8();
    let (pw, ph) = png.dimensions();
    bench_workload("test2.png alpha", png.as_raw(), pw, ph, 80);

    // 3. Full-resolution 3872x2592 real DSLR photo (tests/fixtures/test.jpg)
    let full = jpg.to_rgba8();
    let (fw, fh) = full.dimensions();
    bench_workload("test.jpg full 10MP", full.as_raw(), fw, fh, 80);
}
