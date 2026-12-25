# @plaguefps/img

## 0.6.0

### Minor Changes

- 7649a7b: **Breaking:** `img optimize` now keeps each image's format and file extension unless you pass `--format`, instead of converting everything to WebP. SVG inputs become PNG, since SVG output is not supported.

  To migrate, add `--format webp` wherever you relied on the old default. You need it, or another format, in two more cases:

  - Writing next to the originals, as in `img optimize photo.jpg -o .`, because the output would now replace the original.
  - `--lossless` with JPEG or GIF inputs, because those formats cannot store arbitrary pixels losslessly.

## 0.5.1

### Patch Changes

- 23128b2: Point `img upgrade`, download links, and package metadata at the project's new home, `plagueoss/img`. The npm package name is unchanged, and `img upgrade` in earlier versions keeps working through GitHub's redirect.

## 0.5.0

### Minor Changes

- 9705538: Make reports clearer and easier to scan:

  - `img inspect` accepts directories, with `--recursive` for subdirectories.
  - Skipped files say why. JSON results have a `reason` of `output-exists` or `not-smaller`.
  - Totals count each source once, so `--sizes` no longer inflates the input size and savings. This changes `inputBytes`, `savedBytes`, and `reductionPercent` in the `--summary-json` summary.
  - When an image is too small for the requested size and `--upscale` is off, the report says what size you got. JSON results have a `notice`.
  - Paths are relative to the current directory. Use `--verbose` for absolute paths; JSON paths are still absolute.
  - `--dry-run` reports existing outputs as skipped, matching what a real run does, instead of planned.

- a741c59: Use several CPU cores for single images, not only for batches. Outputs look exactly the same as before, and only PNG files differ in their bytes, by about 0.02% in size.

  - Large photos convert to WebP about twice as fast, also with `--sizes`, which now decodes the source once.
  - PNG output is up to 6 times as fast, animated GIF about 4 times, and TIFF almost 3 times.
  - `img inspect` and `--dry-run` read only the start of JPEG files and check several files at once. Many large JPEGs take a fraction of the time.
  - `--move` no longer copies originals when the archive is on the same filesystem. An existing archive file is still never replaced.

## 0.4.1

### Patch Changes

- 5adba58: Fix converted and archived images being readable only by the user who ran `img`. New outputs now follow your umask (usually `644`), `--overwrite` keeps the replaced file's permissions, and `--move` keeps the original's permissions.

## 0.4.0

### Minor Changes

- 593a294: Add `img upgrade` subcommand to check for and install the latest GitHub Release binary with SHA-256 verification and atomic self-replacement (supports `--check`, `--version`, `--force`, `--json`, and `--json-schema`).
- eabd259: Rewrite the `img` CLI in Rust as a standalone native binary distributed via platform npm packages (`optionalDependencies`) and GitHub Releases.

  - **Performance**: ~50× faster startup (~1.3 ms vs ~68 ms), 3.7–6.1× faster large JPG/PNG → WebP conversion, and 16.5× faster small-image conversion via Highway-accelerated still WebP (`img-webp`) and `fast_image_resize` SIMD.
  - **Agent-friendly UX**: Auto-creates missing `--output` directories without prompting (`-y`/`--yes` kept as a no-op), emits structured `{ "error": "..." }` JSON envelopes on stdout when `--json`/`--summary-json` fails pre-flight, and adds `img inspect`, multiple positional inputs, `--only-smaller`, `--palette` (PNG quantization via `quantette`), `--progressive` (JPEG), `--density` (SVG DPI), and `--json-schema`.
  - **Breaking changes**: Drops animated WebP input/output support (animated GIF → GIF remains supported) and removes the interactive missing-directory prompt.

### Patch Changes

- 35f934c: Shorten the README, remove outdated Sharp references, and add the Rust vs Node/Sharp performance benchmark table.
- 7725195: Enforce `block.index < 16` and `start <= samples.len()` FFI bounds in `img-highway`, replace the stale Node CLI verification skill with TLA+ executor-safety and FFI bounds verification skills.

## 0.3.0

### Minor Changes

- cfec724: Allow `--width`, `--height`, or both with `--sizes` to resize the primary output using the configured fit while generating aspect-preserving variants directly from the original image.

### Patch Changes

- 413eddf: Allow `--move` after the primary output and all eligible variants succeed when an oversized variant is rejected without `--upscale`. Keep the rejected result failed and exit with code 1, while every result reports the moved source and its archive destination.

## 0.2.0

### Minor Changes

- ed3efcb: Add `--move <directory>` to archive original images after all their outputs succeed, preserving filenames and relative paths. Dry runs, skips, and failures leave originals in place, and existing archive files are never overwritten.

## 0.1.0

Initial release of the `img` CLI for image conversion, resizing, directory processing,
and structured reports. Supports dry runs and preserves source images.
