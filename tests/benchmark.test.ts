import sharp from "sharp";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { afterAll, expect, test } from "vite-plus/test";

interface SummaryEntry {
  readonly case: string;
  readonly variant: string;
  readonly n: number;
  readonly optimized: number;
  readonly failures: number;
}

interface OutputEntry {
  readonly bytes: number;
  readonly width: number;
  readonly height: number;
  readonly alphaError: number;
  readonly sha256: string;
}

interface RunRow {
  readonly variant: string;
  readonly prime: boolean;
  readonly optimized: number;
  readonly failures: number;
  readonly cpu_seconds: null;
  readonly output_bytes: number;
  readonly outputs: ReadonlyArray<OutputEntry>;
}

interface EnvironmentSnapshot {
  readonly pool: string | null;
  readonly cache: string | null;
  readonly disabled: string | null;
  readonly removed: string | null;
}

interface SpawnResult {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

const parseJson = <T>(text: string): T =>
  // SAFETY: test-only JSON parse of benchmark output; values are asserted by expect().
  JSON.parse(text) as T;

const readJson = <T>(file: string): T => parseJson<T>(readFileSync(file, "utf8"));

const root = mkdtempSync(join(tmpdir(), "image-benchmark-test-"));

const benchmark = resolve("tools/bench/cli.ts");

const helper = join(root, "encode.cjs");

writeFileSync(
  helper,
  `const sharp = require(${JSON.stringify(resolve("node_modules/sharp"))});
const encode = JSON.stringify;
const fs = require('node:fs/promises');
const path = require('node:path');
const argv = process.argv.slice(2);
const value = flag => argv[argv.indexOf(flag) + 1];
const source = value('-s');
const output = value('-o');
(async () => {
  await fs.writeFile(path.join(output, 'environment.json'), encode({
    pool: process.env.UV_THREADPOOL_SIZE ?? null,
    cache: process.env.NODE_COMPILE_CACHE ?? null,
    disabled: process.env.NODE_DISABLE_COMPILE_CACHE ?? null,
    removed: process.env.BENCHMARK_TEST_REMOVE ?? null
  }));
  const quality = Number(process.env.BENCHMARK_TEST_QUALITY ?? '80');
  await sharp(source).rotate().webp({ quality, effort: 4 }).toFile(path.join(output, path.parse(source).name + '.webp'));
  const mode = process.env.BENCHMARK_TEST_MODE;
  console.log(encode({ summary: { optimized: mode === 'counts' ? 0 : 1, failed: 0, skipped: 0 } }));
  if (mode === 'exit') {
    process.stderr.write('intentional child failure');
    process.exitCode = 7;
  }
})().catch(error => { process.stderr.write(String(error)); process.exitCode = 1; });`,
);

const spawnNode = (args: ReadonlyArray<string>): Promise<SpawnResult> =>
  new Promise((resolvePromise, reject) => {
    const child = spawn(process.execPath, args, {
      cwd: resolve("."),
      stdio: ["ignore", "pipe", "pipe"],
    });

    const stdoutChunks: Array<Buffer> = [];
    const stderrChunks: Array<Buffer> = [];
    let settled = false;

    const timer = setTimeout(() => {
      if (!settled) {
        settled = true;
        child.kill("SIGKILL");
        reject(new Error(`node timed out after 25000ms: ${args.join(" ")}`));
      }
    }, 25000);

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

const run = async (config: string, name: string, launcher = benchmark) => {
  const file = join(root, `${name}.json`);
  writeFileSync(file, config);

  const output = join(root, name);

  const result = await spawnNode([
    "--experimental-strip-types",
    launcher,
    file,
    "--output",
    output,
  ]);

  return { output, result };
};

const lines = (file: string) =>
  readFileSync(file, "utf8")
    .trim()
    .split("\n")
    .map((line) => parseJson<RunRow>(line));

afterAll(() => rmSync(root, { recursive: true, force: true }));

test.concurrent("benchmark excludes cache priming and preserves output and environment contracts", async () => {
  const launcher = join(root, "inherited-environment.cjs");
  writeFileSync(
    launcher,
    `process.env.UV_THREADPOOL_SIZE = '2';
process.env.NODE_COMPILE_CACHE = ${JSON.stringify(join(root, "inherited-cache"))};
process.env.NODE_DISABLE_COMPILE_CACHE = '1';
process.env.BENCHMARK_TEST_REMOVE = 'inherited';
process.argv[1] = ${JSON.stringify(benchmark)};
import(${JSON.stringify(pathToFileURL(benchmark).href)}).catch(error => { console.error(error); process.exitCode = 1; });`,
  );

  const { output, result } = await run(
    JSON.stringify({
      cases: ["small"],
      rounds: 1,
      variants: [
        { name: "warm", command: [process.execPath, helper], cache: "warm" },
        {
          name: "cold",
          command: [process.execPath, helper],
          cache: "cold",
          env: { UV_THREADPOOL_SIZE: "3", BENCHMARK_TEST_REMOVE: null },
        },
      ],
    }),
    "cache-and-environment",
    launcher,
  );

  expect(result.status, result.stderr).toBe(0);
  expect(readJson<ReadonlyArray<SummaryEntry>>(join(output, "summary.json"))).toMatchObject([
    { case: "small", variant: "warm", n: 1, optimized: 1, failures: 0 },
    { case: "small", variant: "cold", n: 1, optimized: 1, failures: 0 },
  ]);

  const rows = readJson<ReadonlyArray<RunRow>>(join(output, "runs.json"));
  const journal = lines(join(output, "runs.jsonl"));

  expect(rows).toHaveLength(2);
  expect(rows.every((row) => !row.prime && row.cpu_seconds === null)).toBe(true);
  expect(journal).toHaveLength(3);
  expect(journal.filter((row) => row.prime)).toHaveLength(1);
  expect(rows.map((row) => row.outputs)).toEqual([rows[0]?.outputs, rows[0]?.outputs]);

  for (const name of ["warm", "cold"]) {
    const directory = join(output, `small-${name}-0`);
    const image = join(directory, "test2.webp");

    const decoded = await sharp(image).raw().toBuffer({ resolveWithObject: true });

    expect(decoded.info.width).toBe(567);
    expect(decoded.info.height).toBe(324);
    expect(decoded.data.length).toBeGreaterThan(0);

    const bytes = readFileSync(image);

    expect(rows).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          variant: name,
          output_bytes: bytes.length,
          outputs: [
            expect.objectContaining({
              bytes: bytes.length,
              width: 567,
              height: 324,
              alphaError: 0,
              sha256: createHash("sha256").update(bytes).digest("hex"),
            }),
          ],
        }),
      ]),
    );

