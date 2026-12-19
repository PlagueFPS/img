#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("end of file")]
    UnexpectedEof,
    #[error("invalid RIFF container")]
    InvalidContainer,
    #[error("animated WebP images are not supported")]
    AnimatedNotSupported,
    #[error("invalid VP8 frame")]
    InvalidLossyFrame,
    #[error("invalid VP8L bitstream")]
    InvalidLosslessBitstream,
    #[error("invalid ALPH chunk")]
    InvalidAlpha,
    #[error("a WebP image is 1 to 16383 pixels wide and high")]
    InvalidDimensions,
    #[error("image dimensions {width}x{height} exceed max_pixels ({max_pixels})")]
    TooManyPixels {
        width: u32,
        height: u32,
        max_pixels: u64,
    },
    #[error("invalid buffer size")]
    InvalidBufferSize,
    #[error("too much data for a WebP file")]
    TooLarge,
    /// For what the types allow and the code rules out.
    #[error("internal error")]
    Internal,
    #[error("memory allocation failed")]
    Alloc,
}

impl From<std::collections::TryReserveError> for Error {
    fn from(_: std::collections::TryReserveError) -> Self {
        Self::Alloc
    }
}

pub type Result<T, E = Error> = core::result::Result<T, E>;
