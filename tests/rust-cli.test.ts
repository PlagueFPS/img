import { Array as Arr, Effect, Match, Schema, String as Str } from "effect";
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import sharp from "sharp";
import { afterAll, expect, test } from "vite-plus/test";

const bin = resolve("target/release/img");

const root = mkdtempSync(join(tmpdir(), "img-rust-cli-test-"));

const source = join(root, "input");

mkdirSync(join(source, "nested"), { recursive: true });

copyFileSync(resolve("tests/fixtures/test.jpg"), join(source, "photo.jpg"));

copyFileSync(resolve("tests/fixtures/test2.png"), join(source, "nested", "second.png"));

afterAll(() => rmSync(root, { recursive: true, force: true }));

const execImg = (args: ReadonlyArray<string>, cwd = root) =>
  spawnSync(bin, args, {
    cwd,
    encoding: "utf8",
    input: "",
    timeout: 30000,
  });

const run = (output: string, extra: ReadonlyArray<string> = [], input = source) =>
  execImg(["optimize", "--source", input, "--output", output, "--json", ...extra]);

const MetricsSchema = Schema.Struct({
  inputBytes: Schema.Finite,
  outputBytes: Schema.Finite,
  savedBytes: Schema.Finite,
  reductionPercent: Schema.Finite,
});

const RelocationMovedSchema = Schema.Struct({
  status: Schema.Literal("moved"),
  destination: Schema.String,
});

const JobRowSchema = Schema.Struct({
  source: Schema.String,
  output: Schema.String,
  status: Schema.String,
  archive: Schema.optional(Schema.String),
  relocation: Schema.optional(
    Schema.Union([
      RelocationMovedSchema,
      Schema.Struct({
        status: Schema.Literal("failed"),
        destination: Schema.String,
        error: Schema.String,
      }),
    ]),
  ),
  bytes: Schema.optional(Schema.Finite),
  inputBytes: Schema.optional(Schema.Finite),
  outputBytes: Schema.optional(Schema.Finite),
  savedBytes: Schema.optional(Schema.Finite),
  reductionPercent: Schema.optional(Schema.Finite),
  error: Schema.optional(Schema.String),
});

const CompletedReportSchema = Schema.Struct({
  ...MetricsSchema.fields,
  source: Schema.String,
  output: Schema.String,
  bytes: Schema.Finite,
  status: Schema.Literal("optimized"),
});

const SummaryEnvelopeSchema = Schema.fromJsonString(
  Schema.Struct({
    results: Schema.Array(JobRowSchema),
    summary: Schema.Struct({
      ...MetricsSchema.fields,
      optimized: Schema.Finite,
      skipped: Schema.Finite,
      planned: Schema.Finite,
      failed: Schema.Finite,
    }),
  }),
);

const ErrorEnvelopeSchema = Schema.fromJsonString(
  Schema.Struct({
    error: Schema.String,
  }),
);

const InspectItemSchema = Schema.Struct({
  path: Schema.String,
  format: Schema.String,
  width: Schema.Finite,
  height: Schema.Finite,
  bytes: Schema.Finite,
  hasAlpha: Schema.Boolean,
  orientation: Schema.Finite,
  animated: Schema.Boolean,
  frameCount: Schema.Finite,
  hasExif: Schema.Boolean,
  hasIcc: Schema.Boolean,
  hasXmp: Schema.Boolean,
});

const JsonSchemaDoc = Schema.fromJsonString(
  Schema.Struct({
    title: Schema.String,
    type: Schema.String,
    properties: Schema.Record(Schema.String, Schema.Struct({})),
  }),
);

const decodeRows = (text: string) =>
  Effect.runSync(Schema.decodeEffect(Schema.fromJsonString(Schema.Array(JobRowSchema)))(text));

const decodeCompleted = (text: string) =>
  Effect.runSync(
    Schema.decodeEffect(Schema.fromJsonString(Schema.Array(CompletedReportSchema)))(text),
  );

const decodeSummary = (text: string) =>
  Effect.runSync(Schema.decodeEffect(SummaryEnvelopeSchema)(text));

const decodeError = (text: string) =>
  Effect.runSync(Schema.decodeEffect(ErrorEnvelopeSchema)(text));

const decodeInspect = (text: string) =>
  Effect.runSync(Schema.decodeEffect(Schema.fromJsonString(Schema.Array(InspectItemSchema)))(text));

const expectMetrics = (
  metrics: typeof MetricsSchema.Type,
  inputBytes: number,
  outputBytes: number,
) => {
  expect(metrics.inputBytes).toBe(inputBytes);
  expect(metrics.outputBytes).toBe(outputBytes);
  expect(metrics.savedBytes).toBe(inputBytes - outputBytes);
  expect(metrics.reductionPercent).toBeCloseTo(
    inputBytes === 0 ? 0 : ((inputBytes - outputBytes) / inputBytes) * 100,
  );
};

const animationPixels = Buffer.concat([
  Buffer.alloc(40 * 10 * 3, Buffer.from([255, 0, 0])),
  Buffer.alloc(40 * 10 * 3, Buffer.from([0, 0, 255])),
]);

const createAnimatedGif = (file: string, delay: [number, number] = [120, 340], loop = 3) =>
  sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
    .gif({ delay, loop })
    .toFile(file);

const injectGifXmpOrientation = (gifBytes: Buffer, orientation: number): Buffer => {
  const xmp = Buffer.from(
    `<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="${orientation}"/></rdf:RDF></x:xmpmeta><?xpacket end="w"?>`,
  );

  const magic = Buffer.alloc(258);
  magic[0] = 0x01;

  for (let i = 0; i < 256; i++) magic[1 + i] = 255 - i;
  magic[257] = 0x00;

  const header = Buffer.concat([Buffer.from([0x21, 0xff, 0x0b]), Buffer.from("XMP DataXMP")]);

  return Buffer.concat([
    gifBytes.subarray(0, gifBytes.length - 1),
    header,
    xmp,
    magic,
    Buffer.from([0x3b]),
  ]);
};

// ---------------------------------------------------------------------------
// 1. Format roundtrips
// ---------------------------------------------------------------------------

test.each(["webp", "avif", "jpeg", "png"] as const)(
  "encodes %s preserving directory structure, stripping metadata, and skipping on re-run",
  (format) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const output = join(root, `fmt-${format}`);
        const result = run(output, ["--format", format, "--width", "16", "--recursive"]);

        expect(result.status).toBe(0);
        expect(result.stderr).toBe("");
        expect(result.stdout).not.toContain('"archive"');
        expect(result.stdout).not.toContain('"relocation"');

        const rows = decodeRows(result.stdout);

        expect(rows).toHaveLength(2);
        expect(Arr.map(rows, (row) => row.status)).toEqual(["optimized", "optimized"]);
        expect(existsSync(join(output, `photo.${format}`))).toBe(true);
        expect(existsSync(join(output, "nested", `second.${format}`))).toBe(true);

        const rerun = run(output, ["--format", format, "--recursive"]);

        expect(rerun.status).toBe(0);
        expect(Arr.map(decodeRows(rerun.stdout), (row) => row.status)).toEqual([
          "skipped",
          "skipped",
        ]);

        const metadata = yield* Effect.promise(() =>
          sharp(join(output, `photo.${format}`)).metadata(),
        );

        expect(metadata.width).toBe(16);
        expect(metadata.format).toBe(format === "avif" ? "heif" : format);
        expect(metadata.exif).toBeUndefined();
        expect(metadata.xmp).toBeUndefined();
      }),
    ),
);

test("webp effort 4 (Highway) and effort 6 (libwebp) both produce valid outputs and quality changes encoding", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const file = join(source, "photo.jpg");
      const e4 = join(root, "webp-effort-4");
      const e6 = join(root, "webp-effort-6");
      const lowQ = join(root, "webp-quality-20");

      expect(run(e4, ["--width", "64", "--quality", "80", "--effort", "4"], file).status).toBe(0);
      expect(run(e6, ["--width", "64", "--quality", "80", "--effort", "6"], file).status).toBe(0);
      expect(run(lowQ, ["--width", "64", "--quality", "20", "--effort", "0"], file).status).toBe(0);

      for (const dir of [e4, e6, lowQ]) {
        const meta = yield* Effect.promise(() => sharp(join(dir, "photo.webp")).metadata());

        expect(meta.format).toBe("webp");
        expect(meta.width).toBe(64);
      }

      const bytesE4 = readFileSync(join(e4, "photo.webp"));
      const bytesE6 = readFileSync(join(e6, "photo.webp"));
      const bytesLowQ = readFileSync(join(lowQ, "photo.webp"));

      expect(bytesE4).not.toEqual(bytesE6);
      expect(bytesLowQ).not.toEqual(bytesE4);
      expect(bytesLowQ.length).toBeLessThan(bytesE4.length);

      expect(run(join(root, "webp-effort-7"), ["--effort", "7"], file).status).not.toBe(0);
    }),
  ));

test("jpeg supports normal and --progressive encoding and rejects --lossless", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const file = join(source, "photo.jpg");
      const normalOut = join(root, "jpeg-normal");
      const progOut = join(root, "jpeg-progressive");

      expect(run(normalOut, ["--format", "jpeg", "--width", "64"], file).status).toBe(0);
      expect(
        run(progOut, ["--format", "jpeg", "--width", "64", "--progressive"], file).status,
      ).toBe(0);

      const normalMeta = yield* Effect.promise(() =>
        sharp(join(normalOut, "photo.jpeg")).metadata(),
      );

      const progMeta = yield* Effect.promise(() => sharp(join(progOut, "photo.jpeg")).metadata());

      expect(normalMeta.format).toBe("jpeg");
      expect(normalMeta.width).toBe(64);
      expect(normalMeta.isProgressive).toBe(false);
      expect(progMeta.format).toBe("jpeg");
      expect(progMeta.width).toBe(64);
      expect(progMeta.isProgressive).toBe(true);

      const rejected = join(root, "jpeg-lossless");
      const res = run(rejected, ["--format", "jpeg", "--lossless"], file);

      expect(res.status).toBe(1);
      expect(decodeError(res.stdout).error).toContain("does not support lossless");
      expect(existsSync(rejected)).toBe(false);
    }),
  ));

