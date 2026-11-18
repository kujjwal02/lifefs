// Prerendered to a static JSON index. The browser downloads it once and searches locally.
import { createFromSource } from "fumadocs-core/search/server";
import { source } from "@/lib/source.server";

const server = createFromSource(source, {
  // remark-search-text gives body text without Markdown. Headings keep their source text, so
  // inline code marks leave here.
  async buildIndex(page) {
    const { structuredData } = await page.data.load();
    return {
      id: page.url,
      url: page.url,
      title: page.data.title,
      ...(page.data.description === undefined ? {} : { description: page.data.description }),
      structuredData: {
        ...structuredData,
        headings: structuredData.headings.map((heading) => ({
          ...heading,
          content: heading.content.replaceAll("`", ""),
        })),
      },
    };
  },
});

export async function loader() {
  return server.staticGET();
}
