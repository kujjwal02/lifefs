// The tab's caption state as the toolbar badge and the popup show it, and the caption problems
// of the call. The tab owns it: the worker and the popup only show what the tab says.
import type { CaptionLook, CaptionProblem } from "../shared/tab-messages";
import type { NoticeReason } from "./caption-notice";
import type { CaptionSourceState } from "./caption-source";
import type { WorkerPort } from "./worker-port";

// Problems one call keeps for the popup, oldest dropped first.
const KEPT_PROBLEMS = 5;

export interface CaptionProblemRecord {
  readonly at_ms: number;
  readonly problem: CaptionProblem;
}

/** Pure: the look of a caption source state. */
function captionLookOf(source: CaptionSourceState): CaptionLook {
  switch (source.source) {
    case "channel":
    case "dom":
      return { kind: "flowing" };
    case "none":
      break;
  }
  if (source.frames === "failing") return { kind: "problem", problem: "frames_failing" };
  switch (source.notice.kind) {
    case "none":
      return { kind: "waiting" };
    case "shown":
      return { kind: "problem", problem: problemOf(source.notice.reason) };
    // The user closed the notice; the call still has no captions.
    case "dismissed":
      return { kind: "problem", problem: "no_captions" };
  }
}

function problemOf(reason: NoticeReason): CaptionProblem {
  switch (reason) {
    case "turn_on":
      return "no_captions";
    case "refused":
      return "captions_refused";
  }
}

function lookKey(look: CaptionLook): string {
  switch (look.kind) {
    case "flowing":
    case "waiting":
      return look.kind;
    case "problem":
      return look.problem;
  }
}

/** Follows one call's look, keeps its problems and tells the worker of each change. */
export class CaptionLookRelay {
  readonly #port: WorkerPort;
  #look: CaptionLook = { kind: "waiting" };
  #problems: readonly CaptionProblemRecord[] = [];

  constructor(port: WorkerPort) {
    this.#port = port;
  }

  get look(): CaptionLook {
    return this.#look;
  }

  get problems(): readonly CaptionProblemRecord[] {
    return this.#problems;
  }

  /** A call began: the last call's look and problems are not this call's. */
  begin(sessionId: string): void {
    this.#look = { kind: "waiting" };
    this.#problems = [];
    this.post(sessionId);
  }

  follow(sessionId: string, source: CaptionSourceState, nowMs: number): void {
    const look = captionLookOf(source);
    if (lookKey(look) === lookKey(this.#look)) return;
    this.#look = look;
    if (look.kind === "problem") {
      const record = { at_ms: nowMs, problem: look.problem };
      this.#problems = [...this.#problems, record].slice(-KEPT_PROBLEMS);
    }
    this.post(sessionId);
  }

  /** Also sent with each keepalive: a post to a closed port is lost, and a new worker has none. */
  post(sessionId: string): void {
    this.#port.post({ type: "caption_look", session_id: sessionId, look: this.#look });
  }
}
