// Node and label sizes. The renderer draws text at the same sizes, so both read these constants.
import type { DiagramNode } from "./diagram-model";
import { textWidth, wrapText } from "./text-metrics";

export const TYPE = {
  titleSizePx: 14,
  titleLinePx: 18,
  summarySizePx: 12.5,
  summaryLinePx: 17,
  labelSizePx: 12.5,
  labelLinePx: 16,
  groupTitleSizePx: 12.5,
} as const;

export const NODE_PADDING = { x: 14, y: 12, titleToSummary: 3 } as const;
/** Person and tool nodes draw a 14 px glyph before the title. */
export const GLYPH = { sizePx: 14, gapPx: 7 } as const;
export const LABEL_PADDING = { x: 5, y: 2 } as const;

const NODE_WIDTHS_PX = [128, 136, 144, 152, 160, 168, 176, 184, 192, 200] as const;
const WIDTH_STEP_PX = 8;
const MAX_SUMMARY_LINES = 2;
const LABEL_MAX_WIDTH_PX = 136;

export interface NodeText {
  readonly width: number;
  readonly height: number;
  readonly titleLines: readonly string[];
  readonly summaryLines: readonly string[];
}

function glyphWidth(node: DiagramNode): number {
  switch (node.shape) {
    case "person":
    case "tool":
      return GLYPH.sizePx + GLYPH.gapPx;
    case "system":
    case "module":
      return 0;
  }
}

function fitAt(node: DiagramNode, width: number): NodeText {
  const inner = width - 2 * NODE_PADDING.x;
  const titleLines = wrapText(node.title, TYPE.titleSizePx, "semibold", inner - glyphWidth(node));
  const summaryLines = wrapText(node.summary, TYPE.summarySizePx, "regular", inner);
  const summaryPx =
    summaryLines.length === 0
      ? 0
      : NODE_PADDING.titleToSummary + summaryLines.length * TYPE.summaryLinePx;
  const height = 2 * NODE_PADDING.y + titleLines.length * TYPE.titleLinePx + summaryPx;
  return { width, height, titleLines, summaryLines };
}

/** The width at which the title fits on one line, rounded up to the width step. */
function titleWidth(node: DiagramNode): number {
  const text = textWidth(node.title, TYPE.titleSizePx, "semibold");
  const needed = text + glyphWidth(node) + 2 * NODE_PADDING.x;
  return Math.ceil(needed / WIDTH_STEP_PX) * WIDTH_STEP_PX;
}

/**
 * The narrowest width that keeps the title on one line and the summary within two. A title
 * never wraps: a long one widens the node past the widest step.
 */
export function sizeNode(node: DiagramNode): NodeText {
  for (const width of NODE_WIDTHS_PX) {
    const fitted = fitAt(node, width);
    if (fitted.titleLines.length === 1 && fitted.summaryLines.length <= MAX_SUMMARY_LINES) {
      return fitted;
    }
  }
  const widest = NODE_WIDTHS_PX[NODE_WIDTHS_PX.length - 1] ?? 0;
  return fitAt(node, Math.max(widest, titleWidth(node)));
}

export interface LabelText {
  readonly width: number;
  readonly height: number;
  readonly lines: readonly string[];
}

export function sizeLabel(text: string, stepWidthPx: number): LabelText {
  const lines = wrapText(text, TYPE.labelSizePx, "regular", LABEL_MAX_WIDTH_PX);
  const widest = Math.max(0, ...lines.map((line) => textWidth(line, TYPE.labelSizePx, "regular")));
  return {
    width: Math.ceil(widest + stepWidthPx + 2 * LABEL_PADDING.x),
    height: lines.length * TYPE.labelLinePx + 2 * LABEL_PADDING.y,
    lines,
  };
}
