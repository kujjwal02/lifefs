// Reads every view of the LikeC4 model into a DiagramSpec. LikeC4 resolves the view rules
// (include, exclude, where), so the diagrams show exactly what `likec4 validate` checked.
import { LikeC4 } from "likec4";
import type {
  DiagramEdge,
  DiagramGroup,
  DiagramNode,
  DiagramSpec,
  EdgeKind,
} from "./diagram-model";
import type { LayoutDirection, NodeShape } from "./diagram-model";

type ComputedModel = Awaited<ReturnType<LikeC4["computedModel"]>>;
type ViewModel = ReturnType<ComputedModel["views"]> extends Iterable<infer View> ? View : never;
type NodeModel = ReturnType<ViewModel["nodes"]> extends Iterable<infer Node> ? Node : never;
type EdgeModel = ReturnType<ViewModel["edges"]> extends Iterable<infer Edge> ? Edge : never;

/** Element kinds declared in architecture/lifefs.c4, mapped to a drawn shape. */
const SHAPE_BY_KIND: Readonly<Record<string, NodeShape>> = {
  person: "person",
  system: "system",
  module: "module",
  tool: "tool",
};

function shapeOf(node: NodeModel): NodeShape {
  const kind = node.element?.kind ?? node.kind;
  const shape = SHAPE_BY_KIND[kind];
  if (shape === undefined) {
    const known = Object.keys(SHAPE_BY_KIND).join(", ");
    throw new Error(`architecture node ${node.id}: element kind "${kind}" has no shape (${known})`);
  }
  return shape;
}

function directionOf(view: ViewModel): LayoutDirection {
  const rule = view.$view.autoLayout;
  switch (rule.direction) {
    case "TB":
    case "BT":
      return "down";
    case "LR":
    case "RL":
      return "right";
  }
}

function toNode(node: NodeModel, groupId: string | undefined): DiagramNode {
  const element = node.element;
  const description = (element?.description ?? node.description).text ?? "";
  const summary = element?.summary.text ?? description;
  const technology = element?.technology ?? node.technology;
  return {
    id: node.id,
    title: node.title,
    summary,
    tooltip: technology === null ? description : `${description}\n${technology}`,
    shape: shapeOf(node),
    groupId,
  };
}

function toEdge(edge: EdgeModel, isDynamic: boolean, index: number): DiagramEdge {
  const kind: EdgeKind = edge.isTagged("runtime") ? "runtime" : "code";
  // LikeC4 labels an edge that merges several relations "[...]"; such an edge stays unlabelled.
  const isMerged = edge.$edge.relations.length > 1;
  const isLabelled = (isDynamic || kind === "runtime") && !isMerged;
  return {
    id: edge.id,
    sourceId: edge.source.id,
    targetId: edge.target.id,
    kind,
    label: isLabelled ? (edge.label ?? "") : "",
    step: isDynamic ? index + 1 : undefined,
  };
}

function toSpec(view: ViewModel): DiagramSpec {
  const nodes: DiagramNode[] = [];
  const groups: DiagramGroup[] = [];
  for (const node of view.nodes()) {
    const groupId = node.parent?.id;
    if (node.hasChildren()) {
      groups.push({ id: node.id, title: node.title, groupId });
    } else {
      nodes.push(toNode(node, groupId));
    }
  }
  const isDynamic = view.isDynamicView();
  return {
    viewId: view.id,
    title: view.titleOrId,
    description: view.description.text ?? "",
    direction: directionOf(view),
    nodes,
    groups,
    edges: [...view.edges()].map((edge, index) => toEdge(edge, isDynamic, index)),
  };
}

/** Every view in the workspace at `workspaceDir`, keyed by view id. */
export async function readViews(workspaceDir: string): Promise<Map<string, DiagramSpec>> {
  const workspace = await LikeC4.fromWorkspace(workspaceDir, {
    logger: false,
    throwIfInvalid: true,
  });
  const model = await workspace.computedModel();
  return new Map([...model.views()].map((view) => [view.id, toSpec(view)]));
}
