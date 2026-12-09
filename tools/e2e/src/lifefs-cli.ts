import { until } from "./log";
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

// Both commands take the meeting id, which every note carries as `lifefs_id` in its front matter.
export const checkQuotes = (meetingId: string) =>
  lifefsJson(["check-quotes", meetingId], checkQuotesReply);
export const reprocess = (meetingId: string) =>
  lifefsJson(["reprocess", meetingId], reprocessReply);

export function meetingIdOfNote(noteText: string): string {
  const id = /^lifefs_id: ([0-9a-f-]{36})$/m.exec(noteText)?.[1];
  if (!id) throw new Error("the note has no lifefs_id in its front matter");
  return id;
}
// Counts observations of one source since the run began, and reports the highest seq among them.
export const observationStats = (source: "meet" | "huddle", sinceUtc: string) =>
  lifefsJson(
    ["observations", "stats", "--source", source, "--since", sinceUtc],
    observationStatsReply,
  );

// Media states at or past `finalized`: the desktop's call media job, which uploads the call's
// audio, is done. `untracked`, `stems` and `finalizing` come before it.
const UNSETTLED_MEDIA = new Set(["untracked", "stems", "finalizing"]);

// Waits until the call's media is finalized and the meeting has no open job. A note is written
// before the desktop uploads the call's audio, which queues a new revision's jobs, and
// `reprocess` refuses a meeting with open jobs. `meetings show` applies the store's own rule.
export async function waitForMeetingSettled(meetingId: string, timeoutMs: number): Promise<void> {
  let last = "no reply yet";
  await until("the meeting's media and jobs to settle", timeoutMs, async () => {
    const reply = await lifefs(["meetings", "show", meetingId]);
    if (reply.exitCode !== 0)
      throw new Error(
        `lifefs meetings show exited ${String(reply.exitCode)}: ${reply.stderr.trim()}`,
      );
    const media = /^media\s+(\S+)$/m.exec(reply.stdout)?.[1];
    const openJobs = /^open jobs\s+(\d+)$/m.exec(reply.stdout)?.[1];
    if (media === undefined || openJobs === undefined) {
      throw new Error(
        `lifefs meetings show printed no media or open jobs line: ${reply.stdout.trim()}`,
      );
    }
    last = `media ${media}, open jobs ${openJobs}`;
    return !UNSETTLED_MEDIA.has(media) && openJobs === "0";
  }).catch((error: unknown) => {
    throw new Error(
      `${error instanceof Error ? error.message : String(error)}; last read: ${last}`,
    );
  });
}
