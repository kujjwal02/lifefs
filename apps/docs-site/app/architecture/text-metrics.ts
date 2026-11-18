// Diagrams render at build time, where no browser can measure text. Node sizes come from
// Helvetica advance widths (AFM, units per 1000 em), which run close to the system UI faces.
// The safety factor covers SF Pro and Segoe UI, both slightly wider than Helvetica.

const ASCII_WIDTHS = [
  278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
  556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
  611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
  667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
  222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
const FIRST_PRINTABLE = 32;
const UNKNOWN_GLYPH_WIDTH = 600;
const SAFETY_FACTOR = { regular: 1.08, semibold: 1.14 } as const;

export type FontWeight = keyof typeof SAFETY_FACTOR;

/** Estimated rendered width in px of one line of text. */
export function textWidth(text: string, fontSizePx: number, weight: FontWeight): number {
  let units = 0;
  for (const char of text) {
    units += ASCII_WIDTHS[(char.codePointAt(0) ?? 0) - FIRST_PRINTABLE] ?? UNKNOWN_GLYPH_WIDTH;
  }
  return (units / 1000) * fontSizePx * SAFETY_FACTOR[weight];
}

/** Greedy word wrap. A single word wider than the line keeps its own line. */
export function wrapText(
  text: string,
  fontSizePx: number,
  weight: FontWeight,
  maxWidthPx: number,
): string[] {
  const lines: string[] = [];
  let current = "";
  for (const word of text.split(/\s+/).filter((part) => part !== "")) {
    const candidate = current === "" ? word : `${current} ${word}`;
    if (current !== "" && textWidth(candidate, fontSizePx, weight) > maxWidthPx) {
      lines.push(current);
      current = word;
    } else {
      current = candidate;
    }
  }
  if (current !== "") {
    lines.push(current);
  }
  return lines;
}
