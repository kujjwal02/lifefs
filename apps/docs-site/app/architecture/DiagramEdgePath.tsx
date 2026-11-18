// One edge: an orthogonal path with rounded bends, an arrowhead, and its label if it has one.
import type { PlacedEdge, Point } from "./diagram-model";
import { STEP_BADGE } from "./layout";
import { LABEL_PADDING, TYPE } from "./node-size";

const BEND_RADIUS_PX = 8;

function towards(from: Point, to: Point, distance: number): Point {
  const length = Math.hypot(to.x - from.x, to.y - from.y);
  if (length === 0) {
    return from;
  }
  return {
    x: from.x + ((to.x - from.x) * distance) / length,
    y: from.y + ((to.y - from.y) * distance) / length,
  };
}

const coords = ({ x, y }: Point): string => `${x.toFixed(1)} ${y.toFixed(1)}`;

/** A polyline whose bends are quarter curves, so right angles read as one continuous line. */
export function roundedPath(points: readonly Point[]): string {
  const [first, ...rest] = points;
  if (first === undefined) {
    return "";
  }
  let path = `M ${coords(first)}`;
  rest.forEach((corner, index) => {
    const previous = points[index] ?? corner;
    const next = rest[index + 1];
    if (next === undefined) {
      path += ` L ${coords(corner)}`;
      return;
    }
    const radius = Math.min(
      BEND_RADIUS_PX,
      Math.hypot(corner.x - previous.x, corner.y - previous.y) / 2,
      Math.hypot(next.x - corner.x, next.y - corner.y) / 2,
    );
    path += ` L ${coords(towards(corner, previous, radius))}`;
    path += ` Q ${coords(corner)} ${coords(towards(corner, next, radius))}`;
  });
  return path;
}

function EdgeLabel({ placed }: { readonly placed: PlacedEdge }) {
  const box = placed.labelBox;
  if (box === undefined) {
    return null;
  }
  const { step } = placed.edge;
  const badgePx = step === undefined ? 0 : STEP_BADGE.diameterPx + STEP_BADGE.gapPx;
  const textLeft = box.x + LABEL_PADDING.x + badgePx;
  const firstCenter = box.y + LABEL_PADDING.y + TYPE.labelLinePx / 2;
  return (
    <g className={`arch-edge__label arch-edge__label--on-${placed.labelSurface}`}>
      <rect x={box.x} y={box.y} width={box.width} height={box.height} rx={4} />
      {step === undefined ? null : (
        <g className="arch-edge__step" aria-hidden="true">
          <circle
            cx={box.x + LABEL_PADDING.x + STEP_BADGE.diameterPx / 2}
            cy={firstCenter}
            r={STEP_BADGE.diameterPx / 2}
          />
          <text x={box.x + LABEL_PADDING.x + STEP_BADGE.diameterPx / 2} y={firstCenter}>
            {step}
          </text>
        </g>
      )}
      <text fontSize={TYPE.labelSizePx}>
        {placed.labelLines.map((line, index) => (
          <tspan key={line} x={textLeft} y={firstCenter + index * TYPE.labelLinePx}>
            {line}
          </tspan>
        ))}
      </text>
    </g>
  );
}

export function DiagramEdgePath({
  placed,
  arrowId,
}: {
  readonly placed: PlacedEdge;
  readonly arrowId: string;
}) {
  const { edge } = placed;
  return (
    <g
      className={`arch-edge arch-edge--${edge.kind}`}
      data-source={edge.sourceId}
      data-target={edge.targetId}
    >
      <path
        className="arch-edge__line"
        d={roundedPath(placed.points)}
        markerEnd={`url(#${arrowId})`}
      />
      <EdgeLabel placed={placed} />
    </g>
  );
}
