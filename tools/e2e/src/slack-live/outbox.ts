// The dev desktop's outbox, read-only: the huddle lines the reader wrote and the call-audio lines
// the capture wrote. The outbox is the reader's first record, so every huddle check starts here.

import { Database } from "bun:sqlite";
import { z } from "zod";

const lineRow = z.object({
  id: z.number(),
  external_id: z.string(),
  stream_key: z.string(),
  event: z.string().nullable(),
  seen_at: z.string().nullable(),
});
export type OutboxLine = z.infer<typeof lineRow>;

const readerRow = z.object({ huddle: z.string().nullable(), stopped_at: z.string().nullable() });

/** A read-only handle on the outbox file. The pass opens one and closes it at the end. */
export class Outbox {
  private readonly database: Database;

  constructor(path: string) {
    this.database = new Database(path, { readonly: true });
  }

  /** The highest outbox row id now. Lines after it are this pass's. */
  newestRowId(): number {
    const row = z
      .object({ id: z.number().nullable() })
      .parse(this.database.query("SELECT max(id) AS id FROM outbox").get());
    return row.id ?? 0;
  }

  /** The huddle id of the first `started` line after `afterRowId`. */
  startedHuddle(afterRowId: number): OutboxLine | undefined {
    const row = this.database
      .query(
        `SELECT id, external_id, stream_key, json_extract(body, '$.event') AS event,
                json_extract(body, '$.seen_at') AS seen_at
         FROM outbox WHERE source = 'slack-huddle' AND id > ?1
           AND json_extract(body, '$.event') = 'started' ORDER BY id LIMIT 1`,
      )
      .get(afterRowId);
    return row === null ? undefined : lineRow.parse(row);
  }

  /** Whether the reader's newest huddle line is anything but `ended`: it still holds a huddle. */
  isReaderInHuddle(): boolean {
    const row = this.database
      .query(
        `SELECT json_extract(body, '$.event') AS event FROM outbox
         WHERE source = 'slack-huddle' ORDER BY id DESC LIMIT 1`,
      )
      .get();
    return row !== null && z.object({ event: z.string() }).parse(row).event !== "ended";
  }

  /** Every `event` line of `huddleId`, oldest first. */
  linesOf(huddleId: string, event: string): OutboxLine[] {
    const rows = this.database
      .query(
        `SELECT id, external_id, stream_key, json_extract(body, '$.event') AS event,
                json_extract(body, '$.seen_at') AS seen_at
         FROM outbox WHERE source = 'slack-huddle' AND stream_key = ?1 ORDER BY id`,
      )
      .all(huddleId);
    return z
      .array(lineRow)
      .parse(rows)
      .filter((line) => line.event === event);
  }

  /** Whether the capture wrote `capture_started` for the huddle's call. */
  hasCaptureStarted(huddleId: string): boolean {
    const row = this.database
      .query(
        `SELECT count(*) AS lines FROM outbox WHERE source = 'call-audio' AND stream_key = ?1
           AND json_extract(body, '$.type') = 'capture_started'`,
      )
      .get(huddleId);
    return z.object({ lines: z.number() }).parse(row).lines > 0;
  }

  /** The reader's saved state: whether the huddle is stopped, and since when. */
  readerState(): z.infer<typeof readerRow> | undefined {
    const row = this.database
      .query(
        `SELECT json_extract(reader_state, '$.huddle') AS huddle,
                json_extract(reader_state, '$.stopped_at') AS stopped_at
         FROM reader_states WHERE source = 'slack-huddle'`,
      )
      .get();
    return row === null ? undefined : readerRow.parse(row);
  }

  close(): void {
    this.database.close();
  }
}
