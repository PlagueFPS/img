use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use img_codecs::{
    AnimationData, CodecError, CodecRegistry, DecodeOptions, EncodeInput, EncodeOptions, Frame,
    ImageMetadata, InputFormat, MAX_INPUT_PIXELS, ProbeInfo, normalize_exif_orientation,
    rgba_has_transparency,
};
use img_core::{
    CoreError, ImageProcessor, InputInfo, InspectResult, Job, JobError, OptimizeConfig,
    OutputFormat, Parallelism, ResizeSpec,
};

use crate::color::parse_color;
use crate::orient::apply_orientation;
use crate::resize::{
    TransformPlan, apply_transform, compute_transform_plan, flatten_rgba, not_enlarged_notice,
};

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

/// Enough for the header of most images, including their metadata.
const HEAD_LEN: usize = 64 * 1024;

enum ProbeError {
    Io(io::Error),
    Codec(CodecError),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => err.fmt(f),
            Self::Codec(err) => err.fmt(f),
        }
    }
}

/// How well to look for damage in the pixels of an image.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// As much as is ever done without decoding a still image.
    Thorough,
    /// Leaves some of it to the decoder, which runs next.
    Quick,
}

struct Probed {
    info: ProbeInfo,
    /// The whole file, if there may be damage that a quick check did not look for.
    unchecked: Option<Vec<u8>>,
}

/// An upright image to make outputs from. Several jobs can borrow it.
struct Source<'a> {
    width: u32,
    height: u32,
    has_alpha: bool,
    pixels: Pixels<'a>,
}

enum Pixels<'a> {
    Still {
        rgba: Cow<'a, [u8]>,
        has_transparency: bool,
        metadata: Cow<'a, ImageMetadata>,
    },
    Animated(Cow<'a, AnimationData>),
}

impl Source<'_> {
    fn borrowed(&self) -> Source<'_> {
        Source {
            pixels: match &self.pixels {
                Pixels::Still {
                    rgba,
                    has_transparency,
                    metadata,
                } => Pixels::Still {
                    rgba: Cow::Borrowed(rgba),
                    has_transparency: *has_transparency,
                    metadata: Cow::Borrowed(metadata),
                },
                Pixels::Animated(animation) => Pixels::Animated(Cow::Borrowed(animation)),
            },
            ..*self
        }
    }
}

impl ImageProcessor for PipelineProcessor {
    fn validate_encoder(&self, config: &OptimizeConfig) -> Result<(), CoreError> {
        config.validate()?;
        parse_color(&config.background)?;
        Ok(())
    }

    fn validate_input(&self, job: &Job, config: &OptimizeConfig) -> Result<InputInfo, JobError> {
        let cannot_read =
            |err| JobError::Failed(format!("Cannot read {}: {err}", job.source.display()));
        let options = decode_options_for(config, job.resize);
        // A dry run ends here, so it has to find what the decoder would.
        let check = if config.dry_run {
            Check::Thorough
        } else {
            Check::Quick
        };
        let Probed { info, unchecked } = self
            .probe_file(&job.source, &options, check)
            .map_err(cannot_read)?;
        check_input(info, job, config).map_err(|err| {
            // Damage goes before whatever else is wrong.
            let damage = unchecked.and_then(|bytes| {
                self.registry
                    .probe(&bytes, Some(&job.source), &options)
                    .err()
            });
            damage.map_or(err, |damage| cannot_read(ProbeError::Codec(damage)))
        })
    }

    fn encode(
        &self,
        job: &Job,
        config: &OptimizeConfig,
        _input: &InputInfo,
    ) -> Result<Vec<u8>, JobError> {
        let bytes = read_source(&job.source)?;
        let source = self.decode(&bytes, job, config, Parallelism::default())?;
        self.encode_source(source, job, config, Parallelism::default())
    }

