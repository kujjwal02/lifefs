// The Setup checklist, derived from live state on every read (decision 109). Nothing stores that a
// step is done, so a revoked grant opens its step again. Each open step names the Settings row
// that holds its fix: Setup links to the fix and never copies it.
import type {
  GoogleFact,
  ModelSetInstall,
  NotesAiFact,
  PermissionAnswer,
  SetupFacts,
  SetupServerFacts,
} from "../gen/bindings";
import { extensionReadiness } from "./extension-readiness";
import type { StepReadiness } from "./readiness";

/** Required steps first, in the order they depend on each other. */
export const requiredSteps = ["hear_calls", "speech_model", "google", "notes_ai"] as const;
export const optionalSteps = ["chrome_extension", "huddle_captions"] as const;
type RequiredStep = (typeof requiredSteps)[number];
type OptionalStep = (typeof optionalSteps)[number];
export type SetupStep = RequiredStep | OptionalStep;

export type SetupChecklist = Readonly<Record<SetupStep, StepReadiness>>;

/**
 * `unknown` counts as allowed, as in the app's launch check: macOS gives no system audio answer
 * until a capture meets one, so the step would stay open for a fact nobody can read.
 */
function isAllowed(answer: PermissionAnswer): boolean {
  switch (answer) {
    case "granted":
    case "unknown":
      return true;
    case "denied":
    case "not_determined":
      return false;
  }
}

function hearCallsReadiness(
  microphone: PermissionAnswer,
  systemAudio: PermissionAnswer,
): StepReadiness {
  const fix = { row: "call-audio", label: "Allow" } as const;
  if (microphone === "denied" || systemAudio === "denied") {
    const refused = microphone === "denied" ? "the microphone" : "system audio";
    return {
      state: "open",
      status: "needs_you",
      reason: `macOS refused ${refused}. Allow it in System Settings.`,
      fix: { ...fix, label: "Fix" },
    };
  }
  if (!isAllowed(microphone) || !isAllowed(systemAudio)) {
    return {
      state: "open",
      status: "not_set_up",
      reason: "lifefs needs the microphone and system audio to record a call.",
      fix,
    };
  }
  return {
    state: "done",
    reason:
      systemAudio === "unknown"
        ? "The microphone is allowed. macOS asks for system audio at the first call."
        : "The microphone and system audio are allowed.",
  };
}

function speechModelReadiness(install: ModelSetInstall): StepReadiness {
  const fix = { row: "speech-model", label: "Download" } as const;
  switch (install.state) {
    case "installed":
      return { state: "done", reason: "Calls are transcribed on this Mac." };
    case "installing":
      return {
        state: "working",
        reason: `Downloading, ${String(install.downloaded_megabytes)} of ${String(install.total_megabytes)} MB.`,
      };
    case "not_installed":
      return {
        state: "open",
        status: "not_set_up",
        reason: "Transcribes calls on this Mac. It downloads once.",
        fix,
      };
    case "failed":
      return {
        state: "open",
        status: "needs_you",
        reason: "The download failed. Try it again.",
        fix: { ...fix, label: "Try again" },
      };
  }
}

/**
 * Google, as Setup sees it. Its input is the one fact Setup reads about Google; the Google
 * accounts work replaces `GoogleFact` with its account list and keeps this signature's shape.
 */
function googleReadiness(google: GoogleFact): StepReadiness {
  const fix = { row: "google", label: "Connect" } as const;
  if (google.state === "not_connected") {
    return {
      state: "open",
      status: "not_set_up",
      reason: "Names calls from your calendar and keeps copies in Drive.",
      fix,
    };
  }
  switch (google.calendar) {
    case "healthy":
    case "degraded":
      return { state: "done", reason: "Calls are named from your calendar." };
    case "paused":
      return { state: "done", reason: "Connected. Calendar reads are turned off." };
    case "needs_auth":
      return {
        state: "open",
        status: "needs_you",
        reason: "The Google sign-in expired or was removed. Sign in again.",
        fix: { ...fix, label: "Sign in" },
      };
  }
}

function notesAiReadiness(ai: NotesAiFact): StepReadiness {
  const fix = { row: "notes-ai", label: "Set up" } as const;
  switch (ai.chosen) {
    case "none":
      return {
        state: "open",
        status: "not_set_up",
        reason: "No AI is chosen, so notes get a transcript and no summary.",
        fix: { ...fix, label: "Choose" },
      };
    case "anthropic":
    case "openai_compatible":
      return {
        state: "open",
        status: "needs_you",
        reason: "Only Claude Code writes notes today. Choose it instead.",
        fix: { ...fix, label: "Change" },
      };
    case "claude_code":
      break;
  }
  switch (ai.runner) {
    case "ready":
      return { state: "done", reason: "Claude Code writes the summaries." };
    case "checking":
      return { state: "working", reason: "Checking Claude Code." };
    case "missing":
      return {
        state: "open",
        status: "needs_you",
        reason: "Claude Code is not installed, so notes get no summary.",
        fix,
      };
    case "signed_out":
      return {
        state: "open",
        status: "needs_you",
        reason: "Claude Code is installed. Sign in to finish.",
        fix,
      };
    case "failing":
      return {
        state: "open",
        status: "needs_you",
        reason: "Claude Code did not answer its last check.",
        fix,
      };
  }
}

function huddleCaptionsReadiness(accessibility: PermissionAnswer): StepReadiness {
  const fix = { row: "slack-huddle", label: "Turn on" } as const;
  switch (accessibility) {
    case "granted":
      return { state: "done", reason: "Captions turn on when a huddle starts." };
    case "denied":
      return {
        state: "open",
        status: "needs_you",
        reason: "macOS refused Accessibility. Allow it in System Settings.",
        fix: { ...fix, label: "Fix" },
      };
    case "not_determined":
    case "unknown":
      return {
        state: "open",
        status: "not_set_up",
        reason: "Needs Accessibility to turn on captions when a huddle starts.",
        fix,
      };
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