    const environment = readJson<EnvironmentSnapshot>(join(directory, "environment.json"));

    expect(environment.pool).toBe(name === "warm" ? null : "3");
    expect(environment.disabled).toBeNull();
    expect(environment.removed).toBe(name === "warm" ? "inherited" : null);
    expect(environment.cache).toBe(
      join(output, name === "warm" ? "warm-cache-warm" : "cold-cache-small-cold-0"),
    );
  }
});

test.concurrent("benchmark rejects an existing output tree without modifying it", async () => {
  const output = join(root, "existing");
  mkdirSync(output);
  writeFileSync(join(output, "sentinel.txt"), "keep me");

  const { result } = await run(
    JSON.stringify({ cases: ["help"], rounds: 1, variants: [{ name: "cli" }] }),
    "existing",
  );

  expect(result.status).not.toBe(0);
  expect(readdirSync(output)).toEqual(["sentinel.txt"]);
  expect(readFileSync(join(output, "sentinel.txt"), "utf8")).toBe("keep me");
});

test.concurrent("benchmark creates missing ancestors for a fresh output tree", async () => {
  const file = join(root, "nested-output.json");
  const output = join(root, "missing-parent", "nested", "results");
  writeFileSync(file, JSON.stringify({ cases: ["help"], rounds: 1, variants: [{ name: "cli" }] }));

  const result = await spawnNode([
    "--experimental-strip-types",
    benchmark,
    file,
    "--output",
    output,
  ]);

  expect(result.status, result.stderr).toBe(0);
  expect(readJson<ReadonlyArray<SummaryEntry>>(join(output, "summary.json"))).toMatchObject([
    { case: "help", variant: "cli", n: 1, optimized: 0, failures: 0 },
  ]);
});

