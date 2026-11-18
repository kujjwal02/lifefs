// Serves `virtual:architecture-diagrams`: the SVG markup of every view, rendered at build time
// by render-diagrams.tsx in a child process. In dev, a model edit re-renders the views and
// reloads the open page.
import { execFile } from "node:child_process";
import path from "node:path";
import { promisify } from "node:util";
import type { Plugin, ViteDevServer } from "vite";

const MODULE_ID = "virtual:architecture-diagrams";
const RESOLVED_ID = `\0${MODULE_ID}`;
const RENDERER = "app/architecture/render-diagrams.tsx";
const WORKSPACE_DIR = "architecture";
const MAX_OUTPUT_BYTES = 32 * 1024 * 1024;
// Two views render in about a second. A hung LikeC4 process fails the build instead of stalling it.
const RENDER_TIMEOUT_MS = 60_000;

const run = promisify(execFile);

async function renderViews(root: string): Promise<string> {
  // process.execPath is Bun: every site command runs with `bun x --bun`.
  const { stdout } = await run(process.execPath, [RENDERER, WORKSPACE_DIR], {
    cwd: root,
    maxBuffer: MAX_OUTPUT_BYTES,
    timeout: RENDER_TIMEOUT_MS,
  });
  return stdout;
}

function reloadOnModelEdit(server: ViteDevServer, root: string): void {
  const workspace = path.join(root, WORKSPACE_DIR);
  // The model spans subfolders (crates/, packages/, ...), so the whole folder is watched.
  server.watcher.add(workspace);
  server.watcher.on("all", (_event, file) => {
    const isInWorkspace = !path.relative(workspace, file).startsWith("..");
    if (!isInWorkspace || !file.endsWith(".c4")) {
      return;
    }
    for (const environment of Object.values(server.environments)) {
      const module = environment.moduleGraph.getModuleById(RESOLVED_ID);
      if (module !== undefined) {
        environment.moduleGraph.invalidateModule(module);
      }
    }
    server.ws.send({ type: "full-reload" });
  });
}

export function architectureDiagramsPlugin(): Plugin {
  let root = process.cwd();
  return {
    name: "lifefs-architecture-diagrams",
    configResolved(config) {
      root = config.root;
    },
    configureServer(server) {
      reloadOnModelEdit(server, root);
    },
    resolveId(id) {
      return id === MODULE_ID ? RESOLVED_ID : undefined;
    },
    async load(id) {
      if (id !== RESOLVED_ID) {
        return undefined;
      }
      return `export const diagramMarkup = ${await renderViews(root)};`;
    },
  };
}
