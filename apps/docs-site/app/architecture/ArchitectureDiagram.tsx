// Renders a laid-out view as static SVG with a legend. No state and no effects, so it renders
// on the server in any React host. Colours come from architecture-diagram.css, which app.css imports.
import type { DiagramLayout, PlacedGroup } from "./diagram-model";
import { DiagramEdgePath } from "./DiagramEdgePath";
import { DiagramNodeShape } from "./DiagramNodeShape";
import { TYPE } from "./node-size";
import { textWidth } from "./text-metrics";

/** The smallest text is 12.5 px; the drawing never shrinks below 12 px text. */
const MIN_SCALE = 12 / TYPE.summarySizePx;

interface LegendEntry {
  readonly key: string;
  readonly swatchClass: string;
  readonly text: string;
}

function legendFor(layout: DiagramLayout): LegendEntry[] {
  const shapes = new Set(layout.nodes.map((placed) => placed.node.shape));
  const entries: LegendEntry[] = [];
  if (shapes.has("module")) {
    entries.push({ key: "module", swatchClass: "module", text: "Crate or package" });
  }
  if (shapes.has("tool")) {
    entries.push({ key: "tool", swatchClass: "tool", text: "Tool" });
  }
  if (
    layout.edges.some((placed) => placed.edge.kind === "code" && placed.edge.step === undefined)
  ) {
    entries.push({ key: "code", swatchClass: "arrow", text: "Unlabelled arrow: code dependency" });
  }
  return entries;
}

function Legend({ layout }: { readonly layout: DiagramLayout }) {
  return (
    <figcaption className="arch-diagram__legend">
      {legendFor(layout).map((entry) => (
        <span key={entry.key} className="arch-diagram__legend-item">
          <span className={`arch-swatch arch-swatch--${entry.swatchClass}`} aria-hidden="true" />
          {entry.text}
        </span>
      ))}
    </figcaption>
  );
}

function GroupTitle({ placed }: { readonly placed: PlacedGroup }) {
  const width = textWidth(placed.group.title, TYPE.groupTitleSizePx, "semibold") + 8;
  return (
    <g className="arch-group-title">
      <rect x={placed.x + 12} y={placed.y + 11} width={width} height={18} rx={3} />
      <text x={placed.x + 16} y={placed.y + 20} fontSize={TYPE.groupTitleSizePx}>
        {placed.group.title}
      </text>
    </g>
  );
}

export function ArchitectureDiagram({ layout }: { readonly layout: DiagramLayout }) {
  const { spec, width, height } = layout;
  const arrowId = `arch-arrow-${spec.viewId}`;
  return (
    <figure className="arch-diagram" data-view={spec.viewId}>
      <div className="arch-diagram__canvas">
        <svg
          className="arch-diagram__svg"
          viewBox={`0 0 ${String(width)} ${String(height)}`}
          style={{
            maxWidth: `${String(width)}px`,
            minWidth: `${String(Math.ceil(width * MIN_SCALE))}px`,
          }}
          role="img"
          aria-label={`${spec.title}. ${spec.description}`}
        >
          <defs>
            <marker
              id={arrowId}
              viewBox="0 0 10 10"
              refX={9.5}
              refY={5}
              markerWidth={8}
              markerHeight={8}
              markerUnits="userSpaceOnUse"
              orient="auto-start-reverse"
            >
              <path className="arch-edge__arrow" d="M 1 1.5 L 9.5 5 L 1 8.5 Z" />
            </marker>
          </defs>
          {layout.groups.map((placed) => (
            <g key={placed.group.id} className="arch-group">
              <rect x={placed.x} y={placed.y} width={placed.width} height={placed.height} rx={12} />
            </g>
          ))}
          {layout.edges.map((placed) => (
            <DiagramEdgePath key={placed.edge.id} placed={placed} arrowId={arrowId} />
          ))}
          {layout.groups.map((placed) => (
            <GroupTitle key={placed.group.id} placed={placed} />
          ))}
          {layout.nodes.map((placed) => (
            <DiagramNodeShape key={placed.node.id} placed={placed} />
          ))}
        </svg>
      </div>
      <Legend layout={layout} />
    </figure>
  );
}
