#!/usr/bin/env node

// Copies the package.json version into Cargo.toml and Cargo.lock, because the
// binary reports its Cargo version. With --check, only reports a mismatch.

import { readFileSync, writeFileSync } from "node:fs";
import process from "node:process";

const check = process.argv.includes("--check");
const root = new URL("../", import.meta.url);
const { version } = JSON.parse(readFileSync(new URL("package.json", root), "utf8"));

function syncManifest(text) {
  const pattern = /(\[workspace\.package\][^[]*?\nversion = ")[^"]+(")/;
  if (!pattern.test(text)) throw new Error("Cargo.toml has no [workspace.package] version");
  return text.replace(pattern, `$1${version}$2`);
}

// Workspace members are the only lockfile packages without a `source`.
function syncLockfile(text) {
  return text
    .split("\n[[package]]\n")
    .map((block, index) =>
      index === 0 || /^source = /m.test(block)
        ? block
        : block.replace(/^version = "[^"]+"/m, `version = "${version}"`),
    )
    .join("\n[[package]]\n");
}

const stale = [];

for (const [file, sync] of [
  ["Cargo.toml", syncManifest],
  ["Cargo.lock", syncLockfile],
]) {
  const url = new URL(file, root);
  const before = readFileSync(url, "utf8");
  const after = sync(before);
  if (before === after) continue;
  stale.push(file);
  if (!check) writeFileSync(url, after);
}

if (check && stale.length > 0) {
  process.stderr.write(
    `${stale.join(" and ")} do not match package.json version ${version}. Run: node scripts/sync-cargo-version.mjs\n`,
  );
  process.exit(1);
}
