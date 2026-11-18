// Turns search records into the rows the dialog shows: one heading row per page, then its best
// hits, each with its section path. Pure, so the dialog only renders.
import type { SortedResult } from "fumadocs-core/search";
import { z } from "zod";

export const sectionTitlesSchema = z.record(z.string(), z.string());
/** Section title by heading URL (`/design#rules`). From the `/api/search-sections` file. */
export type SectionTitles = z.infer<typeof sectionTitlesSchema>;

export interface SearchRow {
  readonly id: string;
  readonly url: string;
  readonly kind: "page" | "hit";
  /** For a page row, the page title. For a hit, the matched text. */
  readonly text: string;
  /** For a hit, "Page › Section". */
  readonly path: string;
}

const HITS_PER_PAGE = 3;
const SNIPPET_CHARS = 140;
const PATH_SEPARATOR = " › ";

/** A window of `text` around the first query term, so the match is always in view. */
export function snippetAround(text: string, query: string): string {
  if (text.length <= SNIPPET_CHARS) {
    return text;
  }
  const terms = query
    .toLowerCase()
    .split(/\s+/)
    .filter((term) => term !== "");
  const lower = text.toLowerCase();
  const first = Math.min(...terms.map((term) => lower.indexOf(term)).filter((at) => at >= 0));
  const start = Number.isFinite(first) ? Math.max(0, first - 40) : 0;
  const end = Math.min(text.length, start + SNIPPET_CHARS);
  const head = start > 0 ? "..." : "";
  const tail = end < text.length ? "..." : "";
  return `${head}${text.slice(start, end).trim()}${tail}`;
}

function hitRow(
  record: SortedResult,
  page: SortedResult,
  sections: SectionTitles,
  query: string,
): SearchRow {
  const section = record.type === "heading" ? record.content : sections[record.url];
  const path = section === undefined ? page.content : `${page.content}${PATH_SEPARATOR}${section}`;
  return {
    id: record.id,
    url: record.url,
    kind: "hit",
    text: record.type === "heading" ? record.content : snippetAround(record.content, query),
    path,
  };
}

/** Rows in result order: each page, then up to three of its hits. */
export function searchRows(
  records: readonly SortedResult[],
  sections: SectionTitles,
  query: string,
): SearchRow[] {
  const rows: SearchRow[] = [];
  let page: SortedResult | undefined;
  let hitCount = 0;
  for (const record of records) {
    if (record.type === "page") {
      page = record;
      hitCount = 0;
      rows.push({ id: record.id, url: record.url, kind: "page", text: record.content, path: "" });
    } else if (page !== undefined && hitCount < HITS_PER_PAGE) {
      hitCount += 1;
      rows.push(hitRow(record, page, sections, query));
    }
  }
  return rows;
}
