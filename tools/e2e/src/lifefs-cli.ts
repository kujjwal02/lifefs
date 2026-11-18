import { z } from "zod";

const checkQuotesReply = z.object({ checked: z.number().int(), failed: z.number().int() });
const reprocessReply = z.object({ bytes_written: z.number().int() });
const observationStatsReply = z.object({ count: z.number().int(), last_seq: z.number().int() });

// The subcommands this driver needs. Other agents build them; a missing one stops the run early.
const REQUIRED_SUBCOMMANDS: readonly (readonly string[])[] = [
  ["check-quotes"],
  ["reprocess"],
  ["observations", "stats"],
];

const lifefsBinary = (): string => process.env["LIFEFS_BIN"] ?? "lifefs";

async function lifefs(
  args: readonly string[],
): Promise<{ stdout: string; exitCode: number; stderr: string }> {
  try {
    const child = Bun.spawn([lifefsBinary(), ...args], { stdout: "pipe", stderr: "pipe" });
    const [stdout, stderr, exitCode] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    return { stdout, stderr, exitCode };
  } catch {
    throw new Error(
      `cannot run "${lifefsBinary()}". Build the CLI and put it on PATH, or set LIFEFS_BIN.`,
    );
  }
}

async function lifefsJson<T>(args: readonly string[], schema: z.ZodType<T>): Promise<T> {
  const reply = await lifefs([...args, "--json"]);
  if (reply.exitCode !== 0) {
    throw new Error(
      `lifefs ${args.join(" ")} exited ${String(reply.exitCode)}: ${reply.stderr.trim()}`,
    );
  }
  const parsed = schema.safeParse(JSON.parse(reply.stdout));
  if (!parsed.success) {
    throw new Error(
      `lifefs ${args.join(" ")} printed JSON the e2e driver cannot read: ${parsed.error.message}`,
    );
  }
  return parsed.data;
}

export async function requireSubcommands(): Promise<void> {
  const missing: string[] = [];
  for (const subcommand of REQUIRED_SUBCOMMANDS) {
    const reply = await lifefs([...subcommand, "--help"]);
    if (reply.exitCode !== 0) missing.push(subcommand.join(" "));
  }
  if (missing.length > 0) {
    throw new Error(
      `lifefs has no subcommand: ${missing.join(", ")}. Merge the agents that build them first.`,
    );
  }
}

export const checkQuotes = (notePath: string) =>
  lifefsJson(["check-quotes", notePath], checkQuotesReply);
export const reprocess = (notePath: string) => lifefsJson(["reprocess", notePath], reprocessReply);
// Counts observations of one source since the run began, and reports the highest seq among them.
export const observationStats = (source: "meet" | "huddle", sinceUtc: string) =>
  lifefsJson(
    ["observations", "stats", "--source", source, "--since", sinceUtc],
    observationStatsReply,
  );
