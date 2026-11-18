// One node: a rounded box, a glyph for a person or a tool, and left-aligned text.
import type { PlacedNode } from "./diagram-model";
import { GLYPH, NODE_PADDING, TYPE } from "./node-size";

const CORNER_PX = 8;

function Outline({ placed }: { readonly placed: PlacedNode }) {
  return (
    <rect
      className="arch-node__outline"
      x={placed.x}
      y={placed.y}
      width={placed.width}
      height={placed.height}
      rx={CORNER_PX}
    />
  );
}

/** A person: head and shoulders. A tool: a terminal prompt. Drawn in the muted colour. */
function Glyph({ placed, centerY }: { readonly placed: PlacedNode; readonly centerY: number }) {
  const left = placed.x + NODE_PADDING.x;
  const half = GLYPH.sizePx / 2;
  const cx = left + half;
  switch (placed.node.shape) {
    case "person":
      return (
        <g className="arch-node__glyph" aria-hidden="true">
          <circle cx={cx} cy={centerY - 2.5} r={3} />
          <path d={`M ${String(cx - 5.5)} ${String(centerY + 6)} a 5.5 5 0 0 1 11 0`} />
        </g>
      );
    case "tool":
      return (
        <g className="arch-node__glyph" aria-hidden="true">
          <rect
            x={left + 0.75}
            y={centerY - half + 1.5}
            width={GLYPH.sizePx - 1.5}
            height={GLYPH.sizePx - 3}
            rx={2.5}
          />
          <path
            d={`M ${String(left + 3.5)} ${String(centerY - 2)} l 2.5 2 l -2.5 2 M ${String(cx)} ${String(centerY + 2.5)} h 3.5`}
          />
        </g>
      );
    case "system":
    case "module":
      return null;
  }
}

function hasGlyph(placed: PlacedNode): boolean {
  return placed.node.shape === "person" || placed.node.shape === "tool";
}

export function DiagramNodeShape({ placed }: { readonly placed: PlacedNode }) {
  const { node } = placed;
  const top = placed.y + NODE_PADDING.y;
  const left = placed.x + NODE_PADDING.x;
  const titleLeft = left + (hasGlyph(placed) ? GLYPH.sizePx + GLYPH.gapPx : 0);
  const firstTitleCenter = top + TYPE.titleLinePx / 2;
  const summaryTop =
    top + placed.titleLines.length * TYPE.titleLinePx + NODE_PADDING.titleToSummary;
  return (
    <g className={`arch-node arch-node--${node.shape}`} data-node={node.id}>
      <title>{`${node.title}: ${node.tooltip}`}</title>
      <Outline placed={placed} />
      <Glyph placed={placed} centerY={firstTitleCenter} />
      <text className="arch-node__title" fontSize={TYPE.titleSizePx}>
        {placed.titleLines.map((line, index) => (
          <tspan key={line} x={titleLeft} y={firstTitleCenter + index * TYPE.titleLinePx}>
            {line}
          </tspan>
        ))}
      </text>
      <text className="arch-node__summary" fontSize={TYPE.summarySizePx}>
        {placed.summaryLines.map((line, index) => (
          <tspan key={line} x={left} y={summaryTop + (index + 0.5) * TYPE.summaryLinePx}>
            {line}
          </tspan>
        ))}
      </text>
    </g>
  );
}