test.concurrent.each(["exit", "counts"])(
  "benchmark records a child %s failure without a success summary",
  async (mode) => {
    const { output, result } = await run(
      JSON.stringify({
        cases: ["small"],
        rounds: 1,
        variants: [
          { name: "good", command: [process.execPath, helper] },
          {
            name: "bad",
            command: [process.execPath, helper],
            env: { BENCHMARK_TEST_MODE: mode },
          },
        ],
      }),
      `failure-${mode}`,
    );

    expect(result.status).not.toBe(0);
    expect(readFileSync(join(output, "failure.txt"), "utf8").trim()).not.toBe("");
    expect(existsSync(join(output, "summary.json"))).toBe(false);
    expect(existsSync(join(output, "runs.json"))).toBe(false);
    expect(lines(join(output, "runs.jsonl"))).toHaveLength(1);
  },
);

test.concurrent("benchmark rejects different bytes from otherwise valid image variants", async () => {
  const { output, result } = await run(
    JSON.stringify({
      cases: ["small"],
      rounds: 1,
      variants: [
        { name: "quality80", command: [process.execPath, helper] },
        {
          name: "quality90",
          command: [process.execPath, helper],
          env: { BENCHMARK_TEST_QUALITY: "90" },
        },
      ],
    }),
    "different-output",
  );

  expect(result.status).not.toBe(0);
  expect(existsSync(join(output, "summary.json"))).toBe(false);
  expect(readFileSync(join(output, "failure.txt"), "utf8").trim()).not.toBe("");
  expect(lines(join(output, "runs.jsonl"))).toHaveLength(1);
});

test.concurrent("benchmark covers every kind of work of the built CLI", async () => {
  const command = [resolve("target/release/img")];
  const cases = ["png", "tiff", "gif", "rotated", "inspect", "dry-run", "move"];

  const { output, result } = await run(
    JSON.stringify({ cases, rounds: 1, variants: [{ name: "cli", command }] }),
    "every-kind",
  );

  expect(result.status, result.stderr).toBe(0);

  const summary = readJson<ReadonlyArray<SummaryEntry>>(join(output, "summary.json"));

  expect(summary.map((entry) => [entry.case, entry.optimized])).toEqual([
    ["png", 1],
    ["tiff", 1],
    ["gif", 1],
    ["rotated", 1],
    ["inspect", 0],
    ["dry-run", 0],
    ["move", 200],
  ]);
  expect(readdirSync(join(output, "move-cli-0-archive"))).toHaveLength(200);
  expect(readdirSync(join(output, "move-cli-0-sources"))).toHaveLength(0);
});

test.concurrent("benchmark accepts another PNG compression but no other pixels", async () => {
  const command = [resolve("target/release/img")];

  const compare = (name: string, flags: ReadonlyArray<string>) =>
    run(
      JSON.stringify({
        cases: ["png-resize"],
        rounds: 1,
        variants: [
          { name: "best", command },
          { name: "other", command, flags },
        ],
      }),
      name,
    );

  const [faster, different] = await Promise.all([
    compare("other-compression", ["--compression", "2"]),
    compare("other-pixels", ["--palette"]),
  ]);

  expect(faster.result.status, faster.result.stderr).toBe(0);

  const [best, other] = readJson<ReadonlyArray<RunRow>>(join(faster.output, "runs.json"));

  expect(best?.output_bytes).not.toBe(other?.output_bytes);
  expect(different.result.status).not.toBe(0);
  expect(readFileSync(join(different.output, "failure.txt"), "utf8")).toContain("Output changed");
});

test.concurrent("benchmark does not time other tools on work they cannot do", async () => {
  const { output, result } = await run(
    JSON.stringify({
      cases: ["png"],
      rounds: 1,
      variants: [{ name: "native", kind: "cwebp", command: ["cwebp"] }],
    }),
    "native-png",
  );

  expect(result.status).not.toBe(0);
  expect(readFileSync(join(output, "failure.txt"), "utf8")).toContain("cwebp cannot run png");
});
