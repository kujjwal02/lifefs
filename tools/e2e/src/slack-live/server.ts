// The dev server and its database, read for what the server made of the huddle lines: the call,
// its end, the transcript verdict, the jobs and the note.

import { SQL } from "bun";
import { z } from "zod";

const callRow = z.object({
  id: z.string(),
  state: z.string(),
  reason: z.string().nullable(),
});
export type CallFacts = z.infer<typeof callRow>;

/** A connection to the dev database. The pass opens one and closes it at the end. */
export class DevServer {
  private readonly database: SQL;

  constructor(databaseUrl: string) {
    this.database = new SQL(databaseUrl);
  }

  /** The call the huddle opened, by its huddle id. */
  async callOf(huddleId: string): Promise<CallFacts | undefined> {
    const rows: unknown = await this.database`
      SELECT c.id::text AS id, c.state::text AS state, c.call->>'reason' AS reason
      FROM call_sessions s JOIN calls c ON c.id = s.call_id
      WHERE s.source_kind = 'slack-huddle' AND s.stream_key = ${huddleId}`;
    return z.array(callRow).parse(rows)[0];
  }

  async close(): Promise<void> {
    await this.database.close();
  }
}
