// Words for sources and their health, shared by the tray and Settings.
import type { BadgeTone } from "@lifefs/ui";
import type { SourceConnection, SourceKind } from "./server/schema";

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
  }
}

/** What the source does, for its Settings row. */
export function sourcePurpose(source: SourceKind): string {
  switch (source) {
    case "meet":
      return "Captions, chat and participants from Chrome";
    case "slack-huddle":
      return "Turns on captions when a huddle starts";
    case "google-calendar":
      return "Matches calls to calendar events";
    case "mc-legacy":
      return "Meetings imported from meeting-capture";
  }
}

export function connectionBadge(connection: SourceConnection): {
  readonly tone: BadgeTone;
  readonly word: string;
} {
  switch (connection) {
    case "healthy":
      return { tone: "success", word: "Healthy" };
    case "degraded":
      return { tone: "warning", word: "Degraded" };
    case "needs_auth":
      return { tone: "warning", word: "Sign in needed" };
    case "paused":
      return { tone: "neutral", word: "Paused" };
  }
}
