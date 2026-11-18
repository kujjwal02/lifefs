// Lays out one DiagramSpec with ELK's layered algorithm and orthogonal edge routing.
// ELK gives straight runs with right-angle bends, so edges never sweep across the page.
import ELK from "elkjs/lib/elk.bundled.js";
import type { ElkExtendedEdge, ElkNode, LayoutOptions } from "elkjs/lib/elk-api";
import type { DiagramLayout, DiagramSpec, LayoutDirection, PlacedEdge } from "./diagram-model";
import type { Box, LabelSurface, PlacedGroup, PlacedNode, Point } from "./diagram-model";
import { placeLabel, runBoxes } from "./label-placement";
import type { LabelObstacles } from "./label-placement";
import { sizeLabel, sizeNode } from "./node-size";
import type { LabelText, NodeText } from "./node-size";

/** A dynamic view's step badge: an 18 px circle and a 6 px gap before the label text. */
export const STEP_BADGE = { diameterPx: 18, gapPx: 6 } as const;
const GROUP_PADDING = "[top=36,left=14,bottom=16,right=14]";
/** Group outlines block labels like edges do, so no label straddles a border. */
const GROUP_BORDERS_KEY = "group borders";
/** Edge labels keep clear of the group title in the top-left corner. */
const GROUP_TITLE_BOX = { width: 140, height: 30 } as const;

const ELK_DIRECTION: Readonly<Record<LayoutDirection, string>> = { down: "DOWN", right: "RIGHT" };

function rootOptions(direction: LayoutDirection): LayoutOptions {
  return {
    "elk.algorithm": "layered",
    "elk.direction": ELK_DIRECTION[direction],
    "elk.hierarchyHandling": "INCLUDE_CHILDREN",
    "elk.edgeRouting": "ORTHOGONAL",
    "elk.json.shapeCoords": "ROOT",
    "elk.json.edgeCoords": "ROOT",
    "elk.padding": "[top=4,left=4,bottom=4,right=4]",
    "elk.spacing.nodeNode": "22",
    "elk.layered.spacing.nodeNodeBetweenLayers": "52",
    "elk.spacing.edgeNode": "18",
    "elk.spacing.edgeEdge": "12",
    "elk.layered.spacing.edgeNodeBetweenLayers": "20",
    "elk.layered.spacing.edgeEdgeBetweenLayers": "12",
    "elk.spacing.edgeLabel": "4",
    "elk.edgeLabels.placement": "CENTER",
    "elk.layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
    "elk.layered.considerModelOrder.strategy": "NODES_AND_EDGES",
    "elk.layered.crossingMinimization.forceNodeModelOrder": "false",
    "elk.layered.mergeEdges": "false",
  };
}

interface Measured {
  readonly nodes: ReadonlyMap<string, NodeText>;
  readonly labels: ReadonlyMap<string, LabelText>;
}

function measure(spec: DiagramSpec): Measured {
  const labels = new Map<string, LabelText>();
  for (const edge of spec.edges) {
    const badgePx = edge.step === undefined ? 0 : STEP_BADGE.diameterPx + STEP_BADGE.gapPx;
    if (edge.label !== "") {
      labels.set(edge.id, sizeLabel(edge.label, badgePx));
    }
  }
  return { nodes: new Map(spec.nodes.map((node) => [node.id, sizeNode(node)])), labels };
}

function elkChildren(
  spec: DiagramSpec,
  measured: Measured,
  groupId: string | undefined,
): ElkNode[] {
  const groups: ElkNode[] = spec.groups
    .filter((group) => group.groupId === groupId)
    .map((group) => ({
      id: group.id,
      layoutOptions: { "elk.padding": GROUP_PADDING },
      children: elkChildren(spec, measured, group.id),
    }));
  const leaves: ElkNode[] = spec.nodes
    .filter((node) => node.groupId === groupId)
    .map((node) => {
      const text = measured.nodes.get(node.id);
      return { id: node.id, width: text?.width ?? 0, height: text?.height ?? 0 };
    });
  return [...groups, ...leaves];
}

function elkEdges(spec: DiagramSpec, measured: Measured): ElkExtendedEdge[] {
  return spec.edges.map((edge) => {
    const label = measured.labels.get(edge.id);
    return {
      id: edge.id,
      sources: [edge.sourceId],
      targets: [edge.targetId],
      labels:
        label === undefined ? [] : [{ text: edge.label, width: label.width, height: label.height }],
    };
  });
}

function flatten(node: ElkNode): ElkNode[] {
  return (node.children ?? []).flatMap((child) => [child, ...flatten(child)]);
}

/** ELK leaves a few-pixel sideways step where an edge passes a label slot. Steps this short read
 * as a glitch, so the part of the edge before the step slides over and the line runs straight. */