    fn encode_all(
        &self,
        jobs: &[(&Job, &InputInfo)],
        config: &OptimizeConfig,
        parallelism: Parallelism,
        done: &(dyn Fn(usize, Result<Vec<u8>, JobError>) + Sync),
    ) {
        let Some(&(first, _)) = jobs.first() else {
            return;
        };
        let fail_all = |err: &JobError| (0..jobs.len()).for_each(|i| done(i, Err(err.clone())));
        let bytes = match read_source(&first.source) {
            Ok(bytes) => bytes,
            Err(err) => return fail_all(&err),
        };

        // An SVG is drawn anew for each size.
        let is_shared = jobs.len() > 1
            && InputFormat::detect(&bytes, Some(&first.source)) != Some(InputFormat::Svg);
        if !is_shared {
            parallelism.map(jobs.len(), |index| {
                let (job, _) = jobs[index];
                let source = self.decode(&bytes, job, config, parallelism);
                done(
                    index,
                    source.and_then(|it| self.encode_source(it, job, config, parallelism)),
                );
            });
            return;
        }

        let source = match self.decode(&bytes, first, config, parallelism) {
            Ok(source) => source,
            Err(err) => return fail_all(&err),
        };
        drop(bytes);
        parallelism.map(jobs.len(), |index| {
            let (job, _) = jobs[index];
            done(
                index,
                self.encode_source(source.borrowed(), job, config, parallelism),
            );
        });
    }

