// Fails when a published page links to a page, heading or file that does not exist. A link to an
// unpublished file passes: the site prints it as plain text.
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { getTableOfContents } from "fumadocs-core/content/toc";
import { type FileObject, printErrors, validateFiles } from "next-validate-link";
import { listPublishedPages, urlForAbsolutePath } from "../app/lib/site-pages";

function scannedUrls(files: readonly FileObject[]) {
  const urls = new Map(
    files.map((file) => [
      file.url ?? "",
      { hashes: getTableOfContents(file.content).map((item) => item.url.slice(1)) },
    ]),
  );
  return { urls, fallbackUrls: [] };
}

/** The repo docs link `name.md`, without the `./` the library default expects. */
function classifyHref(pathname: string): "url" | "relative-file-path" | "relative-url" {
  if (pathname.startsWith("/")) {
    return "url";
  }
  return /\.mdx?$/.test(pathname) ? "relative-file-path" : "relative-url";
}

/**
 * The site URL of a linked file. An unpublished file passes: the site prints that link as plain
 * text. A missing file maps to a URL no page has, so the check reports it.
 */
function urlForLinkedFile(filePath: string): string | undefined {
  const absolutePath = path.resolve(filePath);
  if (!existsSync(absolutePath)) {
    return `/missing-file${absolutePath}`;
  }
  return urlForAbsolutePath(absolutePath);
}

const files: FileObject[] = listPublishedPages().map((page) => ({
  path: page.absolutePath,
  content: readFileSync(page.absolutePath, "utf8"),
  url: page.url,
}));
const scanned = scannedUrls(files);

const results = await Promise.all(
  files.map((file) =>
    validateFiles([file], {
      scanned,
      checkRelativePaths: "as-url",
      baseDir: path.dirname(file.path),
      pathToUrl: urlForLinkedFile,
      determinatePathname: classifyHref,
      markdown: { components: { ArchitectureView: { attributes: [] } } },
    }),
  ),
);
const failures = results.flat();
printErrors(failures, true);
const errorCount = failures.reduce((total, result) => total + result.errors.length, 0);
console.log(`Link check: ${String(files.length)} pages, ${String(errorCount)} broken links.`);
