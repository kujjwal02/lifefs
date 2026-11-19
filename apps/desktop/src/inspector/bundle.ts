// The debug bundle's snapshot: one server read of ids, states, transitions, fault kinds and the
// server's recent log lines. It carries no titles, caption text, session ids or accounts, so the
// folder is safe to attach to a report.
import type { ServerApi } from "../server/api";

export async function snapshotText(api: ServerApi): Promise<string> {
  return JSON.stringify(await api.debugBundle(null));
}