test.each([
  { format: "png", extra: [] },
  { format: "webp", extra: ["--effort", "0"] },
  { format: "webp", extra: ["--effort", "4"] },
  { format: "webp", extra: ["--effort", "6"] },
  { format: "avif", extra: ["--effort", "0"] },
  { format: "tiff", extra: [] },
] as const)("$format lossless ($extra) preserves exact decoded pixels", ({ format, extra }) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const pixels = Buffer.alloc(32 * 32 * 3);

      for (let index = 0; index < pixels.length; index++) {
        pixels[index] = (index * 37 + Math.floor(index / 3)) % 256;
      }

      const tag = `${format}-${Arr.join(extra, "")}`;
      const file = join(root, `lossless-${tag}.png`);

      yield* Effect.promise(() =>
        sharp(pixels, { raw: { width: 32, height: 32, channels: 3 } })
          .png()
          .toFile(file),
      );

      const output = join(root, `lossless-out-${tag}`);
      const res = run(output, ["--format", format, "--lossless", ...extra], file);

      expect(res.status, res.stdout + res.stderr).toBe(0);

      const decoded = yield* Effect.promise(() =>
        sharp(join(output, `lossless-${tag}.${format}`))
          .raw()
          .toBuffer(),
      );

      expect(decoded).toEqual(pixels);
    }),
  ),
);

test("png --palette produces indexed PNG preserving opaque and alpha regions", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const rgba = Buffer.alloc(32 * 32 * 4);

      for (let y = 0; y < 32; y++) {
        for (let x = 0; x < 32; x++) {
          const idx = (y * 32 + x) * 4;

          if (x < 10) {
            rgba[idx] = 0;
            rgba[idx + 1] = 0;
            rgba[idx + 2] = 0;
            rgba[idx + 3] = 0;
          } else if (x < 20) {
            rgba[idx] = 255;
            rgba[idx + 1] = 0;
            rgba[idx + 2] = 0;
            rgba[idx + 3] = 128;
          } else {
            rgba[idx] = 0;
            rgba[idx + 1] = 0;
            rgba[idx + 2] = 255;
            rgba[idx + 3] = 255;
          }
        }
      }

      const alphaSrc = join(root, "palette-alpha.png");

      yield* Effect.promise(() =>
        sharp(rgba, { raw: { width: 32, height: 32, channels: 4 } })
          .png()
          .toFile(alphaSrc),
      );

      const alphaOut = join(root, "palette-alpha-out");

      expect(run(alphaOut, ["--format", "png", "--palette"], alphaSrc).status).toBe(0);

      const outFile = join(alphaOut, "palette-alpha.png");
      const rawBytes = readFileSync(outFile);

      // PNG IHDR color type byte at offset 25: 3 = Indexed-color
      expect(rawBytes[25]).toBe(3);
      expect(rawBytes.includes(Buffer.from("PLTE"))).toBe(true);
      expect(rawBytes.includes(Buffer.from("tRNS"))).toBe(true);

      const decoded = yield* Effect.promise(() => sharp(outFile).ensureAlpha().raw().toBuffer());

      // Transparent region
      expect(decoded[3]).toBe(0);
      // Semi-transparent red region
      expect(decoded[15 * 4]).toBeGreaterThan(240);
      expect(decoded[15 * 4 + 3]).toBeGreaterThan(115);
      expect(decoded[15 * 4 + 3]).toBeLessThan(140);
      // Opaque blue region
      expect(decoded[25 * 4 + 2]).toBeGreaterThan(240);
      expect(decoded[25 * 4 + 3]).toBe(255);

      // Opaque photo fixture also encodes smaller indexed PNG
      const photoSrc = join(source, "nested", "second.png");
      const photoOut = join(root, "palette-photo-out");

      expect(run(photoOut, ["--format", "png", "--palette"], photoSrc).status).toBe(0);
      const photoBytes = readFileSync(join(photoOut, "second.png"));

      expect(photoBytes[25]).toBe(3);
      expect(photoBytes.length).toBeLessThan(statSync(photoSrc).size);
    }),
  ));

test.each(["gif", "tiff"] as const)("%s still output roundtrips through the CLI", (format) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const output = join(root, `roundtrip-src-${format}`);
      const original = readFileSync(join(source, "photo.jpg"));
      const result = run(output, ["--format", format, "--width", "16"]);

      expect(result.status, result.stdout + result.stderr).toBe(0);
      const file = join(output, `photo.${format}`);

      const decoded = yield* Effect.promise(() =>
        sharp(file).raw().toBuffer({ resolveWithObject: true }),
      );

      expect(decoded.info.width).toBe(16);

      const roundtrip = join(root, `roundtrip-dst-${format}`);

      expect(run(roundtrip, ["--format", "png"], file).status).toBe(0);

      const pixels = yield* Effect.promise(() =>
        sharp(join(roundtrip, "photo.png")).raw().toBuffer(),
      );

      expect(pixels).toEqual(decoded.data);
      expect(readFileSync(join(source, "photo.jpg"))).toEqual(original);
    }),
  ),
);

test("gif rejects --lossless before writes", () => {
  const rejected = join(root, "gif-lossless");
  const result = run(rejected, ["--format", "gif", "--lossless"]);

  expect(result.status).toBe(1);
  expect(decodeError(result.stdout).error).toContain("does not support lossless");
  expect(existsSync(rejected)).toBe(false);
});

test.each([0, 1, 3])("animated GIF resize preserves frames, delays, and loop=%i", (loop) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const pixels = Buffer.alloc(16 * 32 * 3);

      for (let index = 0; index < 16 * 16; index++) {
        pixels[index * 3] = 255;
        pixels[16 * 16 * 3 + index * 3 + 2] = 255;
      }

      const file = join(root, `anim-loop-${loop}.gif`);

      yield* Effect.promise(() =>
        sharp(pixels, { raw: { width: 16, height: 32, channels: 3, pageHeight: 16 } })
          .gif({ delay: [100, 200], loop })
          .toFile(file),
      );

      const original = readFileSync(file);
      const output = join(root, `anim-loop-${loop}-out`);
      const res = run(output, ["--format", "gif", "--width", "8"], file);

      expect(res.status, res.stdout + res.stderr).toBe(0);
      const destination = join(output, `anim-loop-${loop}.gif`);

      const metadata = yield* Effect.promise(() =>
        sharp(destination, { animated: true }).metadata(),
      );

      expect(metadata.pages).toBe(2);
      expect(metadata.pageHeight).toBe(8);
      expect(metadata.width).toBe(8);
      expect(metadata.delay).toEqual([100, 200]);
      expect(metadata.loop).toBe(loop);

      const decoded = yield* Effect.promise(() =>
        sharp(destination, { animated: true }).removeAlpha().raw().toBuffer(),
      );

      expect([...decoded.subarray((4 * 8 + 4) * 3, (4 * 8 + 4) * 3 + 3)]).toEqual([255, 0, 0]);
      expect([...decoded.subarray((8 * 8 + 4 * 8 + 4) * 3, (8 * 8 + 4 * 8 + 4) * 3 + 3)]).toEqual([
        0, 0, 255,
      ]);
      expect(readFileSync(file)).toEqual(original);
    }),
  ),
);

test.each([
  { extra: [] },
  { extra: ["--width", "4", "--height", "1", "--fit", "fill"] },
  { extra: ["--sizes", "4,8"] },
])("animated GIF frames match independent still transforms for %j", ({ extra }) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const input = join(root, `gif-indep-${extra.length}.gif`);

      yield* Effect.promise(() => createAnimatedGif(input, [10, 65530], 3));
      const original = readFileSync(input);
      const output = `${input}-out`;

      expect(run(output, ["--format", "gif", ...extra], input).status).toBe(0);
      const stem = `gif-indep-${extra.length}`;
      const variants = extra[0] === "--sizes" ? ["", "-4", "-8"] : [""];

      for (const suffix of variants) {
        const file = join(output, `${stem}${suffix}.gif`);
        const metadata = yield* Effect.promise(() => sharp(file, { animated: true }).metadata());

        expect(metadata.pages).toBe(2);
        expect(metadata.delay).toEqual([10, 65530]);
        expect(metadata.loop).toBe(3);

        for (let page = 0; page < 2; page++) {
          const still = join(root, `gif-still-${extra.length}-${page}.png`);

          yield* Effect.promise(() => sharp(input, { page, pages: 1 }).png().toFile(still));
          const stillOutput = `${still}-out`;

          expect(run(stillOutput, ["--format", "gif", ...extra], still).status).toBe(0);

          const expected = yield* Effect.promise(() =>
            sharp(join(stillOutput, `gif-still-${extra.length}-${page}${suffix}.gif`))
              .ensureAlpha()
              .raw()
              .toBuffer(),
          );

          const actual = yield* Effect.promise(() =>
            sharp(file, { page, pages: 1 }).ensureAlpha().raw().toBuffer(),
          );

          expect(actual).toEqual(expected);
        }
      }

      expect(readFileSync(input)).toEqual(original);
    }),
  ),
);

