import { Database } from "bun:sqlite";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

// What the run's own dev app wrote into its data folder. Only lengths, kinds and times leave this
// file: caption and chat text stay in the app's folder.

export interface CallEventRow {
  readonly kind: string;
  readonly atUtc: string;
  readonly text: string | undefined;
  readonly isCaptionBoxShown: boolean | undefined;
}

// The extension's lines, as the native host stored them before upload. The body is the wire form
// with a `kind` field; a body that nests the event under `event` reads the same.
export function readCallEvents(dataFolder: string, sinceUtc: string): CallEventRow[] {
  const outboxPath = join(dataFolder, "outbox.sqlite");
  if (!existsSync(outboxPath)) return [];
  const outbox = new Database(outboxPath, { readonly: true });
  try {
    const rows = outbox
      .query<{ body: string }, [string]>(
        "SELECT body FROM outbox WHERE source = 'meet' AND observed_at >= ?1 ORDER BY id",
      )
      .all(sinceUtc);
    return rows.flatMap(({ body }) => {
      const parsed = JSON.parse(body) as Record<string, unknown>;
      const event = (parsed["event"] ?? parsed) as Record<string, unknown>;
      const kind = event["kind"];
      const atUtc = event["at"];
      if (typeof kind !== "string" || typeof atUtc !== "string") return [];
      return [
        {
          kind,
          atUtc,
          text: typeof event["text"] === "string" ? event["text"] : undefined,
          isCaptionBoxShown:
            typeof event["caption_box_shown"] === "boolean"
              ? event["caption_box_shown"]
              : undefined,
        },
      ];
    });
  } finally {
    outbox.close();
  }
}

export interface DesktopLogLine {
  readonly body: string;
  readonly errorKind: string | undefined;
  readonly timestampUtc: string;
}

// Daily files, `desktop-<UTC date>.jsonl`: a run can cross midnight UTC.
export function readDesktopLog(dataFolder: string, sinceUtc: string): DesktopLogLine[] {
  const logFolder = join(dataFolder, "logs");
  if (!existsSync(logFolder)) return [];
  return readdirSync(logFolder)
    .filter((name) => /^desktop-\d{4}-\d{2}-\d{2}\.jsonl$/.test(name))
    .sort()
    .flatMap((name) => readFileSync(join(logFolder, name), "utf8").split("\n"))
    .filter(Boolean)
    .flatMap((line) => {
      const parsed = JSON.parse(line) as Record<string, unknown>;
      const attributes = (parsed["attributes"] ?? {}) as Record<string, unknown>;
      const errorKind = attributes["error.kind"];
      if (typeof parsed["body"] !== "string" || typeof parsed["timestamp"] !== "string") return [];
      if (parsed["timestamp"] < sinceUtc) return [];
      return [
        {
          body: parsed["body"],
          timestampUtc: parsed["timestamp"],
          errorKind: typeof errorKind === "string" ? errorKind : undefined,
        },
      ];
    });
}

// The fragments the app wrote from the Meet tab, in every `NNN-video` folder of the call folder.
export function videoFragmentCount(callsFolder: string): number {
  if (!existsSync(callsFolder)) return 0;
  return readdirSync(callsFolder, { recursive: true, withFileTypes: true }).filter(
    (entry) =>
      entry.isFile() && entry.name.endsWith(".m4s") && /\d{3}-video/.test(entry.parentPath),
  ).length;
}
