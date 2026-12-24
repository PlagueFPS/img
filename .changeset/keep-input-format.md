---
"@plaguefps/img": minor
---

**Breaking:** `img optimize` now keeps each image's format and file extension unless you pass `--format`, instead of converting everything to WebP. SVG inputs become PNG, since SVG output is not supported.

To migrate, add `--format webp` wherever you relied on the old default. You need it, or another format, in two more cases:

- Writing next to the originals, as in `img optimize photo.jpg -o .`, because the output would now replace the original.
- `--lossless` with JPEG or GIF inputs, because those formats cannot store arbitrary pixels losslessly.
