// lifefs pages stay plain markdown that reads well on GitHub: no front matter, and the first
// `# ` line outside a code fence is the title. Fumadocs validates front matter before any remark
// plugin runs, so the schema reads the title from the source text.
import { pageSchema } from "fumadocs-core/source/schema";
import { z } from "zod";

/** The text of the first level-one heading outside a code fence. */
export function titleFromFirstHeading(markdown: string): string | undefined {
  let isInFence = false;
  for (const line of markdown.split("\n")) {
    if (/^\s*(```|~~~)/.test(line)) {
      isInFence = !isInFence;
    } else if (!isInFence && line.startsWith("# ")) {
      return line.slice(2).replaceAll("`", "").trim();
    }
  }
  return undefined;
}

/** Front matter schema: the title defaults to the first heading, and a page without one fails. */
export function plainPageSchema({ path, source }: { path: string; source: string }) {
  const title = titleFromFirstHeading(source);
  if (title === undefined) {
    throw new Error(`${path}: a page needs a first "# " heading for its title`);
  }
  return pageSchema.extend({ title: z.string().default(title) });
}
