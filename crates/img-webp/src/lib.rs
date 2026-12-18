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

// Adapted upstream Bun codec modules: keep diffs minimal while enforcing
// `#![forbid(unsafe_code)]`, `correctness = deny`, and no-panic indexing lints.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::enum_glob_use,
    clippy::float_cmp,
    clippy::if_not_else,
    clippy::inline_always,
    clippy::large_stack_arrays,
    clippy::match_bool,
    clippy::match_same_arms,
    clippy::needless_bitwise_bool,
    clippy::needless_for_each,
    clippy::similar_names,
    clippy::struct_field_names,
    clippy::type_complexity,
    clippy::unnecessary_wraps
)]
#[path = "."]
mod codec {
    pub(crate) mod alpha;
    pub(crate) mod array;
    pub(crate) mod lossless;
    pub(crate) mod lossy;
    pub(crate) mod slice;
    pub(crate) mod vec;
}

use codec::{alpha, array, lossless, lossy, slice, vec};

mod decoder;
mod encoder;
mod error;
mod riff;

pub use decoder::{DecodedWebp, DecodedWebpMetadata, WebpInfo, decode, probe};
pub use encoder::{Compression, WebpMetadata, encode};
pub use error::{Error, Result};
