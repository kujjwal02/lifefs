// What a press of the extension's shortcut does (decisions 131 and 133). Pure. While any capture
// waits for a press, the press only arms tab video, since Chrome counts it as an invocation of the
// extension. At other times it is the user's stop and resume key, as it was in meeting-capture:
// it stops a recording call, resumes a stopped one, and, pressed away from a Meet call, stops
// every live call.
// Behaviour from meeting-capture `extension/tab-video.js:453-491` at 9ea7e3a.

/** What the worker's session book says about the pressed tab. */
export type PressedTab =
  /** The tab's session records, or waits for its page to come back to record again. */
  | { readonly kind: "records" }
  | { readonly kind: "stopped" }
  /** The tab's session records nothing: refused by the host, or ended. */
  | { readonly kind: "not_recorded" }
  /** The tab holds no call session. `liveCallCount` counts the sessions that record. */
  | { readonly kind: "no_call"; readonly liveCallCount: number };

export interface ShortcutFacts {
  /** Some capture waits for the user's press, on any tab. */
  readonly isPressExpected: boolean;
  readonly pressedTab: PressedTab;
}

export type ShortcutPlan =
  | { readonly kind: "arm_video" }
  | { readonly kind: "stop_tab" }
  | { readonly kind: "resume_tab" }
  | { readonly kind: "stop_every_call" };

export function planShortcut(facts: ShortcutFacts): ShortcutPlan {
  if (facts.isPressExpected) return { kind: "arm_video" };
  switch (facts.pressedTab.kind) {
    case "records":
      return { kind: "stop_tab" };
    case "stopped":
      return { kind: "resume_tab" };
    case "not_recorded":
      return { kind: "arm_video" };
    case "no_call":
      return facts.pressedTab.liveCallCount > 0
        ? { kind: "stop_every_call" }
        : { kind: "arm_video" };
  }
}
