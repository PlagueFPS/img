import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import sharp from "sharp";
import { afterAll, expect, test } from "vite-plus/test";

const bin = resolve("target/release/img");

const root = realpathSync(mkdtempSync(join(tmpdir(), "img-rust-cli-test-")));

const source = join(root, "input");

mkdirSync(join(source, "nested"), { recursive: true });

copyFileSync(resolve("tests/fixtures/test.jpg"), join(source, "photo.jpg"));

copyFileSync(resolve("tests/fixtures/test2.png"), join(source, "nested", "second.png"));

afterAll(() => rmSync(root, { recursive: true, force: true }));

interface ExecResult {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

const execImg = (args: ReadonlyArray<string>, cwd = root): Promise<ExecResult> =>
  new Promise((resolvePromise, reject) => {
    const child = spawn(bin, args, {
      cwd,
      stdio: ["ignore", "pipe", "pipe"],
    });

    const stdoutChunks: Array<Buffer> = [];
    const stderrChunks: Array<Buffer> = [];
    let settled = false;

    const timer = setTimeout(() => {
      if (!settled) {
        settled = true;
        child.kill("SIGKILL");
        reject(new Error(`img timed out after 30000ms: ${args.join(" ")}`));
      }
    }, 30000);

    child.stdout.on("data", (chunk: Buffer) => {
      stdoutChunks.push(chunk);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      stderrChunks.push(chunk);
    });
    child.on("error", (err) => {
      if (!settled) {
        settled = true;
        clearTimeout(timer);
        reject(err);
      }
    });
    child.on("close", (code) => {
      if (!settled) {
        settled = true;
        clearTimeout(timer);
        resolvePromise({
          status: code,
          stdout: Buffer.concat(stdoutChunks).toString("utf8"),
          stderr: Buffer.concat(stderrChunks).toString("utf8"),
        });
      }
    });
  });

/** Writes WebP unless `extra` has a `--format`. */
const run = (output: string, extra: ReadonlyArray<string> = [], input = source) => {
  const format = extra.includes("--format") ? [] : ["--format", "webp"];

  return execImg([
    "optimize",
    "--source",
    input,
    "--output",
    output,
    "--json",
    ...format,
    ...extra,
  ]);
};

interface Metrics {
  readonly inputBytes: number;
  readonly outputBytes: number;
  readonly savedBytes: number;
  readonly reductionPercent: number;
}

type Relocation =
  | { readonly status: "moved"; readonly destination: string }
  | { readonly status: "failed"; readonly destination: string; readonly error: string };

interface JobRow {
  readonly source: string;
  readonly output: string;
  readonly status: string;
  readonly archive?: string;
  readonly relocation?: Relocation;
  readonly bytes?: number;
  readonly inputBytes?: number;
  readonly outputBytes?: number;
  readonly savedBytes?: number;
  readonly reductionPercent?: number;
  readonly error?: string;
  readonly reason?: string;
  readonly notice?: string;
}

interface CompletedReport extends Metrics {
  readonly source: string;
  readonly output: string;
  readonly bytes: number;
  readonly status: "optimized";
}

interface SummaryEnvelope {
  readonly results: ReadonlyArray<JobRow>;
  readonly summary: Metrics & {
    readonly optimized: number;
    readonly skipped: number;
    readonly planned: number;
    readonly failed: number;
  };
}

interface ErrorEnvelope {
  readonly error: string;
}

interface InspectItem {
  readonly path: string;
  readonly format: string;
  readonly width: number;
  readonly height: number;
  readonly bytes: number;
  readonly hasAlpha: boolean;
  readonly orientation: number;
  readonly animated: boolean;
  readonly frameCount: number;
  readonly hasExif: boolean;
  readonly hasIcc: boolean;
  readonly hasXmp: boolean;
}

interface JsonSchemaProperty {
  readonly type?: string | ReadonlyArray<string>;
}

interface JsonSchemaDoc {
  readonly title: string;
  readonly type: string;
  readonly properties: Record<string, JsonSchemaProperty>;
}

const parseJson = <T>(text: string): T =>
  // SAFETY: test-only JSON parse of CLI stdout; fields are asserted by expect().
  JSON.parse(text) as T;

const decodeRows = (text: string): ReadonlyArray<JobRow> => parseJson(text);

const decodeCompleted = (text: string): ReadonlyArray<CompletedReport> => parseJson(text);

const decodeSummary = (text: string): SummaryEnvelope => parseJson(text);

const decodeError = (text: string): ErrorEnvelope => parseJson(text);

const decodeInspect = (text: string): ReadonlyArray<InspectItem> => parseJson(text);

const decodeJsonSchema = (text: string): JsonSchemaDoc => parseJson(text);

const expectBytesEqual = (actual: Buffer, expected: Buffer) => {
  expect(actual.length).toBe(expected.length);
  expect(actual.equals(expected)).toBe(true);
};

const expectMetrics = (metrics: Metrics, inputBytes: number, outputBytes: number) => {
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

test.concurrent.each(["webp", "avif", "jpeg", "png"] as const)(
  "encodes %s preserving directory structure, stripping metadata, and skipping on re-run",
  async (format) => {
    const output = join(root, `fmt-${format}`);
    const result = await run(output, ["--format", format, "--width", "16", "--recursive"]);

    expect(result.status).toBe(0);
    expect(result.stderr).toBe("");
    expect(result.stdout).not.toContain('"archive"');
    expect(result.stdout).not.toContain('"relocation"');

    const rows = decodeRows(result.stdout);

    expect(rows).toHaveLength(2);
    expect(rows.map((row) => row.status)).toEqual(["optimized", "optimized"]);
    expect(existsSync(join(output, `photo.${format}`))).toBe(true);
    expect(existsSync(join(output, "nested", `second.${format}`))).toBe(true);

    const rerun = await run(output, ["--format", format, "--recursive"]);

    expect(rerun.status).toBe(0);
    expect(decodeRows(rerun.stdout).map((row) => row.status)).toEqual(["skipped", "skipped"]);

    const metadata = await sharp(join(output, `photo.${format}`)).metadata();

    expect(metadata.width).toBe(16);
    expect(metadata.format).toBe(format === "avif" ? "heif" : format);
    expect(metadata.exif).toBeUndefined();
    expect(metadata.xmp).toBeUndefined();
  },
);

test.concurrent("keeps each input's format and file name without --format, and turns SVG into PNG", async () => {
  const input = join(root, "keep-input");
  mkdirSync(input);
  copyFileSync(join(source, "photo.jpg"), join(input, "photo.JPG"));

  for (const format of ["png", "webp", "avif", "tiff"] as const) {
    await sharp(join(source, "photo.jpg"))
      .resize(64)
      .toFormat(format)
      .toFile(join(input, `${format}.${format}`));
  }

  await createAnimatedGif(join(input, "moving.gif"));
  writeFileSync(
    join(input, "icon.svg"),
    '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="80" height="40" fill="red"/></svg>',
  );

  const output = join(root, "keep-output");
  const args = ["optimize", input, "-o", output, "--width", "16", "--sizes", "8", "--json"];
  const result = await execImg(args);

  expect(result.status, result.stdout + result.stderr).toBe(0);

  const expected = [
    ["photo", "JPG", "jpeg"],
    ["png", "png", "png"],
    ["webp", "webp", "webp"],
    ["avif", "avif", "heif"],
    ["tiff", "tiff", "tiff"],
    ["moving", "gif", "gif"],
    ["icon", "png", "png"],
  ] as const;

  expect(readdirSync(output)).toHaveLength(expected.length * 2);

  for (const [stem, extension, format] of expected) {
    for (const [suffix, width] of [
      ["", 16],
      ["-8", 8],
    ] as const) {
      const metadata = await sharp(join(output, `${stem}${suffix}.${extension}`)).metadata();

      expect(metadata.format).toBe(format);
      expect(metadata.width).toBe(width);
    }
  }

  expect((await sharp(join(output, "moving.gif")).metadata()).pages).toBe(2);

  const rejected = join(root, "keep-lossless");

  const lossless = await execImg([
    "optimize",
    join(source, "photo.jpg"),
    "-o",
    rejected,
    "--lossless",
    "--json",
  ]);

  expect(lossless.status).toBe(1);
  expect(decodeError(lossless.stdout).error).toContain("does not support lossless");
  expect(existsSync(rejected)).toBe(false);
});

test.concurrent("webp effort 4 (Highway) and effort 6 (libwebp) both produce valid outputs and quality changes encoding", async () => {
  const file = join(source, "photo.jpg");
  const e4 = join(root, "webp-effort-4");
  const e6 = join(root, "webp-effort-6");
  const lowQ = join(root, "webp-quality-20");

  expect((await run(e4, ["--width", "64", "--quality", "80", "--effort", "4"], file)).status).toBe(
    0,
  );
  expect((await run(e6, ["--width", "64", "--quality", "80", "--effort", "6"], file)).status).toBe(
    0,
  );
  expect(
    (await run(lowQ, ["--width", "64", "--quality", "20", "--effort", "0"], file)).status,
  ).toBe(0);

  for (const dir of [e4, e6, lowQ]) {
    const meta = await sharp(join(dir, "photo.webp")).metadata();

    expect(meta.format).toBe("webp");
    expect(meta.width).toBe(64);
  }

  const bytesE4 = readFileSync(join(e4, "photo.webp"));
  const bytesE6 = readFileSync(join(e6, "photo.webp"));
  const bytesLowQ = readFileSync(join(lowQ, "photo.webp"));

  expect(bytesE4).not.toEqual(bytesE6);
  expect(bytesLowQ).not.toEqual(bytesE4);
  expect(bytesLowQ.length).toBeLessThan(bytesE4.length);

  expect((await run(join(root, "webp-effort-7"), ["--effort", "7"], file)).status).not.toBe(0);
});

test.concurrent("jpeg supports normal and --progressive encoding and rejects --lossless", async () => {
  const file = join(source, "photo.jpg");
  const normalOut = join(root, "jpeg-normal");
  const progOut = join(root, "jpeg-progressive");

  expect((await run(normalOut, ["--format", "jpeg", "--width", "64"], file)).status).toBe(0);
  expect(
    (await run(progOut, ["--format", "jpeg", "--width", "64", "--progressive"], file)).status,
  ).toBe(0);

  const normalMeta = await sharp(join(normalOut, "photo.jpeg")).metadata();

  const progMeta = await sharp(join(progOut, "photo.jpeg")).metadata();

  expect(normalMeta.format).toBe("jpeg");
  expect(normalMeta.width).toBe(64);
  expect(normalMeta.isProgressive).toBe(false);
  expect(progMeta.format).toBe("jpeg");
  expect(progMeta.width).toBe(64);
  expect(progMeta.isProgressive).toBe(true);

  const rejected = join(root, "jpeg-lossless");
  const res = await run(rejected, ["--format", "jpeg", "--lossless"], file);

  expect(res.status).toBe(1);
  expect(decodeError(res.stdout).error).toContain("does not support lossless");
  expect(existsSync(rejected)).toBe(false);
});

test.concurrent.each([
  { format: "png", extra: [] },
  { format: "webp", extra: ["--effort", "0"] },
  { format: "webp", extra: ["--effort", "4"] },
  { format: "webp", extra: ["--effort", "6"] },
  { format: "avif", extra: ["--effort", "0"] },
  { format: "tiff", extra: [] },
] as const)(
  "$format lossless ($extra) preserves exact decoded pixels",
  async ({ format, extra }) => {
    const pixels = Buffer.alloc(32 * 32 * 3);

    for (let index = 0; index < pixels.length; index++) {
      pixels[index] = (index * 37 + Math.floor(index / 3)) % 256;
    }

    const tag = `${format}-${extra.join("")}`;
    const file = join(root, `lossless-${tag}.png`);

    await sharp(pixels, { raw: { width: 32, height: 32, channels: 3 } })
      .png()
      .toFile(file);

    const output = join(root, `lossless-out-${tag}`);
    const res = await run(output, ["--format", format, "--lossless", ...extra], file);

    expect(res.status, res.stdout + res.stderr).toBe(0);

    const decoded = await sharp(join(output, `lossless-${tag}.${format}`))
      .raw()
      .toBuffer();

    expectBytesEqual(decoded, pixels);
  },
);

test.concurrent("png --palette produces indexed PNG preserving opaque and alpha regions", async () => {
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

  await sharp(rgba, { raw: { width: 32, height: 32, channels: 4 } })
    .png()
    .toFile(alphaSrc);

  const alphaOut = join(root, "palette-alpha-out");

  expect((await run(alphaOut, ["--format", "png", "--palette"], alphaSrc)).status).toBe(0);

  const outFile = join(alphaOut, "palette-alpha.png");
  const rawBytes = readFileSync(outFile);

  // PNG IHDR color type byte at offset 25: 3 = Indexed-color
  expect(rawBytes[25]).toBe(3);
  expect(rawBytes.includes(Buffer.from("PLTE"))).toBe(true);
  expect(rawBytes.includes(Buffer.from("tRNS"))).toBe(true);

  const decoded = await sharp(outFile).ensureAlpha().raw().toBuffer();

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

  expect((await run(photoOut, ["--format", "png", "--palette"], photoSrc)).status).toBe(0);
  const photoBytes = readFileSync(join(photoOut, "second.png"));

  expect(photoBytes[25]).toBe(3);
  expect(photoBytes.length).toBeLessThan(statSync(photoSrc).size);
});

test.concurrent.each(["gif", "tiff"] as const)(
  "%s still output roundtrips through the CLI",
  async (format) => {
    const output = join(root, `roundtrip-src-${format}`);
    const original = readFileSync(join(source, "photo.jpg"));
    const result = await run(output, ["--format", format, "--width", "16"]);

    expect(result.status, result.stdout + result.stderr).toBe(0);
    const file = join(output, `photo.${format}`);

    const decoded = await sharp(file).raw().toBuffer({ resolveWithObject: true });

    expect(decoded.info.width).toBe(16);

    const roundtrip = join(root, `roundtrip-dst-${format}`);

    expect((await run(roundtrip, ["--format", "png"], file)).status).toBe(0);

    const pixels = await sharp(join(roundtrip, "photo.png")).raw().toBuffer();

    expectBytesEqual(pixels, decoded.data);
    expectBytesEqual(readFileSync(join(source, "photo.jpg")), original);
  },
);

test.concurrent("gif rejects --lossless before writes", async () => {
  const rejected = join(root, "gif-lossless");
  const result = await run(rejected, ["--format", "gif", "--lossless"]);

  expect(result.status).toBe(1);
  expect(decodeError(result.stdout).error).toContain("does not support lossless");
  expect(existsSync(rejected)).toBe(false);
});

test.concurrent.each([0, 1, 3])(
  "animated GIF resize preserves frames, delays, and loop=%i",
  async (loop) => {
    const pixels = Buffer.alloc(16 * 32 * 3);

    for (let index = 0; index < 16 * 16; index++) {
      pixels[index * 3] = 255;
      pixels[16 * 16 * 3 + index * 3 + 2] = 255;
    }

    const file = join(root, `anim-loop-${loop}.gif`);

    await sharp(pixels, { raw: { width: 16, height: 32, channels: 3, pageHeight: 16 } })
      .gif({ delay: [100, 200], loop })
      .toFile(file);

    const original = readFileSync(file);
    const output = join(root, `anim-loop-${loop}-out`);
    const res = await run(output, ["--format", "gif", "--width", "8"], file);

    expect(res.status, res.stdout + res.stderr).toBe(0);
    const destination = join(output, `anim-loop-${loop}.gif`);

    const metadata = await sharp(destination, { animated: true }).metadata();

    expect(metadata.pages).toBe(2);
    expect(metadata.pageHeight).toBe(8);
    expect(metadata.width).toBe(8);
    expect(metadata.delay).toEqual([100, 200]);
    expect(metadata.loop).toBe(loop);

    const decoded = await sharp(destination, { animated: true }).removeAlpha().raw().toBuffer();

    expect([...decoded.subarray((4 * 8 + 4) * 3, (4 * 8 + 4) * 3 + 3)]).toEqual([255, 0, 0]);
    expect([...decoded.subarray((8 * 8 + 4 * 8 + 4) * 3, (8 * 8 + 4 * 8 + 4) * 3 + 3)]).toEqual([
      0, 0, 255,
    ]);
    expectBytesEqual(readFileSync(file), original);
  },
);

test.concurrent.each([
  { extra: [] },
  { extra: ["--width", "4", "--height", "1", "--fit", "fill"] },
  { extra: ["--sizes", "4,8"] },
])("animated GIF frames match independent still transforms for %j", async ({ extra }) => {
  const input = join(root, `gif-indep-${extra.length}.gif`);

  await createAnimatedGif(input, [10, 65530], 3);
  const original = readFileSync(input);
  const output = `${input}-out`;

  expect((await run(output, ["--format", "gif", ...extra], input)).status).toBe(0);
  const stem = `gif-indep-${extra.length}`;
  const variants = extra[0] === "--sizes" ? ["", "-4", "-8"] : [""];

  for (const suffix of variants) {
    const file = join(output, `${stem}${suffix}.gif`);
    const metadata = await sharp(file, { animated: true }).metadata();

    expect(metadata.pages).toBe(2);
    expect(metadata.delay).toEqual([10, 65530]);
    expect(metadata.loop).toBe(3);

    for (let page = 0; page < 2; page++) {
      const still = join(root, `gif-still-${extra.length}-${page}.png`);

      await sharp(input, { page, pages: 1 }).png().toFile(still);
      const stillOutput = `${still}-out`;

      expect((await run(stillOutput, ["--format", "gif", ...extra], still)).status).toBe(0);

      const expected = await sharp(
        join(stillOutput, `gif-still-${extra.length}-${page}${suffix}.gif`),
      )
        .ensureAlpha()
        .raw()
        .toBuffer();

      const actual = await sharp(file, { page, pages: 1 }).ensureAlpha().raw().toBuffer();

      expectBytesEqual(actual, expected);
    }
  }

  expectBytesEqual(readFileSync(input), original);
});

test.concurrent("animated GIF rejects invalid 0ms delay and unrepresentable 65536 loop count before writes", async () => {
  const baseBytes = await sharp(animationPixels, {
    raw: { width: 40, height: 20, channels: 3, pageHeight: 10 },
  })
    .gif({ delay: [120, 340], loop: 3 })
    .toBuffer();

  // 1) Invalid 0ms delay in first Graphic Control Extension
  const zeroDelayBytes = Buffer.from(baseBytes);
  const gceOffset = zeroDelayBytes.indexOf(Buffer.from([0x21, 0xf9, 0x04]));

  expect(gceOffset).toBeGreaterThan(0);
  zeroDelayBytes.writeUInt16LE(0, gceOffset + 4);
  const zeroDelayFile = join(root, "gif-zero-delay.gif");
  writeFileSync(zeroDelayFile, zeroDelayBytes);

  const delayOut = join(root, "gif-zero-delay-out");

  for (const extra of [[], ["--dry-run"], ["--sizes", "4"]]) {
    const res = await run(delayOut, ["--format", "gif", ...extra], zeroDelayFile);

    expect(res.status).toBe(1);
    expect(res.stdout).toContain("Cannot preserve animation delays");
    expect(existsSync(delayOut)).toBe(false);
  }

  mkdirSync(delayOut);
  const existingDelay = join(delayOut, "gif-zero-delay.gif");
  writeFileSync(existingDelay, "keep");

  expect((await run(delayOut, ["--format", "gif", "--overwrite"], zeroDelayFile)).status).toBe(1);
  expect(readFileSync(existingDelay, "utf8")).toBe("keep");
  expectBytesEqual(readFileSync(zeroDelayFile), zeroDelayBytes);

  // 2) Unrepresentable loop count (NETSCAPE2.0 = 65535 -> 65536 plays)
  const badLoopBytes = Buffer.from(baseBytes);
  const netscapeOffset = badLoopBytes.indexOf(Buffer.from("NETSCAPE2.0"));

  expect(netscapeOffset).toBeGreaterThan(0);
  badLoopBytes.writeUInt16LE(65535, netscapeOffset + 13);
  const badLoopFile = join(root, "gif-bad-loop.gif");
  writeFileSync(badLoopFile, badLoopBytes);

  const loopMeta = await sharp(badLoopFile).metadata();

  expect(loopMeta.loop).toBe(65536);

  const loopOut = join(root, "gif-bad-loop-out");

  for (const extra of [[], ["--dry-run"]]) {
    const res = await run(loopOut, ["--format", "gif", ...extra], badLoopFile);

    expect(res.status).toBe(1);
    expect(res.stdout).toContain("Cannot preserve animation loop count");
    expect(existsSync(loopOut)).toBe(false);
  }

  expectBytesEqual(readFileSync(badLoopFile), badLoopBytes);
});

test.concurrent.each(["webp", "avif", "jpeg", "png", "tiff"] as const)(
  "rejects animated GIF to %s without replacing files",
  async (format) => {
    const input = join(root, `anim-reject-${format}.gif`);

    await createAnimatedGif(input);
    const original = readFileSync(input);
    const output = join(root, `anim-reject-${format}-out`);

    for (const extra of [[], ["--dry-run"], ["--sizes", "20"]]) {
      const result = await run(output, ["--format", format, ...extra], input);

      expect(result.status).toBe(1);
      expect(result.stdout).toContain("Cannot convert animated input");
      expect(existsSync(output)).toBe(false);
    }

    mkdirSync(output);
    const destination = join(output, `anim-reject-${format}.${format}`);
    writeFileSync(destination, "keep existing output");

    expect((await run(output, ["--format", format, "--overwrite"], input)).status).toBe(1);
    expect(readFileSync(destination, "utf8")).toBe("keep existing output");
    expectBytesEqual(readFileSync(input), original);
  },
);

test.concurrent.each(["png", "tiff", "gif"] as const)(
  "multipage TIFF keeps first-page behavior for %s without becoming an animation",
  async (format) => {
    const input = join(root, `multipage-${format}.tiff`);

    await sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
      .tiff()
      .toFile(input);

    const inputMetadata = await sharp(input).metadata();

    expect(inputMetadata.pages).toBe(2);
    const output = join(root, `multipage-out-${format}`);

    expect((await run(output, ["--format", format], input)).status).toBe(0);

    const metadata = await sharp(join(output, `multipage-${format}.${format}`)).metadata();

    expect(metadata.width).toBe(40);
    expect(metadata.height).toBe(10);
    expect(metadata.pages ?? 1).toBe(1);

    const decoded = await sharp(join(output, `multipage-${format}.${format}`))
      .removeAlpha()
      .raw()
      .toBuffer();

    const centerIdx = (5 * 40 + 20) * 3;

    expect(decoded[centerIdx]).toBeGreaterThan(240);
    expect(decoded[centerIdx + 1]).toBeLessThan(15);
    expect(decoded[centerIdx + 2]).toBeLessThan(15);
  },
);

test.concurrent("SVG rasterizes with default density, --density scaling, uppercase extensions, sizes, and recursive dirs", async () => {
  const input = join(root, "svg-input");
  mkdirSync(join(input, "nested"), { recursive: true });

  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="80" height="40" fill="red"/></svg>';

  const file = join(input, "nested", "icon.SVG");
  writeFileSync(file, svg);
  writeFileSync(join(input, "top.svg"), svg);

  // Default density (72 DPI) -> 80x40
  const defaultOut = join(root, "svg-default");

  expect((await run(defaultOut, ["--format", "png"], file)).status).toBe(0);

  const defaultMeta = await sharp(join(defaultOut, "icon.png")).metadata();

  expect(defaultMeta.width).toBe(80);
  expect(defaultMeta.height).toBe(40);

  // Double density (144 DPI) -> 160x80
  const hiDpiOut = join(root, "svg-144dpi");

  expect((await run(hiDpiOut, ["--format", "png", "--density", "144"], file)).status).toBe(0);

  const hiDpiMeta = await sharp(join(hiDpiOut, "icon.png")).metadata();

  expect(hiDpiMeta.width).toBe(160);
  expect(hiDpiMeta.height).toBe(80);

  // Width + sizes
  const sizedOut = join(root, "svg-sizes");

  expect(
    (await run(sizedOut, ["--format", "png", "--width", "20", "--sizes", "10,40"], file)).status,
  ).toBe(0);

  for (const [name, width] of [
    ["icon.png", 20],
    ["icon-10.png", 10],
    ["icon-40.png", 40],
  ] as const) {
    const decoded = await sharp(join(sizedOut, name)).raw().toBuffer({ resolveWithObject: true });

    expect(decoded.info.width).toBe(width);
    expect(decoded.info.height).toBe(width / 2);
  }

  // Recursive directory + dry run
  const dirOut = join(root, "svg-dir");

  expect(
    (await run(dirOut, ["--format", "png", "--width", "20", "--recursive"], input)).status,
  ).toBe(0);
  expect(existsSync(join(dirOut, "top.png"))).toBe(true);
  expect(existsSync(join(dirOut, "nested", "icon.png"))).toBe(true);

  const preview = join(root, "svg-preview");

  expect((await run(preview, ["--recursive", "--dry-run"], input)).stdout).toContain("icon.webp");
  expect(existsSync(preview)).toBe(false);
  expect(readFileSync(file, "utf8")).toBe(svg);
});

test.concurrent.each(["svg", "raw", "jp2", "heif", "jxl"])(
  "rejects unsupported output format %s without writing",
  async (format) => {
    const output = join(root, `invalid-fmt-${format}`);

    expect((await run(output, ["--format", format])).status).not.toBe(0);
    expect(existsSync(output)).toBe(false);
  },
);

// ---------------------------------------------------------------------------
// 2. Resize & crop
// ---------------------------------------------------------------------------

test.concurrent.each(["cover", "contain", "fill", "inside", "outside"] as const)(
  "fit %s produces documented dimensions and contain pads with --background",
  async (fit) => {
    const output = join(root, `fit-${fit}`);

    const result = await run(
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
    const metadata = await sharp(dest).metadata();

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
      const pixels = await sharp(dest).removeAlpha().raw().toBuffer();

      // Top-left padding pixel (0, 0) must match #ff0000 background
      expect([pixels[0], pixels[1], pixels[2]]).toEqual([255, 0, 0]);
    }
  },
);

test.concurrent("cover position selects compass east, west, north, south and smart entropy, attention regions", async () => {
  // Horizontal split: left red, right blue
  const horizFile = join(root, "split-h.png");

  await sharp({ create: { width: 40, height: 20, channels: 3, background: "red" } })
    .composite([
      {
        input: { create: { width: 20, height: 20, channels: 3, background: "blue" } },
        left: 20,
        top: 0,
      },
    ])
    .png()
    .toFile(horizFile);

  for (const position of ["west", "east"] as const) {
    expect(
      (
        await run(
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
        )
      ).status,
    ).toBe(0);
  }

  const westPx = await sharp(join(root, "pos-west", "split-h.png"))
    .removeAlpha()
    .raw()
    .toBuffer();

  const eastPx = await sharp(join(root, "pos-east", "split-h.png"))
    .removeAlpha()
    .raw()
    .toBuffer();

  expect([westPx[0], westPx[1], westPx[2]]).toEqual([255, 0, 0]);
  expect([eastPx[0], eastPx[1], eastPx[2]]).toEqual([0, 0, 255]);

  // Vertical split: top green, bottom yellow
  const vertFile = join(root, "split-v.png");

  await sharp({ create: { width: 20, height: 40, channels: 3, background: "#00ff00" } })
    .composite([
      {
        input: { create: { width: 20, height: 20, channels: 3, background: "#ffff00" } },
        left: 0,
        top: 20,
      },
    ])
    .png()
    .toFile(vertFile);

  for (const position of ["north", "south"] as const) {
    expect(
      (
        await run(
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
        )
      ).status,
    ).toBe(0);
  }

  const northPx = await sharp(join(root, "pos-north", "split-v.png"))
    .removeAlpha()
    .raw()
    .toBuffer();

  const southPx = await sharp(join(root, "pos-south", "split-v.png"))
    .removeAlpha()
    .raw()
    .toBuffer();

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

  await sharp(smartRaw, { raw: { width: 120, height: 60, channels: 3 } })
    .png()
    .toFile(smartFile);

  for (const mode of ["entropy", "attention"] as const) {
    const smartOut = join(root, `pos-${mode}`);

    expect(
      (
        await run(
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
        )
      ).status,
    ).toBe(0);

    const decoded = await sharp(join(smartOut, "smart-crop.png")).removeAlpha().raw().toBuffer();

    let sum = 0;

    for (const byte of decoded) sum += byte;
    const meanChannel = sum / decoded.length;

    expect(meanChannel).toBeGreaterThan(100);
  }
});

test.concurrent("--flatten composites transparency onto --background and drops alpha", async () => {
  const rgba = Buffer.alloc(16 * 16 * 4);

  for (let i = 0; i < 16 * 16; i++) {
    rgba[i * 4] = 0;
    rgba[i * 4 + 1] = 0;
    rgba[i * 4 + 2] = 0;
    rgba[i * 4 + 3] = 128;
  }

  const file = join(root, "semi-alpha.png");

  await sharp(rgba, { raw: { width: 16, height: 16, channels: 4 } })
    .png()
    .toFile(file);

  const out = join(root, "flatten-out");

  expect(
    (await run(out, ["--format", "png", "--flatten", "--background", "#00ff00"], file)).status,
  ).toBe(0);

  const dest = join(out, "semi-alpha.png");
  const meta = await sharp(dest).metadata();

  expect(meta.hasAlpha).toBe(false);

  const pixels = await sharp(dest).raw().toBuffer();

  expect(pixels[0]).toBe(0);
  expect(pixels[1]).toBeGreaterThanOrEqual(125);
  expect(pixels[1]).toBeLessThanOrEqual(130);
  expect(pixels[2]).toBe(0);
});

test.concurrent("enlargement requires explicit --upscale opt-in", async () => {
  const file = join(source, "nested", "second.png");

  expect((await run(join(root, "no-upscale"), ["--width", "1000"], file)).status).toBe(0);
  expect(
    (await run(join(root, "with-upscale"), ["--width", "1000", "--upscale"], file)).status,
  ).toBe(0);

  const clamped = await sharp(join(root, "no-upscale", "second.webp")).metadata();

  const enlarged = await sharp(join(root, "with-upscale", "second.webp")).metadata();

  expect(clamped.width).toBe(567);
  expect(enlarged.width).toBe(1000);
});

test.concurrent("sizes dedupe widths and create primary plus aspect-preserving variants", async () => {
  const file = join(root, "sizes.png");

  await sharp({ create: { width: 120, height: 60, channels: 3, background: "red" } })
    .png()
    .toFile(file);

  const original = readFileSync(file);
  const output = join(root, "sizes-output");
  const result = await run(output, ["--sizes", " 30, 60,30,120 ", "--format", "png"], file);

  expect(result.status).toBe(0);
  expect(result.stderr).toBe("");
  expectBytesEqual(readFileSync(file), original);

  const reports = decodeRows(result.stdout);

  expect(reports.map((r) => r.status)).toEqual([
    "optimized",
    "optimized",
    "optimized",
    "optimized",
  ]);
  expect(reports.map((r) => r.output)).toEqual([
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
    const decoded = await sharp(join(output, name)).raw().toBuffer({ resolveWithObject: true });

    expect(decoded.info.width).toBe(width);
    expect(decoded.info.height).toBe(height);
  }
});

test.concurrent.each([
  { width: 32, height: 0, fit: "inside", upscale: false, dimensions: [32, 18] },
  { width: 1000, height: 0, fit: "inside", upscale: false, dimensions: [567, 324] },
  { width: 1000, height: 0, fit: "inside", upscale: true, dimensions: [1000, 571] },
  { width: 0, height: 32, fit: "inside", upscale: false, dimensions: [56, 32] },
  { width: 32, height: 32, fit: "cover", upscale: false, dimensions: [32, 32] },
  { width: 32, height: 32, fit: "fill", upscale: false, dimensions: [32, 32] },
  { width: 0, height: 648, fit: "inside", upscale: true, dimensions: [1134, 648] },
])(
  "width/height with sizes resizes only the primary while deriving variants from original %j",
  async ({ width, height, fit, upscale, dimensions }) => {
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

    const result = await run(output, extra, file);

    expect(result.status).toBe(0);
    expect(readdirSync(output).sort()).toEqual(["second-128.png", "second-64.png", "second.png"]);

    const primary = await sharp(join(output, "second.png")).metadata();

    expect([primary.width, primary.height]).toEqual(dimensions);

    for (const [targetWidth, expectedHeight] of [
      [64, 37],
      [128, 73],
    ] as const) {
      const variant = await sharp(join(output, `second-${targetWidth}.png`)).metadata();

      expect(variant.width).toBe(targetWidth);
      expect(variant.height).toBe(expectedHeight);
    }
  },
);

test.concurrent.each([
  "",
  "0",
  "-1",
  "1.5",
  "NaN",
  "16,",
  ",16",
  "16,,32",
  "1e2",
  "0x10",
  "9007199254740992",
])("rejects invalid --sizes value %s before writing", async (sizes) => {
  const output = join(root, `sizes-invalid-${sizes.replace(/[^a-zA-Z0-9]/g, "_")}`);
  const result = await run(output, ["--sizes", sizes]);

  expect(result.status).toBe(1);
  expect(decodeError(result.stdout).error.length).toBeGreaterThan(0);
  expect(existsSync(output)).toBe(false);
});

test.concurrent("oversized variant fails without clamping while completing valid outputs and --upscale permits it", async () => {
  const file = join(source, "nested", "second.png");
  const output = join(root, "sizes-oversized");
  const result = await run(output, ["--width", "8", "--sizes", "16,1000"], file);

  expect(result.status).toBe(1);
  expect(result.stdout).toContain("exceeds source width");
  expect(existsSync(join(output, "second.webp"))).toBe(true);
  expect(existsSync(join(output, "second-16.webp"))).toBe(true);
  expect(existsSync(join(output, "second-1000.webp"))).toBe(false);

  const enlarged = join(root, "sizes-enlarged");

  expect((await run(enlarged, ["--width", "8", "--sizes", "1000", "--upscale"], file)).status).toBe(
    0,
  );

  const meta = await sharp(join(enlarged, "second-1000.webp")).metadata();

  expect(meta.width).toBe(1000);
});

test.concurrent("sizes validate against auto-oriented width", async () => {
  const file = join(root, "sizes-rotated.jpg");

  await sharp({ create: { width: 80, height: 40, channels: 3, background: "blue" } })
    .withMetadata({ orientation: 6 })
    .jpeg()
    .toFile(file);

  const output = join(root, "sizes-rotated-out");
  const result = await run(output, ["--sizes", "20,60"], file);

  expect(result.status).toBe(1);
  expect(result.stdout).toContain("exceeds source width 40");
  expect(existsSync(join(output, "sizes-rotated-60.webp"))).toBe(false);

  const meta = await sharp(join(output, "sizes-rotated-20.webp")).metadata();

  expect(meta.width).toBe(20);
  expect(meta.height).toBe(40);
});

test.concurrent("sizes dry runs list mirrored variants and reject oversize without writes", async () => {
  const output = join(root, "sizes-preview");

  const result = await run(output, [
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

  const invalid = await run(
    output,
    ["--width", "8", "--height", "8", "--sizes", "1000", "--dry-run"],
    join(source, "nested", "second.png"),
  );

  expect(invalid.status).toBe(1);
  expect(invalid.stdout).toContain("exceeds source width");
  expect(existsSync(output)).toBe(false);
});

test.concurrent("sizes preserve skip/overwrite per output and continue valid files beside corrupt ones", async () => {
  const output = join(root, "sizes-overwrite");
  mkdirSync(output);
  const variant = join(output, "photo-16.webp");
  writeFileSync(variant, "keep");

  expect((await run(output, ["--sizes", "16"])).status).toBe(0);
  expect(readFileSync(variant, "utf8")).toBe("keep");
  expect(existsSync(join(output, "photo.webp"))).toBe(true);

  expect((await run(output, ["--sizes", "16", "--overwrite"])).status).toBe(0);
  const meta = await sharp(variant).metadata();

  expect(meta.width).toBe(16);

  const corruptDir = join(root, "sizes-corrupt");
  mkdirSync(corruptDir);
  writeFileSync(join(corruptDir, "broken.png"), "invalid");
  copyFileSync(join(source, "photo.jpg"), join(corruptDir, "valid.jpg"));
  const corruptOut = join(root, "sizes-corrupt-out");
  const res = await run(corruptOut, ["--sizes", "16"], corruptDir);

  expect(res.status).toBe(1);
  expect(res.stdout).toContain('"failed"');
  expect(existsSync(join(corruptOut, "valid.webp"))).toBe(true);
  expect(existsSync(join(corruptOut, "valid-16.webp"))).toBe(true);
});

// ---------------------------------------------------------------------------
// 3. Directory processing & safety
// ---------------------------------------------------------------------------

test.concurrent("non-recursive default, --recursive, --exclude, symlink skips, and short aliases", async () => {
  const dir = join(root, "walk-src");
  mkdirSync(join(dir, "nested"), { recursive: true });
  mkdirSync(join(dir, "keepdir"), { recursive: true });
  copyFileSync(join(source, "photo.jpg"), join(dir, "photo.jpg"));
  copyFileSync(join(source, "nested", "second.png"), join(dir, "nested", "second.png"));
  copyFileSync(join(source, "nested", "second.png"), join(dir, "keepdir", "third.png"));
  symlinkSync(join(dir, "photo.jpg"), join(dir, "linked.jpg"));

  // Non-recursive default
  const shallow = join(root, "walk-shallow");

  expect((await run(shallow, ["--width", "16"], dir)).status).toBe(0);
  expect(existsSync(join(shallow, "photo.webp"))).toBe(true);
  expect(existsSync(join(shallow, "linked.webp"))).toBe(false);
  expect(existsSync(join(shallow, "nested"))).toBe(false);

  // Recursive with --exclude
  const excluded = join(root, "walk-excluded");
  const res = await run(excluded, ["--recursive", "--exclude", "nested", "--width", "16"], dir);

  expect(res.status).toBe(0);
  expect(res.stdout).not.toContain("linked.jpg");
  expect(res.stdout).not.toContain("second.png");
  expect(existsSync(join(excluded, "keepdir", "third.webp"))).toBe(true);

  // Short aliases
  const aliasOut = join(root, "walk-aliases");

  const aliasRes = await execImg([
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
  const aliasMeta = await sharp(join(aliasOut, "photo.png")).metadata();

  expect(aliasMeta.format).toBe("png");
  expect(aliasMeta.width).toBe(16);
  expect(aliasMeta.height).toBe(16);
});

test.concurrent("single-file input, multi-input positional args, and self-overwrite protection", async () => {
  const fileA = join(source, "photo.jpg");
  const fileB = join(source, "nested", "second.png");
  const originalA = readFileSync(fileA);

  // Single-file input
  const singleOut = join(root, "single-file-out");

  expect((await run(singleOut, ["--width", "32", "--format", "avif"], fileA)).status).toBe(0);
  expectBytesEqual(readFileSync(fileA), originalA);

  const singleMeta = await sharp(join(singleOut, "photo.avif")).metadata();

  expect(singleMeta.width).toBe(32);
  expect(singleMeta.format).toBe("heif");

  // Multi-input positional arguments
  const multiOut = join(root, "multi-pos-out");

  const multiRes = await execImg([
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
  expect(existsSync(join(multiOut, "photo.jpg"))).toBe(true);
  expect(existsSync(join(multiOut, "second.png"))).toBe(true);

  // Self-overwrite rejected even with --overwrite
  const originalB = readFileSync(fileB);
  const selfRes = await run(join(source, "nested"), ["--format", "png", "--overwrite"], fileB);

  expect(selfRes.status).toBe(1);
  expect(decodeError(selfRes.stdout).error).toContain("replace an original");
  expectBytesEqual(readFileSync(fileB), originalB);
});

test("new outputs follow the umask, while overwritten and archived files keep their permissions", () => {
  const input = join(root, "permissions-input");
  const output = join(root, "permissions-output");
  const archive = join(root, "permissions-archive");
  const original = join(input, "photo.png");
  const converted = join(output, "photo.webp");
  const modeOf = (path: string) => (statSync(path).mode & 0o777).toString(8);

  const runWithUmask = (umask: string, ...args: ReadonlyArray<string>) =>
    spawnSync(
      "sh",
      ["-c", `umask ${umask}; exec "$@"`, "sh", bin, "optimize", original, "-o", output, ...args],
      { encoding: "utf8" },
    ).status;

  mkdirSync(input);
  copyFileSync(resolve("tests/fixtures/test2.png"), original);

  expect(runWithUmask("022", "--format", "webp")).toBe(0);
  expect(modeOf(converted)).toBe("644");

  rmSync(converted);
  expect(runWithUmask("027", "--format", "webp")).toBe(0);
  expect(modeOf(converted)).toBe("640");

  for (const mode of [0o600, 0o664]) {
    chmodSync(converted, mode);
    expect(runWithUmask("022", "--format", "webp", "--overwrite")).toBe(0);
    expect(modeOf(converted)).toBe(mode.toString(8));
  }

  chmodSync(original, 0o464);
  expect(runWithUmask("022", "--format", "webp", "--overwrite", "--move", archive)).toBe(0);
  expect(existsSync(original)).toBe(false);
  expect(modeOf(join(archive, "photo.png"))).toBe("464");
});

test.concurrent("overwrite replaces existing output only when requested and dry-run writes nothing", async () => {
  const output = join(root, "overwrite-check");
  mkdirSync(output);
  const file = join(output, "photo.webp");
  writeFileSync(file, "keep");

  expect((await run(output)).status).toBe(0);
  expect(readFileSync(file, "utf8")).toBe("keep");

  expect((await run(output, ["--overwrite"])).status).toBe(0);
  expect(readFileSync(file).length).toBeGreaterThan(4);

  const dryOut = join(root, "dry-run-only");
  const dryRes = await run(dryOut, ["--dry-run"]);

  expect(dryRes.status).toBe(0);
  expect(dryRes.stderr).toBe("");
  expect(dryRes.stdout).toContain('"planned"');
  expect(existsSync(dryOut)).toBe(false);
});

test.concurrent.each([1, 8, 32])("accepts explicit concurrency %i", async (concurrency) => {
  const output = join(root, `concurrency-${concurrency}`);

  const result = await run(output, [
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

test.concurrent("rejects invalid concurrency 0 and negative flags before writing", async () => {
  const zeroOut = join(root, "invalid-concurrency-0");
  const zeroRes = await run(zeroOut, ["--concurrency", "0"]);

  expect(zeroRes.status).toBe(1);
  expect(decodeError(zeroRes.stdout).error).toContain("Concurrency");
  expect(existsSync(zeroOut)).toBe(false);

  for (const flag of ["--quality", "--concurrency", "--width", "--compression"]) {
    const out = join(root, `invalid-flag-${flag.slice(2)}`);

    expect((await run(out, [flag, "-1"])).status).not.toBe(0);
    expect(existsSync(out)).toBe(false);
  }
});

test.concurrent("rejects overlapping source/output/archive trees, filesystem root, and symlink aliases", async () => {
  // Output inside source
  const nestedOut = join(source, "unsafe-out");
  const r1 = await run(nestedOut);

  expect(r1.status).toBe(1);
  expect(decodeError(r1.stdout).error).toContain("must not overlap");
  expect(existsSync(nestedOut)).toBe(false);

  // Filesystem root output
  const rRoot = await run(resolve("/"), ["--dry-run"]);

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
    const res = await run(moveOut, ["--move", archive]);

    expect(res.status).toBe(1);
    expect(decodeError(res.stdout).error).toContain("must not overlap");
    expect(existsSync(moveOut)).toBe(false);
  }
});

test.concurrent("rejects case-insensitive output, sizes, and archive collisions before writing", async () => {
  // Case-insensitive output collision
  const outCollDir = join(root, "coll-out-src");
  mkdirSync(outCollDir);
  copyFileSync(join(source, "photo.jpg"), join(outCollDir, "Same.jpg"));
  copyFileSync(join(source, "photo.jpg"), join(outCollDir, "same.png"));
  const outCollDest = join(root, "coll-out-dest");
  const r1 = await run(outCollDest, [], outCollDir);

  expect(r1.status).toBe(1);
  expect(decodeError(r1.stdout).error).toContain("same output");
  expect(existsSync(outCollDest)).toBe(false);

  // Sizes basename collision
  const sizesCollDir = join(root, "coll-sizes-src");
  mkdirSync(sizesCollDir);
  copyFileSync(join(source, "photo.jpg"), join(sizesCollDir, "photo.jpg"));
  copyFileSync(join(source, "photo.jpg"), join(sizesCollDir, "photo-16.jpg"));
  const sizesCollDest = join(root, "coll-sizes-dest");
  const r2 = await run(sizesCollDest, ["--sizes", "16"], sizesCollDir);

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
  const r3 = await run(archCollOut, ["--move", archCollDirDest], archCollDir);

  expect(r3.status).toBe(1);
  expect(decodeError(r3.stdout).error).toContain("same archive");
  expect(existsSync(archCollOut)).toBe(false);
});

test.concurrent("rejects direct symlink source and symlink output or archive parents", async () => {
  // Direct symlink source file
  const linkFile = join(root, "direct-link.jpg");
  symlinkSync(join(source, "photo.jpg"), linkFile);
  const linkFileOut = join(root, "direct-link-out");
  const rSrc = await run(linkFileOut, [], linkFile);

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

  expect((await run(symOut, ["--recursive"], symInput)).status).toBe(1);
  expect(existsSync(join(outsideOut, "deeper"))).toBe(false);

  // Symlink archive parent
  const symArch = join(root, "sym-parent-arch");
  const outsideArch = join(root, "sym-outside-arch");
  mkdirSync(symArch);
  mkdirSync(outsideArch);
  symlinkSync(outsideArch, join(symArch, "nested"));
  const symArchOut = join(root, "sym-arch-out");

  expect((await run(symArchOut, ["--move", symArch, "--recursive"], source)).status).toBe(1);
  expect(existsSync(symArchOut)).toBe(false);
  expect(readdirSync(outsideArch)).toEqual([]);
});

test.concurrent("move archives exact original bytes, mirrors recursive paths, and leaves non-image/excluded files", async () => {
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

  const result = await run(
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
    expectBytesEqual(readFileSync(join(archive, name)), bytes);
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

test.concurrent.each(["json", "summary-json", "human"] as const)(
  "move archives source on every result despite an oversized variant in %s mode",
  async (reporting) => {
    const original = await sharp({
      create: { width: 128, height: 128, channels: 3, background: "#336699" },
    })
      .webp()
      .toBuffer();

    const dir = join(root, `move-oversized-${reporting}`);
    mkdirSync(dir);
    const input = join(dir, "source.webp");
    const output = join(dir, "output");
    const archive = join(dir, "archive");
    const destination = join(archive, "source.webp");
    writeFileSync(input, original);

    const res = await execImg([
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
    expectBytesEqual(readFileSync(destination), original);
    expect(existsSync(join(output, "source-256.webp"))).toBe(false);

    if (reporting === "human") {
      const rows = res.stdout.trim().split("\n").slice(0, 3);

      expect(rows).toHaveLength(3);

      for (const row of rows) {
        expect(row).toContain(`archive moved: ${relative(root, destination)}`);
        expect(row).not.toContain(root);
      }

      expect(rows[2]).toContain("failed:");
      expect(rows[2]).toContain("exceeds source width 128");
    } else {
      const rows =
        reporting === "summary-json" ? decodeSummary(res.stdout).results : decodeRows(res.stdout);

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
      const meta = await sharp(join(output, name)).metadata();

      expect([meta.width, meta.height]).toEqual([dim, dim]);
    }
  },
);

test.concurrent("move archives primary when every variant is oversized", async () => {
  const input = join(root, "move-all-oversized.jpg");
  const original = readFileSync(join(source, "photo.jpg"));
  writeFileSync(input, original);
  const archive = `${input}-archive`;
  const output = `${input}-output`;
  const result = await run(output, ["--sizes", "999998,999999", "--move", archive], input);

  expect(result.status).toBe(1);
  expect(existsSync(input)).toBe(false);
  expectBytesEqual(readFileSync(join(archive, "move-all-oversized.jpg")), original);
  expect(readdirSync(output)).toEqual(["move-all-oversized.webp"]);
});

test.concurrent.each([
  "dry",
  "skip",
  "corrupt",
  "partial",
  "partial-skip",
  "variant-skip",
  "truncated",
] as const)("move preserves sources on %s", async (mode) => {
  const input = join(root, `move-preserve-${mode}.jpg`);
  const fixture = readFileSync(join(source, "photo.jpg"));

  const original =
    mode === "corrupt"
      ? Buffer.from("broken")
      : mode === "truncated"
        ? fixture.subarray(0, Math.floor(fixture.length / 2))
        : fixture;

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

  const result = await run(output, extra, input);

  expect(result.status).toBe(
    mode === "corrupt" || mode === "partial" || mode === "variant-skip" || mode === "truncated"
      ? 1
      : 0,
  );
  expectBytesEqual(readFileSync(input), original);
  expect(existsSync(archive)).toBe(false);

  if (mode === "dry") expect(existsSync(output)).toBe(false);

  if (mode === "partial" || mode === "partial-skip") {
    expect(existsSync(join(output, `move-preserve-${mode}-4.webp`))).toBe(true);
  }
});

test.concurrent.each(["file", "directory", "symlink", "dangling"] as const)(
  "move rejects existing archive %s before writes even with --overwrite",
  async (kind) => {
    const archive = join(root, `move-exists-${kind}`);
    mkdirSync(archive);
    const destination = join(archive, "photo.jpg");

    if (kind === "file") writeFileSync(destination, "keep");

    if (kind === "directory") mkdirSync(destination);

    if (kind === "symlink") symlinkSync(join(source, "photo.jpg"), destination);

    if (kind === "dangling") symlinkSync(join(root, "absent-target"), destination);

    const output = `${archive}-output`;
    const original = readFileSync(join(source, "photo.jpg"));

    const result = await run(output, ["--move", archive, "--overwrite"], join(source, "photo.jpg"));

    expect(result.status).toBe(1);
    expect(decodeError(result.stdout).error).toContain("Archive already exists");
    expect(existsSync(output)).toBe(false);
    expectBytesEqual(readFileSync(join(source, "photo.jpg")), original);

    if (kind === "file") expect(readFileSync(destination, "utf8")).toBe("keep");
  },
);

// ---------------------------------------------------------------------------
// 4. Metadata & orientation
// ---------------------------------------------------------------------------

test.concurrent("EXIF auto-orientation physically rotates still images and swaps dimensions", async () => {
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

  await sharp(raw, { raw: { width: 40, height: 20, channels: 3 } })
    .withMetadata({ orientation: 6 })
    .jpeg({ quality: 100 })
    .toFile(file6);

  const out6 = join(root, "orient-6-out");

  expect((await run(out6, ["--format", "png"], file6)).status).toBe(0);

  const dec6 = await sharp(join(out6, "orient-6.png"))
    .removeAlpha()
    .raw()
    .toBuffer({ resolveWithObject: true });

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

  await sharp(raw, { raw: { width: 40, height: 20, channels: 3 } })
    .withMetadata({ orientation: 3 })
    .jpeg({ quality: 100 })
    .toFile(file3);

  const out3 = join(root, "orient-3-out");

  expect((await run(out3, ["--format", "png"], file3)).status).toBe(0);

  const dec3 = await sharp(join(out3, "orient-3.png"))
    .removeAlpha()
    .raw()
    .toBuffer({ resolveWithObject: true });

  expect(dec3.info.width).toBe(40);
  expect(dec3.info.height).toBe(20);
  const bottomIdx = (18 * 40 + 20) * 3;

  expect(dec3.data[bottomIdx]).toBeGreaterThan(200);
  expect(dec3.data[bottomIdx + 2]).toBeLessThan(50);
});

test.concurrent("--metadata preserves EXIF, ICC, and XMP (with orientation normalized to 1) while default strips them", async () => {
  const srcWithMeta = join(root, "full-meta.jpg");

  await sharp(join(source, "photo.jpg"))
    .resize(64, 32)
    .withMetadata({ orientation: 6, icc: "srgb" })
    .jpeg()
    .toFile(srcWithMeta);

  const srcMeta = await sharp(srcWithMeta).metadata();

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

    expect((await run(strippedOut, ["--format", format, ...extra], srcWithMeta)).status).toBe(0);

    const stripped = await sharp(join(strippedOut, `full-meta.${format}`)).metadata();

    expect(stripped.width).toBe(32);
    expect(stripped.height).toBe(64);
    expect(stripped.exif).toBeUndefined();
    expect(stripped.icc).toBeUndefined();
    expect(stripped.xmp).toBeUndefined();

    const keptOut = join(root, `meta-keep-${label}`);

    expect(
      (await run(keptOut, ["--format", format, "--metadata", ...extra], srcWithMeta)).status,
    ).toBe(0);

    const kept = await sharp(join(keptOut, `full-meta.${format}`)).metadata();

    expect(kept.width).toBe(32);
    expect(kept.height).toBe(64);
    expect(kept.orientation).toBe(1);
    expect(kept.exif).toBeDefined();
    expect(kept.icc).toBeDefined();
    expect(kept.xmp).toBeDefined();
  }

  // AVIF preserves EXIF when --metadata is enabled
  const avifOut = join(root, "meta-keep-avif");

  expect((await run(avifOut, ["--format", "avif", "--metadata"], srcWithMeta)).status).toBe(0);

  const avifMeta = await sharp(join(avifOut, "full-meta.avif")).metadata();

  expect(avifMeta.exif).toBeDefined();
});

test.concurrent("animated GIF with orientation != 1 is rejected before writes", async () => {
  const baseGif = await sharp(animationPixels, {
    raw: { width: 40, height: 20, channels: 3, pageHeight: 10 },
  })
    .gif({ delay: [120, 340], loop: 3 })
    .toBuffer();

  const orientedGif = injectGifXmpOrientation(baseGif, 6);
  const input = join(root, "anim-oriented.gif");
  writeFileSync(input, orientedGif);

  const output = join(root, "anim-oriented-out");

  for (const extra of [[], ["--dry-run"]]) {
    const res = await run(output, ["--format", "gif", ...extra], input);

    expect(res.status).toBe(1);
    expect(res.stdout).toContain("Cannot auto-orient animated input");
    expect(existsSync(output)).toBe(false);
  }
});

// ---------------------------------------------------------------------------
// 5. Agent-first Rust CLI behaviors
// ---------------------------------------------------------------------------

test.concurrent("auto-creates missing nested output directories without prompting and accepts -y/--yes as no-op", async () => {
  const autoOut = join(root, "auto-created", "deep", "output");
  const autoRes = await run(autoOut, ["--width", "16"]);

  expect(autoRes.status).toBe(0);
  expect(autoRes.stderr).toBe("");
  expect(autoRes.stdout).toContain('"optimized"');
  expect(existsSync(join(autoOut, "photo.webp"))).toBe(true);

  for (const flag of ["-y", "--yes"]) {
    const tag = flag.replace(/-/g, "");
    const out = join(root, `noop-${tag}`, "nested");
    const res = await run(out, [flag, "--width", "16"]);

    expect(res.status).toBe(0);
    expect(res.stderr).toBe("");
    expect(existsSync(join(out, "photo.webp"))).toBe(true);

    const preview = join(root, `noop-dry-${tag}`);
    const dry = await run(preview, [flag, "--dry-run"]);

    expect(dry.status).toBe(0);
    expect(existsSync(preview)).toBe(false);
  }
});

test.concurrent("img inspect --json reports metadata for JPG, PNG, WebP, and animated GIF plus --json-schema", async () => {
  const stillWebp = join(root, "inspect-still.webp");

  await sharp(join(source, "nested", "second.png"))
    .webp()
    .toFile(stillWebp);

  const animGif = join(root, "inspect-anim.gif");

  await createAnimatedGif(animGif);

  const jpgPath = join(source, "photo.jpg");
  const pngPath = join(source, "nested", "second.png");

  const res = await execImg(["inspect", "--json", jpgPath, pngPath, stillWebp, animGif]);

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

  const schemaRes = await execImg(["inspect", "--json-schema"]);

  expect(schemaRes.status).toBe(0);
  const schema = decodeJsonSchema(schemaRes.stdout);

  expect(schema.title).toBe("InspectResult");
  expect(schema.properties).toHaveProperty("frameCount");
});

test.concurrent("--json array contract, --summary-json aggregate totals, and skipped totals", async () => {
  const input = join(source, "photo.jpg");
  const sizesOut = join(root, "json-sizes");
  const aggOut = join(root, "json-summary-agg");

  const [sizesRes, aggRes] = await Promise.all([
    run(sizesOut, ["--sizes", "16,32"], input),
    run(aggOut, ["--sizes", "16,32", "--summary-json"], input),
  ]);

  expect(sizesRes.status).toBe(0);
  const completed = decodeCompleted(sizesRes.stdout);

  expect(completed).toHaveLength(3);

  for (const row of completed) {
    expectMetrics(row, statSync(input).size, statSync(row.output).size);
    expect(row.bytes).toBe(row.outputBytes);
  }

  const skipSummaryRes = await run(sizesOut, ["--sizes", "16,32", "--summary-json"], input);

  expect(skipSummaryRes.status).toBe(0);
  const skipSummary = decodeSummary(skipSummaryRes.stdout).summary;

  expect(skipSummary).toMatchObject({ optimized: 0, skipped: 3, planned: 0, failed: 0 });
  expectMetrics(skipSummary, 0, 0);

  expect(aggRes.status).toBe(0);
  const aggSummary = decodeSummary(aggRes.stdout).summary;

  expect(aggSummary.optimized).toBe(3);
  expectMetrics(
    aggSummary,
    statSync(input).size,
    ["photo.webp", "photo-16.webp", "photo-32.webp"].reduce(
      (total, file) => total + statSync(join(aggOut, file)).size,
      0,
    ),
  );
});

test.concurrent("--summary-json handles mixed success, skip, failure, and blocked overwrite directory", async () => {
  const input = join(source, "photo.jpg");
  const mixedIn = join(root, "summary-mixed-in");
  const mixedOut = join(root, "summary-mixed-out");
  mkdirSync(mixedIn);
  mkdirSync(join(mixedOut, "blocked.webp"), { recursive: true });
  copyFileSync(input, join(mixedIn, "valid.jpg"));
  copyFileSync(input, join(mixedIn, "skip.jpg"));
  copyFileSync(input, join(mixedIn, "blocked.jpg"));
  writeFileSync(join(mixedIn, "broken.png"), "invalid");
  writeFileSync(join(mixedOut, "skip.webp"), "keep");

  const mixedRes = await run(mixedOut, ["--summary-json"], mixedIn);

  expect(mixedRes.status).toBe(1);
  const mixedReport = decodeSummary(mixedRes.stdout);

  expect(mixedReport.summary).toMatchObject({ optimized: 1, skipped: 2, planned: 0, failed: 1 });
  expectMetrics(
    mixedReport.summary,
    statSync(join(mixedIn, "valid.jpg")).size,
    statSync(join(mixedOut, "valid.webp")).size,
  );

  // With --overwrite, blocked.webp directory fails to replace and contributes no savings
  const overwriteFailRes = await run(mixedOut, ["--overwrite", "--summary-json"], mixedIn);

  expect(overwriteFailRes.status).toBe(1);
  expect(decodeSummary(overwriteFailRes.stdout).summary.failed).toBe(2);
  expect(statSync(join(mixedOut, "blocked.webp")).isDirectory()).toBe(true);
});

test.concurrent("negative savings (JPG -> PNG growth) reported in JSON and human output", async () => {
  const input = join(source, "photo.jpg");
  const growthOut = join(root, "summary-growth");

  const [growthRes, humanRes] = await Promise.all([
    run(growthOut, ["--format", "png", "--summary-json"], input),
    execImg(["optimize", "-s", input, "-o", join(root, "summary-human"), "-f", "png"]),
  ]);

  expect(growthRes.status).toBe(0);
  const growthSummary = decodeSummary(growthRes.stdout).summary;

  expect(growthSummary.savedBytes).toBeLessThan(0);
  expect(growthSummary.reductionPercent).toBeLessThan(0);

  expect(humanRes.status).toBe(0);
  expect(humanRes.stdout).toContain(
    `${growthSummary.inputBytes} input bytes -> ${growthSummary.outputBytes} output bytes, ${growthSummary.savedBytes} saved bytes`,
  );
  expect(humanRes.stdout).toContain("Summary: 1 optimized, 0 skipped, 0 planned, 0 failed");
});

test.concurrent("empty dir, --json-schema, and structured JSON error envelope", async () => {
  // Empty directory yields [] and creates nothing
  const emptyDir = join(root, "empty-in");
  const emptyOut = join(root, "empty-out");
  mkdirSync(emptyDir);
  const emptyRes = await run(emptyOut, [], emptyDir);

  expect(emptyRes.status).toBe(0);
  expect(emptyRes.stdout.trim()).toBe("[]");
  expect(emptyRes.stderr).toBe("");
  expect(existsSync(emptyOut)).toBe(false);

  // --json-schema works without -o and prints valid schema
  const schemaRes = await execImg(["optimize", "--json-schema"]);

  expect(schemaRes.status).toBe(0);
  const schema = decodeJsonSchema(schemaRes.stdout);

  expect(schema.title).toBe("ReportEnvelope");
  expect(schema.properties).toHaveProperty("results");
  expect(schema.properties).toHaveProperty("summary");

  // Structured JSON error envelope on stdout for pre-flight/planning failures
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
    const errRes = await execImg(args);

    expect(errRes.status).toBe(1);
    expect(errRes.stderr).toBe("");
    expect(decodeError(errRes.stdout).error.length).toBeGreaterThan(0);
  }
});

test.concurrent("--only-smaller skips outputs >= source bytes and writes genuinely smaller outputs", async () => {
  const tinyPng = join(root, "tiny-solid.png");

  await sharp({ create: { width: 64, height: 64, channels: 3, background: "red" } })
    .png()
    .toFile(tinyPng);

  // TIFF is larger than compressed solid-color PNG -> skipped, no file or empty dir written
  const skipOut = join(root, "only-smaller-skip");
  const skipRes = await run(skipOut, ["--format", "tiff", "--only-smaller"], tinyPng);

  expect(skipRes.status).toBe(0);
  expect(decodeRows(skipRes.stdout)[0]).toMatchObject({ status: "skipped", reason: "not-smaller" });
  expect(existsSync(join(skipOut, "tiny-solid.tiff"))).toBe(false);
  expect(existsSync(skipOut)).toBe(false);

  // Resized WebP of large photo.jpg is much smaller -> optimized
  const okOut = join(root, "only-smaller-ok");
  const okRes = await run(okOut, ["--width", "64", "--only-smaller"], join(source, "photo.jpg"));

  expect(okRes.status).toBe(0);
  expect(decodeRows(okRes.stdout)[0]?.status).toBe("optimized");
  expect(statSync(join(okOut, "photo.webp")).size).toBeLessThan(
    statSync(join(source, "photo.jpg")).size,
  );
});

test.concurrent("animated WebP input is cleanly rejected with exit 1 and clear error message", async () => {
  const animWebp = join(root, "anim-input.webp");

  await sharp(animationPixels, { raw: { width: 40, height: 20, channels: 3, pageHeight: 10 } })
    .webp({ lossless: true, delay: [120, 340], loop: 3 })
    .toFile(animWebp);

  const original = readFileSync(animWebp);

  for (const format of ["webp", "gif"] as const) {
    const out = join(root, `anim-webp-reject-${format}`);
    const res = await run(out, ["--format", format], animWebp);

    expect(res.status).toBe(1);
    const rows = decodeRows(res.stdout);

    expect(rows).toHaveLength(1);
    expect(rows[0]?.status).toBe("failed");
    expect(rows[0]?.error).toContain("Animated WebP");
    expect(existsSync(out)).toBe(false);
  }

  expectBytesEqual(readFileSync(animWebp), original);
});

test.concurrent("img completions bash exits 0 and emits a bash completion script", async () => {
  const res = await execImg(["completions", "bash"]);

  expect(res.status).toBe(0);
  expect(res.stderr).toBe("");
  expect(res.stdout).toContain("img");
  expect(res.stdout).toContain("complete");
});

test.concurrent("img inspect accepts directories, with --recursive for subdirectories", async () => {
  const dir = join(root, "inspect-dir");
  mkdirSync(join(dir, "nested"), { recursive: true });
  copyFileSync(join(source, "nested", "second.png"), join(dir, "a.png"));
  copyFileSync(join(source, "nested", "second.png"), join(dir, "nested", "b.png"));
  writeFileSync(join(dir, "notes.txt"), "not an image");

  const flat = await execImg(["inspect", "inspect-dir", "--json"]);

  expect(flat.status).toBe(0);
  expect(decodeInspect(flat.stdout).map((item) => item.path)).toEqual([
    join("inspect-dir", "a.png"),
  ]);

  const deep = await execImg(["inspect", "inspect-dir", "--recursive", "--json"]);

  expect(decodeInspect(deep.stdout).map((item) => item.path)).toEqual([
    join("inspect-dir", "a.png"),
    join("inspect-dir", "nested", "b.png"),
  ]);

  mkdirSync(join(root, "inspect-empty"));
  const empty = await execImg(["inspect", "inspect-empty", "--json"]);

  expect(empty.status).toBe(0);
  expect(empty.stdout.trim()).toBe("[]");
  expect(empty.stderr).toContain("No supported images in inspect-empty");
});

test.concurrent("human output explains skips and limited sizes, using relative paths unless --verbose", async () => {
  const input = join("input", "nested", "second.png");
  const output = join("human-out", "second.png");
  const args = ["optimize", input, "-o", "human-out", "--width", "2000"];

  const first = await execImg(args);

  expect(first.status).toBe(0);
  expect(first.stdout).toContain(`optimized: ${input} -> ${output} (`);
  expect(first.stdout).toContain(
    "output is 567x324 because the source is too small for the requested width 2000; use --upscale",
  );
  expect(first.stdout).not.toContain(root);

  const again = await execImg(args);

  expect(again.status).toBe(0);
  expect(again.stdout).toContain(
    `skipped: ${input} -> ${output} (output exists; use --overwrite to replace it)`,
  );

  const verbose = await execImg([...args, "--verbose"]);

  expect(verbose.stdout).toContain(`skipped: ${join(root, input)} -> ${join(root, output)}`);

  const skipped = decodeRows((await execImg([...args, "--json"])).stdout);

  expect(skipped[0]).toMatchObject({ source: join(root, input), reason: "output-exists" });

  const dryRun = decodeRows((await execImg([...args, "--dry-run", "--json"])).stdout);

  expect(dryRun[0]).toMatchObject({ status: "skipped", reason: "output-exists" });

  const preview = decodeRows(
    (await execImg([...args, "--overwrite", "--dry-run", "--json"])).stdout,
  );

  expect(preview[0]?.status).toBe("planned");
  expect(preview[0]?.notice).toContain("output is 567x324");

  const enlarged = decodeRows(
    (await execImg([...args, "--overwrite", "--upscale", "--dry-run", "--json"])).stdout,
  );

  expect(enlarged[0]?.notice).toBeUndefined();
});
