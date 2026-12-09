// Readies the host patchrome profile for a Meet run on the dev app: starts its Chrome, writes
// the dev native host manifest into its user data folder, loads the freshly built extension, and
// prints whether the profile is signed in to Google.
//
// Usage: bun tools/e2e/src/host-setup.ts [--profile lifefs-host]
//
// The extension is loaded through the browser-level DevTools endpoint because `patchrome cdp`
// talks to a tab, and `Extensions.loadUnpacked` exists only at the browser level.
import { existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { z } from "zod";
import { BrowserDevTools, chromeUserDataDir, loadExtension } from "./devtools";

const { values } = parseArgs({
  options: { profile: { type: "string", default: "lifefs-host" } },
});
const profile = values.profile;
const repoRoot = resolve(import.meta.dirname, "../../..");
const userDataDir = chromeUserDataDir(profile);
const extensionDir = join(repoRoot, "apps/extension/dist");

async function run(command: string[], cwd = repoRoot): Promise<string> {
  const child = Bun.spawn(command, { cwd, stdout: "pipe", stderr: "pipe" });
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  if (exitCode !== 0)
    throw new Error(`${command.join(" ")} failed: ${stderr.trim() || stdout.trim()}`);
  return stdout;
}

const patchrome = (...args: string[]): Promise<string> =>
  run(["npx", "-y", "patchrome@latest", "--profile", profile, "--session", "host-setup", ...args]);

async function targetDir(): Promise<string> {
  const metadata = z
    .object({ target_directory: z.string() })
    .parse(JSON.parse(await run(["cargo", "metadata", "--format-version", "1", "--no-deps"])));
  return metadata.target_directory;
}

// The profile must be a debug one: only debug Chrome is started with
// --enable-unsafe-extension-debugging, which `Extensions.loadUnpacked` needs.
await patchrome("profile", "create", profile, "--mode", "debug").catch(() => "exists");
await run(["bun", "run", "build"], join(repoRoot, "apps/extension"));
await patchrome("open", "about:blank");
const desktop = join(await targetDir(), "debug/lifefs-desktop");
if (!existsSync(desktop))
  throw new Error(`build the dev app first (just dev): ${desktop} is missing`);
await run([desktop, "write-native-manifest", userDataDir]);
const devtools = await BrowserDevTools.connect(profile);
const extensionId = await loadExtension(devtools, extensionDir).finally(() => {
  devtools.close();
});
const meetHome = await patchrome("goto", "https://meet.google.com/landing");
const isSignedIn =
  !meetHome.includes("accounts.google.com") &&
  !(await patchrome("text", "--inline")).includes("Sign in");
await patchrome("session", "close");
console.log(`extension ${extensionId} loaded from ${extensionDir}`);
console.log(
  isSignedIn
    ? "signed in to Google"
    : `not signed in: run npx -y patchrome@latest --profile ${profile} login https://meet.google.com --until 'https://meet.google.com/*' and sign in`,
);
