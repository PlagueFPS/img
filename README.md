# @plaguefps/img

A fast, safety-first Rust CLI (`img`) for optimizing, inspecting, and resizing images or directories, and converting them to WebP, AVIF, JPEG, PNG, GIF, or TIFF. Distributed as standalone native binaries and thin platform npm packages.

## Install

```sh
npm install -g @plaguefps/img
# or
pnpm add -g @plaguefps/img
# or
bun add -g @plaguefps/img
```

You can also run it without installing via `npx @plaguefps/img`, `pnpm dlx @plaguefps/img`, or `bunx @plaguefps/img`.

## Usage

Optimize a directory, keeping each image's format and file name:

```sh
img optimize ./assets -o ./optimized
```

Convert and resize a single file (missing output directories are created automatically):

```sh
img optimize ./photo.jpg -o ./optimized --format avif --width 1280
```

Generate responsive width variants alongside the primary output (`input.webp`, `input-384.webp`, `input-868.webp`, `input-1200.webp`):

```sh
img optimize ./input.png -o ./optimized -f webp --sizes 384,868,1200
```

Crop a directory tree into square thumbnails using smart attention cropping:

```sh
img optimize ./assets -o ../thumbnails --recursive --width 400 --height 400 --fit cover --position attention
```

Archive originals after all outputs for a file succeed:

```sh
img optimize ./assets -o ../optimized --move ../originals --recursive
```

Preview planned writes as JSON, inspect image metadata, generate shell completions, or upgrade the binary:

```sh
img optimize ./assets -o ../optimized --recursive --dry-run --summary-json
img inspect ./photo.jpg ./assets --recursive --json
img completions bash
img upgrade
```

## Formats

- **Inputs**: `.jpg`, `.jpeg`, `.png`, `.webp`, `.avif`, `.tif`, `.tiff`, `.gif`, and `.svg` (case-insensitive).
- **Outputs**: `webp`, `avif`, `jpeg`, `png`, `gif`, and `tiff`. Without `--format`, each output keeps the format and extension of its input, going by the file extension. SVG inputs become PNG, since SVG output is not supported.
- **Animation & multipage**: Animated GIF -> GIF preserves all frames, delays, and loop counts (including resized outputs and `--sizes`). Animated GIF to other formats and animated WebP are not supported. Multipage TIFF converts the first page.

## Safety & Automation

- **Non-destructive by default**: Originals stay untouched unless `--move` is passed, and existing outputs are skipped, with the reason shown, unless `--overwrite` is set.
- **Pre-flight checks**: Rejects overlapping source/output/archive trees and filename collisions before writing, ignores symlinks, and stages writes atomically.
- **No accidental upscaling**: Images and `--sizes` variants never enlarge beyond their auto-oriented source dimensions unless `--upscale` is set. If that makes an output smaller than you asked for, the report says so.
- **Structured output**: `--json` emits a per-output array (including byte sizes and savings), `--summary-json` wraps results with aggregate totals (each source counted once, even with `--sizes`), and `--json-schema` prints the schema.
- **Concurrency**: Defaults to 75% of available CPU cores (minimum 1); override with `--concurrency`.

## Performance

`img` is a compiled native Rust binary with ~1.3 ms startup latency. WebP decoding and default `--effort 0..=4` encoding run on an adapted safe-Rust + Google Highway SIMD codec (`img-webp`), falling back to `libwebp` for `--effort 5..=6`, while resizing uses `fast_image_resize` SIMD with premultiplied alpha.

Median wall-clock time comparing `img` (Rust) against the previous Node/Sharp CLI (`WebP q=80, e=4`):

| Workload                               | `img` (Rust) | Node / Sharp | Output bytes (Rust / Node) | Speedup |
| -------------------------------------- | -----------: | -----------: | -------------------------: | ------: |
| `optimize --help`                      |       1.3 ms |      67.5 ms |                      0 / 0 |   52.5x |
| Small PNG (567x324) -> WebP            |       8.8 ms |     145.9 ms |            27,956 / 27,956 |   16.5x |
| Large JPG (2000x1125) -> WebP          |      51.8 ms |     278.5 ms |          208,698 / 208,698 |    5.4x |
| Large JPG -> 1280 WebP                 |      35.2 ms |     213.6 ms |          108,024 / 107,930 |    6.1x |
| Large PNG (2.36 MB) -> WebP            |      66.4 ms |     308.8 ms |          208,698 / 208,698 |    4.7x |
| Photo JPG (2.12 MB, 3872x2592) -> WebP |     207.8 ms |     765.6 ms |          458,824 / 458,824 |    3.7x |

## Common Options

Run `img optimize --help` or `img inspect --help` for the complete list of flags and defaults.

| Flag                                       | Default                     | Description                                                                                              |
| ------------------------------------------ | --------------------------- | -------------------------------------------------------------------------------------------------------- |
| `-s, --source`                             | `.`                         | Source file or directory (repeatable; positional inputs also accepted).                                  |
| `-o, --output`                             | Required                    | Output directory.                                                                                        |
| `-f, --format`                             | Same as input               | Output format: `webp`, `avif`, `jpeg`, `png`, `gif`, `tiff`.                                             |
| `-q, --quality`                            | `80`                        | Quality (`1`–`100`) for WebP, AVIF, JPEG, and TIFF.                                                      |
| `-e, --effort`                             | `4`                         | Encoder effort (`0`–`6`) for WebP and AVIF.                                                              |
| `-w, --width`, `--height`                  | `0`                         | Target dimensions in pixels (`0` leaves unconstrained).                                                  |
| `--sizes`                                  | None                        | Additional widths generated from the original image.                                                     |
| `--fit`, `--position`                      | `inside`, `centre`          | Fit mode (`inside`, `contain`, `cover`, `fill`, `outside`) and anchor (compass, `entropy`, `attention`). |
| `--lossless`, `--palette`, `--progressive` | `false`                     | Lossless WebP/AVIF/TIFF, indexed PNG palette quantization, or progressive JPEG.                          |
| `--metadata`, `--flatten`, `--background`  | `false`, `false`, `#ffffff` | Preserve metadata, flatten alpha, or set padding/flatten background color.                               |
| `--recursive`, `--exclude`                 | `false`, None               | Recurse into subdirectories; exclude source-relative prefixes (repeatable).                              |
| `--move`, `--overwrite`, `--only-smaller`  | None, `false`, `false`      | Archive originals after success, replace existing outputs, or skip larger outputs.                       |
| `--dry-run`, `--json`, `--summary-json`    | `false`                     | Preview without writing, or emit structured JSON reports.                                                |
| `--verbose`                                | `false`                     | Print absolute paths instead of paths relative to the current directory. JSON paths are always absolute. |

## Changelog

See [CHANGELOG.md](CHANGELOG.md).
