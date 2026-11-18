import { fileURLToPath } from "node:url";
import { reactRouter } from "@react-router/dev/vite";
import tailwindcss from "@tailwindcss/vite";
import { fumadocsMdx } from "fumadocs-mdx/vite";
import { defineConfig } from "vite";
import { architectureDiagramsPlugin } from "./app/architecture/diagrams-plugin.ts";

export default defineConfig({
  // tsconfig paths do not reach .mdx importers, so the alias is explicit.
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./app", import.meta.url)),
      // Entry files that fumadocs-mdx generates from source.config.ts.
      collections: fileURLToPath(new URL("./.source", import.meta.url)),
    },
  },
  // The default fs.allow is the workspace root, which holds docs/ and packages/ui.
  server: { port: 4321 },
  plugins: [fumadocsMdx(), tailwindcss(), reactRouter(), architectureDiagramsPlugin()],
});
