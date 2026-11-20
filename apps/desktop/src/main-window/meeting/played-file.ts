// Which file of a finalized call the player opens: the one a media link named, or, for the
// whole call, the video when there is one and else the mixed audio.
import type { PlayedMedia, StemSide } from "../../gen/bindings";
import type { MediaFile, MediaManifest } from "../client/schema";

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
  /** The recording has neither a video nor a mixed audio file. */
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

/**
 * The stem file of one segment and side. The stem writer names it `NNN-mic.wav` or
 * `NNN-remote.wav` (`stem_file_name`); the manifest gives the role, so only the number is read
 * from the name. Segments count from 1, as in Rust's `stem_of`; a link to segment 0 fails
 * when the view is parsed. A manifest file that names its segment would make this match go.
 */
function stemFile(manifest: MediaManifest, segment: number, side: StemSide): MediaFile | undefined {
  const role = side === "local" ? "local_stem" : "remote_stem";
  const prefix = `${String(segment).padStart(3, "0")}-`;
  return manifest.files.find(
    (file) => file.role === role && file.relative_path.split("/").at(-1)?.startsWith(prefix),
  );
}

const callClock: PlayedClock = { kind: "call" };

export function playedFile(manifest: MediaManifest, played: PlayedMedia): FileChoice {
  const { files } = manifest;
  const video = files.find((file) => file.role === "call_video");
  switch (played.file) {
    case "folder": {
      const file = video ?? files.find((file) => file.role === "mixed_audio");
      return file === undefined
        ? { kind: "recording_empty" }
        : { kind: "found", file, clock: callClock };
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
