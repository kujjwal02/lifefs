// The text Copy journey puts on the clipboard: what `lifefs debug journey` prints, from the
// server's journey reply, in the shown zone.
import type { Journey } from "../server/inspector-schema";
import { jobKindWord, jobStateWord } from "./labels";
import type { ShownTimes } from "../shown-times";

export function journeyText(journey: Journey, times: ShownTimes): string {
  const lines = [`call ${journey.call_id}`];
  for (const meeting of journey.meetings) {
    lines.push(
      `  meeting ${meeting.id}  started ${times.stamp(meeting.started_at)}  revision ${String(meeting.input_revision)}`,
    );
  }
  lines.push("observed");
  if (journey.observed.length === 0) lines.push("  no observations");
  for (const source of journey.observed) {
    lines.push(
      `  ${source.source}  ${String(source.line_count)} lines  observed ${times.stamp(source.first_observed_at)} to ${times.stamp(source.last_observed_at)}  received ${times.stamp(source.first_received_at)} to ${times.stamp(source.last_received_at)}`,
    );
  }
  lines.push("jobs");
  if (journey.jobs.length === 0) lines.push("  no jobs");
  for (const { job, transitions } of journey.jobs) {
    const kind = job.failure_kind === null ? "" : ` (${job.failure_kind})`;
    lines.push(
      `  job ${String(job.id)} ${jobKindWord(job.kind)}: ${jobStateWord(job.state)}${kind}`,
    );
    for (const step of transitions) {
      lines.push(`    ${times.stamp(step.at)}  ${step.from} -> ${step.to}  (${step.cause})`);
    }
  }
  return `${lines.join("\n")}\n`;
}
