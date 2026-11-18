// Components that compiled pages render with. MDX pages use <ArchitectureView /> without an
// import, so the source stays readable on GitHub.
import type { MDXComponents } from "mdx/types";
import type { ComponentProps } from "react";
import { Link, useLoaderData } from "react-router";
import { z } from "zod";

const diagramsSchema = z.object({ diagrams: z.record(z.string(), z.string()) });

/**
 * One architecture view as static SVG. The route loader rendered it at build time, so the page
 * ships the markup and no diagram code.
 */
function ArchitectureView({ viewId }: { readonly viewId: string }) {
  const { diagrams } = diagramsSchema.parse(useLoaderData());
  const markup = diagrams[viewId];
  if (markup === undefined) {
    throw new Error(`ArchitectureView "${viewId}" has no diagram in the page data`);
  }
  return <div className="not-prose" dangerouslySetInnerHTML={{ __html: markup }} />;
}

/** Site links navigate in the app; every other link is a plain anchor. */
function Anchor({ href = "", children, ...rest }: ComponentProps<"a">) {
  if (href.startsWith("/")) {
    return (
      <Link to={href} prefetch="intent" {...rest}>
        {children}
      </Link>
    );
  }
  return (
    <a href={href} {...rest}>
      {children}
    </a>
  );
}

function Table(props: ComponentProps<"table">) {
  return (
    <div className="table-scroll">
      <table {...props} />
    </div>
  );
}

export const mdxComponents: MDXComponents = { ArchitectureView, a: Anchor, table: Table };
