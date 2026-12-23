#!/usr/bin/env -S node --experimental-strip-types
import { NodeRuntime, NodeServices } from "@effect/platform-node";
import {
  Array as Arr,
  Console,
  Effect,
  FileSystem,
  Order,
  Path,
  PlatformError,
  Record as Rec,
  Schema,
} from "effect";
import { Argument, Command } from "effect/cli";
import { Digest } from "effect/crypto";
import sharp, { type Sharp } from "sharp";
import { Dimensions, Input, Job, type Output } from "./image-protocol.ts";

const Json = Schema.fromJsonString(Schema.Unknown);

class BenchmarkError extends Schema.TaggedError<
  BenchmarkError,
  { readonly brand: unique symbol }
>()("BenchmarkError", { message: Schema.String }) {}

const check = (condition: boolean, message: string) =>
  condition ? Effect.void : Effect.fail(BenchmarkError.make({ message }));

const image = <A>(operation: () => Promise<A>) =>
  Effect.tryPromise({
    try: operation,
    catch: (cause) => BenchmarkError.make({ message: String(cause) }),
  });

const PHOTO = "tests/fixtures/test.jpg";

const UI = "tests/fixtures/test2.png";

type Crop = (index: number, width: number) => Sharp;

/** Decodes the photo only once for all of its crops. */
const openPhoto = Effect.fn("openPhoto")(function* (repo: string) {
  const path = yield* Path.Path;

  const { data, info } = yield* image(() =>
    sharp(path.join(repo, PHOTO)).raw().toBuffer({ resolveWithObject: true }),
  );

  const raw = { width: info.width, height: info.height, channels: info.channels };

  const crop: Crop = (index, width) =>
    sharp(data, { raw })
      .extract({ left: index * 12, top: index * 8, width: 3600, height: 2400 })
      .resize(width);

  return crop;
});

/** Makes `count` files out of 12 different photo crops. */
const preparePhotos = Effect.fn("preparePhotos")(function* (
  repo: string,
  directory: string,
  count: number,
  width: number,
) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  yield* fs.makeDirectory(directory);
  const crop = yield* openPhoto(repo);

  const crops = yield* Effect.forEach(Arr.range(0, 11), (index) =>
    image(() => crop(index, width).jpeg({ quality: 95 }).toBuffer()),
  );

  for (let index = 0; index < count; index++)
    yield* fs.writeFile(path.join(directory, `photo-${index}.jpg`), crops[index % crops.length]);
});

const prepareInput = Effect.fn("prepareInput")(function* (
  repo: string,
  corpus: string,
  input: Input,
) {
  const path = yield* Path.Path;
  const target = path.join(corpus, input);

  switch (input) {
    case "batch":
      yield* preparePhotos(repo, target, 12, 1920);

      for (let index = 0; index < 12; index++)
        yield* image(() =>
          sharp(path.join(repo, UI))
            .modulate({ brightness: 0.8 + index * 0.03 })
            .png()
            .toFile(path.join(target, `ui-${index}.png`)),
        );

      return;
    case "many":
      return yield* preparePhotos(repo, target, 200, 1280);
    case "thumbnails":
      return yield* preparePhotos(repo, target, 200, 320);
    case "photo.png": {
      const crop = yield* openPhoto(repo);

      return yield* image(() => crop(0, 1920).png().toFile(target));
    }

    case "rotated.jpg":
      return yield* image(() =>
        sharp(path.join(repo, PHOTO)).withMetadata({ orientation: 6 }).jpeg().toFile(target),
      );
    case "animation.gif": {
      const crop = yield* openPhoto(repo);

      const frames = yield* Effect.forEach(Arr.range(0, 11), (index) =>
        image(() => crop(index, 480).png().toBuffer()),
      );

      return yield* image(() =>
        sharp(frames, { join: { animated: true } })
          .gif({ delay: Arr.map(frames, () => 80), effort: 1 })
          .toFile(target),
      );
    }
  }
});

