// Puts each edge label on its own edge. A label sits centred on a straight run of the edge, so it
// reads as part of that line. Runs that follow the layout direction come first, longest first,
// tried at the middle and near the thirds, then beside the run. The first spot that covers no
// node, no earlier label and no other edge wins.
import type { Box, LayoutDirection, Point } from "./diagram-model";

const CLEARANCE_PX = 3;
const SPOTS_ALONG_RUN = [0.5, 0.35, 0.65] as const;

interface LabelSize {
  readonly width: number;
  readonly height: number;
}

interface Run {
  readonly start: Point;
  readonly end: Point;
  readonly length: number;
  readonly isAlongFlow: boolean;
}

function centredAt(center: Point, size: LabelSize): Box {
  return {
    x: center.x - size.width / 2,
    y: center.y - size.height / 2,
    width: size.width,
    height: size.height,
  };
}

function overlaps(a: Box, b: Box): boolean {
  return (
    a.x < b.x + b.width + CLEARANCE_PX &&
    b.x < a.x + a.width + CLEARANCE_PX &&
    a.y < b.y + b.height + CLEARANCE_PX &&
    b.y < a.y + a.height + CLEARANCE_PX
  );
}

function runsOf(points: readonly Point[], direction: LayoutDirection): Run[] {
  return points.slice(1).map((end, index) => {
    const start = points[index] ?? end;
    const isVertical = Math.abs(end.x - start.x) < Math.abs(end.y - start.y);
    return {
      start,
      end,
      length: Math.hypot(end.x - start.x, end.y - start.y),
      isAlongFlow: direction === "down" ? isVertical : !isVertical,
    };
  });
}

/** Thin boxes around every run of an edge, so labels keep off other lines. */
export function runBoxes(points: readonly Point[]): Box[] {
  return runsOf(points, "down").map(({ start, end }) => ({
    x: Math.min(start.x, end.x),
    y: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x),
    height: Math.abs(end.y - start.y),
  }));
}

const SIDE_GAP_PX = 6;

/** Boxes centred on the runs first, then beside them when every centred spot is blocked. */
function candidatesOn(
  points: readonly Point[],
  size: LabelSize,
  direction: LayoutDirection,
): Box[] {
  const runs = runsOf(points, direction);
  runs.sort(
    (left, right) =>
      Number(right.isAlongFlow) - Number(left.isAlongFlow) || right.length - left.length,
  );
  const spots = runs.flatMap(({ start, end }) =>
    SPOTS_ALONG_RUN.map((along) => ({
      isVertical: Math.abs(end.x - start.x) < Math.abs(end.y - start.y),
      at: { x: start.x + (end.x - start.x) * along, y: start.y + (end.y - start.y) * along },
    })),
  );
  const centred = spots.map(({ at }) => centredAt(at, size));
  const beside = spots.flatMap(({ at, isVertical }) => {
    const box = centredAt(at, size);
    return isVertical
      ? [
          { ...box, x: at.x + SIDE_GAP_PX },
          { ...box, x: at.x - SIDE_GAP_PX - size.width },
        ]
      : [
          { ...box, y: at.y + SIDE_GAP_PX },
          { ...box, y: at.y - SIDE_GAP_PX - size.height },
        ];
  });
  return [...centred, ...beside];
}

export interface LabelObstacles {
  /** Nodes, group titles and placed labels. Grows with each placed label. */
  readonly taken: Box[];
  /** Runs of every edge, keyed by edge id. */
  readonly runsByEdge: ReadonlyMap<string, readonly Box[]>;
}

/** Places one label on the edge `edgeId`, then marks its box as taken. */
export function placeLabel(
  edgeId: string,
  points: readonly Point[],
  size: LabelSize,
  direction: LayoutDirection,
  obstacles: LabelObstacles,
): Box {
  const otherRuns = [...obstacles.runsByEdge]
    .filter(([id]) => id !== edgeId)
    .flatMap(([, boxes]) => boxes);
  const blockers = [...obstacles.taken, ...otherRuns];
  const candidates = candidatesOn(points, size, direction);
  const chosen =
    candidates.find((candidate) => blockers.every((box) => !overlaps(candidate, box))) ??
    candidates.find((candidate) => obstacles.taken.every((box) => !overlaps(candidate, box))) ??
    candidates[0] ??
    centredAt(points[0] ?? { x: 0, y: 0 }, size);
  obstacles.taken.push(chosen);
  return chosen;
}
