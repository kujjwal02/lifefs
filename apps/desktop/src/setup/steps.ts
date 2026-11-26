// The Setup checklist, derived from live state on every read (decision 109). Nothing stores that a
// step is done, so a revoked grant opens its step again. Each open step names the Settings row
// that holds its fix: Setup links to the fix and never copies it.
import {
  agentStatus,
  modelInstallStatus,
  type NotesAi,
  notesAiStatus,
  permissionStatus,
} from "../settings/row-status";
import type {
  ChosenAi,
  CalendarUse,
  GoogleFact,
  ModelSetInstall,
  NotesAiFact,
  PermissionAnswer,
  SetupFacts,
  SetupServerFacts,
} from "../gen/bindings";
import { extensionReadiness } from "./extension-readiness";
import { type StepReadiness, stepReadiness } from "./readiness";

/** Required steps first, in the order they depend on each other. */
export const requiredSteps = ["hear_calls", "speech_model", "google", "notes_ai"] as const;
export const optionalSteps = ["chrome_extension", "huddle_captions"] as const;
type RequiredStep = (typeof requiredSteps)[number];
type OptionalStep = (typeof optionalSteps)[number];
export type SetupStep = RequiredStep | OptionalStep;

export type SetupChecklist = Readonly<Record<SetupStep, StepReadiness>>;

function hearCallsReadiness(
  microphone: PermissionAnswer,
  systemAudio: PermissionAnswer,
): StepReadiness {
  const fix = { row: "call-audio", label: "Grant" } as const;
  const statuses = [
    permissionStatus("microphone", microphone, "required"),
    permissionStatus("system_audio", systemAudio, "required"),
  ];
  const refused = [
    microphone === "denied" ? "the microphone" : null,
    systemAudio === "denied" ? "system audio" : null,
  ].filter((name) => name !== null);
  if (refused.length > 0) {
    return stepReadiness(
      "needs_you",
      `macOS refused ${refused.join(" and ")}. Allow it in System Settings.`,
      { ...fix, label: "Open System Settings" },
    );
  }
  if (statuses.includes("not_set_up")) {
    return stepReadiness(
      "not_set_up",
      "lifefs needs the microphone and system audio to record a call.",
      fix,
    );
  }
  // The microphone is granted here. macOS gives no system audio answer until a capture meets one.
  return stepReadiness(
    "on",
    systemAudio === "unknown"
      ? "The microphone is allowed. macOS asks for system audio at the first call."
      : "The microphone and system audio are allowed.",
    fix,
  );
}

function speechModelReadiness(install: ModelSetInstall): StepReadiness {
  const fix = { row: "speech-model", label: "Install" } as const;
  const status = modelInstallStatus(install);
  switch (install.state) {
    case "installed":
      return stepReadiness(status, "Calls are transcribed on this Mac.", fix);
    case "installing":
      return stepReadiness(
        status,
        `Downloading, ${String(install.downloaded_megabytes)} of ${String(install.total_megabytes)} MB.`,
        fix,
      );
    case "not_installed":
      return stepReadiness(status, "Transcribes calls on this Mac. It downloads once.", fix);
    case "failed":
      return stepReadiness(status, "The download failed. Try it again.", {
        ...fix,
        label: "Install again",
      });
  }
}

/** How far one account's Calendar is from naming calls, best first. */
type CalendarReach = "reading" | "first_read" | "needs_sign_in" | "off";

function calendarReach(calendar: CalendarUse): CalendarReach {
  switch (calendar.state) {
    case "off":
      return "off";
    case "needs_sign_in":
      return "needs_sign_in";
    case "not_checked":
      return "first_read";
    case "connected":
      switch (calendar.connection) {
        case "healthy":
        case "degraded":
          return "reading";
        case "needs_auth":
          return "needs_sign_in";
        case "paused":
          return "off";
      }
  }
}

/**
 * Google is done when at least one account reads its calendar. The best account decides the
 * step, so a second account that needs a sign-in shows in Accounts, not here.
 */
