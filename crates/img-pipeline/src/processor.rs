use std::fs;
use std::path::Path;

use img_codecs::{
    AnimationData, CodecRegistry, DecodeOptions, EncodeInput, EncodeOptions, Frame, ImageMetadata,
    InputFormat, MAX_INPUT_PIXELS, normalize_exif_orientation, rgba_has_transparency,
};
use img_core::{
    CoreError, ImageProcessor, InputInfo, InspectResult, Job, JobError, OptimizeConfig,
    OutputFormat, ResizeSpec,
};

use crate::color::parse_color;
use crate::orient::apply_orientation;
use crate::resize::{apply_transform, compute_transform_plan, flatten_rgba, not_enlarged_notice};

#[derive(Clone, Default)]
pub struct PipelineProcessor {
    registry: CodecRegistry,
}

impl PipelineProcessor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_registry(registry: CodecRegistry) -> Self {
        Self { registry }
    }

    pub fn registry(&self) -> &CodecRegistry {
        &self.registry
    }
}

fn decode_options_for(config: &OptimizeConfig, resize: ResizeSpec) -> DecodeOptions {
    let (target_width, target_height) = match resize {
        ResizeSpec::Width { width } => (Some(width), None),
        ResizeSpec::Configured => (
            (config.width > 0).then_some(config.width),
            (config.height > 0).then_some(config.height),
        ),
    };
    DecodeOptions {
        density: config.density,
        target_width,
        target_height,
        max_pixels: MAX_INPUT_PIXELS,
    }
}

impl ImageProcessor for PipelineProcessor {
    fn validate_encoder(&self, config: &OptimizeConfig) -> Result<(), CoreError> {
        config.validate()?;
        parse_color(&config.background)?;
        Ok(())
    }

    fn validate_input(&self, job: &Job, config: &OptimizeConfig) -> Result<InputInfo, JobError> {
        let bytes = fs::read(&job.source).map_err(|err| {
            JobError::Failed(format!("Cannot read {}: {err}", job.source.display()))
        })?;
        let opts = decode_options_for(config, job.resize);
        let probe = self
            .registry
            .probe(&bytes, Some(&job.source), &opts)
            .map_err(|err| {
                JobError::Failed(format!("Cannot read {}: {err}", job.source.display()))
            })?;

        if probe.format == InputFormat::Webp && probe.animated {
            return Err(JobError::Failed(format!(
                "Animated WebP input {} is not supported. Convert animated WebP files to still frames or animated GIF first.",
                job.source.display()
            )));
        }

        if probe.animated {
            if probe.format != InputFormat::Gif || config.format != OutputFormat::Gif {
                return Err(JobError::Failed(format!(
                    "Cannot convert animated input {} to {}. Use --format gif with representable timing to preserve animation.",
                    job.source.display(),
                    config.format
                )));
            }

            if probe.orientation != 1 {
                return Err(JobError::Failed(format!(
                    "Cannot auto-orient animated input {}. Normalize frame orientation before conversion.",
                    job.source.display()
                )));
            }

            if probe
                .frame_delays_ms
                .iter()
                .any(|&d| !(10..=65_530).contains(&d) || !d.is_multiple_of(10))
            {
                return Err(JobError::Failed(format!(
                    "Cannot preserve animation delays for {}. GIF encoding requires frame delays between 10 and 65530 milliseconds in steps of 10.",
                    job.source.display()
                )));
            }

            if probe.loop_count > 65_535 {
                return Err(JobError::Failed(format!(
                    "Cannot preserve animation loop count {} for {}. Encoding requires a loop count between 0 and 65535.",
                    probe.loop_count,
                    job.source.display()
                )));
            }
        }

        let (auto_w, auto_h) = probe.auto_oriented_dimensions();

        if let ResizeSpec::Width { width } = job.resize
            && !config.upscale
            && width > auto_w
        {
            return Err(JobError::OversizedVariant(format!(
                "Requested width {width} exceeds source width {auto_w} for {}. Use --upscale to allow enlargement.",
                job.source.display()
            )));
        }

        Ok(InputInfo {
            width: auto_w,
            height: auto_h,
            animated: probe.animated,
            frame_delays_ms: probe.frame_delays_ms,
            loop_count: probe.loop_count,
            notice: not_enlarged_notice(auto_w, auto_h, job.resize, config),
        })
    }