test("animated GIF rejects invalid 0ms delay and unrepresentable 65536 loop count before writes", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const baseBytes = yield* Effect.promise(() =>
        sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
          .gif({ delay: [120, 340], loop: 3 })
          .toBuffer(),
      );

      // 1) Invalid 0ms delay in first Graphic Control Extension
      const zeroDelayBytes = Buffer.from(baseBytes);
      const gceOffset = zeroDelayBytes.indexOf(Buffer.from([0x21, 0xf9, 0x04]));

      expect(gceOffset).toBeGreaterThan(0);
      zeroDelayBytes.writeUInt16LE(0, gceOffset + 4);
      const zeroDelayFile = join(root, "gif-zero-delay.gif");
      writeFileSync(zeroDelayFile, zeroDelayBytes);

      const delayOut = join(root, "gif-zero-delay-out");

      for (const extra of [[], ["--dry-run"], ["--sizes", "4"]]) {
        const res = run(delayOut, ["--format", "gif", ...extra], zeroDelayFile);

        expect(res.status).toBe(1);
        expect(res.stdout).toContain("Cannot preserve animation delays");
        expect(existsSync(delayOut)).toBe(false);
      }

      mkdirSync(delayOut);
      const existingDelay = join(delayOut, "gif-zero-delay.gif");
      writeFileSync(existingDelay, "keep");

      expect(run(delayOut, ["--format", "gif", "--overwrite"], zeroDelayFile).status).toBe(1);
      expect(readFileSync(existingDelay, "utf8")).toBe("keep");
      expect(readFileSync(zeroDelayFile)).toEqual(zeroDelayBytes);

      // 2) Unrepresentable loop count (NETSCAPE2.0 = 65535 -> 65536 plays)
      const badLoopBytes = Buffer.from(baseBytes);
      const netscapeOffset = badLoopBytes.indexOf(Buffer.from("NETSCAPE2.0"));

      expect(netscapeOffset).toBeGreaterThan(0);
      badLoopBytes.writeUInt16LE(65535, netscapeOffset + 13);
      const badLoopFile = join(root, "gif-bad-loop.gif");
      writeFileSync(badLoopFile, badLoopBytes);

      const loopMeta = yield* Effect.promise(() => sharp(badLoopFile).metadata());

      expect(loopMeta.loop).toBe(65536);

      const loopOut = join(root, "gif-bad-loop-out");

      for (const extra of [[], ["--dry-run"]]) {
        const res = run(loopOut, ["--format", "gif", ...extra], badLoopFile);

        expect(res.status).toBe(1);
        expect(res.stdout).toContain("Cannot preserve animation loop count");
        expect(existsSync(loopOut)).toBe(false);
      }

      expect(readFileSync(badLoopFile)).toEqual(badLoopBytes);
    }),
  ));

test.each(["webp", "avif", "jpeg", "png", "tiff"] as const)(
  "rejects animated GIF to %s without replacing files",
  (format) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const input = join(root, `anim-reject-${format}.gif`);

        yield* Effect.promise(() => createAnimatedGif(input));
        const original = readFileSync(input);
        const output = join(root, `anim-reject-${format}-out`);

        for (const extra of [[], ["--dry-run"], ["--sizes", "20"]]) {
          const result = run(output, ["--format", format, ...extra], input);

          expect(result.status).toBe(1);
          expect(result.stdout).toContain("Cannot convert animated input");
          expect(existsSync(output)).toBe(false);
        }

        mkdirSync(output);
        const destination = join(output, `anim-reject-${format}.${format}`);
        writeFileSync(destination, "keep existing output");

        expect(run(output, ["--format", format, "--overwrite"], input).status).toBe(1);
        expect(readFileSync(destination, "utf8")).toBe("keep existing output");
        expect(readFileSync(input)).toEqual(original);
      }),
    ),
);

test.each(["png", "tiff", "gif"] as const)(
  "multipage TIFF keeps first-page behavior for %s without becoming an animation",
  (format) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const input = join(root, `multipage-${format}.tiff`);

        yield* Effect.promise(() =>
          sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
            .tiff()
            .toFile(input),
        );

        const inputMetadata = yield* Effect.promise(() => sharp(input).metadata());

        expect(inputMetadata.pages).toBe(2);
        const output = join(root, `multipage-out-${format}`);

        expect(run(output, ["--format", format], input).status).toBe(0);

        const metadata = yield* Effect.promise(() =>
          sharp(join(output, `multipage-${format}.${format}`)).metadata(),
        );

        expect(metadata.width).toBe(40);
        expect(metadata.height).toBe(10);
        expect(metadata.pages ?? 1).toBe(1);

        const decoded = yield* Effect.promise(() =>
          sharp(join(output, `multipage-${format}.${format}`))
            .removeAlpha()
            .raw()
            .toBuffer(),
        );

        const centerIdx = (5 * 40 + 20) * 3;

        expect(decoded[centerIdx]).toBeGreaterThan(240);
        expect(decoded[centerIdx + 1]).toBeLessThan(15);
        expect(decoded[centerIdx + 2]).toBeLessThan(15);
      }),
    ),
);

test("SVG rasterizes with default density, --density scaling, uppercase extensions, sizes, and recursive dirs", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const input = join(root, "svg-input");
      mkdirSync(join(input, "nested"), { recursive: true });

      const svg =
        '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="80" height="40" fill="red"/></svg>';

      const file = join(input, "nested", "icon.SVG");
      writeFileSync(file, svg);
      writeFileSync(join(input, "top.svg"), svg);

      // Default density (72 DPI) -> 80x40
      const defaultOut = join(root, "svg-default");

      expect(run(defaultOut, ["--format", "png"], file).status).toBe(0);

      const defaultMeta = yield* Effect.promise(() =>
        sharp(join(defaultOut, "icon.png")).metadata(),
      );

      expect(defaultMeta.width).toBe(80);
      expect(defaultMeta.height).toBe(40);

      // Double density (144 DPI) -> 160x80
      const hiDpiOut = join(root, "svg-144dpi");

      expect(run(hiDpiOut, ["--format", "png", "--density", "144"], file).status).toBe(0);

      const hiDpiMeta = yield* Effect.promise(() => sharp(join(hiDpiOut, "icon.png")).metadata());

      expect(hiDpiMeta.width).toBe(160);
      expect(hiDpiMeta.height).toBe(80);

      // Width + sizes
      const sizedOut = join(root, "svg-sizes");

      expect(
        run(sizedOut, ["--format", "png", "--width", "20", "--sizes", "10,40"], file).status,
      ).toBe(0);

      for (const [name, width] of [
        ["icon.png", 20],
        ["icon-10.png", 10],
        ["icon-40.png", 40],
      ] as const) {
        const decoded = yield* Effect.promise(() =>
          sharp(join(sizedOut, name)).raw().toBuffer({ resolveWithObject: true }),
        );

        expect(decoded.info.width).toBe(width);
        expect(decoded.info.height).toBe(width / 2);
      }

      // Recursive directory + dry run
      const dirOut = join(root, "svg-dir");

      expect(run(dirOut, ["--format", "png", "--width", "20", "--recursive"], input).status).toBe(
        0,
      );
      expect(existsSync(join(dirOut, "top.png"))).toBe(true);
      expect(existsSync(join(dirOut, "nested", "icon.png"))).toBe(true);

      const preview = join(root, "svg-preview");

      expect(run(preview, ["--recursive", "--dry-run"], input).stdout).toContain("icon.webp");
      expect(existsSync(preview)).toBe(false);
      expect(readFileSync(file, "utf8")).toBe(svg);
    }),
  ));

test.each(["svg", "raw", "jp2", "heif", "jxl"])(
  "rejects unsupported output format %s without writing",
  (format) => {
    const output = join(root, `invalid-fmt-${format}`);

    expect(run(output, ["--format", format]).status).not.toBe(0);
    expect(existsSync(output)).toBe(false);
  },
);

// ---------------------------------------------------------------------------
// 2. Resize & crop
// ---------------------------------------------------------------------------

test.each(["cover", "contain", "fill", "inside", "outside"] as const)(
  "fit %s produces documented dimensions and contain pads with --background",
  (fit) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const output = join(root, `fit-${fit}`);

        const result = run(
          output,
          [
            "--format",
            "png",
            "--width",
            "20",
            "--height",
            "20",
            "--fit",
            fit,
            "--background",
            "#ff0000",
          ],
          join(source, "nested", "second.png"),
        );

        expect(result.status).toBe(0);
        const dest = join(output, "second.png");
        const metadata = yield* Effect.promise(() => sharp(dest).metadata());

        if (fit === "inside") {
          expect(metadata.width).toBe(20);
          expect(metadata.height).toBeLessThan(20);
        } else if (fit === "outside") {
          expect(metadata.height).toBe(20);
          expect(metadata.width).toBeGreaterThan(20);
        } else {
          expect(metadata.width).toBe(20);
          expect(metadata.height).toBe(20);
        }

        if (fit === "contain") {
          const pixels = yield* Effect.promise(() => sharp(dest).removeAlpha().raw().toBuffer());

          // Top-left padding pixel (0, 0) must match #ff0000 background
          expect([pixels[0], pixels[1], pixels[2]]).toEqual([255, 0, 0]);
        }
      }),
    ),
);

