// Sends tab video messages to the native host, and holds a few while its port is not welcomed.
// They are not kept in storage: a lost fragment costs two seconds of video.
import type { ExtensionMessage } from "../gen/ExtensionMessage";
import type { PressedTab, ShortcutPlan } from "./shortcut-plan";
import type { CapturingSession } from "./wanted-tab";

const MAX_BUFFERED_FRAGMENTS = 30;

export type VideoMessage = Extract<ExtensionMessage, { type: "video_fragment" | "video_state" }>;

export interface TabVideoHost {
  /** Posts on the native port. Returns false when the port is not welcomed. */
  readonly sendToApp: (message: VideoMessage) => boolean;
  /** Opens the native port when it is closed. */
  readonly ensureApp: () => void;
  /** The sessions that capture now, from the worker's stored book. */
  readonly capturingSessions: () => Promise<readonly CapturingSession[]>;
  /** Whether the app has sent no call status for 10 s, so nothing pairs with the video. */
  readonly isAppSilent: () => Promise<boolean>;
  /** What the worker's session book says about the tab the shortcut was pressed on. */
  readonly pressedTab: (tabId: number) => Promise<PressedTab>;
  /** Stops or resumes the recording the plan names; the worker owns the session book. */
  readonly applyShortcut: (
    plan: Exclude<ShortcutPlan, { readonly kind: "arm_video" }>,
    tabId: number,
  ) => void;
}

export interface AppForwarder {
  readonly forwardToApp: (message: VideoMessage) => void;
  readonly flushBuffered: () => void;
}

export function createAppForwarder(host: TabVideoHost): AppForwarder {
  // Oldest first.
  const pendingForApp: VideoMessage[] = [];

  function flushBuffered(): void {
    for (;;) {
      const next = pendingForApp[0];
      if (next === undefined || !host.sendToApp(next)) return;
      pendingForApp.shift();
    }
  }

  function forwardToApp(message: VideoMessage): void {
    if (pendingForApp.length === 0 && host.sendToApp(message)) return;
    host.ensureApp();
    pendingForApp.push(message);
    const fragmentCount = pendingForApp.filter((m) => m.type === "video_fragment").length;
    if (fragmentCount > MAX_BUFFERED_FRAGMENTS) {
      pendingForApp.splice(
        pendingForApp.findIndex((m) => m.type === "video_fragment"),
        1,
      );
      console.warn("lifefs-meet video: app not connected, dropped the oldest fragment");
    }
    flushBuffered();
  }

  return { forwardToApp, flushBuffered };
}
