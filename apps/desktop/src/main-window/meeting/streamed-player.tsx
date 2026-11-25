// A recording that only Drive keeps, played through the server's stream under a ticket. When
// Drive will not stream it, the player shows the notice the file had before streaming.
import { Skeleton } from "@lifefs/ui";
import { useRef, useState } from "react";
import type { DriveStreamFailure } from "../client/schema";
import type { Playback } from "./playback";
import type { Streamed } from "./player-media";
import { DriveFallbackNotice } from "./player-notes";
import { RecordingVideo } from "./recording-video";
import { useStreamTicket } from "./stream-ticket";

/** Whether the stream still sends the file. A stopped stream does not come back on its own. */
type StreamState = "sending" | "stopped";

function failureWords(failure: DriveStreamFailure): string {
  switch (failure) {
    case "needs_sign_in":
      return "Drive needs a new sign-in to play this here. Settings shows how.";
    case "not_found":
      return "Drive no longer has this file.";
    case "refused":
      return "Drive refused access to this file.";
  }
}

interface StreamedProps {
  readonly media: Streamed;
  readonly playback: Playback;
  readonly focusPlayer: () => void;
}

/** A new file is a new player, so it asks its own ticket and its stream starts as sending. */
export function StreamedPlayer(props: StreamedProps) {
  const { meetingId, relativePath } = props.media.target;
  return <StreamedFile key={`${meetingId}/${relativePath}`} {...props} />;
}

function StreamedFile({ media, playback, focusPlayer }: StreamedProps) {
  const ticket = useStreamTicket(media.target);
  const [stream, setStream] = useState<StreamState>("sending");
  const isPlayingRef = useRef(false);
  const fallback = (why: string) => (
    <DriveFallbackNotice fallback={media.fallback} why={why} focusPlayer={focusPlayer} />
  );
  if (stream === "stopped") return fallback("Drive stopped sending the recording.");
  switch (ticket.kind) {
    case "asking":
      return <Skeleton className="h-10 w-full rounded-md" />;
    case "unavailable":
      return fallback(failureWords(ticket.failure));
    case "failed":
      return fallback(`The stream from Drive did not start. ${ticket.message}`);
    case "ready":
      return (
        <div className="flex flex-col gap-1.5">
          {/* A new URL is a new element, which resumes where the old one stopped. */}
          <RecordingVideo
            key={ticket.url}
            src={ticket.url}
            file={media.file}
            playback={playback}
            isPlayingRef={isPlayingRef}
            onUnplayable={() => {
              setStream("stopped");
            }}
          />
          <p className="text-caption text-muted">Streaming from Drive</p>
        </div>
      );
  }
}