test("cover position selects compass east, west, north, south and smart entropy, attention regions", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      // Horizontal split: left red, right blue
      const horizFile = join(root, "split-h.png");

      yield* Effect.promise(() =>
        sharp({ create: { width: 40, height: 20, channels: 3, background: "red" } })
          .composite([
            {
              input: { create: { width: 20, height: 20, channels: 3, background: "blue" } },
              left: 20,
              top: 0,
            },
          ])
          .png()
          .toFile(horizFile),
      );

      for (const position of ["west", "east"] as const) {
        expect(
          run(
            join(root, `pos-${position}`),
            [
              "--format",
              "png",
              "--width",
              "20",
              "--height",
              "20",
              "--fit",
              "cover",
              "--position",
              position,
            ],
            horizFile,
          ).status,
        ).toBe(0);
      }

      const westPx = yield* Effect.promise(() =>
        sharp(join(root, "pos-west", "split-h.png"))
          .removeAlpha()
          .raw()
          .toBuffer(),
      );

      const eastPx = yield* Effect.promise(() =>
        sharp(join(root, "pos-east", "split-h.png"))
          .removeAlpha()
          .raw()
          .toBuffer(),
      );

      expect([westPx[0], westPx[1], westPx[2]]).toEqual([255, 0, 0]);
      expect([eastPx[0], eastPx[1], eastPx[2]]).toEqual([0, 0, 255]);

      // Vertical split: top green, bottom yellow
      const vertFile = join(root, "split-v.png");

      yield* Effect.promise(() =>
        sharp({ create: { width: 20, height: 40, channels: 3, background: "#00ff00" } })
          .composite([
            {
              input: { create: { width: 20, height: 20, channels: 3, background: "#ffff00" } },
              left: 0,
              top: 20,
            },
          ])
          .png()
          .toFile(vertFile),
      );

      for (const position of ["north", "south"] as const) {
        expect(
          run(
            join(root, `pos-${position}`),
            [
              "--format",
              "png",
              "--width",
              "20",
              "--height",
              "20",
              "--fit",
              "cover",
              "--position",
              position,
            ],
            vertFile,
          ).status,
        ).toBe(0);
      }

      const northPx = yield* Effect.promise(() =>
        sharp(join(root, "pos-north", "split-v.png"))
          .removeAlpha()
          .raw()
          .toBuffer(),
      );

      const southPx = yield* Effect.promise(() =>
        sharp(join(root, "pos-south", "split-v.png"))
          .removeAlpha()
          .raw()
          .toBuffer(),
      );

      expect([northPx[0], northPx[1], northPx[2]]).toEqual([0, 255, 0]);
      expect([southPx[0], southPx[1], southPx[2]]).toEqual([255, 255, 0]);

      // Smart crop: left half flat dark gray, right half high-contrast colorful checkerboard
      const smartRaw = Buffer.alloc(120 * 60 * 3);

      for (let y = 0; y < 60; y++) {
        for (let x = 0; x < 120; x++) {
          const idx = (y * 120 + x) * 3;

          if (x < 60) {
            smartRaw[idx] = 30;
            smartRaw[idx + 1] = 30;
            smartRaw[idx + 2] = 30;
          } else if ((Math.floor(x / 4) + Math.floor(y / 4)) % 2 === 0) {
            smartRaw[idx] = 240;
            smartRaw[idx + 1] = 140;
            smartRaw[idx + 2] = 80;
          } else {
            smartRaw[idx] = 20;
            smartRaw[idx + 1] = 200;
            smartRaw[idx + 2] = 240;
          }
        }
      }

      const smartFile = join(root, "smart-crop.png");

      yield* Effect.promise(() =>
        sharp(smartRaw, { raw: { width: 120, height: 60, channels: 3 } })
          .png()
          .toFile(smartFile),
      );

      for (const mode of ["entropy", "attention"] as const) {
        const smartOut = join(root, `pos-${mode}`);

        expect(
          run(
            smartOut,
            [
              "--format",
              "png",
              "--width",
              "60",
              "--height",
              "60",
              "--fit",
              "cover",
              "--position",
              mode,
            ],
            smartFile,
          ).status,
        ).toBe(0);

        const decoded = yield* Effect.promise(() =>
          sharp(join(smartOut, "smart-crop.png")).removeAlpha().raw().toBuffer(),
        );

        let sum = 0;

        for (const byte of decoded) sum += byte;
        const meanChannel = sum / decoded.length;

        expect(meanChannel).toBeGreaterThan(100);
      }
    }),
  ));

test("--flatten composites transparency onto --background and drops alpha", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const rgba = Buffer.alloc(16 * 16 * 4);

      for (let i = 0; i < 16 * 16; i++) {
        rgba[i * 4] = 0;
        rgba[i * 4 + 1] = 0;
        rgba[i * 4 + 2] = 0;
        rgba[i * 4 + 3] = 128;
      }

      const file = join(root, "semi-alpha.png");

      yield* Effect.promise(() =>
        sharp(rgba, { raw: { width: 16, height: 16, channels: 4 } })
          .png()
          .toFile(file),
      );

      const out = join(root, "flatten-out");

      expect(
        run(out, ["--format", "png", "--flatten", "--background", "#00ff00"], file).status,
      ).toBe(0);

      const dest = join(out, "semi-alpha.png");
      const meta = yield* Effect.promise(() => sharp(dest).metadata());

      expect(meta.hasAlpha).toBe(false);

      const pixels = yield* Effect.promise(() => sharp(dest).raw().toBuffer());

      expect(pixels[0]).toBe(0);
      expect(pixels[1]).toBeGreaterThanOrEqual(125);
      expect(pixels[1]).toBeLessThanOrEqual(130);
      expect(pixels[2]).toBe(0);
    }),
  ));

test("enlargement requires explicit --upscale opt-in", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const file = join(source, "nested", "second.png");

      expect(run(join(root, "no-upscale"), ["--width", "1000"], file).status).toBe(0);
      expect(run(join(root, "with-upscale"), ["--width", "1000", "--upscale"], file).status).toBe(
        0,
      );

      const clamped = yield* Effect.promise(() =>
        sharp(join(root, "no-upscale", "second.webp")).metadata(),
      );

      const enlarged = yield* Effect.promise(() =>
        sharp(join(root, "with-upscale", "second.webp")).metadata(),
      );

      expect(clamped.width).toBe(567);
      expect(enlarged.width).toBe(1000);
    }),
  ));

test("sizes dedupe widths and create primary plus aspect-preserving variants", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const file = join(root, "sizes.png");

      yield* Effect.promise(() =>
        sharp({ create: { width: 120, height: 60, channels: 3, background: "red" } })
          .png()
          .toFile(file),
      );

      const original = readFileSync(file);
      const output = join(root, "sizes-output");
      const result = run(output, ["--sizes", " 30, 60,30,120 ", "--format", "png"], file);

      expect(result.status).toBe(0);
      expect(result.stderr).toBe("");
      expect(readFileSync(file)).toEqual(original);

      const reports = decodeRows(result.stdout);

      expect(Arr.map(reports, (r) => r.status)).toEqual([
        "optimized",
        "optimized",
        "optimized",
        "optimized",
      ]);
      expect(Arr.map(reports, (r) => r.output)).toEqual([
        join(output, "sizes.png"),
        join(output, "sizes-30.png"),
        join(output, "sizes-60.png"),
        join(output, "sizes-120.png"),
      ]);

      for (const [name, width, height] of [
        ["sizes.png", 120, 60],
        ["sizes-30.png", 30, 15],
        ["sizes-60.png", 60, 30],
        ["sizes-120.png", 120, 60],
      ] as const) {
        const decoded = yield* Effect.promise(() =>
          sharp(join(output, name)).raw().toBuffer({ resolveWithObject: true }),
        );

        expect(decoded.info.width).toBe(width);
        expect(decoded.info.height).toBe(height);
      }
    }),
  ));

test.each([
  { width: 32, height: 0, fit: "inside", upscale: false, dimensions: [32, 18] },
  { width: 1000, height: 0, fit: "inside", upscale: false, dimensions: [567, 324] },
  { width: 1000, height: 0, fit: "inside", upscale: true, dimensions: [1000, 571] },
  { width: 0, height: 32, fit: "inside", upscale: false, dimensions: [56, 32] },
  { width: 32, height: 32, fit: "cover", upscale: false, dimensions: [32, 32] },
  { width: 32, height: 32, fit: "fill", upscale: false, dimensions: [32, 32] },
  { width: 0, height: 648, fit: "inside", upscale: true, dimensions: [1134, 648] },
])(
  "width/height with sizes resizes only the primary while deriving variants from original %j",
  ({ width, height, fit, upscale, dimensions }) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const file = join(source, "nested", "second.png");
        const output = join(root, `sizes-combo-${width}-${height}-${fit}-${upscale}`);

        const extra = [
          ...(width > 0 ? ["--width", String(width)] : []),
          ...(height > 0 ? ["--height", String(height)] : []),
          ...(fit === "inside" ? [] : ["--fit", fit]),
          "--sizes",
          "64,128",
          "--format",
          "png",
          ...(upscale ? ["--upscale"] : []),
        ];

        const result = run(output, extra, file);

        expect(result.status).toBe(0);
        expect(readdirSync(output).sort()).toEqual([
          "second-128.png",
          "second-64.png",
          "second.png",
        ]);

        const primary = yield* Effect.promise(() => sharp(join(output, "second.png")).metadata());

        expect([primary.width, primary.height]).toEqual(dimensions);

        for (const [targetWidth, expectedHeight] of [
          [64, 37],
          [128, 73],
        ] as const) {
          const variant = yield* Effect.promise(() =>
            sharp(join(output, `second-${targetWidth}.png`)).metadata(),
          );

          expect(variant.width).toBe(targetWidth);
          expect(variant.height).toBe(expectedHeight);
        }
      }),
    ),
);

test.each(["", "0", "-1", "1.5", "NaN", "16,", ",16", "16,,32", "1e2", "0x10", "9007199254740992"])(
  "rejects invalid --sizes value %s before writing",
  (sizes) => {
    const output = join(root, `sizes-invalid-${Str.replace(/[^a-zA-Z0-9]/g, "_")(sizes)}`);
    const result = run(output, ["--sizes", sizes]);

    expect(result.status).toBe(1);
    expect(decodeError(result.stdout).error.length).toBeGreaterThan(0);
    expect(existsSync(output)).toBe(false);
  },
);

test("oversized variant fails without clamping while completing valid outputs and --upscale permits it", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const file = join(source, "nested", "second.png");
      const output = join(root, "sizes-oversized");
      const result = run(output, ["--width", "8", "--sizes", "16,1000"], file);

      expect(result.status).toBe(1);
      expect(result.stdout).toContain("exceeds source width");
      expect(existsSync(join(output, "second.webp"))).toBe(true);
      expect(existsSync(join(output, "second-16.webp"))).toBe(true);
      expect(existsSync(join(output, "second-1000.webp"))).toBe(false);

      const enlarged = join(root, "sizes-enlarged");

      expect(run(enlarged, ["--width", "8", "--sizes", "1000", "--upscale"], file).status).toBe(0);

      const meta = yield* Effect.promise(() =>
        sharp(join(enlarged, "second-1000.webp")).metadata(),
      );

      expect(meta.width).toBe(1000);
    }),
  ));

