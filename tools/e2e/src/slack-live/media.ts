// The call folder the capture writes for a huddle: `<app data>/calls/<huddle id>-<UTC start>/`
// (crates/capture-supervisor/src/folder_name.rs), and its stems.

import { readdir, stat } from "node:fs/promises";
import { join } from "node:path";
import { DEV } from "./config";

/** The calls folder shows with the first call; any other read failure is real. */
async function callFolderNames(): Promise<string[]> {
  try {
    return await readdir(DEV.callMedia);
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return [];
    throw error;
  }
}

export async function callFolder(huddleId: string): Promise<string | undefined> {
  const names = await callFolderNames();
  const name = names.find((entry) => entry.startsWith(`${huddleId}-`));
  return name === undefined ? undefined : join(DEV.callMedia, name);
}

/** The total bytes of the folder's mic stems (`NNN-mic.wav`, stem-writer). */
export async function micStemBytes(folder: string): Promise<number> {
  let bytes = 0;
  for (const name of await readdir(folder)) {
    if (name.endsWith("-mic.wav")) bytes += (await stat(join(folder, name))).size;
  }
  return bytes;
}
