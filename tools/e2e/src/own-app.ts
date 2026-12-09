import { spawn } from "node:child_process";
import { chmod, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { z } from "zod";
import { step } from "./log";

// The run's own dev app, with its own data folder, so the owner's installed app and data stay
// untouched. The app is built, copied to the work folder, signed and started from there.

const DEV_APP_NAME = "lifefs dev";
const SIGNING_IDENTITY_NAME = "lifefs Dev";
const HOST_MANIFEST_FILE = "app.lifefs.host.json";

const cargoMetadataSchema = z.object({ target_directory: z.string() });
// The copy keeps every field the app wrote and swaps only `path`.
const hostManifestSchema = z.looseObject({ path: z.string() });

export interface OwnApp {
  readonly pid: number;
  readonly dataFolder: string;
  readonly hostWrapperPath: string;
  stop(): void;
}

async function runChecked(command: string, args: readonly string[], cwd: string): Promise<string> {
  const child = Bun.spawn([command, ...args], { cwd, stdout: "pipe", stderr: "pipe" });
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  if (exitCode !== 0) {
    throw new Error(
      `${command} ${args.slice(0, 2).join(" ")} exited ${String(exitCode)}: ${stderr.trim()}`,
    );
  }
  return stdout;
}

// A stable identity keeps the Accessibility grant that the shortcut press needs across builds.
// The hash form avoids the ambiguity of two certificates with one name.
async function signingIdentity(repoRoot: string): Promise<string> {
  const named = process.env["LIFEFS_DEV_SIGNING_IDENTITY"];
  if (named) return named;
  const listed = await runChecked(
    "security",
    ["find-identity", "-v", "-p", "codesigning"],
    repoRoot,
  );
  const hash = new RegExp(`(\\w{40})\\s+"${SIGNING_IDENTITY_NAME}"`).exec(listed)?.[1];
  if (!hash) {
    throw new Error(
      `no trusted "${SIGNING_IDENTITY_NAME}" signing certificate. Create one in Keychain Access or set LIFEFS_DEV_SIGNING_IDENTITY.`,
    );
  }
  return hash;
}

async function buildBundle(repoRoot: string, identity: string): Promise<string> {
  step("building the dev app bundle (first build takes minutes)");
  const desktopFolder = join(repoRoot, "apps", "desktop");
  const build = Bun.spawn(
    [
      "cargo",
      "tauri",
      "build",
      "--debug",
      "--bundles",
      "app",
      "--config",
      "src-tauri/tauri.dev.conf.json",
    ],
    {
      cwd: desktopFolder,
      env: { ...process.env, APPLE_SIGNING_IDENTITY: identity },
      stdout: "ignore",
      stderr: "pipe",
    },
  );
  const [stderr, exitCode] = await Promise.all([new Response(build.stderr).text(), build.exited]);
  if (exitCode !== 0) throw new Error(`cargo tauri build failed: ${stderr.trim().slice(-2000)}`);
  const metadata = cargoMetadataSchema.parse(
    JSON.parse(
      await runChecked("cargo", ["metadata", "--format-version", "1", "--no-deps"], repoRoot),
    ),
  );
  return join(metadata.target_directory, "debug", "bundle", "macos", `${DEV_APP_NAME}.app`);
}

// The host runs as a separate process that Chrome starts from the manifest. Only a wrapper can
// give it the run's data folder, so the manifest in the browser's data folder names the wrapper.
async function writeHostWrapper(
  workFolder: string,
  binary: string,
  dataFolder: string,
): Promise<string> {
  const wrapperPath = join(workFolder, "host.sh");
  const script = `#!/bin/sh\nLIFEFS_DATA_DIR=${JSON.stringify(dataFolder)} exec ${JSON.stringify(binary)} "$@" 2>> ${JSON.stringify(join(workFolder, "host.log"))}\n`;
  await writeFile(wrapperPath, script);
  await chmod(wrapperPath, 0o755);
  return wrapperPath;
}

// Chrome started with `--user-data-dir` reads the manifests in that folder first. The app wrote
// its own manifest into the default folder at start; this copy keeps its fields and swaps the path.
export async function pointHostAtWrapper(
  wrapperPath: string,
  browserDataFolder: string,
): Promise<void> {
  const defaultManifest = join(
    homedir(),
    "Library/Application Support/Google/Chrome/NativeMessagingHosts",
    HOST_MANIFEST_FILE,
  );
  const manifest = hostManifestSchema.parse(JSON.parse(await readFile(defaultManifest, "utf8")));
  const target = join(browserDataFolder, "NativeMessagingHosts", HOST_MANIFEST_FILE);
  await mkdir(dirname(target), { recursive: true });
  await writeFile(target, `${JSON.stringify({ ...manifest, path: wrapperPath }, null, 2)}\n`);
}

export async function startOwnApp(repoRoot: string, workFolder: string): Promise<OwnApp> {
  const identity = await signingIdentity(repoRoot);
  const built = await buildBundle(repoRoot, identity);
  const bundle = join(workFolder, `${DEV_APP_NAME}.app`);
  await rm(bundle, { recursive: true, force: true });
  await mkdir(workFolder, { recursive: true });
  // `ditto` keeps the bundle's signature, symlinks and frameworks intact.
  await runChecked("ditto", [built, bundle], repoRoot);
  await runChecked("codesign", ["--verify", "--strict", bundle], repoRoot);
  const binary = join(bundle, "Contents", "MacOS", "lifefs-desktop");
  const dataFolder = join(workFolder, "data");
  await mkdir(dataFolder, { recursive: true });
  const child = spawn(binary, [], {
    env: { ...process.env, LIFEFS_DATA_DIR: dataFolder },
    stdio: ["ignore", "ignore", "ignore"],
    detached: true,
  });
  const pid = child.pid;
  if (pid === undefined) throw new Error(`the dev app did not start from ${binary}`);
  child.unref();
  step(`dev app running as pid ${String(pid)}, data in ${dataFolder}`);
  const hostWrapperPath = await writeHostWrapper(workFolder, binary, dataFolder);
  return {
    pid,
    dataFolder,
    hostWrapperPath,
    stop: () => {
      try {
        process.kill(pid, "SIGTERM");
      } catch {
        // The app already exited.
      }
    },
  };
}
