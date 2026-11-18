// What a doc page needs from the build: its place in the collections, the navigation, and the
// architecture diagrams it embeds, rendered to SVG markup.
import { readFile } from "node:fs/promises";
import { diagramMarkup } from "virtual:architecture-diagrams";
import { listPublishedPages } from "./site-pages";
import { type DocPage, source } from "./source.server";

export type PageCollection = "engineering" | "site" | "generated";

export interface NavLink {
  readonly url: string;
  readonly title: string;
}

export interface NavGroup {
  readonly title: string;
  readonly links: readonly NavLink[];
}

/** Site pages first in a fixed order, then the guides by title. */
const START_ORDER = ["/", "/architecture-views", "/libraries"];

function navigation(): NavGroup[] {
  const pages = source.getPages();
  const start = START_ORDER.flatMap((url) => {
    const page = pages.find((candidate) => candidate.url === url);
    return page === undefined ? [] : [{ url, title: url === "/" ? "Overview" : page.data.title }];
  });
  const guides = pages
    .filter((page) => page.type === "engineering")
    .map((page) => ({ url: page.url, title: page.data.title }))
    .toSorted((left, right) => left.title.localeCompare(right.title));
  return [
    { title: "Start", links: start },
    { title: "Guides", links: guides },
  ];
}

const VIEW_ID = /<ArchitectureView\s+viewId="([^"]+)"/g;

async function embeddedViewIds(url: string): Promise<string[]> {
  const published = listPublishedPages().find((candidate) => candidate.url === url);
  if (published === undefined) {
    return [];
  }
  const markdown = await readFile(published.absolutePath, "utf8");
  return [...markdown.matchAll(VIEW_ID)].flatMap((match) =>
    match[1] === undefined ? [] : [match[1]],
  );
}

/** The markup of each view the page embeds. An unknown view id fails the build. */
function diagramsFor(viewIds: readonly string[]): Record<string, string> {
  const known = Object.keys(diagramMarkup).join(", ");
  return Object.fromEntries(
    viewIds.map((viewId) => {
      const markup = diagramMarkup[viewId];
      if (markup === undefined) {
        throw new Error(
          `ArchitectureView viewId "${viewId}" is not a view in the model (${known})`,
        );
      }
      return [viewId, markup];
    }),
  );
}

export async function pageData(page: DocPage) {
  return {
    collection: page.type,
    path: page.path,
    url: page.url,
    title: page.data.title,
    description: page.data.description ?? "",
    nav: navigation(),
    diagrams: diagramsFor(await embeddedViewIds(page.url)),
  };
}
