import { Schema } from "effect";

export const Format = Schema.Literals(["webp", "png", "gif", "tiff"]);

export type Format = typeof Format.Type;

/** What the worker can prepare besides the committed fixtures. */
export const Input = Schema.Literals([
  "batch",
  "many",
  "thumbnails",
  "photo.png",
  "rotated.jpg",
  "animation.gif",
]);

export type Input = typeof Input.Type;

export const Job = Schema.Struct({
  source: Schema.String,
  output: Schema.String,
  format: Format,
  width: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
});

export type Job = typeof Job.Type;

export const Output = Schema.Struct({
  bytes: Schema.Finite,
  width: Schema.Finite,
  height: Schema.Finite,
  psnr: Schema.NullOr(Schema.Finite),
  alphaError: Schema.Finite,
  sha256: Schema.String,
  /** Of the decoded pixels, which stay the same if only the compression changes. */
  pixelsSha256: Schema.String,
});

export type Output = typeof Output.Type;

export const Dimensions = Schema.Record(
  Schema.String,
  Schema.Struct({ width: Schema.Finite, height: Schema.Finite }),
);
