use std::path::Path;
use std::sync::Arc;

use img_core::OutputFormat;

use crate::avif::AvifCodec;
use crate::error::CodecError;
use crate::gif::GifCodec;
use crate::jpeg::JpegCodec;
use crate::png::PngCodec;
use crate::svg::SvgCodec;
use crate::tiff::TiffCodec;
use crate::types::{
    DecodeOptions, DecodedImage, EncodeInput, EncodeOptions, InputFormat, ProbeInfo,
};
use crate::webp::HighwayWebpCodec;

pub trait FormatCodec: Send + Sync {
    fn probe(&self, bytes: &[u8], options: &DecodeOptions) -> Result<ProbeInfo, CodecError>;

    /// The same as `probe`, but may leave damaged pixel data for `decode` to find.
    fn probe_structure(
        &self,
        bytes: &[u8],
        options: &DecodeOptions,
    ) -> Result<ProbeInfo, CodecError> {
        self.probe(bytes, options)
    }

    /// What `probe` returns for a file that starts with `head`, if that is enough to tell.
    fn probe_head(&self, head: &[u8], options: &DecodeOptions) -> Option<ProbeInfo> {
        let _ = (head, options);
        None
    }

    fn decode(&self, bytes: &[u8], options: &DecodeOptions) -> Result<DecodedImage, CodecError>;
    fn encode(
        &self,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError>;
}

#[derive(Clone)]
pub struct CodecRegistry {
    webp: Arc<dyn FormatCodec>,
    avif: Arc<dyn FormatCodec>,
    jpeg: Arc<dyn FormatCodec>,
    png: Arc<dyn FormatCodec>,
    gif: Arc<dyn FormatCodec>,
    tiff: Arc<dyn FormatCodec>,
    svg: Arc<dyn FormatCodec>,
}

impl Default for CodecRegistry {
    fn default() -> Self {
        Self {
            webp: Arc::new(HighwayWebpCodec),
            avif: Arc::new(AvifCodec),
            jpeg: Arc::new(JpegCodec),
            png: Arc::new(PngCodec),
            gif: Arc::new(GifCodec),
            tiff: Arc::new(TiffCodec),
            svg: Arc::new(SvgCodec),
        }
    }
}

impl CodecRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_webp(mut self, codec: Arc<dyn FormatCodec>) -> Self {
        self.webp = codec;
        self
    }

    #[must_use]
    pub fn with_codec(mut self, format: InputFormat, codec: Arc<dyn FormatCodec>) -> Self {
        match format {
            InputFormat::Webp => self.webp = codec,
            InputFormat::Avif => self.avif = codec,
            InputFormat::Jpeg => self.jpeg = codec,
            InputFormat::Png => self.png = codec,
            InputFormat::Gif => self.gif = codec,
            InputFormat::Tiff => self.tiff = codec,
            InputFormat::Svg => self.svg = codec,
        }
        self
    }

    pub fn codec_for_input(&self, format: InputFormat) -> &dyn FormatCodec {
        match format {
            InputFormat::Webp => self.webp.as_ref(),
            InputFormat::Avif => self.avif.as_ref(),
            InputFormat::Jpeg => self.jpeg.as_ref(),
            InputFormat::Png => self.png.as_ref(),
            InputFormat::Gif => self.gif.as_ref(),
            InputFormat::Tiff => self.tiff.as_ref(),
            InputFormat::Svg => self.svg.as_ref(),
        }
    }

    pub fn codec_for_output(&self, format: OutputFormat) -> &dyn FormatCodec {
        match format {
            OutputFormat::Webp => self.webp.as_ref(),
            OutputFormat::Avif => self.avif.as_ref(),
            OutputFormat::Jpeg => self.jpeg.as_ref(),
            OutputFormat::Png => self.png.as_ref(),
            OutputFormat::Gif => self.gif.as_ref(),
            OutputFormat::Tiff => self.tiff.as_ref(),
        }
    }

    pub fn probe(
        &self,
        bytes: &[u8],
        path: Option<&Path>,
        options: &DecodeOptions,
    ) -> Result<ProbeInfo, CodecError> {
        let format = InputFormat::detect(bytes, path).ok_or(CodecError::UnknownFormat)?;
        self.codec_for_input(format).probe(bytes, options)
    }

    pub fn probe_structure(
        &self,
        bytes: &[u8],
        path: Option<&Path>,
        options: &DecodeOptions,
    ) -> Result<ProbeInfo, CodecError> {
        let format = InputFormat::detect(bytes, path).ok_or(CodecError::UnknownFormat)?;
        self.codec_for_input(format).probe_structure(bytes, options)
    }

    pub fn probe_head(
        &self,
        head: &[u8],
        path: Option<&Path>,
        options: &DecodeOptions,
    ) -> Option<ProbeInfo> {
        let format = InputFormat::detect(head, path)?;
        self.codec_for_input(format).probe_head(head, options)
    }

    pub fn decode(
        &self,
        bytes: &[u8],
        path: Option<&Path>,
        options: &DecodeOptions,
    ) -> Result<DecodedImage, CodecError> {
        let format = InputFormat::detect(bytes, path).ok_or(CodecError::UnknownFormat)?;
        self.codec_for_input(format).decode(bytes, options)
    }

    pub fn encode(
        &self,
        format: OutputFormat,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        self.codec_for_output(format).encode(image, options)
    }
}