test("sizes validate against auto-oriented width", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const file = join(root, "sizes-rotated.jpg");

      yield* Effect.promise(() =>
        sharp({ create: { width: 80, height: 40, channels: 3, background: "blue" } })
          .withMetadata({ orientation: 6 })
          .jpeg()
          .toFile(file),
      );

      const output = join(root, "sizes-rotated-out");
      const result = run(output, ["--sizes", "20,60"], file);

      expect(result.status).toBe(1);
      expect(result.stdout).toContain("exceeds source width 40");
      expect(existsSync(join(output, "sizes-rotated-60.webp"))).toBe(false);

      const meta = yield* Effect.promise(() =>
        sharp(join(output, "sizes-rotated-20.webp")).metadata(),
      );

      expect(meta.width).toBe(20);
      expect(meta.height).toBe(40);
    }),
  ));

test("sizes dry runs list mirrored variants and reject oversize without writes", () => {
  const output = join(root, "sizes-preview");

  const result = run(output, [
    "--width",
    "8",
    "--height",
    "8",
    "--sizes",
    "16,32",
    "--recursive",
    "--dry-run",
  ]);

  expect(result.status).toBe(0);
  expect(result.stdout).toContain(join(output, "photo.webp"));
  expect(result.stdout).toContain(join(output, "photo-16.webp"));
  expect(result.stdout).toContain(join(output, "nested", "second-32.webp"));
  expect(existsSync(output)).toBe(false);

  const invalid = run(
    output,
    ["--width", "8", "--height", "8", "--sizes", "1000", "--dry-run"],
    join(source, "nested", "second.png"),
  );

  expect(invalid.status).toBe(1);
  expect(invalid.stdout).toContain("exceeds source width");
  expect(existsSync(output)).toBe(false);
});

test("sizes preserve skip/overwrite per output and continue valid files beside corrupt ones", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const output = join(root, "sizes-overwrite");
      mkdirSync(output);
      const variant = join(output, "photo-16.webp");
      writeFileSync(variant, "keep");

      expect(run(output, ["--sizes", "16"]).status).toBe(0);
      expect(readFileSync(variant, "utf8")).toBe("keep");
      expect(existsSync(join(output, "photo.webp"))).toBe(true);

      expect(run(output, ["--sizes", "16", "--overwrite"]).status).toBe(0);
      const meta = yield* Effect.promise(() => sharp(variant).metadata());

      expect(meta.width).toBe(16);

      const corruptDir = join(root, "sizes-corrupt");
      mkdirSync(corruptDir);
      writeFileSync(join(corruptDir, "broken.png"), "invalid");
      copyFileSync(join(source, "photo.jpg"), join(corruptDir, "valid.jpg"));
      const corruptOut = join(root, "sizes-corrupt-out");
      const res = run(corruptOut, ["--sizes", "16"], corruptDir);

      expect(res.status).toBe(1);
      expect(res.stdout).toContain('"failed"');
      expect(existsSync(join(corruptOut, "valid.webp"))).toBe(true);
      expect(existsSync(join(corruptOut, "valid-16.webp"))).toBe(true);
    }),
  ));

// ---------------------------------------------------------------------------
// 3. Directory processing & safety
// ---------------------------------------------------------------------------

test("non-recursive default, --recursive, --exclude, symlink skips, and short aliases", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const dir = join(root, "walk-src");
      mkdirSync(join(dir, "nested"), { recursive: true });
      mkdirSync(join(dir, "keepdir"), { recursive: true });
      copyFileSync(join(source, "photo.jpg"), join(dir, "photo.jpg"));
      copyFileSync(join(source, "nested", "second.png"), join(dir, "nested", "second.png"));
      copyFileSync(join(source, "nested", "second.png"), join(dir, "keepdir", "third.png"));
      symlinkSync(join(dir, "photo.jpg"), join(dir, "linked.jpg"));

      // Non-recursive default
      const shallow = join(root, "walk-shallow");

      expect(run(shallow, ["--width", "16"], dir).status).toBe(0);
      expect(existsSync(join(shallow, "photo.webp"))).toBe(true);
      expect(existsSync(join(shallow, "linked.webp"))).toBe(false);
      expect(existsSync(join(shallow, "nested"))).toBe(false);

      // Recursive with --exclude
      const excluded = join(root, "walk-excluded");
      const res = run(excluded, ["--recursive", "--exclude", "nested", "--width", "16"], dir);

      expect(res.status).toBe(0);
      expect(res.stdout).not.toContain("linked.jpg");
      expect(res.stdout).not.toContain("second.png");
      expect(existsSync(join(excluded, "keepdir", "third.webp"))).toBe(true);

      // Short aliases
      const aliasOut = join(root, "walk-aliases");

      const aliasRes = execImg([
        "optimize",
        "-s",
        join(dir, "photo.jpg"),
        "-o",
        aliasOut,
        "-f",
        "png",
        "-q",
        "75",
        "-w",
        "16",
        "--height",
        "16",
        "-e",
        "0",
        "--fit",
        "cover",
        "--json",
      ]);

      expect(aliasRes.status).toBe(0);
      const aliasMeta = yield* Effect.promise(() => sharp(join(aliasOut, "photo.png")).metadata());

      expect(aliasMeta.format).toBe("png");
      expect(aliasMeta.width).toBe(16);
      expect(aliasMeta.height).toBe(16);
    }),
  ));

test("single-file input, multi-input positional args, and self-overwrite protection", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const fileA = join(source, "photo.jpg");
      const fileB = join(source, "nested", "second.png");
      const originalA = readFileSync(fileA);

      // Single-file input
      const singleOut = join(root, "single-file-out");

      expect(run(singleOut, ["--width", "32", "--format", "avif"], fileA).status).toBe(0);
      expect(readFileSync(fileA)).toEqual(originalA);

      const singleMeta = yield* Effect.promise(() =>
        sharp(join(singleOut, "photo.avif")).metadata(),
      );

      expect(singleMeta.width).toBe(32);
      expect(singleMeta.format).toBe("heif");

      // Multi-input positional arguments
      const multiOut = join(root, "multi-pos-out");

      const multiRes = execImg([
        "optimize",
        fileA,
        fileB,
        "-o",
        multiOut,
        "--width",
        "24",
        "--json",
      ]);

      expect(multiRes.status).toBe(0);
      expect(decodeRows(multiRes.stdout)).toHaveLength(2);
      expect(existsSync(join(multiOut, "photo.webp"))).toBe(true);
      expect(existsSync(join(multiOut, "second.webp"))).toBe(true);

      // Self-overwrite rejected even with --overwrite
      const originalB = readFileSync(fileB);
      const selfRes = run(join(source, "nested"), ["--format", "png", "--overwrite"], fileB);

      expect(selfRes.status).toBe(1);
      expect(decodeError(selfRes.stdout).error).toContain("replace an original");
      expect(readFileSync(fileB)).toEqual(originalB);
    }),
  ));

test("overwrite replaces existing output only when requested and dry-run writes nothing", () => {
  const output = join(root, "overwrite-check");
  mkdirSync(output);
  const file = join(output, "photo.webp");
  writeFileSync(file, "keep");

  expect(run(output).status).toBe(0);
  expect(readFileSync(file, "utf8")).toBe("keep");

  expect(run(output, ["--overwrite"]).status).toBe(0);
  expect(readFileSync(file).length).toBeGreaterThan(4);

  const dryOut = join(root, "dry-run-only");
  const dryRes = run(dryOut, ["--dry-run"]);

  expect(dryRes.status).toBe(0);
  expect(dryRes.stderr).toBe("");
  expect(dryRes.stdout).toContain('"planned"');
  expect(existsSync(dryOut)).toBe(false);
});

test.each([1, 8, 32])("accepts explicit concurrency %i", (concurrency) => {
  const output = join(root, `concurrency-${concurrency}`);

  const result = run(output, [
    "--concurrency",
    String(concurrency),
    "--recursive",
    "--width",
    "16",
  ]);

  expect(result.status).toBe(0);
  expect(existsSync(join(output, "photo.webp"))).toBe(true);
  expect(existsSync(join(output, "nested", "second.webp"))).toBe(true);
});

test("rejects invalid concurrency 0 and negative flags before writing", () => {
  const zeroOut = join(root, "invalid-concurrency-0");
  const zeroRes = run(zeroOut, ["--concurrency", "0"]);

  expect(zeroRes.status).toBe(1);
  expect(decodeError(zeroRes.stdout).error).toContain("Concurrency");
  expect(existsSync(zeroOut)).toBe(false);

  for (const flag of ["--quality", "--concurrency", "--width", "--compression"]) {
    const out = join(root, `invalid-flag-${Str.slice(2)(flag)}`);

    expect(run(out, [flag, "-1"]).status).not.toBe(0);
    expect(existsSync(out)).toBe(false);
  }
});

test("rejects overlapping source/output/archive trees, filesystem root, and symlink aliases", () => {
  // Output inside source
  const nestedOut = join(source, "unsafe-out");
  const r1 = run(nestedOut);

  expect(r1.status).toBe(1);
  expect(decodeError(r1.stdout).error).toContain("must not overlap");
  expect(existsSync(nestedOut)).toBe(false);

  // Filesystem root output
  const rRoot = run(resolve("/"), ["--dry-run"]);

  expect(rRoot.status).toBe(1);
  expect(decodeError(rRoot.stdout).error).toContain("must not overlap");

  // Archive overlaps source, output, parent, or symlink alias
  const moveOut = join(root, "overlap-move-out");
  const alias = join(root, "source-alias");
  symlinkSync(source, alias);

  for (const archive of [
    source,
    join(source, "archive"),
    root,
    moveOut,
    join(moveOut, "archive"),
    alias,
  ]) {
    const res = run(moveOut, ["--move", archive]);

    expect(res.status).toBe(1);
    expect(decodeError(res.stdout).error).toContain("must not overlap");
    expect(existsSync(moveOut)).toBe(false);
  }
});

