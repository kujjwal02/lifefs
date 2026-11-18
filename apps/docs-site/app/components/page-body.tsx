// The article for one page: title, description, compiled body and the TOC rail. Bodies load on
// demand from `collections/browser`; route loaders preload them so navigation never suspends.
import browserCollections from "collections/browser";
import type { TOCItemType } from "fumadocs-core/toc";
import type { MDXProps } from "mdx/types";
import type { FC } from "react";
import { Suspense } from "react";
import type { PageCollection } from "@/lib/page-data.server";
import { mdxComponents } from "./mdx-components";
import { TocRail } from "./toc-rail";

interface PageHeader {
  readonly title: string;
  readonly description: string;
}

interface CompiledPage {
  readonly default: FC<MDXProps>;
  readonly toc: TOCItemType[] | ((props: Record<string, unknown>) => TOCItemType[]);
}

function tocOf(page: CompiledPage): TOCItemType[] {
  return typeof page.toc === "function" ? page.toc({}) : page.toc;
}

function renderPage(page: CompiledPage, header: PageHeader) {
  const Body = page.default;
  const toc = tocOf(page);
  return (
    <>
      <article className="min-w-0 pt-10 pb-24 lg:pt-14">
        <h1 className="font-display text-[2.5rem] leading-[1.1] font-[560] tracking-[-0.02em] text-balance">
          {header.title}
        </h1>
        {header.description !== "" && (
          <p className="mt-3 max-w-[60ch] text-lg text-muted">{header.description}</p>
        )}
        <div className="prose mt-8">
          <Body components={mdxComponents} />
        </div>
      </article>
      <TocRail toc={toc} />
    </>
  );
}

const pageBodies = {
  engineering: browserCollections.engineering.createClientLoader({
    id: "engineering",
    component: renderPage,
  }),
  site: browserCollections.site.createClientLoader({ id: "site", component: renderPage }),
  generated: browserCollections.generated.createClientLoader({
    id: "generated",
    component: renderPage,
  }),
} as const satisfies Record<PageCollection, unknown>;

/** Loads the compiled body ahead of render. */
export async function preloadPageBody(collection: PageCollection, path: string): Promise<void> {
  await pageBodies[collection].preload(path);
}

interface PageBodyProps extends PageHeader {
  readonly collection: PageCollection;
  readonly path: string;
}

function LoadedPage({ collection, path, ...header }: PageBodyProps) {
  return pageBodies[collection].useContent(path, header);
}

/**
 * On first load the prerendered HTML stays on screen while the body chunk loads: React keeps
 * server markup inside a suspended boundary during hydration.
 */
export function PageBody(props: PageBodyProps) {
  return (
    <Suspense fallback={null}>
      <LoadedPage {...props} />
    </Suspense>
  );
}
