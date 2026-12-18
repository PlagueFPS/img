---
"@plaguefps/img": minor
---

Rewrite the `img` CLI in Rust as a standalone native binary distributed via platform npm packages (`optionalDependencies`) and GitHub Releases.

- **Performance**: ~50× faster startup (~1.3 ms vs ~68 ms), 3.7–6.1× faster large JPG/PNG → WebP conversion, and 16.5× faster small-image conversion via Highway-accelerated still WebP (`img-webp`) and `fast_image_resize` SIMD.
- **Agent-friendly UX**: Auto-creates missing `--output` directories without prompting (`-y`/`--yes` kept as a no-op), emits structured `{ "error": "..." }` JSON envelopes on stdout when `--json`/`--summary-json` fails pre-flight, and adds `img inspect`, multiple positional inputs, `--only-smaller`, `--palette` (PNG quantization via `quantette`), `--progressive` (JPEG), `--density` (SVG DPI), and `--json-schema`.
- **Breaking changes**: Drops animated WebP input/output support (animated GIF → GIF remains supported) and removes the interactive missing-directory prompt.
