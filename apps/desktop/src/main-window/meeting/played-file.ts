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
  | { readonly kind: "missing"; readonly reason: string };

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
 * from the name.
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
        ? { kind: "missing", reason: "The recording has no file to play." }
        : { kind: "found", file, clock: callClock };
    }
    case "video":
      return video === undefined
        ? { kind: "missing", reason: "The link asks for the call's video, and this call has none." }
        : { kind: "found", file: video, clock: callClock };
    case "stem": {
      const { segment, side } = played;
      const file = stemFile(manifest, segment, side);
      return file === undefined
        ? {
            kind: "missing",
            reason: `The link asks for segment ${String(segment)} of ${sideWords(side)}, and the recording has no such file.`,
          }
        : { kind: "found", file, clock: { kind: "stem", segment, side } };
    }
  }
}
