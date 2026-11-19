// The tray's Last notes are the server's recent calls that have a note state. The server serves
// `GET /calls/recent`; this keeps the tray's own row shape.
import type { RecentCallView } from "./inspector-schema";
import type { NoteState, RecentNote } from "./schema";

function noteOf(entry: RecentCallView): NoteState | null {
  const path = entry.note_path ?? null;
  const jobId =
    entry.failed_job_id === null || entry.failed_job_id === undefined
      ? null
      : String(entry.failed_job_id);
  switch (entry.note) {
    case "call_open":
      return null;
    case "writing_note":
      return { state: "writing" };
    case "too_short":
      return { state: "too_short" };
    case "note_ready":
      return path === null ? null : { state: "ready", path };
    case "summary_failed":
      return path === null || jobId === null
        ? null
        : { state: "summary_failed", path, job_id: jobId };
    case "note_failed":
      return jobId === null ? null : { state: "note_failed", job_id: jobId };
    case "cancelled":
      return jobId === null ? null : { state: "cancelled", job_id: jobId };
  }
}

export function recentNotesOf(entries: readonly RecentCallView[], limit: number): RecentNote[] {
  const notes: RecentNote[] = [];
  for (const entry of entries) {
    const note = noteOf(entry);
    const meetingId = entry.meeting_id ?? null;
    if (note === null || meetingId === null) {
      continue;
    }
    const endedAt =
      entry.call.status.state === "ended" ? entry.call.status.ended_at : entry.call.updated_at;
    notes.push({
      meeting_id: meetingId,
      title: entry.call.title ?? "Untitled call",
      ended_at: endedAt,
      note,
    });
  }
  return notes.slice(0, limit);
}
