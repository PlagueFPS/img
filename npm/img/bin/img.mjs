#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const RELEASES_URL = "https://github.com/plagueoss/img/releases";

const PLATFORMS = {
  "linux:x64": { pkg: "@plaguefps/img-linux-x64-gnu", bin: "bin/img" },
  "linux:arm64": { pkg: "@plaguefps/img-linux-arm64-gnu", bin: "bin/img" },
  "darwin:arm64": { pkg: "@plaguefps/img-darwin-arm64", bin: "bin/img" },
  "darwin:x64": { pkg: "@plaguefps/img-darwin-x64", bin: "bin/img" },
  "win32:x64": { pkg: "@plaguefps/img-win32-x64-msvc", bin: "bin/img.exe" },
};

function fail(message) {
  process.stderr.write(`img: ${message}\n`);
  process.exit(1);
}

function resolveBinary() {
  const override = process.env.IMG_BINARY_PATH?.trim();

  if (override) {
    if (!existsSync(override)) {
      fail(`IMG_BINARY_PATH points to a missing file: ${override}`);
    }

    return override;
  }

  const key = `${process.platform}:${process.arch}`;
  const target = PLATFORMS[key];

  if (!target) {
    const supported = Object.keys(PLATFORMS).join(", ");
    fail(
      `Unsupported platform ${process.platform}/${process.arch}.\n` +
        `Supported platforms: ${supported}.\n` +
        `You can download a standalone binary or build from source at ${RELEASES_URL} ` +
        `and set IMG_BINARY_PATH to its path.`,
    );
  }

  const require = createRequire(import.meta.url);
  let pkgJsonPath;

  try {
    pkgJsonPath = require.resolve(`${target.pkg}/package.json`);
  } catch {
    // Allow running directly from a local repository checkout where target/release/img exists.
    const repoBinary = resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../..",
      "target",
      "release",
      process.platform === "win32" ? "img.exe" : "img",
    );
    if (existsSync(repoBinary)) {
      return repoBinary;
    }

    fail(
      `Optional platform package ${target.pkg} is not installed.\n` +
        `This commonly happens when installing with --no-optional, --omit=optional, ` +
        `or on an unsupported libc (Linux requires glibc).\n` +
        `Reinstall with optional dependencies enabled (e.g. "npm install @plaguefps/img"), ` +
        `or download the standalone binary from ${RELEASES_URL} and set IMG_BINARY_PATH.`,
    );
  }

  const binPath = join(dirname(pkgJsonPath), target.bin);

  if (!existsSync(binPath)) {
    fail(
      `Expected native binary not found at ${binPath} (from ${target.pkg}).\n` +
        `Try reinstalling @plaguefps/img or downloading the binary from ${RELEASES_URL}.`,
    );
  }

  return binPath;
}

const binPath = resolveBinary();

const result = spawnSync(binPath, process.argv.slice(2), { stdio: "inherit" });

if (result.error) {
  fail(`Failed to execute ${binPath}: ${result.error.message}`);
}

if (result.signal) {
  process.kill(process.pid, result.signal);
}

process.exit(result.status ?? 1);
