// Words for sources, for Settings. The menu bar menu has its own in Rust. Settings never lists
// the meeting-capture import: only the owner runs it, from the CLI.
import type { SourceKind } from "./server/schema";

export function sourceName(source: SourceKind): string {
  switch (source) {
    case "meet":
      return "Meet extension";
    case "slack-huddle":
      return "Slack huddle captions";
    case "google-calendar":
      return "Google Calendar";
    case "mc-legacy":
      return "meeting-capture import";
    case "call-audio":
      return "Call audio";
  }
}

/** What the source does, for its Settings row. */
export function sourcePurpose(source: SourceKind): string {
  switch (source) {
    case "meet":
      return "Captions, chat and participants from Chrome";
    case "slack-huddle":
      return "Reads huddle captions from the Slack app";
    case "google-calendar":
      return "Matches calls to calendar events";
    case "mc-legacy":
      return "Meetings imported from meeting-capture";
    case "call-audio":
      return "Records each call and transcribes it on this Mac";
  }
}