test("rejects case-insensitive output, sizes, and archive collisions before writing", () => {
  // Case-insensitive output collision
  const outCollDir = join(root, "coll-out-src");
  mkdirSync(outCollDir);
  copyFileSync(join(source, "photo.jpg"), join(outCollDir, "Same.jpg"));
  copyFileSync(join(source, "photo.jpg"), join(outCollDir, "same.png"));
  const outCollDest = join(root, "coll-out-dest");
  const r1 = run(outCollDest, [], outCollDir);

  expect(r1.status).toBe(1);
  expect(decodeError(r1.stdout).error).toContain("same output");
  expect(existsSync(outCollDest)).toBe(false);

  // Sizes basename collision
  const sizesCollDir = join(root, "coll-sizes-src");
  mkdirSync(sizesCollDir);
  copyFileSync(join(source, "photo.jpg"), join(sizesCollDir, "photo.jpg"));
  copyFileSync(join(source, "photo.jpg"), join(sizesCollDir, "photo-16.jpg"));
  const sizesCollDest = join(root, "coll-sizes-dest");
  const r2 = run(sizesCollDest, ["--sizes", "16"], sizesCollDir);

  expect(r2.status).toBe(1);
  expect(decodeError(r2.stdout).error).toContain("same output");
  expect(existsSync(sizesCollDest)).toBe(false);

  // Case-insensitive archive collision
  const archCollDir = join(root, "coll-arch-src");
  mkdirSync(archCollDir);
  copyFileSync(join(source, "photo.jpg"), join(archCollDir, "photo.jpg"));
  copyFileSync(join(source, "photo.jpg"), join(archCollDir, "Photo.JPG"));
  const archCollOut = join(root, "coll-arch-out");
  const archCollDirDest = join(root, "coll-arch-dest");
  const r3 = run(archCollOut, ["--move", archCollDirDest], archCollDir);

  expect(r3.status).toBe(1);
  expect(decodeError(r3.stdout).error).toContain("same archive");
  expect(existsSync(archCollOut)).toBe(false);
});

test("rejects direct symlink source and symlink output or archive parents", () => {
  // Direct symlink source file
  const linkFile = join(root, "direct-link.jpg");
  symlinkSync(join(source, "photo.jpg"), linkFile);
  const linkFileOut = join(root, "direct-link-out");
  const rSrc = run(linkFileOut, [], linkFile);

  expect(rSrc.status).toBe(1);
  expect(decodeError(rSrc.stdout).error).toContain("Symlinks are not followed");
  expect(existsSync(linkFileOut)).toBe(false);

  // Symlink output parent
  const symInput = join(root, "sym-parent-src");
  mkdirSync(join(symInput, "nested", "deeper"), { recursive: true });
  copyFileSync(join(source, "photo.jpg"), join(symInput, "nested", "deeper", "image.jpg"));
  const symOut = join(root, "sym-parent-out");
  const outsideOut = join(root, "sym-outside-out");
  mkdirSync(symOut);
  mkdirSync(outsideOut);
  symlinkSync(outsideOut, join(symOut, "nested"));

  expect(run(symOut, ["--recursive"], symInput).status).toBe(1);
  expect(existsSync(join(outsideOut, "deeper"))).toBe(false);

  // Symlink archive parent
  const symArch = join(root, "sym-parent-arch");
  const outsideArch = join(root, "sym-outside-arch");
  mkdirSync(symArch);
  mkdirSync(outsideArch);
  symlinkSync(outsideArch, join(symArch, "nested"));
  const symArchOut = join(root, "sym-arch-out");

  expect(run(symArchOut, ["--move", symArch, "--recursive"], source).status).toBe(1);
  expect(existsSync(symArchOut)).toBe(false);
  expect(readdirSync(outsideArch)).toEqual([]);
});

test("move archives exact original bytes, mirrors recursive paths, and leaves non-image/excluded files", () => {
  const input = join(root, "move-ok-input");
  const archive = join(root, "move-ok-archive");
  const output = join(root, "move-ok-output");
  mkdirSync(join(input, "nested"), { recursive: true });
  mkdirSync(join(input, "skipme"), { recursive: true });

  const originals = [
    ["Photo.JPG", readFileSync(join(source, "photo.jpg"))],
    [join("nested", "second.png"), readFileSync(join(source, "nested", "second.png"))],
  ] as const;

  for (const [name, bytes] of originals) writeFileSync(join(input, name), bytes);
  writeFileSync(join(input, "keep.txt"), "keep");
  copyFileSync(join(source, "photo.jpg"), join(input, "skipme", "ignored.jpg"));

  const result = run(
    output,
    [
      "--move",
      archive,
      "--recursive",
      "--exclude",
      "skipme",
      "--sizes",
      "4,8",
      "--concurrency",
      "8",
    ],
    input,
  );

  expect(result.status).toBe(0);
  const rows = decodeRows(result.stdout);

  expect(rows).toHaveLength(6);

  for (const row of rows) {
    expect(row.archive).toBeDefined();
    expect(row.relocation?.status).toBe("moved");
  }

  for (const [name, bytes] of originals) {
    expect(readFileSync(join(archive, name))).toEqual(bytes);
    expect(existsSync(join(input, name))).toBe(false);
  }

  for (const stem of ["Photo", join("nested", "second")]) {
    for (const suffix of ["", "-4", "-8"]) {
      expect(existsSync(join(output, `${stem}${suffix}.webp`))).toBe(true);
    }
  }

  expect(readFileSync(join(input, "keep.txt"), "utf8")).toBe("keep");
  expect(existsSync(join(input, "skipme", "ignored.jpg"))).toBe(true);
  expect(existsSync(join(archive, "skipme"))).toBe(false);
});

test.each(["json", "summary-json", "human"] as const)(
  "move archives source on every result despite an oversized variant in %s mode",
  (reporting) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const original = yield* Effect.promise(() =>
          sharp({ create: { width: 128, height: 128, channels: 3, background: "#336699" } })
            .webp()
            .toBuffer(),
        );

        const dir = join(root, `move-oversized-${reporting}`);
        mkdirSync(dir);
        const input = join(dir, "source.webp");
        const output = join(dir, "output");
        const archive = join(dir, "archive");
        const destination = join(archive, "source.webp");
        writeFileSync(input, original);

        const res = execImg([
          "optimize",
          "-s",
          input,
          "-o",
          output,
          "--sizes",
          "64,256",
          "--move",
          archive,
          ...(reporting === "human" ? [] : [`--${reporting}`]),
        ]);

        expect(res.status).toBe(1);
        expect(existsSync(input)).toBe(false);
        expect(readFileSync(destination)).toEqual(original);
        expect(existsSync(join(output, "source-256.webp"))).toBe(false);

        if (reporting === "human") {
          const rows = Arr.take(Str.split(Str.trim(res.stdout), "\n"), 3);

          expect(rows).toHaveLength(3);

          for (const row of rows) expect(row).toContain(`archive moved: ${destination}`);
          expect(rows[2]).toContain("failed:");
          expect(rows[2]).toContain("exceeds source width 128");
        } else {
          const rows =
            reporting === "summary-json"
              ? decodeSummary(res.stdout).results
              : decodeRows(res.stdout);

          expect(rows).toHaveLength(3);

          for (const row of rows) {
            expect(row.relocation).toEqual({ status: "moved", destination });
          }

          expect(rows[2]?.status).toBe("failed");
          expect(rows[2]?.error).toContain("256");

          if (reporting === "summary-json") {
            expect(decodeSummary(res.stdout).summary).toMatchObject({
              optimized: 2,
              failed: 1,
              skipped: 0,
              planned: 0,
            });
          }
        }

        for (const [name, dim] of [
          ["source.webp", 128],
          ["source-64.webp", 64],
        ] as const) {
          const meta = yield* Effect.promise(() => sharp(join(output, name)).metadata());

          expect([meta.width, meta.height]).toEqual([dim, dim]);
        }
      }),
    ),
);

test("move archives primary when every variant is oversized", () => {
  const input = join(root, "move-all-oversized.jpg");
  const original = readFileSync(join(source, "photo.jpg"));
  writeFileSync(input, original);
  const archive = `${input}-archive`;
  const output = `${input}-output`;
  const result = run(output, ["--sizes", "999998,999999", "--move", archive], input);

  expect(result.status).toBe(1);
  expect(existsSync(input)).toBe(false);
  expect(readFileSync(join(archive, "move-all-oversized.jpg"))).toEqual(original);
  expect(readdirSync(output)).toEqual(["move-all-oversized.webp"]);
});

test.each([
  "dry",
  "skip",
  "corrupt",
  "partial",
  "partial-skip",
  "variant-skip",
  "truncated",
] as const)("move preserves sources on %s", (mode) => {
  const input = join(root, `move-preserve-${mode}.jpg`);
  const fixture = readFileSync(join(source, "photo.jpg"));

  const original = Match.value(mode).pipe(
    Match.when("corrupt", () => Buffer.from("broken")),
    Match.when("truncated", () => fixture.subarray(0, Math.floor(fixture.length / 2))),
    Match.orElse(() => fixture),
  );

  writeFileSync(input, original);
  const archive = `${input}-archive`;
  const output = `${input}-output`;
  const extra = ["--move", archive];

  if (mode === "dry") extra.push("--dry-run");

  if (mode === "skip" || mode === "partial-skip") {
    mkdirSync(output);
    writeFileSync(join(output, `move-preserve-${mode}.webp`), "keep");
  }

  if (mode === "partial") {
    mkdirSync(join(output, `move-preserve-${mode}-8.webp`), { recursive: true });
    extra.push("--sizes", "4,8,999999", "--overwrite");
  }

  if (mode === "variant-skip") {
    mkdirSync(output);
    writeFileSync(join(output, `move-preserve-${mode}-4.webp`), "keep");
    extra.push("--sizes", "4,999999");
  }

  if (mode === "partial-skip") extra.push("--sizes", "4,8");

  if (mode === "truncated") extra.push("--sizes", "4,8");

  const result = run(output, extra, input);

  expect(result.status).toBe(
    mode === "corrupt" || mode === "partial" || mode === "variant-skip" || mode === "truncated"
      ? 1
      : 0,
  );
  expect(readFileSync(input)).toEqual(original);
  expect(existsSync(archive)).toBe(false);

  if (mode === "dry") expect(existsSync(output)).toBe(false);

  if (mode === "partial" || mode === "partial-skip") {
    expect(existsSync(join(output, `move-preserve-${mode}-4.webp`))).toBe(true);
  }
});

