// Prerendered to static JSON: the title of each section by heading URL, so a search hit can
// show "Page › Section".
import { source } from "@/lib/source.server";

export async function loader() {
  const entries = await Promise.all(
    source.getPages().map(async (page) => {
      const { structuredData } = await page.data.load();
      return structuredData.headings.map((heading) => [
        `${page.url}#${heading.id}`,
        heading.content.replaceAll("`", ""),
      ]);
    }),
  );
  return Response.json(Object.fromEntries(entries.flat()));
}
