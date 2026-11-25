// The dev stack's state in process-compose, read for preflight. The pass runs against it as is.

import { z } from "zod";
import { DEV } from "./config";
import { output } from "./shell";
import { PROCESS_COMPOSE_MS } from "./timers";

const pcProcess = z.object({ name: z.string(), status: z.string() });

/** The process-compose status of each dev process, by name. */
export async function stackStatus(): Promise<Map<string, string>> {
  const listed = await output(
    [
      "process-compose",
      "process",
      "list",
      "-o",
      "json",
      "--use-uds",
      "--unix-socket",
      DEV.processComposeSocket,
    ],
    { timeoutMs: PROCESS_COMPOSE_MS },
  );
  const processes = z.array(pcProcess).parse(JSON.parse(listed));
  return new Map(processes.map((entry) => [entry.name, entry.status]));
}
