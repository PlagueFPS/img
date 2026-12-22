---
"@plaguefps/img": minor
---

Use several CPU cores for single images, not only for batches. Outputs look exactly the same as before, and only PNG files differ in their bytes, by about 0.02% in size.

- Large photos convert to WebP about twice as fast, also with `--sizes`, which now decodes the source once.
- PNG output is up to 6 times as fast, animated GIF about 4 times, and TIFF about 3 to 4 times.
- `img inspect` and `--dry-run` read only the start of JPEG files and check several files at once. Many large JPEGs take a fraction of the time.
- `--move` no longer copies originals when the archive is on the same filesystem. An existing archive file is still never replaced.
