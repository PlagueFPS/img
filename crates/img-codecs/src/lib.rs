#![forbid(unsafe_code)]

pub mod avif;
pub mod error;
pub mod gif;
pub mod jpeg;
pub mod metadata;
pub mod png;
mod png_stream;
pub mod registry;
pub mod svg;
pub mod tiff;
pub mod types;
pub mod webp;

pub use error::CodecError;
pub use metadata::{normalize_exif_orientation, parse_exif_orientation};
pub use registry::{CodecRegistry, FormatCodec};
pub use types::{
    AnimationData, DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, Frame, ImageMetadata,
    InputFormat, MAX_INPUT_PIXELS, ProbeInfo, check_pixel_limit, rgba_has_transparency,
    try_alloc_bytes, try_alloc_rgba,
};
