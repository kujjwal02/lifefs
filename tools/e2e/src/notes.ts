import { readdir, readFile, stat } from "node:fs/promises";
import { join } from "node:path";
import { until } from "./log";

export interface WrittenNote {
  readonly path: string;
  readonly writtenAtUtc: string;
  readonly text: string;
}

async function notesSince(folder: string, sinceMs: number): Promise<WrittenNote[]> {
  const entries = await readdir(folder, { recursive: true });
  const found: WrittenNote[] = [];
  for (const entry of entries.filter((name) => name.endsWith(".md"))) {
    const path = join(folder, entry);
    const { mtimeMs } = await stat(path);
    if (mtimeMs >= sinceMs) {
      found.push({
        path,
        writtenAtUtc: new Date(mtimeMs).toISOString(),
        text: await readFile(path, "utf8"),
      });
    }
  }
  return found.sort((a, b) => a.writtenAtUtc.localeCompare(b.writtenAtUtc));
}

// Waits for the first note newer than the run start, then lets the folder settle to count extras.
export async function waitForNote(
  folder: string,
  sinceMs: number,
  timeoutMs: number,
): Promise<WrittenNote[]> {
  await until(
    "a note in the notes folder",
    timeoutMs,
    async () => (await notesSince(folder, sinceMs))[0],
  );
  const settleMs = 10_000;
  await new Promise((resolve) => setTimeout(resolve, settleMs));
  return notesSince(folder, sinceMs);
}