    fn encode(
        &self,
        job: &Job,
        config: &OptimizeConfig,
        _input: &InputInfo,
    ) -> Result<Vec<u8>, JobError> {
        let background =
            parse_color(&config.background).map_err(|err| JobError::Failed(err.to_string()))?;
        let bytes = fs::read(&job.source).map_err(|err| {
            JobError::Failed(format!("Cannot read {}: {err}", job.source.display()))
        })?;
        let decode_opts = decode_options_for(config, job.resize);
        let decoded = self
            .registry
            .decode(&bytes, Some(&job.source), &decode_opts)
            .map_err(|err| {
                JobError::Failed(format!("Cannot decode {}: {err}", job.source.display()))
            })?;

        let encode_opts = EncodeOptions {
            quality: config.quality,
            effort: config.effort,
            compression: config.compression,
            lossless: config.lossless,
            palette: config.palette,
            progressive: config.progressive,
            preserve_metadata: config.metadata,
        };

        if let Some(anim) = decoded.animation {
            return self.encode_animated(
                job,
                config,
                anim,
                decoded.width,
                decoded.height,
                decoded.has_alpha,
                background,
                encode_opts,
            );
        }

        let orientation = decoded.metadata.orientation;
        let (oriented_w, oriented_h, oriented_rgba) =
            apply_orientation(decoded.width, decoded.height, decoded.rgba, orientation).map_err(
                |err| JobError::Failed(format!("Cannot orient {}: {err}", job.source.display())),
            )?;

        let mut metadata = decoded.metadata;
        if config.metadata && orientation != 1 {
            if let Some(exif) = &metadata.exif {
                metadata.exif = Some(normalize_exif_orientation(exif));
            }
            metadata.orientation = 1;
        }

        let plan = compute_transform_plan(oriented_w, oriented_h, job.resize, config);
        let needs_premul = decoded.has_alpha && rgba_has_transparency(&oriented_rgba);
        let (out_w, out_h, mut out_rgba, mut out_alpha) = apply_transform(
            oriented_rgba,
            oriented_w,
            oriented_h,
            needs_premul,
            plan,
            background,
        )
        .map_err(|err| {
            JobError::Failed(format!("Cannot resize {}: {err}", job.source.display()))
        })?;

        if config.flatten || (config.format == OutputFormat::Jpeg && out_alpha) {
            flatten_rgba(&mut out_rgba, background);
            out_alpha = false;
        }

        let encode_input = EncodeInput {
            width: out_w,
            height: out_h,
            rgba: &out_rgba,
            has_alpha: out_alpha,
            metadata: &metadata,
            animation: None,
        };

        self.registry
            .encode(config.format, &encode_input, &encode_opts)
            .map_err(|err| {
                JobError::Failed(format!("Cannot encode {}: {err}", job.source.display()))
            })
    }

    fn inspect(&self, path: &Path) -> Result<InspectResult, CoreError> {
        let file_meta = fs::metadata(path).map_err(|err| CoreError::io(path, err))?;
        let bytes = fs::read(path).map_err(|err| CoreError::io(path, err))?;
        let probe = self
            .registry
            .probe(&bytes, Some(path), &DecodeOptions::default())
            .map_err(|err| {
                CoreError::InvalidConfig(format!("Cannot inspect {}: {err}", path.display()))
            })?;
        let (width, height) = probe.auto_oriented_dimensions();

        Ok(InspectResult {
            path: path.to_path_buf(),
            format: probe.format.as_str().to_owned(),
            width,
            height,
            bytes: file_meta.len(),
            has_alpha: probe.has_alpha,
            orientation: probe.orientation,
            animated: probe.animated,
            frame_count: probe.frame_count,
            has_exif: probe.has_exif,
            has_icc: probe.has_icc,
            has_xmp: probe.has_xmp,
        })
    }
}

impl PipelineProcessor {
    #[allow(clippy::too_many_arguments)]
    fn encode_animated(
        &self,
        job: &Job,
        config: &OptimizeConfig,
        anim: AnimationData,
        src_w: u32,
        src_h: u32,
        has_alpha: bool,
        background: [u8; 4],
        encode_opts: EncodeOptions,
    ) -> Result<Vec<u8>, JobError> {
        let plan = compute_transform_plan(src_w, src_h, job.resize, config);
        let mut out_frames = Vec::with_capacity(anim.frames.len());
        let mut out_w = src_w;
        let mut out_h = src_h;
        let mut out_alpha = has_alpha;

        for frame in anim.frames {
            let frame_alpha = has_alpha && rgba_has_transparency(&frame.rgba);
            let (fw, fh, mut frgba, mut fa) = apply_transform(
                frame.rgba,
                frame.width,
                frame.height,
                frame_alpha,
                plan,
                background,
            )
            .map_err(|err| {
                JobError::Failed(format!(
                    "Cannot resize frame of {}: {err}",
                    job.source.display()
                ))
            })?;

            if config.flatten {
                flatten_rgba(&mut frgba, background);
                fa = false;
            }

            out_w = fw;
            out_h = fh;
            out_alpha = out_alpha || fa;

            out_frames.push(Frame {
                width: fw,
                height: fh,
                rgba: frgba,
                delay_ms: frame.delay_ms,
            });
        }

        if config.flatten {
            out_alpha = false;
        }

        let out_anim = AnimationData {
            frames: out_frames,
            loop_count: anim.loop_count,
        };
        let empty_meta = ImageMetadata::default();
        let encode_input = EncodeInput {
            width: out_w,
            height: out_h,
            rgba: &[],
            has_alpha: out_alpha,
            metadata: &empty_meta,
            animation: Some(&out_anim),
        };

        self.registry
            .encode(config.format, &encode_input, &encode_opts)
            .map_err(|err| {
                JobError::Failed(format!("Cannot encode {}: {err}", job.source.display()))
            })
    }
}