const MAX_JOG_PX = 8;

function straightenJogs(points: readonly Point[]): Point[] {
  const straight = [...points];
  for (let index = 1; index + 2 < straight.length; index += 1) {
    const from = straight[index];
    const to = straight[index + 1];
    if (from === undefined || to === undefined) {
      continue;
    }
    const dx = to.x - from.x;
    const dy = to.y - from.y;
    if (Math.hypot(dx, dy) > MAX_JOG_PX) {
      continue;
    }
    for (let earlier = 0; earlier <= index; earlier += 1) {
      const point = straight[earlier];
      if (point !== undefined) {
        straight[earlier] = { x: point.x + dx, y: point.y + dy };
      }
    }
  }
  return straight.filter(
    (point, index) =>
      index === 0 || point.x !== straight[index - 1]?.x || point.y !== straight[index - 1]?.y,
  );
}

function edgePoints(edge: ElkExtendedEdge): Point[] {
  return straightenJogs(
    (edge.sections ?? []).flatMap((section) => [
      section.startPoint,
      ...(section.bendPoints ?? []),
      section.endPoint,
    ]),
  );
}

function surfaceUnder(box: Box | undefined, groups: readonly PlacedGroup[]): LabelSurface {
  if (box === undefined) {
    return "canvas";
  }
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  const isInGroup = groups.some(
    (group) =>
      cx > group.x && cx < group.x + group.width && cy > group.y && cy < group.y + group.height,
  );
  return isInGroup ? "group" : "canvas";
}

function placeEdges(
  spec: DiagramSpec,
  measured: Measured,
  laidOut: ElkNode,
  groups: readonly PlacedGroup[],
  taken: Box[],
): PlacedEdge[] {
  const byId = new Map((laidOut.edges ?? []).map((edge) => [edge.id, edge]));
  const pointsByEdge = new Map(
    spec.edges.map((edge) => {
      const elkEdge = byId.get(edge.id);
      return [edge.id, elkEdge === undefined ? [] : edgePoints(elkEdge)];
    }),
  );
  const runsByEdge = new Map([...pointsByEdge].map(([id, points]) => [id, runBoxes(points)]));
  runsByEdge.set(GROUP_BORDERS_KEY, groups.flatMap(groupBorders));
  const obstacles: LabelObstacles = { taken, runsByEdge };
  return spec.edges.map((edge) => {
    const points = pointsByEdge.get(edge.id) ?? [];
    const labelText = measured.labels.get(edge.id);
    const labelBox =
      labelText === undefined
        ? undefined
        : placeLabel(edge.id, points, labelText, spec.direction, obstacles);
    return {
      edge,
      points,
      labelBox,
      labelSurface: surfaceUnder(labelBox, groups),
      labelLines: labelText?.lines ?? [],
    };
  });
}

function groupBorders({ x, y, width, height }: PlacedGroup): Box[] {
  return [
    { x, y, width, height: 0 },
    { x, y: y + height, width, height: 0 },
    { x, y, width: 0, height },
    { x: x + width, y, width: 0, height },
  ];
}

function groupTitleBox(placed: PlacedGroup): Box {
  return { x: placed.x, y: placed.y, width: GROUP_TITLE_BOX.width, height: GROUP_TITLE_BOX.height };
}

/** Positions every node, group, edge and label of one view. */
export async function layoutDiagram(spec: DiagramSpec): Promise<DiagramLayout> {
  const measured = measure(spec);
  const laidOut: ElkNode = await new ELK().layout({
    id: spec.viewId,
    layoutOptions: rootOptions(spec.direction),
    children: elkChildren(spec, measured, undefined),
    edges: elkEdges(spec, measured),
  });
  const shapes = new Map(flatten(laidOut).map((shape) => [shape.id, shape]));
  const boxOf = (id: string) => {
    const shape = shapes.get(id);
    return {
      x: shape?.x ?? 0,
      y: shape?.y ?? 0,
      width: shape?.width ?? 0,
      height: shape?.height ?? 0,
    };
  };
  const nodes: PlacedNode[] = spec.nodes.map((node) => {
    const text = measured.nodes.get(node.id);
    return {
      ...boxOf(node.id),
      node,
      titleLines: text?.titleLines ?? [],
      summaryLines: text?.summaryLines ?? [],
    };
  });
  const groups: PlacedGroup[] = spec.groups.map((group) => ({ ...boxOf(group.id), group }));
  return {
    spec,
    width: Math.ceil(laidOut.width ?? 0),
    height: Math.ceil(laidOut.height ?? 0),
    nodes,
    groups,
    edges: placeEdges(spec, measured, laidOut, groups, [...nodes, ...groups.map(groupTitleBox)]),
  };
}
