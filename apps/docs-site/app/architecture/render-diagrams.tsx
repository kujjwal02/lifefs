// Prints every architecture view as static SVG markup, one JSON object keyed by view id.
// diagrams-plugin.ts runs this file in its own Bun process. LikeC4 keeps a language server
// alive, so a separate process ends cleanly and keeps LikeC4 out of the site's server build.
import path from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import { ArchitectureDiagram } from "./ArchitectureDiagram";
import { layoutDiagram } from "./layout";
import { readViews } from "./read-views";

const workspaceDir = path.resolve(process.argv[2] ?? "architecture");
const specs = await readViews(workspaceDir);
const layouts = await Promise.all([...specs.values()].map((spec) => layoutDiagram(spec)));
const markupByView = Object.fromEntries(
  layouts.map((layout) => [
    layout.spec.viewId,
    renderToStaticMarkup(<ArchitectureDiagram layout={layout} />),
  ]),
);
// Bun can exit before a pipe drains: stdout was cut at a 64 KiB multiple and the plugin got
// unterminated JSON. Waiting for the write callback keeps the process alive until the reader has it.
await new Promise<void>((resolve, reject) => {
  process.stdout.write(JSON.stringify(markupByView), (error) => {
    if (error === null || error === undefined) {
      resolve();
    } else {
      reject(error);
    }
  });
});
// LikeC4 keeps its language server alive; the markup is out, so the process ends here.
process.exit(0);
