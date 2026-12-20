# @plaguefps/img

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
