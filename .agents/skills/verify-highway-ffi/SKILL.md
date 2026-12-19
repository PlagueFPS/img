---
name: verify-highway-ffi
description: Verify FFI memory-safety preconditions in `crates/img-highway/src/webp.rs` across all `unsafe` C++ Highway kernel wrappers. Use when changing `crates/img-highway/src/webp.rs` or kernel buffer/index contracts in `crates/img-highway/csrc/`.
---

# Verify Highway FFI Preconditions

`crates/img-highway/src/webp.rs` is the only crate in the workspace with `unsafe` code (all other crates enforce `#![forbid(unsafe_code)]`). This skill verifies that every safe Rust wrapper asserts the exact memory-access preconditions required by the C++ Highway kernels in `crates/img-highway/csrc/highway_webp_decoder.cpp` and `crates/img-highway/csrc/highway_webp_encoder.cpp`, with no integer overflow or out-of-bounds pointers.

## Why Exhaustive Rust Tests Instead of Kani

Kani is not installed in the default development environment and cannot symbolically execute C++ `extern "C"` kernels directly. Instead, `crates/img-highway/src/webp.rs` tests the real Rust wrappers directly against exhaustive small-domain grids and `usize::MAX` / `u32::MAX` overflow boundaries, comparing every wrapper's runtime `assert!` against the exact mathematical `u128` memory-access contract of the C++ kernels.

## Coverage Record

- **Sync commit:** `b81bc56cc7602571ecff380757e8686062ee0fbb`
- **Covered file:** `crates/img-highway/src/webp.rs`
  - `Plane::as_mut_ptr` (`filter_normally`, `filter_simply`): `start <= samples.len()`, `count * size <= stride`, `start + stride * size <= samples.len()`, `stride * rows_above <= start`
  - `upsample`: `from[i].len() > padded`, `to[i].len() >= 2 * padded` where `padded = ceil(count / ROW_STEP) * ROW_STEP`
  - `yuv_to_rgba`: `start <= rgba.len()`, `start + width <= rgba.capacity()`, `yuva[i].len() >= next_multiple_of(width, ROW_STEP)`
  - `undo_prediction`: `!row.is_empty()`, `row.len() == above.len()`, `tile_bits < 16`, `(row.len() - 1) >> tile_bits < tiles.len()`
  - `undo_cross_color`: `tile_bits < 16`, `row.is_empty() || ((row.len() - 1) >> tile_bits) < tiles.len()`
  - `try_straight_modes` and `try_diagonal_modes`: `block.index < 16` (C++ indexes `source->columns[y][block]`, `source->spectra[y][block]`, and `source->textures[block]`, all length 16)

Check whether a change touches covered code:

```sh
git diff b81bc56cc7602571ecff380757e8686062ee0fbb..HEAD -- crates/img-highway/src/webp.rs crates/img-highway/csrc/
```

## How to Run the Check

```sh
cargo test -p img-highway -- ffi_bounds_
```

All five `ffi_bounds_*` suites must pass with exit code 0:
- `ffi_bounds_plane_as_mut_ptr_exhaustive_and_overflow`
- `ffi_bounds_upsample_exhaustive_and_overflow`
- `ffi_bounds_yuv_to_rgba_exhaustive_and_overflow`
- `ffi_bounds_vp8l_transforms_exhaustive`
- `ffi_bounds_subblock_index_enforced`

## When Your Change Touches `img-highway`

1. If you change a C++ kernel's buffer, stride, padding, or index requirement in `crates/img-highway/csrc/`, update both the Rust `assert!` in `crates/img-highway/src/webp.rs` and the corresponding `u128` mathematical contract in `ffi_bounds_*`.
2. If you add a new `extern "C"` function in `crates/img-highway/src/webp.rs`, check every pointer and integer index parameter in the C++ implementation before deciding whether `safe fn` is sound; if the C++ code indexes an array by an integer parameter (like `block: usize`), keep it `unsafe` and assert the bound in Rust.
3. Run `cargo test -p img-highway -- ffi_bounds_`.
4. To verify a new or edited check is able to fail, temporarily weaken the Rust `assert!` in `webp.rs`, confirm `ffi_bounds_*` catches it, and revert.

## Scope & Limitations

- **Verified:** Rust wrapper preconditions against the documented C++ buffer/index contracts across exhaustive small domains and `usize::MAX` / `u32::MAX` overflow boundaries.
- **Not verified here:** Internal C++ SIMD arithmetic or memory accesses inside `highway_webp_decoder.cpp` / `highway_webp_encoder.cpp` (only the ABI struct sizes via `const _: () = assert!(...)` and the Rust-to-C++ call boundary preconditions).