test.each(["file", "directory", "symlink", "dangling"] as const)(
  "move rejects existing archive %s before writes even with --overwrite",
  (kind) => {
    const archive = join(root, `move-exists-${kind}`);
    mkdirSync(archive);
    const destination = join(archive, "photo.jpg");

    if (kind === "file") writeFileSync(destination, "keep");

    if (kind === "directory") mkdirSync(destination);

    if (kind === "symlink") symlinkSync(join(source, "photo.jpg"), destination);

    if (kind === "dangling") symlinkSync(join(root, "absent-target"), destination);

    const output = `${archive}-output`;
    const original = readFileSync(join(source, "photo.jpg"));

    const result = run(output, ["--move", archive, "--overwrite"], join(source, "photo.jpg"));

    expect(result.status).toBe(1);
    expect(decodeError(result.stdout).error).toContain("Archive already exists");
    expect(existsSync(output)).toBe(false);
    expect(readFileSync(join(source, "photo.jpg"))).toEqual(original);

    if (kind === "file") expect(readFileSync(destination, "utf8")).toBe("keep");
  },
);

// ---------------------------------------------------------------------------
// 4. Metadata & orientation
// ---------------------------------------------------------------------------

test("EXIF auto-orientation physically rotates still images and swaps dimensions", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      // Raw 40x20 image: top row (y=0..4) bright red, rest blue.
      const raw = Buffer.alloc(40 * 20 * 3);

      for (let y = 0; y < 20; y++) {
        for (let x = 0; x < 40; x++) {
          const idx = (y * 40 + x) * 3;

          if (y < 4) {
            raw[idx] = 255;
            raw[idx + 1] = 0;
            raw[idx + 2] = 0;
          } else {
            raw[idx] = 0;
            raw[idx + 1] = 0;
            raw[idx + 2] = 255;
          }
        }
      }

      // Orientation 6 = 90 deg CW: 40x20 -> 20x40, red top strip moves to rightmost columns (x=16..19)
      const file6 = join(root, "orient-6.jpg");

      yield* Effect.promise(() =>
        sharp(raw, { raw: { width: 40, height: 20, channels: 3 } })
          .withMetadata({ orientation: 6 })
          .jpeg({ quality: 100 })
          .toFile(file6),
      );

      const out6 = join(root, "orient-6-out");

      expect(run(out6, ["--format", "png"], file6).status).toBe(0);

      const dec6 = yield* Effect.promise(() =>
        sharp(join(out6, "orient-6.png")).removeAlpha().raw().toBuffer({ resolveWithObject: true }),
      );

      expect(dec6.info.width).toBe(20);
      expect(dec6.info.height).toBe(40);
      // Right edge (x=18, y=20) should be red
      const rightIdx = (20 * 20 + 18) * 3;

      expect(dec6.data[rightIdx]).toBeGreaterThan(200);
      expect(dec6.data[rightIdx + 2]).toBeLessThan(50);
      // Left edge (x=2, y=20) should be blue
      const leftIdx = (20 * 20 + 2) * 3;

      expect(dec6.data[leftIdx]).toBeLessThan(50);
      expect(dec6.data[leftIdx + 2]).toBeGreaterThan(200);

      // Orientation 3 = 180 deg: 40x20 stays 40x20, red top strip moves to bottom rows
      const file3 = join(root, "orient-3.jpg");

      yield* Effect.promise(() =>
        sharp(raw, { raw: { width: 40, height: 20, channels: 3 } })
          .withMetadata({ orientation: 3 })
          .jpeg({ quality: 100 })
          .toFile(file3),
      );

      const out3 = join(root, "orient-3-out");

      expect(run(out3, ["--format", "png"], file3).status).toBe(0);

      const dec3 = yield* Effect.promise(() =>
        sharp(join(out3, "orient-3.png")).removeAlpha().raw().toBuffer({ resolveWithObject: true }),
      );

      expect(dec3.info.width).toBe(40);
      expect(dec3.info.height).toBe(20);
      const bottomIdx = (18 * 40 + 20) * 3;

      expect(dec3.data[bottomIdx]).toBeGreaterThan(200);
      expect(dec3.data[bottomIdx + 2]).toBeLessThan(50);
    }),
  ));

test("--metadata preserves EXIF, ICC, and XMP (with orientation normalized to 1) while default strips them", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const srcWithMeta = join(root, "full-meta.jpg");

      yield* Effect.promise(() =>
        sharp(join(source, "photo.jpg"))
          .resize(64, 32)
          .withMetadata({ orientation: 6, icc: "srgb" })
          .jpeg()
          .toFile(srcWithMeta),
      );

      const srcMeta = yield* Effect.promise(() => sharp(srcWithMeta).metadata());

      expect(srcMeta.orientation).toBe(6);
      expect(srcMeta.exif).toBeDefined();
      expect(srcMeta.icc).toBeDefined();
      expect(srcMeta.xmp).toBeDefined();

      for (const [label, format, extra] of [
        ["webp-e4", "webp", ["--effort", "4"]],
        ["webp-e6", "webp", ["--effort", "6"]],
        ["jpeg", "jpeg", []],
        ["png", "png", []],
      ] as const) {
        const strippedOut = join(root, `meta-strip-${label}`);

        expect(run(strippedOut, ["--format", format, ...extra], srcWithMeta).status).toBe(0);

        const stripped = yield* Effect.promise(() =>
          sharp(join(strippedOut, `full-meta.${format}`)).metadata(),
        );

        expect(stripped.width).toBe(32);
        expect(stripped.height).toBe(64);
        expect(stripped.exif).toBeUndefined();
        expect(stripped.icc).toBeUndefined();
        expect(stripped.xmp).toBeUndefined();

        const keptOut = join(root, `meta-keep-${label}`);

        expect(run(keptOut, ["--format", format, "--metadata", ...extra], srcWithMeta).status).toBe(
          0,
        );

        const kept = yield* Effect.promise(() =>
          sharp(join(keptOut, `full-meta.${format}`)).metadata(),
        );

        expect(kept.width).toBe(32);
        expect(kept.height).toBe(64);
        expect(kept.orientation).toBe(1);
        expect(kept.exif).toBeDefined();
        expect(kept.icc).toBeDefined();
        expect(kept.xmp).toBeDefined();
      }

      // AVIF preserves EXIF when --metadata is enabled
      const avifOut = join(root, "meta-keep-avif");

      expect(run(avifOut, ["--format", "avif", "--metadata"], srcWithMeta).status).toBe(0);

      const avifMeta = yield* Effect.promise(() =>
        sharp(join(avifOut, "full-meta.avif")).metadata(),
      );

      expect(avifMeta.exif).toBeDefined();
    }),
  ));

test("animated GIF with orientation != 1 is rejected before writes", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const baseGif = yield* Effect.promise(() =>
        sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
          .gif({ delay: [120, 340], loop: 3 })
          .toBuffer(),
      );

      const orientedGif = injectGifXmpOrientation(baseGif, 6);
      const input = join(root, "anim-oriented.gif");
      writeFileSync(input, orientedGif);

      const output = join(root, "anim-oriented-out");

      for (const extra of [[], ["--dry-run"]]) {
        const res = run(output, ["--format", "gif", ...extra], input);

        expect(res.status).toBe(1);
        expect(res.stdout).toContain("Cannot auto-orient animated input");
        expect(existsSync(output)).toBe(false);
      }
    }),
  ));

// ---------------------------------------------------------------------------
// 5. Agent-first Rust CLI behaviors
// ---------------------------------------------------------------------------

test("auto-creates missing nested output directories without prompting and accepts -y/--yes as no-op", () => {
  const autoOut = join(root, "auto-created", "deep", "output");
  const autoRes = run(autoOut, ["--width", "16"]);

  expect(autoRes.status).toBe(0);
  expect(autoRes.stderr).toBe("");
  expect(autoRes.stdout).toContain('"optimized"');
  expect(existsSync(join(autoOut, "photo.webp"))).toBe(true);

  for (const flag of ["-y", "--yes"]) {
    const tag = Str.replace(/-/g, "")(flag);
    const out = join(root, `noop-${tag}`, "nested");
    const res = run(out, [flag, "--width", "16"]);

    expect(res.status).toBe(0);
    expect(res.stderr).toBe("");
    expect(existsSync(join(out, "photo.webp"))).toBe(true);

    const preview = join(root, `noop-dry-${tag}`);
    const dry = run(preview, [flag, "--dry-run"]);

    expect(dry.status).toBe(0);
    expect(existsSync(preview)).toBe(false);
  }
});

