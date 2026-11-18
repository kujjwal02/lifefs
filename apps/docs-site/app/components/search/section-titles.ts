// The section title of each heading URL, fetched once when the reader first searches.
import { type SectionTitles, sectionTitlesSchema } from "./search-rows";

let sectionTitles: Promise<SectionTitles> | undefined;

export function loadSectionTitles(): Promise<SectionTitles> {
  sectionTitles ??= fetch("/api/search-sections")
    .then((response) => response.json())
    .then((body: unknown) => sectionTitlesSchema.parse(body))
    // Without titles, hits still show their page. The next search fetches again.
    .catch((): SectionTitles => {
      sectionTitles = undefined;
      return {};
    });
  return sectionTitles;
}
