// The shapes a diagram is made of, before and after layout. The renderer reads only these types,
// so it does not depend on LikeC4 or on the layout engine.

/** What an element is. Code draws in the accent, a tool in neutral grey, a person with a glyph. */
export type NodeShape = "system" | "module" | "tool" | "person";

/** Code edges are uniform dependencies and stay unlabelled. Runtime edges say what they carry. */
export type EdgeKind = "code" | "runtime";

export type LayoutDirection = "down" | "right";

export interface DiagramNode {
  readonly id: string;
  readonly title: string;
  readonly summary: string;
  /** Full description and technology, shown as the hover tooltip. */
  readonly tooltip: string;
  readonly shape: NodeShape;
  /** Id of the group that contains this node, if any. */
  readonly groupId: string | undefined;
}

export interface DiagramGroup {
  readonly id: string;
  readonly title: string;
  readonly groupId: string | undefined;
}

export interface DiagramEdge {
  readonly id: string;
  readonly sourceId: string;
  readonly targetId: string;
  readonly kind: EdgeKind;
  /** Shown text. Empty when the edge kind already says it all. */
  readonly label: string;
  /** Position in a dynamic view, from 1. */
  readonly step: number | undefined;
}

export interface DiagramSpec {
  readonly viewId: string;
  readonly title: string;
  readonly description: string;
  readonly direction: LayoutDirection;
  readonly nodes: readonly DiagramNode[];
  readonly groups: readonly DiagramGroup[];
  readonly edges: readonly DiagramEdge[];
}

export interface Point {
  readonly x: number;
  readonly y: number;
}

export interface Box {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface PlacedNode extends Box {
  readonly node: DiagramNode;
  readonly titleLines: readonly string[];
  readonly summaryLines: readonly string[];
}

export interface PlacedGroup extends Box {
  readonly group: DiagramGroup;
}

/** What a label sits on. Its backing matches it, so the label masks the line and nothing else. */
export type LabelSurface = "canvas" | "group";

export interface PlacedEdge {
  readonly edge: DiagramEdge;
  readonly points: readonly Point[];
  readonly labelBox: Box | undefined;
  readonly labelSurface: LabelSurface;
  readonly labelLines: readonly string[];
}

export interface DiagramLayout {
  readonly spec: DiagramSpec;
  readonly width: number;
  readonly height: number;
  readonly nodes: readonly PlacedNode[];
  readonly groups: readonly PlacedGroup[];
  readonly edges: readonly PlacedEdge[];
}
