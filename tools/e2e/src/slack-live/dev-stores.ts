// The two dev stores the pass reads: the desktop's outbox and the server's database.

import { DEV } from "./config";
import { Outbox } from "./outbox";
import { DevServer } from "./server";

export interface DevStores {
  readonly outbox: Outbox;
  readonly server: DevServer;
}

/** Opens both stores for the huddle steps and closes them on every exit path. */
export async function withDevStores(use: (stores: DevStores) => Promise<void>): Promise<void> {
  // The SQL client connects on its first query, so it cannot fail here and leak the outbox.
  const server = new DevServer(DEV.databaseUrl);
  const outbox = new Outbox(DEV.outbox);
  try {
    await use({ outbox, server });
  } finally {
    outbox.close();
    await server.close();
  }
}
