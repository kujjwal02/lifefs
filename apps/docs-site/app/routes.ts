import { index, type RouteConfig, route } from "@react-router/dev/routes";

export default [
  route("api/search", "routes/search-index.ts"),
  route("api/search-sections", "routes/search-sections.ts"),
  route("404", "routes/not-found.tsx"),
  // A splat route does not match `/` during prerender, so the home page needs its own entry.
  index("routes/doc-page.tsx", { id: "home" }),
  route("*", "routes/doc-page.tsx"),
] satisfies RouteConfig;