    fn inspect(&self, path: &Path) -> Result<InspectResult, CoreError> {
        let file_meta = fs::metadata(path).map_err(|err| CoreError::io(path, err))?;
        let Probed { info: probe, .. } = self
            .probe_file(path, &DecodeOptions::default(), Check::Thorough)
            .map_err(|err| match err {
                ProbeError::Io(err) => CoreError::io(path, err),
                ProbeError::Codec(err) => {
                    CoreError::InvalidConfig(format!("Cannot inspect {}: {err}", path.display()))
                }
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

fn read_source(path: &Path) -> Result<Vec<u8>, JobError> {
    fs::read(path).map_err(|err| JobError::Failed(format!("Cannot read {}: {err}", path.display())))
}

/// Whether the image can be converted as the job asks for.
fn check_input(
    probe: ProbeInfo,
    job: &Job,
    config: &OptimizeConfig,
) -> Result<InputInfo, JobError> {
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

impl PipelineProcessor {
    /// Reads no more of the file than it takes.
    fn probe_file(
        &self,
        path: &Path,
        options: &DecodeOptions,
        check: Check,
    ) -> Result<Probed, ProbeError> {
        let mut file = File::open(path).map_err(ProbeError::Io)?;
        let mut bytes = Vec::with_capacity(HEAD_LEN);
        file.by_ref()
            .take(HEAD_LEN as u64)
            .read_to_end(&mut bytes)
            .map_err(ProbeError::Io)?;
        if let Some(info) = self.registry.probe_head(&bytes, Some(path), options) {
            return Ok(Probed {
                info,
                unchecked: None,
            });
        }

        file.read_to_end(&mut bytes).map_err(ProbeError::Io)?;
        if check == Check::Quick
            && let Ok(info) = self.registry.probe_structure(&bytes, Some(path), options)
        {
            // For other formats this is all there is to check without decoding.
            let unchecked = (info.format == InputFormat::Gif).then_some(bytes);
            return Ok(Probed { info, unchecked });
        }
        let info = self
            .registry
            .probe(&bytes, Some(path), options)
            .map_err(ProbeError::Codec)?;
        Ok(Probed {
            info,
            unchecked: None,
        })
    }

    fn decode(
        &self,
        bytes: &[u8],
        job: &Job,
        config: &OptimizeConfig,
        parallelism: Parallelism,
    ) -> Result<Source<'static>, JobError> {
        let options = decode_options_for(config, job.resize);
        let decoded = self
            .registry
            .decode(bytes, Some(&job.source), &options)
            .map_err(|err| {
                // Report what the quick check left to the decoder as a dry run does.
                let source = job.source.display();
                let message = match self.registry.probe(bytes, Some(&job.source), &options) {
                    Err(err) => format!("Cannot read {source}: {err}"),
                    Ok(_) => format!("Cannot decode {source}: {err}"),
                };
                JobError::Failed(message)
            })?;
        if let Some(animation) = decoded.animation {
            return Ok(Source {
                width: decoded.width,
                height: decoded.height,
                has_alpha: decoded.has_alpha,
                pixels: Pixels::Animated(Cow::Owned(animation)),
            });
        }

        let mut metadata = decoded.metadata;
        let orientation = metadata.orientation;
        let (width, height, rgba) = apply_orientation(
            decoded.width,
            decoded.height,
            decoded.rgba,
            orientation,
            parallelism,
        )
        .map_err(|err| {
            JobError::Failed(format!("Cannot orient {}: {err}", job.source.display()))
        })?;
        if config.metadata && orientation != 1 {
            if let Some(exif) = &metadata.exif {
                metadata.exif = Some(normalize_exif_orientation(exif));
            }
            metadata.orientation = 1;
        }

        Ok(Source {
            width,
            height,
            has_alpha: decoded.has_alpha,
            pixels: Pixels::Still {
                has_transparency: decoded.has_alpha && rgba_has_transparency(&rgba),
                rgba: Cow::Owned(rgba),
                metadata: Cow::Owned(metadata),
            },
        })
    }

    fn encode_source(
        &self,
        source: Source<'_>,
        job: &Job,
        config: &OptimizeConfig,
        parallelism: Parallelism,
    ) -> Result<Vec<u8>, JobError> {
        let background =
            parse_color(&config.background).map_err(|err| JobError::Failed(err.to_string()))?;
        let options = EncodeOptions {
            quality: config.quality,
            effort: config.effort,
            compression: config.compression,
            lossless: config.lossless,
            palette: config.palette,
            progressive: config.progressive,
            preserve_metadata: config.metadata,
            parallelism,
        };
        let plan = compute_transform_plan(source.width, source.height, job.resize, config);

        let (rgba, has_transparency, metadata) = match source.pixels {
            Pixels::Still {
                rgba,
                has_transparency,
                metadata,
            } => (rgba, has_transparency, metadata),
            Pixels::Animated(animation) => {
                return self.encode_animated(
                    job,
                    config,
                    &animation,
                    source.has_alpha,
                    plan,
                    background,
                    &options,
                );
            }
        };

        let (out_w, out_h, mut out_rgba, mut out_alpha) = apply_transform(
            rgba,
            source.width,
            source.height,
            has_transparency,
            plan,
            background,
        )
        .map_err(|err| {
            JobError::Failed(format!("Cannot resize {}: {err}", job.source.display()))
        })?;

        if config.flatten || (config.format == OutputFormat::Jpeg && out_alpha) {
            flatten_rgba(out_rgba.to_mut(), background);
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
        self.encode_output(job, config, &encode_input, &options)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_animated(
        &self,
        job: &Job,
        config: &OptimizeConfig,
        animation: &AnimationData,
        has_alpha: bool,
        plan: TransformPlan,
        background: [u8; 4],
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, JobError> {
        if plan == TransformPlan::Keep && !config.flatten {
            let encode_input = EncodeInput {
                width: animation.frames.last().map_or(0, |it| it.width),
                height: animation.frames.last().map_or(0, |it| it.height),
                rgba: &[],
                has_alpha,
                metadata: &ImageMetadata::default(),
                animation: Some(animation),
            };
            return self.encode_output(job, config, &encode_input, options);
        }

        let transform = |frame: &Frame| {
            let frame_alpha = has_alpha && rgba_has_transparency(&frame.rgba);
            let (width, height, mut rgba, mut alpha) = apply_transform(
                Cow::Borrowed(&frame.rgba),
                frame.width,
                frame.height,
                frame_alpha,
                plan,
                background,
            )?;
            if config.flatten {
                flatten_rgba(rgba.to_mut(), background);
                alpha = false;
            }
            let frame = Frame {
                width,
                height,
                rgba: rgba.into_owned(),
                delay_ms: frame.delay_ms,
            };
            Ok::<_, CodecError>((frame, alpha))
        };

        let transformed = options.parallelism.map(animation.frames.len(), |index| {
            transform(&animation.frames[index])
        });
        let mut frames = Vec::with_capacity(transformed.len());
        let mut out_alpha = has_alpha;
        for result in transformed {
            let (frame, alpha) = result.map_err(|err| {
                JobError::Failed(format!(
                    "Cannot resize frame of {}: {err}",
                    job.source.display()
                ))
            })?;
            frames.push(frame);
            out_alpha = out_alpha || alpha;
        }
        if config.flatten {
            out_alpha = false;
        }

        let (width, height) = frames.last().map_or((0, 0), |it| (it.width, it.height));
        let out_animation = AnimationData {
            frames,
            loop_count: animation.loop_count,
        };
        let encode_input = EncodeInput {
            width,
            height,
            rgba: &[],
            has_alpha: out_alpha,
            metadata: &ImageMetadata::default(),
            animation: Some(&out_animation),
        };
        self.encode_output(job, config, &encode_input, options)
    }

    fn encode_output(
        &self,
        job: &Job,
        config: &OptimizeConfig,
        image: &EncodeInput<'_>,
        options: &EncodeOptions,
    ) -> Result<Vec<u8>, JobError> {
        self.registry
            .encode(config.format, image, options)
            .map_err(|err| {
                JobError::Failed(format!("Cannot encode {}: {err}", job.source.display()))
            })
    }
}