const validate = Effect.fn("validate")(function* (
  job: Job,
): Effect.fn.Return<
  Output,
  BenchmarkError | PlatformError.PlatformError,
  FileSystem.FileSystem | Digest.Digest
> {
  const fs = yield* FileSystem.FileSystem;
  const digest = yield* Digest.Digest;
  const animated = job.format === "gif";
  const metadata = yield* image(() => sharp(job.output, { animated }).metadata());
  let reference = sharp(job.source, { animated });

  if (!animated) reference = reference.rotate();

  if (job.width > 0) reference = reference.resize({ width: job.width, withoutEnlargement: true });

  const expected = yield* image(() =>
    reference.ensureAlpha().raw().toBuffer({ resolveWithObject: true }),
  );

  const actual = yield* image(() =>
    sharp(job.output, { animated }).ensureAlpha().raw().toBuffer({ resolveWithObject: true }),
  );

  yield* check(
    metadata.format === job.format &&
      expected.info.width === actual.info.width &&
      expected.info.height === actual.info.height &&
      expected.data.length === actual.data.length,
    `Dimension or format mismatch: ${job.output}`,
  );
  let rgb = 0;
  let alpha = 0;

  for (let index = 0; index < expected.data.length; index++) {
    const difference = expected.data[index] - actual.data[index];

    if (index % 4 === 3) alpha += difference * difference;
    else rgb += difference * difference;
  }

  const mse = rgb / (expected.info.width * expected.info.height * 3);
  const psnr = 10 * Math.log10((255 * 255) / mse);
  const isLossless = (job.format === "png" || job.format === "tiff") && job.width === 0;
  yield* check(
    alpha === 0 && (isLossless ? rgb === 0 : psnr >= 20),
    `Quality or alpha mismatch: ${job.output}`,
  );
  const bytes = yield* fs.readFile(job.output);

  return {
    bytes: bytes.length,
    width: actual.info.width,
    height: actual.info.height,
    psnr: Number.isFinite(psnr) ? psnr : null,
    alphaError: alpha,
    sha256: yield* digest.digestHex(Digest.sha256, bytes),
    pixelsSha256: yield* digest.digestHex(Digest.sha256, actual.data),
  };
});

const prepareImages = Effect.fn("prepareImages")(function* (
  corpus: string,
  inputs: readonly Input[],
) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const repo = path.resolve(".");
  yield* fs.makeDirectory(corpus);
  const sources = [path.join(repo, PHOTO), path.join(repo, UI)];

  for (const input of inputs) {
    yield* prepareInput(repo, corpus, input);

    // The other tools only run on these.
    if (input === "batch") {
      const directory = path.join(corpus, input);
      const names = yield* fs.readDirectory(directory);
      sources.push(...Arr.map(Arr.sort(names, Order.String), (name) => path.join(directory, name)));
    }
  }

  let dimensions: typeof Dimensions.Type = {};

  for (const source of sources) {
    const metadata = yield* image(() => sharp(source).metadata());
    dimensions = Rec.set(dimensions, source, metadata.autoOrient);
  }

  return dimensions;
});

const validateImages = Effect.fn("validateImages")(function* (manifest: string) {
  const fs = yield* FileSystem.FileSystem;
  const text = yield* fs.readFileString(manifest);
  const jobs = yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Array(Job)))(text);

  return yield* Effect.forEach(jobs, validate);
});

Command.make("benchmark-images").pipe(
  Command.withSubcommands([
    Command.make(
      "prepare",
      { corpus: Argument.String("corpus"), inputs: Argument.String("inputs") },
      ({ corpus, inputs }) =>
        Schema.decodeEffect(Schema.fromJsonString(Schema.Array(Input)))(inputs).pipe(
          Effect.flatMap((decoded) => prepareImages(corpus, decoded)),
          Effect.flatMap(Schema.encodeEffect(Json)),
          Effect.flatMap(Console.log),
        ),
    ),
    Command.make(
      "validate",
      { manifest: Argument.File("manifest", { mustExist: true }) },
      ({ manifest }) =>
        validateImages(manifest).pipe(
          Effect.flatMap(Schema.encodeEffect(Json)),
          Effect.flatMap(Console.log),
        ),
    ),
  ]),
  Command.run({ version: "0.1.0" }),
  Effect.tapError((error) => Console.error(String(error))),
  Effect.provide([NodeServices.layer, Digest.layerWebCrypto]),
  NodeRuntime.runMain({ disableErrorReporting: true }),
);
