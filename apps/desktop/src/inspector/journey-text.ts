// The text Copy journey puts on the clipboard: what `lifefs debug journey` prints, from the
// server's journey reply, in IST.
import { istStamp } from "../format";
import type { Journey } from "../server/inspector-schema";
import { jobKindWord, jobStateWord } from "./labels";

export function journeyText(journey: Journey): string {
  const lines = [`call ${journey.call_id}`];
  for (const meeting of journey.meetings) {
    lines.push(
      `  meeting ${meeting.id}  started ${istStamp(meeting.started_at)}  revision ${String(meeting.input_revision)}`,
    );
  }
  lines.push("observed");
  if (journey.observed.length === 0) lines.push("  no observations");
  for (const source of journey.observed) {
    lines.push(
      `  ${source.source}  ${String(source.line_count)} lines  observed ${istStamp(source.first_observed_at)} to ${istStamp(source.last_observed_at)}  received ${istStamp(source.first_received_at)} to ${istStamp(source.last_received_at)}`,
    );
  }
  lines.push("jobs");
  if (journey.jobs.length === 0) lines.push("  no jobs");
  for (const { job, transitions } of journey.jobs) {
    // The server sends `null` where the schema says the field is absent, so `??` reads both.
    const failure = job.failure_kind ?? "none";
    const kind = failure === "none" ? "" : ` (${failure})`;
    lines.push(
      `  job ${String(job.id)} ${jobKindWord(job.kind)}: ${jobStateWord(job.state)}${kind}`,
    );
    for (const step of transitions) {
      lines.push(`    ${istStamp(step.at)}  ${step.from} -> ${step.to}  (${step.cause})`);
    }
  }
  return `${lines.join("\n")}\n`;
}
