// How transcript lines read on screen: who spoke each run of lines, in what colour, and when.
import type { TranscriptLine } from "../client/schema";

/** Back-to-back lines with one speaker label. */
export interface Turn {
  readonly speaker: string | null;
  /** The index of the turn's first line in the whole transcript. */
  readonly firstIndex: number;
  readonly lines: readonly TranscriptLine[];
}

/** Splits the lines where the label changes; labels, not numbers, name the speaker. */
export function turnsOf(lines: readonly TranscriptLine[]): readonly Turn[] {
  const turns: { speaker: string | null; firstIndex: number; lines: TranscriptLine[] }[] = [];
  lines.forEach((line, index) => {
    const last = turns.at(-1);
    if (last?.speaker === line.speaker) {
      last.lines.push(line);
    } else {
      turns.push({ speaker: line.speaker, firstIndex: index, lines: [line] });
    }
  });
  return turns;
}

const speakerClasses = [
  "text-speaker-1",
  "text-speaker-2",
  "text-speaker-3",
  "text-speaker-4",
  "text-speaker-5",
  "text-speaker-6",
] as const;

/** Each speaker's colour, in the order they first speak, so two labels never share one. */
export function speakerColours(lines: readonly TranscriptLine[]): ReadonlyMap<string, string> {
  const colours = new Map<string, string>();
  for (const line of lines) {
    if (line.speaker === null || colours.has(line.speaker)) continue;
    colours.set(line.speaker, speakerClasses[colours.size % speakerClasses.length] ?? "text-muted");
  }
  return colours;
}

/** A position as m:ss, or h:mm:ss past an hour. */
export function clockOf(positionMs: number): string {
  const totalSeconds = Math.floor(positionMs / 1000);
  const seconds = String(totalSeconds % 60).padStart(2, "0");
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  return hours === 0
    ? `${String(minutes)}:${seconds}`
    : `${String(hours)}:${String(minutes).padStart(2, "0")}:${seconds}`;
}
