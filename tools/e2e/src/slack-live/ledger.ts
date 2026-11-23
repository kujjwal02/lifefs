// The pass's steps: each one timed, with its outcome and the evidence it found. The ledger writes
// `report.md`; stored times are UTC, the times shown beside them are IST.

import { step } from "../log";

type StepOutcome = "pass" | "fail" | "not_run";

interface StepRecord {
  readonly name: string;
  readonly startedAt: Date;
  readonly durationMs: number;
  readonly outcome: StepOutcome;
  readonly evidence: readonly string[];
}

const istTime = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

/** Thrown inside a step to fail it with the evidence gathered so far. */
export class StepFailure extends Error {}

export class Ledger {
  private readonly steps: StepRecord[] = [];
  private readonly passStartedAt = new Date();

  /**
   * Runs one step. The step adds evidence lines as it finds them. A throw fails the step and
   * the pass stops, since later steps stand on this one's state.
   */
  async run(name: string, body: (evidence: string[]) => Promise<void>): Promise<void> {
    const evidence: string[] = [];
    const startedAt = new Date();
    step(`step: ${name}`);
    try {
      await body(evidence);
      this.record({ name, startedAt, evidence, outcome: "pass" });
    } catch (error) {
      evidence.push(`failed: ${error instanceof Error ? error.message : String(error)}`);
      this.record({ name, startedAt, evidence, outcome: "fail" });
      throw new StepFailure(`${name} failed`);
    }
  }

  /** Lists the steps the pass did not reach, so the report shows the whole plan. */
  skipRest(names: readonly string[]): void {
    const done = new Set(this.steps.map((record) => record.name));
    for (const name of names.filter((planned) => !done.has(planned))) {
      this.steps.push({
        name,
        startedAt: new Date(),
        durationMs: 0,
        outcome: "not_run",
        evidence: [],
      });
    }
  }

  get isPassing(): boolean {
    return this.steps.length > 0 && this.steps.every((record) => record.outcome === "pass");
  }

  private record(fields: Omit<StepRecord, "durationMs">): void {
    const durationMs = Date.now() - fields.startedAt.getTime();
    this.steps.push({ ...fields, durationMs });
    step(`${fields.outcome.toUpperCase()} ${fields.name} in ${seconds(durationMs)}`);
  }

  markdown(restoreFailures: readonly string[]): string {
    const passMs = Date.now() - this.passStartedAt.getTime();
    const lines = [
      "# Slack huddle live pass",
      "",
      `- Started: ${this.passStartedAt.toISOString()} (${istTime.format(this.passStartedAt)} IST)`,
      `- Duration: ${seconds(passMs)}`,
      `- Outcome: ${this.isPassing ? "pass" : "fail"}`,
      `- Restore: ${restoreFailures.length === 0 ? "every change undone" : restoreFailures.join("; ")}`,
      "",
      "| Step | Started (UTC) | Started (IST) | Duration | Outcome |",
      "|---|---|---|---|---|",
      ...this.steps.map(
        (record) =>
          `| ${record.name} | ${record.startedAt.toISOString()} | ${istTime.format(record.startedAt)} | ${seconds(record.durationMs)} | ${record.outcome} |`,
      ),
      "",
      "## Evidence",
    ];
    for (const record of this.steps.filter((entry) => entry.evidence.length > 0)) {
      lines.push("", `### ${record.name}`, "", ...record.evidence.map((line) => `- ${line}`));
    }
    return `${lines.join("\n")}\n`;
  }
}

const seconds = (ms: number): string => `${(ms / 1000).toFixed(1)} s`;
