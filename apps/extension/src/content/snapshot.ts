// Page snapshot: what the page looked like when the app saw a problem. No caption text. The page
// hook answers its half at once; after a short wait the snapshot goes without it.
import { postToPage } from "../shared/page-messages";
import type { CallTracker } from "./call-tracker";
import { describeCaptionRegion } from "./captions-control";
import type { WorkerPort } from "./worker-port";

const HOOK_SNAPSHOT_WAIT_MS = 2000;

export class SnapshotRequests {
  readonly #pending = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #port: WorkerPort;
  readonly #tracker: CallTracker;

  constructor(port: WorkerPort, tracker: CallTracker) {
    this.#port = port;
    this.#tracker = tracker;
  }

  request(sessionId: string): void {
    if (this.#pending.has(sessionId)) return;
    const timer = setTimeout(() => {
      this.#finish(sessionId, null);
    }, HOOK_SNAPSHOT_WAIT_MS);
    this.#pending.set(sessionId, timer);
    postToPage({ t: "snapshot" });
  }

  finishAll(page: Record<string, unknown>): void {
    for (const sessionId of [...this.#pending.keys()]) this.#finish(sessionId, page);
  }

  #finish(sessionId: string, page: Record<string, unknown> | null): void {
    const timer = this.#pending.get(sessionId);
    if (timer === undefined) return;
    clearTimeout(timer);
    this.#pending.delete(sessionId);
    const control = this.#tracker.controlReader.read();
    const source = this.#tracker.captionSource;
    this.#port.post({
      type: "page_snapshot",
      session_id: sessionId,
      snapshot: {
        at: new Date().toISOString(),
        captions_button: {
          is_found: control.isFound,
          is_on: control.isOn,
          is_unavailable: control.isUnavailable,
          tooltip: control.tooltip,
        },
        caption_source: {
          source: source.source,
          parseFailures: source.parseFailures,
          detail: source.detail,
          isCaptionFramesFailing: source.frames === "failing",
        },
        captions_presses: this.#tracker.presser.presses,
        is_dom_reader_attached: this.#tracker.domCaptions.isAttached(),
        caption_region: describeCaptionRegion(),
        page_hook: page,
        chrome_version: /Chrome\/([\d.]+)/.exec(navigator.userAgent)?.[1] ?? null,
        extension_version: chrome.runtime.getManifest().version,
      },
    });
  }
}
