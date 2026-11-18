import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { type CheckOutcome, type RunEvidence } from "./checks";

// The report folder is `.scratch/<UTC date>-e2e/` at the repo root.
export function reportFolder(repoRoot: string, now: Date): string {
  return join(repoRoot, ".scratch", `${now.toISOString().slice(0, 10)}-e2e`);
}

export async function writeReport(
  folder: string,
  evidence: RunEvidence,
  outcomes: readonly CheckOutcome[],
): Promise<string> {
  await mkdir(folder, { recursive: true });
  const path = join(folder, `${evidence.kind}-${evidence.runId}.json`);
  // The note text stays out of the report: it holds call content.
  const report = {
    ...evidence,
    noteText: undefined,
    isPassing: outcomes.every((check) => check.isPassing),
    checks: outcomes,
  };
  await Bun.write(path, `${JSON.stringify(report, null, 2)}\n`);
  return path;
}
