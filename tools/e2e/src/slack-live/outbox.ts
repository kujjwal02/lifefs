// The dev desktop's outbox, read-only: the huddle lines the reader wrote and the call-audio lines
// the capture wrote. The outbox is the reader's first record, so every huddle check starts here.

import { Database } from "bun:sqlite";
import { z } from "zod";
import { DEV } from "./config";

const lineRow = z.object({
  id: z.number(),
  external_id: z.string(),
  stream_key: z.string(),
  event: z.string().nullable(),
  seen_at: z.string().nullable(),
});
export type OutboxLine = z.infer<typeof lineRow>;

const readerRow = z.object({ huddle: z.string().nullable(), stopped_at: z.string().nullable() });

let database: Database | undefined;
const outbox = (): Database => {
  database ??= new Database(DEV.outbox, { readonly: true });
  return database;
};

/** The highest outbox row id now. Lines after it are this pass's. */
export function newestRowId(): number {
  const row = z
    .object({ id: z.number().nullable() })
    .parse(outbox().query("SELECT max(id) AS id FROM outbox").get());
  return row.id ?? 0;
}

/** The huddle id of the first `started` line after `afterRowId`. */
export function startedHuddle(afterRowId: number): OutboxLine | undefined {
  const row = outbox()
    .query(
      `SELECT id, external_id, stream_key, json_extract(body, '$.event') AS event,
              json_extract(body, '$.seen_at') AS seen_at
       FROM outbox WHERE source = 'slack-huddle' AND id > ?1
         AND json_extract(body, '$.event') = 'started' ORDER BY id LIMIT 1`,
    )
    .get(afterRowId);
  return row === null ? undefined : lineRow.parse(row);
}

/** Every huddle line of `huddleId`, oldest first. */
function huddleLines(huddleId: string): OutboxLine[] {
  const rows = outbox()
    .query(
      `SELECT id, external_id, stream_key, json_extract(body, '$.event') AS event,
              json_extract(body, '$.seen_at') AS seen_at
       FROM outbox WHERE source = 'slack-huddle' AND stream_key = ?1 ORDER BY id`,
    )
    .all(huddleId);
  return z.array(lineRow).parse(rows);
}

export const linesOf = (huddleId: string, event: string): OutboxLine[] =>
  huddleLines(huddleId).filter((line) => line.event === event);

/** Whether the capture wrote `capture_started` for the huddle's call. */
export function hasCaptureStarted(huddleId: string): boolean {
  const row = outbox()
    .query(
      `SELECT count(*) AS lines FROM outbox WHERE source = 'call-audio' AND stream_key = ?1
         AND json_extract(body, '$.type') = 'capture_started'`,
    )
    .get(huddleId);
  return z.object({ lines: z.number() }).parse(row).lines > 0;
}

/** The reader's saved state: whether the huddle is stopped, and since when. */
export function readerState(): z.infer<typeof readerRow> | undefined {
  const row = outbox()
    .query(
      `SELECT json_extract(reader_state, '$.huddle') AS huddle,
              json_extract(reader_state, '$.stopped_at') AS stopped_at
       FROM reader_states WHERE source = 'slack-huddle'`,
    )
    .get();
  return row === null ? undefined : readerRow.parse(row);
}

export function closeOutbox(): void {
  database?.close();
  database = undefined;
}
