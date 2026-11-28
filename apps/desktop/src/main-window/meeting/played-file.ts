// Which file of a finalized call the player opens: the one a media link named, or, for the
// whole call, the video when there is one, else the mixed audio, else the first stem.
import type { PlayedMedia, StemSide } from "../../gen/bindings";
import type { MediaFile, MediaManifest } from "../client/schema";

/** A meeting page plays the whole call unless a media link named one file. */
export const wholeCall: PlayedMedia = { file: "folder" };

/**
 * The clock a file plays on. The call's video and mixed audio share the transcript's clock. A
 * stem file is one segment, so its clock starts at that segment and the transcript cannot follow.
 */
export type PlayedClock =
  | { readonly kind: "call" }
  | { readonly kind: "stem"; readonly segment: number; readonly side: StemSide };

export type FileChoice =
  | { readonly kind: "found"; readonly file: MediaFile; readonly clock: PlayedClock }
  /** The link named a file the recording lacks. */
  | { readonly kind: "link_missing"; readonly reason: string }
  /** The recording has no video, mixed audio or stem file. */
  | { readonly kind: "recording_empty" };

/** "your microphone" or "the other side", as the player's notes name a stem. */
export function sideWords(side: StemSide): string {
  switch (side) {
    case "local":
      return "your microphone";
    case "remote":
      return "the other side";
  }
}

/** The stem file of one segment and side, by the segment core gives each stem file. */
function stemFile(manifest: MediaManifest, segment: number, side: StemSide): MediaFile | undefined {
  const role = side === "local" ? "local_stem" : "remote_stem";
  return manifest.files.find((file) => file.role === role && file.segment === segment);
}

const callClock: PlayedClock = { kind: "call" };

/**
 * The earliest segment's stem, the other side before your microphone: after a video purge a call
 * with no mixed audio still plays from its start.
 */
function firstStem(manifest: MediaManifest): FileChoice {
  const segments = manifest.files.flatMap((file) =>
    (file.role === "local_stem" || file.role === "remote_stem") && file.segment !== null
      ? [file.segment]
      : [],
  );
  if (segments.length === 0) return { kind: "recording_empty" };
  const segment = Math.min(...segments);
  for (const side of ["remote", "local"] as const) {
    const file = stemFile(manifest, segment, side);
    if (file !== undefined) return { kind: "found", file, clock: { kind: "stem", segment, side } };
  }
  return { kind: "recording_empty" };
}

export function playedFile(manifest: MediaManifest, played: PlayedMedia): FileChoice {
  const { files } = manifest;
  const video = files.find((file) => file.role === "call_video");
  switch (played.file) {
    case "folder": {
      const file = video ?? files.find((file) => file.role === "mixed_audio");
      if (file !== undefined) return { kind: "found", file, clock: callClock };
      return firstStem(manifest);
    }
    case "video":
      return video === undefined
        ? {
            kind: "link_missing",
            reason: "The link asks for the call's video, and this call has none.",
          }
        : { kind: "found", file: video, clock: callClock };
    case "stem": {
      const { segment, side } = played;
      const file = stemFile(manifest, segment, side);
      return file === undefined
        ? {
            kind: "link_missing",
            reason: `The link asks for segment ${String(segment)} of ${sideWords(side)}, and the recording has no such file.`,
          }
        : { kind: "found", file, clock: { kind: "stem", segment, side } };
    }
  }
}
