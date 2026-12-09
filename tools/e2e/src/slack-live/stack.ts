// Whether the dev stack the pass runs against is up, read for preflight. It probes each service
// itself, not process-compose: `just dev` with no terminal can hang, and then the stack runs from
// the steps of `scripts/dev-stack.sh` with no process-compose at all.

import { readFile } from "node:fs/promises";
import { DEV } from "./config";
import { run } from "./shell";
import { PGREP_MS, STACK_PROBE_MS } from "./timers";

const SERVER_HEALTH_URL = "http://127.0.0.1:7421/health";

async function isPostgresUp(): Promise<boolean> {
  const ran = await run(["pg_isready", "--dbname", DEV.databaseUrl], { timeoutMs: STACK_PROBE_MS });
  return ran.exitCode === 0;
}

async function isServerUp(): Promise<boolean> {
  const token = (await readFile(DEV.deviceToken, "utf8")).trim();
  try {
    const response = await fetch(SERVER_HEALTH_URL, {
      headers: { Authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(STACK_PROBE_MS),
    });
    return response.ok;
  } catch {
    return false;
  }
}

async function isDesktopUp(desktopBinary: string): Promise<boolean> {
  const ran = await run(["pgrep", "-f", desktopBinary], { timeoutMs: PGREP_MS });
  return ran.exitCode === 0;
}

/** The dev services that do not answer: `postgres`, `server`, `desktop`. */
export async function downServices(desktopBinary: string): Promise<string[]> {
  const probes = [
    ["postgres", isPostgresUp()],
    ["server", isServerUp()],
    ["desktop", isDesktopUp(desktopBinary)],
  ] as const;
  const answers = await Promise.all(
    probes.map(async ([name, isUp]) => [name, await isUp] as const),
  );
  return answers.filter(([, isUp]) => !isUp).map(([name]) => name);
}
