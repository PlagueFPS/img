#!/usr/bin/env node

import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");

const REPOSITORY = {
  type: "git",
  url: "git+https://github.com/PlagueFPS/img.git",
};
const HOMEPAGE = "https://github.com/PlagueFPS/img#readme";
const BUGS = {
  url: "https://github.com/PlagueFPS/img/issues",
};
const PUBLISH_CONFIG = {
  access: "public",
};

const TARGETS = [
  {
    target: "x86_64-unknown-linux-gnu",
    dirName: "img-linux-x64-gnu",
    pkgName: "@plaguefps/img-linux-x64-gnu",
    os: ["linux"],
    cpu: ["x64"],
    libc: ["glibc"],
    binName: "img",
  },
  {
    target: "aarch64-unknown-linux-gnu",
    dirName: "img-linux-arm64-gnu",
    pkgName: "@plaguefps/img-linux-arm64-gnu",
    os: ["linux"],
    cpu: ["arm64"],
    libc: ["glibc"],
    binName: "img",
  },
  {
    target: "aarch64-apple-darwin",
    dirName: "img-darwin-arm64",
    pkgName: "@plaguefps/img-darwin-arm64",
    os: ["darwin"],
    cpu: ["arm64"],
    binName: "img",
  },
  {
    target: "x86_64-apple-darwin",
    dirName: "img-darwin-x64",
    pkgName: "@plaguefps/img-darwin-x64",
    os: ["darwin"],
    cpu: ["x64"],
    binName: "img",
  },
  {
    target: "x86_64-pc-windows-msvc",
    dirName: "img-win32-x64-msvc",
    pkgName: "@plaguefps/img-win32-x64-msvc",
    os: ["win32"],
    cpu: ["x64"],
    binName: "img.exe",
  },
];

const THIRD_PARTY_LICENSES = [
  {
    src: join(REPO_ROOT, "crates", "img-webp", "LICENSE"),
    destName: "img-webp-LICENSE",
  },
  {
    src: join(REPO_ROOT, "crates", "img-highway", "LICENSE"),
    destName: "img-highway-LICENSE",
  },
];

function fail(message) {
  process.stderr.write(`stage-npm-packages: ${message}\n`);
  process.exit(1);
}

function assertExists(filePath, label) {
  if (!existsSync(filePath)) {
    fail(`Missing ${label}: ${filePath}`);
  }
}

function writeJson(filePath, data) {
  writeFileSync(filePath, `${JSON.stringify(data, null, 2)}\n`, "utf8");
}

function copyLicenses(pkgDir) {
  const rootLicense = join(REPO_ROOT, "LICENSE");
  assertExists(rootLicense, "LICENSE");
  copyFileSync(rootLicense, join(pkgDir, "LICENSE"));

  const thirdPartyDir = join(pkgDir, "THIRD_PARTY_LICENSES");
  mkdirSync(thirdPartyDir, { recursive: true });
  for (const item of THIRD_PARTY_LICENSES) {
    assertExists(item.src, item.destName);
    copyFileSync(item.src, join(thirdPartyDir, item.destName));
  }
}

function stagePlatformPackage(entry, version, binariesDir, outDir) {
  const srcBin = join(binariesDir, entry.target, entry.binName);
  assertExists(srcBin, `binary for ${entry.target}`);

  const pkgDir = join(outDir, entry.dirName);
  rmSync(pkgDir, { recursive: true, force: true });
  mkdirSync(join(pkgDir, "bin"), { recursive: true });

  const destBin = join(pkgDir, "bin", entry.binName);
  copyFileSync(srcBin, destBin);
  chmodSync(destBin, 0o755);

  copyLicenses(pkgDir);

  const manifest = {
    name: entry.pkgName,
    version,
    description: `Native binary for @plaguefps/img (${entry.target}).`,
    license: "MIT",
    repository: REPOSITORY,
    homepage: HOMEPAGE,
    bugs: BUGS,
    os: entry.os,
    cpu: entry.cpu,
    files: ["bin", "LICENSE", "THIRD_PARTY_LICENSES"],
    publishConfig: PUBLISH_CONFIG,
  };
  if (entry.libc) {
    manifest.libc = entry.libc;
  }

  writeJson(join(pkgDir, "package.json"), manifest);
  return pkgDir;
}

