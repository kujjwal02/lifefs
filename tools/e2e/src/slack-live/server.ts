// The dev server and its database, read for what the server made of the huddle lines: the call,
// its end, the transcript verdict, the jobs and the note.

import { SQL } from "bun";
import { z } from "zod";
import { DEV } from "./config";

let database: SQL | undefined;
const db = (): SQL => {
  database ??= new SQL(DEV.databaseUrl);
  return database;
};

const callRow = z.object({
  id: z.string(),
  state: z.string(),
  reason: z.string().nullable(),
});
export type CallFacts = z.infer<typeof callRow>;

/** The call the huddle opened, by its huddle id. */
export async function callOf(huddleId: string): Promise<CallFacts | undefined> {
  const rows: unknown = await db()`
    SELECT c.id::text AS id, c.state::text AS state, c.call->>'reason' AS reason
    FROM call_sessions s JOIN calls c ON c.id = s.call_id
    WHERE s.source_kind = 'slack-huddle' AND s.stream_key = ${huddleId}`;
  return z.array(callRow).parse(rows)[0];
}

export async function closeDatabase(): Promise<void> {
  await database?.close();
  database = undefined;
}
