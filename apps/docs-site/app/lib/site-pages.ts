// The pages the site publishes, and their URLs. The site documents built code only. Every page in
// content/ is published: a concept page lands there in the change that builds its code. A page
// elsewhere joins the list below when it states a rule or direction that applies to every change
// now. Plans stay in the repo for agents, unpublished.
// The collections, the prerender list, the link rewriter and the link check all read this module.
// Node only: it resolves paths against the working directory.
import { existsSync, readdirSync } from "node:fs";
import path from "node:path";

/** Every site command runs from apps/docs-site. */
export const SITE_DIR = process.cwd();
export const REPO_ROOT = path.resolve(SITE_DIR, "../..");

interface PublishedPage {
  /** Repo-relative path of the markdown source. */
  readonly repoPath: string;
  /** Why the page is true now. */
  readonly reason: string;
}

const CONTENT_DIR = "apps/docs-site/content";

// A new concept page needs no list edit, so parallel features never touch this file.
const contentPages: readonly PublishedPage[] = readdirSync(path.join(REPO_ROOT, CONTENT_DIR))
  .filter((name) => name.endsWith(".mdx"))
  .toSorted()
  .map((name) => ({
    repoPath: `${CONTENT_DIR}/${name}`,
    reason: "Site page in content/, which holds pages about built code only",
  }));

export const PUBLISHED_PAGES: readonly PublishedPage[] = [
  ...contentPages,
  {
    repoPath: "apps/docs-site/generated/libraries.md",
    reason: "Generated from the workspace by check-arch",
  },
  { repoPath: "docs/engineering-standards.md", reason: "Rules every change follows today" },
  { repoPath: "docs/review-guidelines.md", reason: "The review every change passes today" },
  { repoPath: "docs/design.md", reason: "The design direction the site and app follow" },
  { repoPath: "docs/architecture-docs.md", reason: "How this site and its model work" },
];

// A wrong working directory would turn every link into plain text, so it fails here instead.
for (const page of PUBLISHED_PAGES) {
  if (!existsSync(path.join(REPO_ROOT, page.repoPath))) {
    throw new Error(
      `Published page ${page.repoPath} not found from ${SITE_DIR}. Run site commands in apps/docs-site.`,
    );
  }
}

/** Names of the published files in one repo-relative folder, for a collection's `files`. */
export function publishedFilesIn(folder: string): string[] {
  return PUBLISHED_PAGES.map((page) => page.repoPath)
    .filter((repoPath) => path.posix.dirname(repoPath) === folder)
    .map((repoPath) => path.posix.basename(repoPath));
}

/** `index` is the home page. Every other page maps to `/<file name>`. */
function urlForRepoPath(repoPath: string): string {
  const slug = path.posix.basename(repoPath).replace(/\.mdx?$/, "");
  return slug === "index" ? "/" : `/${slug}`;
}

/** The site URL for an absolute source path, or undefined when the site leaves it out. */
export function urlForAbsolutePath(absolutePath: string): string | undefined {
  const repoPath = path.relative(REPO_ROOT, absolutePath).split(path.sep).join("/");
  const isPublished = PUBLISHED_PAGES.some((page) => page.repoPath === repoPath);
  return isPublished ? urlForRepoPath(repoPath) : undefined;
}

/** Every published page with its absolute path and URL. */
export function listPublishedPages(): { readonly absolutePath: string; readonly url: string }[] {
  return PUBLISHED_PAGES.map(({ repoPath }) => ({
    absolutePath: path.join(REPO_ROOT, repoPath),
    url: urlForRepoPath(repoPath),
  }));
}
