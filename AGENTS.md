# Image Optimizer CLI

This is a Rust command-line interface (CLI) tool (`img`) designed to optimize images for applications and coding agents. It supports JPEG, PNG, WebP, AVIF, TIFF, GIF, and SVG inputs with Highway-accelerated WebP encoding, SIMD resizing, and strict file-safety invariants.

## Tooling

- Rust workspace (`crates/*`) for the CLI binary, safety engine, pipeline, and codecs.
- [`vite-plus`](https://viteplus.dev/llms.txt) (`vp`) for the black-box CLI parity tests (`tests/cli.test.ts`), benchmark driver (`tools/bench/`), and repo JS/TS checks.

## Verification

After making code changes and before handing back to the user, run the following command(s) to verify the codebase:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --bin img
vp check # Lints, Formats, and Typechecks TS test/bench files
vp test # Runs the black-box CLI parity suite against target/release/img
```

## Pull Requests

- Every change to the published package needs a changeset. A pure refactor, a move between modules, or a test-only change with no user-facing effect takes an empty one (`pnpm changeset add --empty`), satisfying `changeset status` without adding a release entry. Use `patch` for bug fixes, docs, and metadata changes, `minor` for features, non-breaking changes, and breaking changes while we are under `v1.0.0`. There is no need for `major` right now while under `v1.0.0`.
- Use conventional commit titles, plain language: `feat(cli): determine default concurrency based on CPU cores`
- Body should explain "what" problem the PR solves, and "how" you implemented it. End with the model and harness that did the work. Example final line: `GPT 6.1 Sol in Codex`.
