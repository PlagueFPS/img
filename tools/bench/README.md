# Image CLI benchmark

Run from the repository root with Node 22.19 or later, installed dependencies and a built CLI. The driver uses TypeScript and Effect's CLI, filesystem, clock and scoped child-process services. A separate image worker prepares the inputs and validates outputs with Sharp. The measuring process does not load Sharp or retain image buffers. Native tools are optional.

Keep a build from before a change, then build the candidate.

```sh
cargo build --release --bin img
cp target/release/img /tmp/img-before
# make the change
cargo build --release --bin img
```

Create a JSON configuration. Relative executable paths resolve from the repository root. Without a `command`, a variant runs the npm launcher, which adds the startup of Node to every sample.

```json
{
  "cases": ["photo", "batch", "png", "inspect"],
  "rounds": 5,
  "variants": [
    { "name": "before", "command": ["/tmp/img-before"] },
    { "name": "after", "command": ["target/release/img"] }
  ]
}
```

```sh
vp run bench /tmp/benchmark-config.json --output /tmp/benchmark-results
```

The output directory must be new. Evidence is retained there.

## Cases

| Case              | Work                                                              |
| ----------------- | ----------------------------------------------------------------- |
| `small`           | One 567x324 PNG to WebP                                           |
| `photo`           | One 10 MP JPEG to WebP                                            |
| `resize`          | The same JPEG to WebP at width 1280                               |
| `batch`           | 12 photo crops and 12 transparent PNGs to WebP, at most 1280 wide |
| `sizes`           | The JPEG to WebP at full size and widths 384, 868 and 1200        |
| `small-sizes`     | The PNG to WebP at full size and widths 128, 256 and 384          |
| `rotated`         | The JPEG with EXIF orientation 6 to WebP                          |
| `png`             | A 1920 wide photo to PNG with the default compression             |
| `png-resize`      | The JPEG to PNG at width 1280                                     |
| `tiff`            | The 1920 wide photo to TIFF                                       |
| `gif`             | A GIF of 12 frames to GIF                                         |
| `inspect`         | `img inspect --json` on 200 JPEGs                                 |
| `dry-run`         | `--dry-run` on the same 200 JPEGs                                 |
| `move`            | 200 small JPEGs to WebP, with `--move`                            |
| `help`, `version` | Startup                                                           |

All inputs are made from two committed fixtures, so this is not a diverse corpus. Only the inputs that the chosen cases need are prepared.

## What is timed

Timing includes subprocess startup, CLI execution, encoding, writes and exit. Native batches include Effect child-process dispatch. Preparation of inputs, output-directory creation and validation are outside timing. `move` gets a fresh copy of its sources for every sample, also outside timing. Outputs are fresh, so skipped destinations cannot produce a fast sample.

The driver rotates variants each round. `summary.json` reports median and full range. `runs.json` retains byte counts, hashes, PSNR and completed output counts. `cpu_seconds` is explicitly `null`: Node and the Effect child-process handle do not expose aggregate child CPU time. Use a separate process profiler for CPU evidence, above all for `batch`, where more threads for each image could cost more than they save.

## What is checked

Each report must have the expected count and zero failures or skips. After timing, every output must fully decode with expected format, dimensions, exact alpha and, against the Sharp reference transform, an RGB PSNR of at least 20 dB. PNG and TIFF without a resize must match every pixel. The threshold detects gross errors; it does not establish equal perceptual quality. The reference transform favors Sharp for resized quality measurements.

All `img` variants must produce identical files for the same case. For PNG, the decoded pixels must be identical, since the compression may differ. `inspect` and `dry-run` must print the same report, and a dry run must not write anything. After `move`, the sources must be gone and the archive must hold the same bytes. Native tools can use different resamplers and are not required to match hashes.

`runs.jsonl` preserves completed samples if a later run fails. Failures abort the comparison and write `failure.txt`; they do not contribute a timing result.

## Variants

A variant can set or remove environment values with `env`, and append CLI arguments with `flags`. A JSON `null` removes an inherited environment value. The driver clears inherited `UV_THREADPOOL_SIZE`, `NODE_COMPILE_CACHE` and `NODE_DISABLE_COMPILE_CACHE` before applying variant settings.

For CLIs that run on Node, compile caching defaults to disabled. Set a variant's `cache` to `cold` for a fresh cache directory every trial or `warm` for a persistent cache. Warm variants prime each case outside reported timings. Priming samples remain in `runs.jsonl` with `prime: true` and are excluded from the summary.

For native comparisons use `kind: "cwebp"` or `kind: "magick"`, an explicit `command`, and a `workers` count. They only run the image cases that write WebP without `--move` or `--dry-run`. Native tools run at quality 80 and effort 4; ImageMagick's OpenMP limit should be set explicitly through `env`. Tune each side before drawing tool-selection conclusions.

The benchmark does not measure physical disk throughput, installation, peak memory, metadata preservation or failure-path performance. Use the CLI verification skill and regression suite for behavior outside these workloads.
