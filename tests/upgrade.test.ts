import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { gzipSync } from "node:zlib";
import { afterAll, expect, test } from "vite-plus/test";

const releaseBin = resolve("target/release/img");

const root = mkdtempSync(join(tmpdir(), "img-upgrade-test-"));

afterAll(() => rmSync(root, { recursive: true, force: true }));

interface ExecResult {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

interface UpgradeReport {
  readonly status: "up-to-date" | "update-available" | "upgraded";
  readonly currentVersion: string;
  readonly targetVersion: string;
  readonly target: string;
  readonly binaryPath: string;
  readonly downloadUrl?: string;
  readonly sha256?: string;
}

interface ErrorEnvelope {
  readonly error: string;
}

interface JsonSchemaDoc {
  readonly title: string;
  readonly type: string;
  readonly properties: Record<string, { readonly type?: string | ReadonlyArray<string> }>;
}

const parseJson = <T>(text: string): T =>
  // SAFETY: test-only JSON parse of CLI stdout; fields are asserted by expect().
  JSON.parse(text) as T;

const execBinary = (
  binPath: string,
  args: ReadonlyArray<string>,
  apiBase?: string,
): Promise<ExecResult> =>
  new Promise((resolvePromise, reject) => {
    const env =
      apiBase !== undefined
        ? { ...process.env, IMG_UPGRADE_API_BASE: apiBase }
        : { ...process.env };

    const child = spawn(binPath, args, {
      cwd: root,
      env,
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

const currentRustTarget = (): string => {
  if (process.platform === "linux" && process.arch === "x64") {
    return "x86_64-unknown-linux-gnu";
  }

  if (process.platform === "linux" && process.arch === "arm64") {
    return "aarch64-unknown-linux-gnu";
  }

  if (process.platform === "darwin" && process.arch === "arm64") {
    return "aarch64-apple-darwin";
  }

  if (process.platform === "darwin" && process.arch === "x64") {
    return "x86_64-apple-darwin";
  }

  throw new Error(`Unsupported test platform: ${process.platform}/${process.arch}`);
};

const buildTarGz = (entryPath: string, content: Buffer): Buffer => {
  const header = Buffer.alloc(512, 0);
  header.write(entryPath, 0, Math.min(entryPath.length, 100), "utf8");
  header.write("0000755\0", 100, 8, "ascii");
  header.write("0000000\0", 108, 8, "ascii");
  header.write("0000000\0", 116, 8, "ascii");
  header.write(`${content.length.toString(8).padStart(11, "0")}\0`, 124, 12, "ascii");
  header.write("00000000000\0", 136, 12, "ascii");
  header.write("        ", 148, 8, "ascii");
  header.write("0", 156, 1, "ascii");
  header.write("ustar\0", 257, 6, "ascii");
  header.write("00", 263, 2, "ascii");

  let checksum = 0;

  for (const byte of header) {
    checksum += byte;
  }

  header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148, 8, "ascii");

  const remainder = content.length % 512;
  const padding = remainder === 0 ? Buffer.alloc(0) : Buffer.alloc(512 - remainder, 0);
  const trailer = Buffer.alloc(1024, 0);

  return gzipSync(Buffer.concat([header, content, padding, trailer]));
};

const sha256Hex = (data: Buffer): string => createHash("sha256").update(data).digest("hex");

const startMockReleaseServer = async (
  tag: string,
  archiveName: string,
  archiveBytes: Buffer,
  checksumText: string,
): Promise<{
  readonly baseUrl: string;
  readonly close: () => Promise<void>;
}> => {
  let baseUrl = "";

  const server = createServer((req, res) => {
    const url = req.url ?? "";

    if (
      url === "/repos/plagueoss/img/releases/latest" ||
      url === `/repos/plagueoss/img/releases/tags/${tag}`
    ) {
      res.setHeader("content-type", "application/json");
      res.end(
        JSON.stringify({
          tag_name: tag,
          assets: [
            {
              name: archiveName,
              browser_download_url: `${baseUrl}/downloads/${archiveName}`,
            },
            {
              name: "SHA256SUMS.txt",
              browser_download_url: `${baseUrl}/downloads/SHA256SUMS.txt`,
            },
          ],
        }),
      );

      return;
    }

    if (url === `/downloads/${archiveName}`) {
      res.setHeader("content-type", "application/gzip");
      res.end(archiveBytes);

      return;
    }

    if (url === "/downloads/SHA256SUMS.txt") {
      res.setHeader("content-type", "text/plain");
      res.end(checksumText);

      return;
    }

    res.statusCode = 404;
    res.end("not found");
  });

  await new Promise<void>((resolveReady) => {
    server.listen(0, "127.0.0.1", () => resolveReady());
  });

  // SAFETY: server.listen on 127.0.0.1 always binds an AddressInfo TCP socket.
  const addr = server.address() as AddressInfo;
  baseUrl = `http://127.0.0.1:${addr.port}`;

  return {
    baseUrl,
    close: () =>
      new Promise<void>((resolveClose, rejectClose) => {
        server.close((err) => (err !== undefined ? rejectClose(err) : resolveClose()));
      }),
  };
};

const copyBinaryToTemp = (label: string): string => {
  const dir = mkdtempSync(join(root, `${label}-`));
  const copied = join(dir, "img");
  copyFileSync(releaseBin, copied);
  chmodSync(copied, 0o755);

  return copied;
};

test.concurrent("img upgrade --json-schema emits UpgradeReport schema", async () => {
  const res = await execBinary(releaseBin, ["upgrade", "--json-schema"]);

  expect(res.status).toBe(0);
  expect(res.stderr).toBe("");
  const schema = parseJson<JsonSchemaDoc>(res.stdout);

  expect(schema.title).toBe("UpgradeReport");
  expect(schema.type).toBe("object");
  expect(schema.properties.status).toBeDefined();
  expect(schema.properties.currentVersion).toBeDefined();
  expect(schema.properties.targetVersion).toBeDefined();
});

test.concurrent("img upgrade --check reports update-available without modifying binary", async () => {
  const target = currentRustTarget();
  const version = "9.9.9";
  const archiveName = `img-v${version}-${target}.tar.gz`;
  const archive = buildTarGz(`img-v${version}-${target}/img`, Buffer.from("#!/bin/sh\necho new\n"));
  const checksums = `${sha256Hex(archive)}  ${archiveName}\n`;
  const server = await startMockReleaseServer(`v${version}`, archiveName, archive, checksums);

  try {
    const binCopy = copyBinaryToTemp("check-only");
    const before = readFileSync(binCopy);
    const res = await execBinary(binCopy, ["upgrade", "--check", "--json"], server.baseUrl);

    expect(res.status).toBe(0);
    const report = parseJson<UpgradeReport>(res.stdout);

    expect(report.status).toBe("update-available");
    expect(report.targetVersion).toBe(version);
    expect(report.target).toBe(target);
    expect(report.downloadUrl).toContain(archiveName);
    expect(readFileSync(binCopy).equals(before)).toBe(true);
  } finally {
    await server.close();
  }
});

test.concurrent("img upgrade reports up-to-date when already on latest version", async () => {
  const versionRes = await execBinary(releaseBin, ["--version"]);
  const currentVersion = versionRes.stdout.trim().split(/\s+/).at(-1) ?? "";
  const target = currentRustTarget();
  const archiveName = `img-v${currentVersion}-${target}.tar.gz`;
  const archive = buildTarGz(`img-v${currentVersion}-${target}/img`, Buffer.from("unused"));
  const checksums = `${sha256Hex(archive)}  ${archiveName}\n`;

  const server = await startMockReleaseServer(
    `v${currentVersion}`,
    archiveName,
    archive,
    checksums,
  );

  try {
    const binCopy = copyBinaryToTemp("up-to-date");
    const res = await execBinary(binCopy, ["upgrade", "--json"], server.baseUrl);

    expect(res.status).toBe(0);
    const report = parseJson<UpgradeReport>(res.stdout);

    expect(report.status).toBe("up-to-date");
    expect(report.currentVersion).toBe(currentVersion);
    expect(report.targetVersion).toBe(currentVersion);
  } finally {
    await server.close();
  }
});

test.concurrent("img upgrade downloads, verifies SHA-256, and replaces the binary", async () => {
  const target = currentRustTarget();
  const version = "9.9.9";
  const archiveName = `img-v${version}-${target}.tar.gz`;
  const fakeScript = Buffer.from("#!/bin/sh\necho upgraded-img-9.9.9\n");
  const archive = buildTarGz(`img-v${version}-${target}/img`, fakeScript);
  const digest = sha256Hex(archive);
  const checksums = `${digest}  ${archiveName}\n`;
  const server = await startMockReleaseServer(`v${version}`, archiveName, archive, checksums);

  try {
    const binCopy = copyBinaryToTemp("self-replace");
    const res = await execBinary(binCopy, ["upgrade", "--json"], server.baseUrl);

    expect(res.status).toBe(0);
    const report = parseJson<UpgradeReport>(res.stdout);

    expect(report.status).toBe("upgraded");
    expect(report.targetVersion).toBe(version);
    expect(report.sha256).toBe(digest);

    const verify = await execBinary(binCopy, []);

    expect(verify.status).toBe(0);
    expect(verify.stdout.trim()).toBe("upgraded-img-9.9.9");
  } finally {
    await server.close();
  }
});

test.concurrent("img upgrade aborts and preserves binary when SHA-256 does not match", async () => {
  const target = currentRustTarget();
  const version = "9.9.9";
  const archiveName = `img-v${version}-${target}.tar.gz`;
  const archive = buildTarGz(`img-v${version}-${target}/img`, Buffer.from("#!/bin/sh\necho bad\n"));
  const badChecksums = `${"0".repeat(64)}  ${archiveName}\n`;
  const server = await startMockReleaseServer(`v${version}`, archiveName, archive, badChecksums);

  try {
    const binCopy = copyBinaryToTemp("bad-sha");
    const before = readFileSync(binCopy);
    const res = await execBinary(binCopy, ["upgrade", "--json"], server.baseUrl);

    expect(res.status).toBe(1);
    const envelope = parseJson<ErrorEnvelope>(res.stdout);

    expect(envelope.error).toContain("SHA-256 checksum mismatch");
    expect(readFileSync(binCopy).equals(before)).toBe(true);
  } finally {
    await server.close();
  }
});

test.concurrent("img upgrade --version installs an explicit release tag and --force reinstalls", async () => {
  const versionRes = await execBinary(releaseBin, ["--version"]);
  const currentVersion = versionRes.stdout.trim().split(/\s+/).at(-1) ?? "";
  const target = currentRustTarget();
  const archiveName = `img-v${currentVersion}-${target}.tar.gz`;
  const fakeScript = Buffer.from("#!/bin/sh\necho forced-reinstall\n");
  const archive = buildTarGz(`img-v${currentVersion}-${target}/img`, fakeScript);
  const digest = sha256Hex(archive);
  const checksums = `${digest}  ${archiveName}\n`;

  const server = await startMockReleaseServer(
    `v${currentVersion}`,
    archiveName,
    archive,
    checksums,
  );

  try {
    const binCopy = copyBinaryToTemp("force-version");

    const res = await execBinary(
      binCopy,
      ["upgrade", "--version", currentVersion, "--force", "--json"],
      server.baseUrl,
    );

    expect(res.status).toBe(0);
    const report = parseJson<UpgradeReport>(res.stdout);

    expect(report.status).toBe("upgraded");
    expect(report.targetVersion).toBe(currentVersion);
    expect(report.sha256).toBe(digest);

    const verify = await execBinary(binCopy, []);

    expect(verify.status).toBe(0);
    expect(verify.stdout.trim()).toBe("forced-reinstall");
  } finally {
    await server.close();
  }
});
