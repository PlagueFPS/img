# Faster single images, inspection and PNG

Before is the build of `0c3bce4`. Times are medians in milliseconds of 5 alternating rounds with the full range, from `tools/bench/cli.ts`. The machine has 16 logical CPUs, and its load was below 1.7 at the start. Outputs go to tmpfs.

| Case          | Before              | After               | Speedup |
| ------------- | ------------------- | ------------------- | ------- |
| `small`       | 11.8 (11.2–14.7)    | 12.2 (11.2–17.7)    | 1.0x    |
| `photo`       | 199.1 (196.4–204.4) | 103.0 (98.6–109.1)  | 1.9x    |
| `resize`      | 85.0 (81.8–87.7)    | 76.2 (73.7–83.8)    | 1.1x    |
| `batch`       | 104.2 (97.3–110.6)  | 91.5 (86.6–101.8)   | 1.1x    |
| `sizes`       | 205.1 (204.3–213.7) | 115.2 (106.3–134.1) | 1.8x    |
| `small-sizes` | 13.3 (11.9–14.1)    | 12.1 (11.1–12.4)    | 1.1x    |
| `rotated`     | 275.2 (267.8–280.2) | 114.6 (112.9–119.5) | 2.4x    |
| `png`         | 911.4 (909.7–959.5) | 148.8 (145.8–152.1) | 6.1x    |
| `png-resize`  | 366.8 (358.7–372.1) | 116.3 (108.4–131.8) | 3.2x    |
| `tiff`        | 199.2 (193.8–203.1) | 74.2 (71.7–75.9)    | 2.7x    |
| `gif`         | 220.5 (218.3–235.5) | 54.1 (53.3–58.4)    | 4.1x    |
| `inspect`     | 43.3 (42.2–51.7)    | 7.4 (7.0–7.8)       | 5.9x    |
| `dry-run`     | 20.1 (16.3–23.4)    | 9.3 (8.9–11.0)      | 2.1x    |
| `move`        | 65.6 (63.2–74.0)    | 66.4 (65.0–68.0)    | 1.0x    |
| `version`     | 4.2 (3.8–4.8)       | 4.5 (4.0–4.9)       | 0.9x    |

`small`, `move`, `version` and, within its range, `batch` did not change. With 200 JPEGs of 10 megapixels instead of 1, `inspect` went from 125 to 4 ms and `--dry-run` from 30 to 6 ms.

## Cost

A batch keeps every thread busy with an image of its own, so images there are still encoded on one thread each. 24 photos of 10 megapixels took 635 ms and 7.0 CPU seconds before, 633 ms and 7.2 after. A single 10 megapixel photo to WebP takes 244 ms of CPU time instead of 210, on at most 6 threads. With 16 threads it was about 5% faster but took about 30% more CPU time, and smaller images got slower, so they get fewer threads.

Peak memory in MiB, before and after: photo 71 and 75, `--sizes` 222 and 115, PNG 93 and 79, batch 754 and 804, animated GIF 37 and 56.

## Outputs

34 inputs of all formats, including damaged ones, went through 31 combinations of options, with the default concurrency, with one thread, and five of them on their own. Files, reports and exit codes were identical to those of the old build. So were those for 4 GIFs with damaged frames in 7 kinds of runs each. PNG files had identical pixels and metadata.

## PNG compression stays at 9

`--compression 6` was a candidate for the default. 105 images from the [QOI benchmark suite](https://qoiformat.org/benchmark/) and the 24 Kodak photos, one at a time:

| Images             |   n | Size at 9, after | Size at 6, after | Before, ms | At 9, ms | At 6, ms |
| ------------------ | --: | ---------------: | ---------------: | ---------: | -------: | -------: |
| Photos             |  38 |           +0.04% |            +0.2% |        159 |       35 |       19 |
| Transparent images |  14 |           +0.09% |            −1.4% |        748 |      147 |       74 |
| Web screenshots    |  13 |           −0.17% |            +6.6% |        698 |      147 |       74 |
| Game screenshots   |  12 |           +0.06% |            +3.2% |        132 |       27 |       12 |
| Icons, 512 px      |  14 |           −0.49% |            +6.2% |         41 |       14 |        7 |
| All 129            | 129 |           +0.02% |            +1.4% |        245 |       53 |       27 |

Sizes are relative to the old build at 9. At level 6 the median image grows by 2.3% and the worst by 41%. Screenshots and icons, which are what PNG is mostly for, grow the most. Level 9 is already 4.7 times as fast as before, so the default stays. `--compression 6` remains available.
