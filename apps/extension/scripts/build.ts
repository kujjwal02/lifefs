// Builds the unpacked extension into dist/: the worker as an ES module, the two content scripts
// as classic scripts (Chrome loads content scripts without module support), and the popup page
// with Tailwind and the @lifefs/ui tokens.
//
// Tailwind runs through its own compiler here, not through Bun's CSS bundler: Bun lowers
// `color-mix()` over custom properties to the unmixed colour, which turns every soft badge
// background into the full colour.
import { cp, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { compile, optimize } from "@tailwindcss/node";
import { Scanner } from "@tailwindcss/oxide";

const root = join(import.meta.dir, "..");
const outdir = join(root, "dist");

async function bundle(config: Parameters<typeof Bun.build>[0]): Promise<void> {
  const built = await Bun.build(config);
  if (built.success) return;
  for (const message of built.logs) console.error(message);
  throw new Error(`build failed: ${config.entrypoints.join(", ")}`);
}

async function popupCss(): Promise<string> {
  const from = join(root, "src/popup/popup.css");
  const compiler = await compile(await Bun.file(from).text(), {
    base: dirname(from),
    from,
    onDependency: () => undefined,
  });
  const sources = [
    { base: join(root, "src"), pattern: "**/*.{ts,tsx}", negated: false },
    ...compiler.sources,
  ];
  const candidates = new Scanner({ sources }).scan();
  return optimize(compiler.build(candidates), { file: from, minify: true }).code;
}

await rm(outdir, { recursive: true, force: true });
await bundle({
  entrypoints: [join(root, "src/worker/background.ts")],
  outdir,
  target: "browser",
  minify: true,
  format: "esm",
  naming: "background.js",
});
await bundle({
  entrypoints: [join(root, "src/content/content-main.ts")],
  outdir,
  target: "browser",
  minify: true,
  format: "iife",
  naming: "content.js",
});
await bundle({
  entrypoints: [join(root, "src/page/page-hook.ts")],
  outdir,
  target: "browser",
  minify: true,
  format: "iife",
  naming: "page-hook.js",
});
await bundle({
  entrypoints: [join(root, "src/popup/main.tsx")],
  outdir: join(outdir, "popup"),
  target: "browser",
  minify: true,
  naming: "popup.js",
});
// The offscreen document that records the Meet tab; its page loads the script as a module.
await bundle({
  entrypoints: [join(root, "src/tab-video/offscreen.ts")],
  outdir: join(outdir, "tab-video"),
  target: "browser",
  minify: true,
  format: "esm",
  naming: "offscreen.js",
});
await cp(join(root, "src/tab-video/offscreen.html"), join(outdir, "tab-video/offscreen.html"));
await Bun.write(join(outdir, "popup/popup.css"), await popupCss());
await cp(join(root, "src/popup/popup.html"), join(outdir, "popup/popup.html"));
await cp(join(root, "icons"), join(outdir, "icons"), { recursive: true });
await cp(join(root, "manifest.json"), join(outdir, "manifest.json"));
console.info(`built ${outdir}`);
