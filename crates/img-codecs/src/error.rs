use thiserror::Error;

#[derive(Debug, Error)]
pub enum CodecError {
    #[error("Unsupported or unrecognized image format.")]
    UnknownFormat,

    #[error(
        "Animated WebP inputs are not supported. Convert animated WebP files to still frames or animated GIF first."
    )]
    UnsupportedAnimatedWebp,

    #[error(
        "Image dimensions {width}x{height} ({pixels} pixels) exceed maximum allowed {max_pixels} pixels."
    )]
    ImageTooLarge {
        width: u32,
        height: u32,
        pixels: u64,
        max_pixels: u64,
    },

    #[error("Image has invalid zero dimension ({width}x{height}).")]
    InvalidDimensions { width: u32, height: u32 },

    #[error("Failed to allocate pixel buffer of {bytes} bytes: {reason}")]
    AllocationFailed { bytes: usize, reason: String },

    #[error("Failed to decode {format} image: {message}")]
    Decode {
        format: &'static str,
        message: String,
    },

    #[error("Failed to encode {format} image: {message}")]
    Encode {
        format: &'static str,
        message: String,
    },

    #[error("Unsupported option: {0}")]
    UnsupportedOption(String),

    #[error("Encoding to {0} is not supported.")]
    UnsupportedEncode(&'static str),
}
