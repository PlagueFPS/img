---
"@plaguefps/img": minor
---

Make reports clearer and easier to scan:

- `img inspect` accepts directories, with `--recursive` for subdirectories.
- Skipped files say why. JSON results have a `reason` of `output-exists` or `not-smaller`.
- Totals count each source once, so `--sizes` no longer inflates the input size and savings. This changes `inputBytes`, `savedBytes`, and `reductionPercent` in the `--summary-json` summary.
- When an image is too small for the requested size and `--upscale` is off, the report says what size you got. JSON results have a `notice`.
- Paths are relative to the current directory. Use `--verbose` for absolute paths; JSON paths are still absolute.
- `--dry-run` reports existing outputs as skipped, matching what a real run does, instead of planned.
