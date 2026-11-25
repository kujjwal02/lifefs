// A recording that only Drive keeps, played through the server's stream under a ticket. When
// Drive will not stream it, the player shows the notice the file had before streaming.
import { Skeleton } from "@lifefs/ui";
import { useEffect } from "react";
import type { StreamFailure } from "../client/schema";
import type { Playback } from "./playback";
import type { Streamed } from "./player-media";
import { DriveFallbackNotice } from "./player-notes";
import { mediaBoxClass, RecordingVideo, usePlaybackSeek } from "./recording-video";
import { type StreamState, useStream } from "./stream-ticket";

function failureWords(failure: StreamFailure): string {
  switch (failure) {
    case "needs_sign_in":
      return "Drive needs a new sign-in to play this here. Settings shows how.";
    case "not_found":
      return "Drive no longer has this file.";
    case "refused":
      return "Drive refused access to this file.";
    case "empty":
      return "The file on Drive is empty.";
    case "remote_server":
      return "Only a lifefs server on this Mac can stream from Drive.";
  }
}

/**
 * Whether the stream shows a notice in place of an element, so nothing plays and the call is no
 * longer under way. An ask keeps the run: the element it brings resumes a call that was playing.
 */
function hasEndedPlay(stream: StreamState): boolean {
  switch (stream.kind) {
    case "unavailable":
    case "failed":
    case "stopped":
      return true;
    case "asking":
    case "ready":
      return false;
  }
}

interface StreamedProps {
  readonly media: Streamed;
  readonly playback: Playback;
  readonly focusPlayer: () => void;
}

/** A new file is a new player, so it asks its own ticket and starts with its recovery unused. */
export function StreamedPlayer(props: StreamedProps) {
  const { meetingId, relativePath } = props.media.target;
  return <StreamedFile key={`${meetingId}/${relativePath}`} {...props} />;
}

function StreamedFile({ media, playback, focusPlayer }: StreamedProps) {
  const [stream, elementFared] = useStream(media.target);
  // The transport lives here, not in the element, so a new URL's element takes over the run.
  const { element, metadataLoaded } = usePlaybackSeek(playback);
  const isEnded = hasEndedPlay(stream);
  useEffect(() => {
    if (isEnded) playback.reportRun("idle");
  }, [isEnded, playback]);
  const fallback = (why: string) => (
    <DriveFallbackNotice fallback={media.fallback} why={why} focusPlayer={focusPlayer} />
  );
  switch (stream.kind) {
    case "asking":
      return <Skeleton className={mediaBoxClass(media.file)} />;
    case "unavailable":
      return fallback(failureWords(stream.failure));
    case "failed":
      return fallback(`The stream from Drive did not start. ${stream.message}`);
    case "stopped":
      return fallback("Drive stopped sending the recording.");
    case "ready":
      return (
        <div className="flex flex-col gap-1.5">
          {/* A new URL is a new element, which resumes where the old one stopped. */}
          <RecordingVideo
            key={stream.url}
            src={stream.url}
            file={media.file}
            playback={playback}
            element={element}
            onMetadataLoaded={metadataLoaded}
            onOutcome={elementFared}
          />
          <p className="text-caption text-muted">Streaming from Drive</p>
        </div>
      );
  }
}
