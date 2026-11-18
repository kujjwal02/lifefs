// Gives the search index plain text. Fumadocs' remark-structure slices the authored Markdown, so
// snippets would show backticks, table pipes and JSX tags. This plugin runs first and hands
// remark-structure the rendered text of each block through `data.structuredData`, which
// remark-structure records in place of the node.
import type { Nodes, Root, Table } from "mdast";
import type { StructuredDataContent } from "fumadocs-core/mdx-plugins/remark-structure";
import type {} from "mdast-util-mdx";
import { toString } from "mdast-util-to-string";

const CELL_SEPARATOR = " · ";

function plain(node: Nodes): string {
  return toString(node).replace(/\s+/g, " ").trim();
}

function tableRows(table: Table): StructuredDataContent[] {
  return table.children.slice(1).map((row) => ({
    heading: undefined,
    content: row.children
      .map(plain)
      .filter((cell) => cell !== "")
      .join(CELL_SEPARATOR),
  }));
}

function searchTextOf(node: Nodes): StructuredDataContent[] | undefined {
  if (node.type === "paragraph" || node.type === "blockquote") {
    return [{ heading: undefined, content: plain(node) }];
  }
  if (node.type === "table") {
    return tableRows(node);
  }
  if (node.type === "mdxJsxFlowElement") {
    // A leaf element (a diagram) has no text. One with children keeps only their text.
    return node.children.length === 0 ? [] : [{ heading: undefined, content: plain(node) }];
  }
  return undefined;
}

function annotate(node: Nodes): void {
  const contents = searchTextOf(node);
  if (contents !== undefined) {
    node.data = { ...node.data, structuredData: { contents } };
    return;
  }
  if ("children" in node) {
    node.children.forEach(annotate);
  }
}

export function remarkSearchText() {
  return (tree: Root) => {
    annotate(tree);
  };
}
