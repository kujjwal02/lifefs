import { DocsShell } from "@/components/docs-shell";
import { NotFoundPage } from "@/components/not-found-page";
import { PageBody, preloadPageBody } from "@/components/page-body";
import { pageData } from "@/lib/page-data.server";
import { source } from "@/lib/source.server";
import { isRouteErrorResponse } from "react-router";
import type { Route } from "./+types/doc-page";

export async function loader({ params }: Route.LoaderArgs) {
  const slugs = (params["*"] ?? "").split("/").filter((segment) => segment !== "");
  const page = source.getPage(slugs);
  if (page === undefined) {
    // Only published URLs are prerendered, so this is reached in dev only.
    throw new Error(`No published page at /${slugs.join("/")}`);
  }
  return pageData(page);
}

// Navigation loads the next body with its data, so the page never shows an empty article.
export async function clientLoader({ serverLoader }: Route.ClientLoaderArgs) {
  const data = await serverLoader();
  await preloadPageBody(data.collection, data.path);
  return data;
}

export function meta({ loaderData }: Route.MetaArgs) {
  if (loaderData === undefined) {
    return [{ title: "Page not found · lifefs docs" }];
  }
  const title = loaderData.url === "/" ? "lifefs docs" : `${loaderData.title} · lifefs docs`;
  return loaderData.description === ""
    ? [{ title }]
    : [{ title }, { name: "description", content: loaderData.description }];
}

export default function DocPage({ loaderData }: Route.ComponentProps) {
  return (
    <DocsShell nav={loaderData.nav}>
      <PageBody
        key={loaderData.url}
        collection={loaderData.collection}
        path={loaderData.path}
        title={loaderData.title}
        description={loaderData.description}
      />
    </DocsShell>
  );
}

export function ErrorBoundary({ error }: Route.ErrorBoundaryProps) {
  if (isRouteErrorResponse(error) && error.status === 404) {
    return <NotFoundPage />;
  }
  throw error;
}
