// Adapts plain GitHub markdown to the site. The layout prints the title, so the first `# `
// heading leaves the body before the TOC is built. Relative `.md` links become site URLs, and
// links into a folder the site leaves out (`docs/port/`) become plain text.
// Hand-written: remark-rewrite-relative-links and similar plugins rewrite paths, but none maps a
// file to a route of this site or drops links to excluded files.
import path from "node:path";
import type { Link, Parent, Root, RootContent } from "mdast";
import { urlForAbsolutePath } from "./site-pages";

const RELATIVE_MARKDOWN_LINK = /^(?![a-z][a-z0-9+.-]*:|\/|#)([^#?]+\.mdx?)(#.*)?$/i;

type LinkTarget =
  | { readonly kind: "site"; readonly url: string }
  | { readonly kind: "excluded" }
  | { readonly kind: "unchanged" };

function resolveLink(url: string, sourcePath: string): LinkTarget {
  const match = RELATIVE_MARKDOWN_LINK.exec(url);
  const target = match?.[1];
  if (target === undefined) {
    return { kind: "unchanged" };
  }
  const page = urlForAbsolutePath(path.resolve(path.dirname(sourcePath), target));
  if (page === undefined) {
    return { kind: "excluded" };
  }
  return { kind: "site", url: `${page}${match?.[2] ?? ""}` };
}

function isParent(node: RootContent): node is RootContent & Parent {
  return "children" in node;
}

function rewriteLinks(parent: Parent, sourcePath: string): void {
  parent.children = parent.children.flatMap((child): RootContent[] => {
    if (child.type === "link") {
      return rewriteLink(child, sourcePath);
    }
    if (isParent(child)) {
      rewriteLinks(child, sourcePath);
    }
    return [child];
  });
}

function rewriteLink(link: Link, sourcePath: string): RootContent[] {
  const target = resolveLink(link.url, sourcePath);
  switch (target.kind) {
    case "site":
      link.url = target.url;
      return [link];
    case "excluded":
      return link.children;
    case "unchanged":
      return [link];
  }
}

export function remarkPlainPages() {
  return (tree: Root, file: { readonly path: string }) => {
    const titleIndex = tree.children.findIndex(
      (node) => node.type === "heading" && node.depth === 1,
    );
    if (titleIndex !== -1) {
      tree.children.splice(titleIndex, 1);
    }
    rewriteLinks(tree, file.path);
  };
}
