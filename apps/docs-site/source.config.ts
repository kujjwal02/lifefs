// Fumadocs MDX collections. Each collection lists only the published pages of its folder, so an
// unpublished page never reaches the build output.
import { defineConfig, defineDocs } from "fumadocs-mdx/config";
import { plainPageSchema } from "./app/lib/page-title";
import { remarkPlainPages } from "./app/lib/remark-plain-pages";
import { remarkSearchText } from "./app/lib/remark-search-text";
import { publishedFilesIn } from "./app/lib/site-pages";

/** One collection per source folder. `async` keeps each page body in its own chunk. */
function publishedDocs(dir: string, folder: string) {
  return defineDocs({
    dir,
    docs: { files: publishedFilesIn(folder), async: true, schema: plainPageSchema },
  });
}

export const engineering = publishedDocs("../../docs", "docs");
export const site = publishedDocs("content", "apps/docs-site/content");
export const generated = publishedDocs("generated", "apps/docs-site/generated");

export default defineConfig({
  mdxOptions: {
    // Both run before the default preset: the title heading never reaches the TOC, and
    // remark-structure reads the plain search text.
    remarkPlugins: (defaults) => [remarkPlainPages, remarkSearchText, ...defaults],
  },
});
