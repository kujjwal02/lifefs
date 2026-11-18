import { rename, rmdir } from "node:fs/promises";
import path from "node:path";
import type { Config } from "@react-router/dev/config";
import { listPublishedPages } from "./app/lib/site-pages";

export default {
  // A fully static site: every page prerenders to HTML at build time, and no server runs.
  ssr: false,
  prerender: {
    paths: () => [
      ...listPublishedPages().map((page) => page.url),
      "/api/search",
      "/api/search-sections",
      "/404",
    ],
    concurrency: 4,
  },
  // Workers static assets serve `404.html` for any path that has no file.
  async buildEnd({ reactRouterConfig }) {
    const client = path.join(reactRouterConfig.buildDirectory, "client");
    await rename(path.join(client, "404", "index.html"), path.join(client, "404.html"));
    await rmdir(path.join(client, "404"));
  },
} satisfies Config;