function googleReadiness(google: GoogleFact): StepReadiness {
  const fix = { row: "google", label: "Add account" } as const;
  if (google.calendars.length === 0) {
    return stepReadiness(
      "not_set_up",
      "Names calls from your calendar and keeps copies in Drive.",
      fix,
    );
  }
  const reaches = new Set(google.calendars.map(calendarReach));
  if (reaches.has("reading"))
    return stepReadiness("on", "Calls are named from your calendar.", fix);
  if (reaches.has("first_read")) {
    return stepReadiness("working", "lifefs is reading your calendar for the first time.", fix);
  }
  if (reaches.has("needs_sign_in")) {
    return stepReadiness("needs_you", "Google needs a new sign-in to read your calendar.", {
      row: "google",
      label: "Open Accounts",
    });
  }
  return stepReadiness("off", "Calendar is off for every account. Turn it on in Accounts.", {
    row: "google",
    label: "Open Accounts",
  });
}

function notesAiOf(chosen: ChosenAi): NotesAi {
  switch (chosen) {
    case "none":
      return "off";
    case "claude_code":
      return "claude-code";
    case "anthropic":
    case "openai_compatible":
      return "cannot_run_yet";
  }
}

function notesAiReadiness(ai: NotesAiFact): StepReadiness {
  const fix = { row: "notes-ai", label: "Set up" } as const;
  const choice = notesAiOf(ai.chosen);
  const choiceStatus = notesAiStatus(choice);
  switch (choice) {
    case "off":
      return stepReadiness(
        choiceStatus,
        "No AI is chosen, so notes get a transcript and no summary.",
        { ...fix, label: "Choose" },
      );
    case "cannot_run_yet":
      return stepReadiness(
        choiceStatus,
        "Only Claude Code writes notes today. Choose it instead.",
        { ...fix, label: "Change" },
      );
    case "claude-code":
      break;
  }
  const status = agentStatus(ai.runner);
  switch (ai.runner) {
    case "ready":
      return stepReadiness(status, "Claude Code writes the summaries.", fix);
    case "checking":
      return stepReadiness(status, "Checking Claude Code.", fix);
    case "missing":
      return stepReadiness(status, "Claude Code is not installed, so notes get no summary.", fix);
    case "signed_out":
      return stepReadiness(status, "Claude Code is installed. Sign in to finish.", fix);
    case "failing":
      return stepReadiness(status, "Claude Code did not answer its last check.", fix);
  }
}

/** Optional: a refusal reads Off, because the user may never use huddle captions. */
function huddleCaptionsReadiness(accessibility: PermissionAnswer): StepReadiness {
  const fix = { row: "slack-huddle", label: "Turn on" } as const;
  const status = permissionStatus("accessibility", accessibility, "optional");
  switch (accessibility) {
    case "granted":
      return stepReadiness(status, "Captions turn on when a huddle starts.", fix);
    case "denied":
      return stepReadiness(
        status,
        "macOS refused Accessibility, so huddle captions stay off. Allow it in System Settings to use them.",
        { ...fix, label: "Open System Settings" },
      );
    case "not_determined":
    case "unknown":
      return stepReadiness(
        status,
        "Needs Accessibility to turn on captions when a huddle starts.",
        { ...fix, label: "Grant" },
      );
  }
}

/** Every step's readiness. A server read that failed leaves its steps unread, with its reason. */
export function setupChecklist(local: SetupFacts, server: SetupServerFacts): SetupChecklist {
  const serverSteps =
    server.state === "read"
      ? { google: googleReadiness(server.google), notes_ai: notesAiReadiness(server.notes_ai) }
      : {
          google: { state: "unread", reason: server.message } as const,
          notes_ai: { state: "unread", reason: server.message } as const,
        };
  return {
    hear_calls: hearCallsReadiness(local.microphone, local.system_audio),
    speech_model: speechModelReadiness(local.speech_model),
    ...serverSteps,
    chrome_extension: extensionReadiness(local.extension),
    huddle_captions: huddleCaptionsReadiness(local.accessibility),
  };
}

/** How many required steps are done, and whether calls record: the first two are done. */
export interface SetupProgress {
  readonly requiredDone: number;
  readonly isRecordingReady: boolean;
  readonly isComplete: boolean;
}

export function setupProgress(checklist: SetupChecklist): SetupProgress {
  const isDone = (step: SetupStep) => checklist[step].state === "done";
  const requiredDone = requiredSteps.filter(isDone).length;
  return {
    requiredDone,
    isRecordingReady: isDone("hear_calls") && isDone("speech_model"),
    isComplete: requiredDone === requiredSteps.length,
  };
}
