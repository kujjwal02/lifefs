import { Database } from "bun:sqlite";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";

// What the run's own dev app wrote into its data folder. Only lengths, kinds and times leave this
// file: caption and chat text stay in the app's folder.

// An outbox body, or the event it nests: fields of another type read as absent.
const outboxEventSchema = z.object({
  kind: z.string().optional().catch(undefined),
  at: z.string().optional().catch(undefined),
  text: z.string().optional().catch(undefined),
  caption_box_shown: z.boolean().optional().catch(undefined),
});
const outboxBodySchema = z.union([z.object({ event: outboxEventSchema }), outboxEventSchema]);

// One JSON line of a desktop log file: fields of another type read as absent.
const desktopLogLineSchema = z.object({
  body: z.string().optional().catch(undefined),
  timestamp: z.string().optional().catch(undefined),
  attributes: z
    .object({ "error.kind": z.string().optional().catch(undefined) })
    .optional()
    .catch(undefined),
});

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
      const read = outboxBodySchema.safeParse(JSON.parse(body));
      if (!read.success) return [];
      const event = "event" in read.data ? read.data.event : read.data;
      const { kind, at: atUtc } = event;
      if (kind === undefined || atUtc === undefined) return [];
      return [{ kind, atUtc, text: event.text, isCaptionBoxShown: event.caption_box_shown }];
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
      const read = desktopLogLineSchema.safeParse(JSON.parse(line));
      if (!read.success) return [];
      const { body, timestamp } = read.data;
      if (body === undefined || timestamp === undefined) return [];
      if (timestamp < sinceUtc) return [];
      return [
        {
          body,
          timestampUtc: timestamp,
          errorKind: read.data.attributes?.["error.kind"],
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
