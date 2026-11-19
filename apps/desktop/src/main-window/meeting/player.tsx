import { useEffect, useRef } from "react";
import type { CallMedia, MediaFile, MediaState, MeetingDetail } from "../client/schema";
import { mediaUrl } from "../media";
import type { Playback } from "./playback";

/** Why a meeting has no player, in words the owner can act on. `null` when it can play. */
function absentReason(state: MediaState): string | null {
  switch (state) {
    case "none":
      return "This meeting has no recording.";
    case "stems":
    case "finalizing":
      return "The recording is still being put together. It plays here when that ends.";
    case "finalize_failed":
      return "The recording could not be put together. Retry its job in the inspector.";
    case "archived":
      return "The recording is in the Drive archive and not on this Mac.";
    case "purged":
      return "The recording was removed from this Mac after it was archived.";
    case "finalized":
      return null;
  }
}

/** The video when the call has one, else the mixed audio. */
function playableFile(media: CallMedia): MediaFile | null {
  const files = media.manifest?.files ?? [];
  return (
    files.find((file) => file.role === "call_video") ??
    files.find((file) => file.role === "mixed_audio") ??
    null
  );
}

function PlayerNotice({ children }: { readonly children: string }) {
  return (
    <p className="rounded-md border border-line bg-subtle/60 px-3 py-2 text-caption text-muted">
      {children}
    </p>
  );
}

function MediaElement({
  source,
  file,
  playback,
}: {
  readonly source: string;
  readonly file: MediaFile;
  readonly playback: Playback;
}) {
  const element = useRef<HTMLVideoElement | null>(null);
  useEffect(
    () =>
      playback.attach((positionMs) => {
        const media = element.current;
        if (media === null) return;
        media.currentTime = positionMs / 1000;
        void media.play().catch(() => undefined);
      }),
    [playback],
  );
  const isVideo = file.role === "call_video";
  return (
    // A <video> element plays audio files too, so one element serves both.
    <video
      ref={element}
      src={source}
      controls
      preload="metadata"
      className={
        isVideo ? "max-h-[42dvh] w-full rounded-md bg-subtle" : "h-10 w-full rounded-md bg-subtle"
      }
      onLoadedMetadata={(event) => {
        // The link or citation that opened the page names where to start.
        event.currentTarget.currentTime = playback.positionMs() / 1000;
      }}
      onTimeUpdate={(event) => {
        playback.report(Math.floor(event.currentTarget.currentTime * 1000));
      }}
    >
      <track kind="captions" />
    </video>
  );
}

/** The meeting's recording, or one line that says why there is none. */
export function Player({
  meeting,
  media,
  playback,
}: {
  readonly meeting: MeetingDetail;
  readonly media: CallMedia | null;
  readonly playback: Playback;
}) {
  const reason = absentReason(media?.state ?? meeting.media);
  if (reason !== null) return <PlayerNotice>{reason}</PlayerNotice>;
  const file = media === null ? null : playableFile(media);
  if (file === null || meeting.call_folder === null) {
    return <PlayerNotice>The recording's files are not listed for this Mac yet.</PlayerNotice>;
  }
  return (
    <MediaElement
      source={mediaUrl(meeting.call_folder, file.relative_path)}
      file={file}
      playback={playback}
    />
  );
}
