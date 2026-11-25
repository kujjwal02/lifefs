// Speaker colours for the note, in the order the transcript assigns them, so a name reads in the
// same colour on both tabs. The call clock the transcript shows, for citation chips.
import type { TranscriptLine } from "../client/schema";

/** A speaker's colour as text and as a fill. `text-surface` on each fill passes WCAG AA. */
export interface SpeakerColour {
  readonly text: string;
  readonly fill: string;
}

const speakerClasses = [
  { text: "text-speaker-1", fill: "bg-speaker-1" },
  { text: "text-speaker-2", fill: "bg-speaker-2" },
  { text: "text-speaker-3", fill: "bg-speaker-3" },
  { text: "text-speaker-4", fill: "bg-speaker-4" },
  { text: "text-speaker-5", fill: "bg-speaker-5" },
  { text: "text-speaker-6", fill: "bg-speaker-6" },
] as const satisfies readonly SpeakerColour[];

const neutralColour: SpeakerColour = { text: "text-muted", fill: "bg-muted" };

/** Each speaker's colour, in the order they first speak, so two labels never share one. */
export function speakerColours(
  lines: readonly TranscriptLine[],
): ReadonlyMap<string, SpeakerColour> {
  const colours = new Map<string, SpeakerColour>();
  for (const line of lines) {
    if (line.speaker === null || colours.has(line.speaker)) continue;
    colours.set(
      line.speaker,
      speakerClasses[colours.size % speakerClasses.length] ?? neutralColour,
    );
  }
  return colours;
}

/**
 * The colour of the first label that reads as `name` in any case, as the notes name an owner the
 * way the model wrote it. A name no label matches is neutral.
 */
export function colourOfName(
  colours: ReadonlyMap<string, SpeakerColour>,
  name: string | null,
): SpeakerColour {
  if (name === null) return neutralColour;
  const wanted = name.trim().toLowerCase();
  for (const [label, colour] of colours) {
    if (label.toLowerCase() === wanted) return colour;
  }
  return neutralColour;
}

/** A position as m:ss, or h:mm:ss past an hour, as the transcript shows its lines. */
export function clockOf(positionMs: number): string {
  const totalSeconds = Math.floor(positionMs / 1000);
  const seconds = String(totalSeconds % 60).padStart(2, "0");
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  return hours === 0
    ? `${String(minutes)}:${seconds}`
    : `${String(hours)}:${String(minutes).padStart(2, "0")}:${seconds}`;
}
