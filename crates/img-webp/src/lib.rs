//! Still WebP images to and from 8-bit RGBA.
//!
//! Adapted from Bun (`oven-sh/bun`, MIT), derived from `libwebp` (BSD-3-Clause),
//! accelerated by Google Highway SIMD kernels via `img-highway` (Apache-2.0).

#![forbid(unsafe_code)]
// Images come from anywhere and a panic aborts the process.
#![deny(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable
)]
#![warn(unused_must_use)]

// Adapted upstream Bun codec modules: allow pedantic style lints so newer Rust
// releases do not break CI on upstream-derived code, while still enforcing
// `#![forbid(unsafe_code)]`, `correctness = deny`, and no-panic indexing lints.
#[allow(clippy::pedantic, clippy::complexity, clippy::style)]
#[path = "."]
mod codec {
    pub(crate) mod alpha;
    pub(crate) mod array;
    pub(crate) mod lossless;
    pub(crate) mod lossy;
    pub(crate) mod slice;
    pub(crate) mod threads;
    pub(crate) mod vec;
}

use codec::{alpha, array, lossless, lossy, slice, threads, vec};

mod decoder;
mod encoder;
mod error;
mod riff;

pub use decoder::{DecodedWebp, DecodedWebpMetadata, WebpInfo, decode, probe};
pub use encoder::{Compression, WebpMetadata, encode, encode_with_threads};
pub use error::{Error, Result};