test("img inspect --json reports metadata for JPG, PNG, WebP, and animated GIF plus --json-schema", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const stillWebp = join(root, "inspect-still.webp");

      yield* Effect.promise(() =>
        sharp(join(source, "nested", "second.png"))
          .webp()
          .toFile(stillWebp),
      );

      const animGif = join(root, "inspect-anim.gif");

      yield* Effect.promise(() => createAnimatedGif(animGif));

      const jpgPath = join(source, "photo.jpg");
      const pngPath = join(source, "nested", "second.png");

      const res = execImg(["inspect", "--json", jpgPath, pngPath, stillWebp, animGif]);

      expect(res.status).toBe(0);
      expect(res.stderr).toBe("");

      const items = decodeInspect(res.stdout);

      expect(items).toHaveLength(4);
      expect(items[0]).toMatchObject({
        format: "jpeg",
        width: 3872,
        height: 2592,
        bytes: statSync(jpgPath).size,
        hasAlpha: false,
        animated: false,
        frameCount: 1,
        hasExif: true,
        hasXmp: true,
      });
      expect(items[1]).toMatchObject({
        format: "png",
        width: 567,
        height: 324,
        bytes: statSync(pngPath).size,
        hasAlpha: true,
        animated: false,
        frameCount: 1,
      });
      expect(items[2]).toMatchObject({
        format: "webp",
        width: 567,
        height: 324,
        bytes: statSync(stillWebp).size,
        animated: false,
        frameCount: 1,
      });
      expect(items[3]).toMatchObject({
        format: "gif",
        width: 40,
        height: 10,
        bytes: statSync(animGif).size,
        animated: true,
        frameCount: 2,
      });

      const schemaRes = execImg(["inspect", "--json-schema"]);

      expect(schemaRes.status).toBe(0);
      const schema = yield* Schema.decodeEffect(JsonSchemaDoc)(schemaRes.stdout);

      expect(schema.title).toBe("InspectResult");
      expect(schema.properties).toHaveProperty("frameCount");
    }),
  ));

test("--json, --summary-json, --json-schema, growth metrics, empty dir, and structured JSON error envelope", () => {
  // 1) --json array contract and per-file metrics
  const input = join(source, "photo.jpg");
  const sizesOut = join(root, "json-sizes");
  const sizesRes = run(sizesOut, ["--sizes", "16,32"], input);

  expect(sizesRes.status).toBe(0);
  const completed = decodeCompleted(sizesRes.stdout);

  expect(completed).toHaveLength(3);

  for (const row of completed) {
    expectMetrics(row, statSync(input).size, statSync(row.output).size);
    expect(row.bytes).toBe(row.outputBytes);
  }

  // 2) --summary-json aggregate totals + skipped totals
  const skipSummaryRes = run(sizesOut, ["--sizes", "16,32", "--summary-json"], input);

  expect(skipSummaryRes.status).toBe(0);
  const skipSummary = decodeSummary(skipSummaryRes.stdout).summary;

  expect(skipSummary).toMatchObject({ optimized: 0, skipped: 3, planned: 0, failed: 0 });
  expectMetrics(skipSummary, 0, 0);

  const aggOut = join(root, "json-summary-agg");
  const aggRes = run(aggOut, ["--sizes", "16,32", "--summary-json"], input);

  expect(aggRes.status).toBe(0);
  const aggSummary = decodeSummary(aggRes.stdout).summary;

  expect(aggSummary.optimized).toBe(3);
  expectMetrics(
    aggSummary,
    statSync(input).size * 3,
    Arr.reduce(
      ["photo.webp", "photo-16.webp", "photo-32.webp"],
      0,
      (total, file) => total + statSync(join(aggOut, file)).size,
    ),
  );

  // 3) Mixed success, skip, failure, and blocked overwrite directory
  const mixedIn = join(root, "summary-mixed-in");
  const mixedOut = join(root, "summary-mixed-out");
  mkdirSync(mixedIn);
  mkdirSync(join(mixedOut, "blocked.webp"), { recursive: true });
  copyFileSync(input, join(mixedIn, "valid.jpg"));
  copyFileSync(input, join(mixedIn, "skip.jpg"));
  copyFileSync(input, join(mixedIn, "blocked.jpg"));
  writeFileSync(join(mixedIn, "broken.png"), "invalid");
  writeFileSync(join(mixedOut, "skip.webp"), "keep");

  const mixedRes = run(mixedOut, ["--summary-json"], mixedIn);

  expect(mixedRes.status).toBe(1);
  const mixedReport = decodeSummary(mixedRes.stdout);

  expect(mixedReport.summary).toMatchObject({ optimized: 1, skipped: 2, planned: 0, failed: 1 });
  expectMetrics(
    mixedReport.summary,
    statSync(join(mixedIn, "valid.jpg")).size,
    statSync(join(mixedOut, "valid.webp")).size,
  );

  // With --overwrite, blocked.webp directory fails to replace and contributes no savings
  const overwriteFailRes = run(mixedOut, ["--overwrite", "--summary-json"], mixedIn);

  expect(overwriteFailRes.status).toBe(1);
  expect(decodeSummary(overwriteFailRes.stdout).summary.failed).toBe(2);
  expect(statSync(join(mixedOut, "blocked.webp")).isDirectory()).toBe(true);

  // 4) Negative savings (JPG -> PNG growth) in JSON and human output
  const growthOut = join(root, "summary-growth");
  const growthRes = run(growthOut, ["--format", "png", "--summary-json"], input);

  expect(growthRes.status).toBe(0);
  const growthSummary = decodeSummary(growthRes.stdout).summary;

  expect(growthSummary.savedBytes).toBeLessThan(0);
  expect(growthSummary.reductionPercent).toBeLessThan(0);

  const humanRes = execImg([
    "optimize",
    "-s",
    input,
    "-o",
    join(root, "summary-human"),
    "-f",
    "png",
  ]);

  expect(humanRes.status).toBe(0);
  expect(humanRes.stdout).toContain(
    `${growthSummary.inputBytes} input bytes -> ${growthSummary.outputBytes} output bytes, ${growthSummary.savedBytes} saved bytes`,
  );
  expect(humanRes.stdout).toContain("Summary: 1 optimized, 0 skipped, 0 planned, 0 failed");

  // 5) Empty directory yields [] and creates nothing
  const emptyDir = join(root, "empty-in");
  const emptyOut = join(root, "empty-out");
  mkdirSync(emptyDir);
  const emptyRes = run(emptyOut, [], emptyDir);

  expect(emptyRes.status).toBe(0);
  expect(Str.trim(emptyRes.stdout)).toBe("[]");
  expect(emptyRes.stderr).toBe("");
  expect(existsSync(emptyOut)).toBe(false);

  // 6) --json-schema works without -o and prints valid schema
  const schemaRes = execImg(["optimize", "--json-schema"]);

  expect(schemaRes.status).toBe(0);
  const schema = Effect.runSync(Schema.decodeEffect(JsonSchemaDoc)(schemaRes.stdout));

  expect(schema.title).toBe("ReportEnvelope");
  expect(schema.properties).toHaveProperty("results");
  expect(schema.properties).toHaveProperty("summary");

  // 7) Structured JSON error envelope on stdout for pre-flight/planning failures
  for (const args of [
    ["optimize", "-s", join(root, "does-not-exist.jpg"), "-o", join(root, "err-missing"), "--json"],
    [
      "optimize",
      "-s",
      resolve("tests/fixtures/test.txt"),
      "-o",
      join(root, "err-ext"),
      "--summary-json",
    ],
    ["optimize", "-s", source, "-o", join(source, "err-overlap"), "--json"],
  ]) {
    const errRes = execImg(args);

    expect(errRes.status).toBe(1);
    expect(errRes.stderr).toBe("");
    expect(decodeError(errRes.stdout).error.length).toBeGreaterThan(0);
  }
});

test("--only-smaller skips outputs >= source bytes and writes genuinely smaller outputs", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const tinyPng = join(root, "tiny-solid.png");

      yield* Effect.promise(() =>
        sharp({ create: { width: 64, height: 64, channels: 3, background: "red" } })
          .png()
          .toFile(tinyPng),
      );

      // TIFF is larger than compressed solid-color PNG -> skipped, no file or empty dir written
      const skipOut = join(root, "only-smaller-skip");
      const skipRes = run(skipOut, ["--format", "tiff", "--only-smaller"], tinyPng);

      expect(skipRes.status).toBe(0);
      expect(decodeRows(skipRes.stdout)[0]?.status).toBe("skipped");
      expect(existsSync(join(skipOut, "tiny-solid.tiff"))).toBe(false);
      expect(existsSync(skipOut)).toBe(false);

      // Resized WebP of large photo.jpg is much smaller -> optimized
      const okOut = join(root, "only-smaller-ok");
      const okRes = run(okOut, ["--width", "64", "--only-smaller"], join(source, "photo.jpg"));

      expect(okRes.status).toBe(0);
      expect(decodeRows(okRes.stdout)[0]?.status).toBe("optimized");
      expect(statSync(join(okOut, "photo.webp")).size).toBeLessThan(
        statSync(join(source, "photo.jpg")).size,
      );
    }),
  ));

test("animated WebP input is cleanly rejected with exit 1 and clear error message", () =>
  Effect.runPromise(
    Effect.gen(function* () {
      const animWebp = join(root, "anim-input.webp");

      yield* Effect.promise(() =>
        sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
          .webp({ lossless: true, delay: [120, 340], loop: 3 })
          .toFile(animWebp),
      );

      const original = readFileSync(animWebp);

      for (const format of ["webp", "gif"] as const) {
        const out = join(root, `anim-webp-reject-${format}`);
        const res = run(out, ["--format", format], animWebp);

        expect(res.status).toBe(1);
        const rows = decodeRows(res.stdout);

        expect(rows).toHaveLength(1);
        expect(rows[0]?.status).toBe("failed");
        expect(rows[0]?.error).toContain("Animated WebP");
        expect(existsSync(out)).toBe(false);
      }

      expect(readFileSync(animWebp)).toEqual(original);
    }),
  ));

test("img completions bash exits 0 and emits a bash completion script", () => {
  const res = execImg(["completions", "bash"]);

  expect(res.status).toBe(0);
  expect(res.stderr).toBe("");
  expect(res.stdout).toContain("img");
  expect(res.stdout).toContain("complete");
});
