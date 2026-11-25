// How transcript lines group on screen: who spoke each run of lines.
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