function stageRootPackage(version, outDir) {
  const launcherSrc = join(REPO_ROOT, "npm", "img", "bin", "img.mjs");
  const readmeSrc = join(REPO_ROOT, "README.md");
  const changelogSrc = join(REPO_ROOT, "CHANGELOG.md");

  assertExists(launcherSrc, "launcher script");
  assertExists(readmeSrc, "README.md");
  assertExists(changelogSrc, "CHANGELOG.md");

  const pkgDir = join(outDir, "img");
  rmSync(pkgDir, { recursive: true, force: true });
  mkdirSync(join(pkgDir, "bin"), { recursive: true });

  const launcherDest = join(pkgDir, "bin", "img.mjs");
  copyFileSync(launcherSrc, launcherDest);
  chmodSync(launcherDest, 0o755);

  copyFileSync(readmeSrc, join(pkgDir, "README.md"));
  copyFileSync(changelogSrc, join(pkgDir, "CHANGELOG.md"));
  copyLicenses(pkgDir);

  const optionalDependencies = Object.fromEntries(
    TARGETS.map((entry) => [entry.pkgName, version]),
  );

  const manifest = {
    name: "@plaguefps/img",
    version,
    description: "An agent-friendly image optimization CLI.",
    license: "MIT",
    repository: REPOSITORY,
    homepage: HOMEPAGE,
    bugs: BUGS,
    type: "module",
    bin: {
      img: "bin/img.mjs",
    },
    files: [
      "bin",
      "README.md",
      "CHANGELOG.md",
      "LICENSE",
      "THIRD_PARTY_LICENSES",
    ],
    engines: {
      node: ">=18.0.0",
    },
    optionalDependencies,
    publishConfig: PUBLISH_CONFIG,
  };

  writeJson(join(pkgDir, "package.json"), manifest);
  return pkgDir;
}

function main() {
  const { values } = parseArgs({
    options: {
      version: { type: "string" },
      "binaries-dir": { type: "string" },
      "out-dir": { type: "string", default: "dist-npm" },
      target: { type: "string" },
      help: { type: "boolean", short: "h", default: false },
    },
    strict: true,
  });

  if (values.help) {
    process.stdout.write(
      "Usage: stage-npm-packages.mjs --version <semver> --binaries-dir <dir> [--out-dir <dir>] [--target <rust-target>]\n",
    );
    return;
  }

  const version = values.version?.trim();
  if (!version) {
    fail("Missing required --version <semver>");
  }
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version)) {
    fail(`Invalid semver version: ${version}`);
  }

  const binariesDir = values["binaries-dir"]?.trim();
  if (!binariesDir) {
    fail("Missing required --binaries-dir <dir>");
  }

  const resolvedBinariesDir = resolve(binariesDir);
  const resolvedOutDir = resolve(values["out-dir"] ?? "dist-npm");

  let selectedTargets = TARGETS;
  if (values.target) {
    const match = TARGETS.find((entry) => entry.target === values.target);
    if (!match) {
      const valid = TARGETS.map((entry) => entry.target).join(", ");
      fail(`Unknown --target "${values.target}". Expected one of: ${valid}`);
    }
    selectedTargets = [match];
  }

  mkdirSync(resolvedOutDir, { recursive: true });

  const staged = [];
  for (const entry of selectedTargets) {
    staged.push(
      stagePlatformPackage(entry, version, resolvedBinariesDir, resolvedOutDir),
    );
  }
  staged.push(stageRootPackage(version, resolvedOutDir));

  for (const dir of staged) {
    process.stdout.write(`staged ${dir}\n`);
  }
}

main();
