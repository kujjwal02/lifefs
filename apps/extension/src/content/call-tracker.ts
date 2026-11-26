// The tab's call: finds call start and end, runs the caption source policy and the DOM reader it
// picks, forwards readings as events, and sends health and roster changes. While the call is
// stopped it sends no content (caption, chat, roster) but keeps its heartbeat, so the server keeps
// the call open. A refused call sends nothing but its end, which the worker needs to close it.
import { captionLine, chatLine, health, heartbeat } from "../shared/call-events";
import type { MeetingConnection, Reading } from "../shared/page-messages";
import { postToPage } from "../shared/page-messages";
import { type Capture, isRefused } from "../shared/tab-messages";
import {
  type CaptionFact,
  type CaptionSourceState,
  decide,
  initialCaptionSource,
} from "./caption-source";
import { type CallExit, type Click, type ExitFact, inCall, stepExit } from "./call-exit";
import type { ReadSource } from "../gen/ReadSource";
import { SESSION_HEARTBEAT_MS } from "../gen/SessionHeartbeat";
import { CaptionLookRelay } from "./caption-look";
import { CaptionsControlReader, healthReading } from "./captions-control";
import { CaptionsNoticeView } from "./captions-notice-view";
import { CaptionsPresser, type HeldTelemetry } from "./captions-press";
import { DomCaptions } from "./dom-readers";
import { RosterRelay } from "./roster-relay";
import {
  captionsTextCode,
  clickTarget,
  findIconButton,
  isLeaveDialogShown,
  selectors,
  shownDialogs,
} from "./selectors";
import { TabSession } from "./tab-session";
import type { WorkerPort } from "./worker-port";

const STORE_SESSION_EVERY_MS = 5000;

type TabCall =
  | { readonly kind: "idle" }
  | { readonly kind: "in_call"; readonly session: TabSession };

export type Recording = Capture;

export class CallTracker {
  readonly controlReader = new CaptionsControlReader();
  readonly presser: CaptionsPresser;
  readonly domCaptions: DomCaptions;
  readonly captionLook: CaptionLookRelay;
  readonly #notice = new CaptionsNoticeView(() => this.follow({ kind: "notice_dismissed" }));
  readonly #port: WorkerPort;
  call: TabCall = { kind: "idle" };
  captionSource: CaptionSourceState = initialCaptionSource;
  recording: Recording = "capturing";
  // Lines seen since the last stop or resume, and the lines a stop or resume cut. A cut line that
  // grows on would mix words from both sides of the change, so it is dropped.
  #liveUtterances = new Set<string>();
  readonly #cutUtterances = new Set<string>();
  #exit: CallExit = inCall;
  readonly #roster = new RosterRelay(() =>
    this.recording === "capturing" ? this.session : undefined,
  );
  #lastHealthKey = "";
  #lastHeartbeatMs = 0;

  constructor(port: WorkerPort, telemetry: HeldTelemetry) {
    this.#port = port;
    this.captionLook = new CaptionLookRelay(port);
    this.presser = new CaptionsPresser(telemetry);
    this.domCaptions = new DomCaptions(
      (reading) => {
        this.onReading("dom", reading);
      },
      () => this.#roster.selfName,
    );
  }

  get session(): TabSession | undefined {
    return this.call.kind === "in_call" ? this.call.session : undefined;
  }

  /** Feeds a fact to the caption source policy and follows its decision. */
  follow(fact: CaptionFact): ReturnType<typeof decide>["decision"] {
    const step = decide(this.captionSource, fact);
    this.captionSource = step.state;
    if (step.state.source === "dom") this.domCaptions.start();
    else this.domCaptions.stop();
    this.#notice.follow(step.decision.notice);
    if (step.decision.reportsHealth) this.reportHealth();
    return step.decision;
  }

  /** Forces the next health check to send, as a restarted app has none. */
  forgetHealth(): void {
    this.#lastHealthKey = "";
  }

  /** Meet removed this person. A notice outside a call must not mark the next one. */
  noteSelfRemoved(): void {
    this.#followExit({ kind: "self_removed" });
  }

  /** What the page hook reads of the peer connection that carries the meeting. */
  noteMeetingConnection(connection: MeetingConnection, nowMs: number): void {
    this.#followExit({ kind: "meeting_connection", connection, nowMs });
  }

  noteClick(target: EventTarget | null): void {
    const landed = clickTarget(target, this.#exit.dialogsAtLeave);
    const click: Click =
      landed === "leave" ? { target: landed, dialogsShown: shownDialogs() } : { target: landed };
    this.#followExit({ kind: "click", click });
  }

  /** The page is unloading: a reload, a navigation or a close. */
  noteUnloading(nowMs: number): void {
    this.#followExit({ kind: "unloading", nowMs });
  }

  #followExit(fact: ExitFact): void {
    const session = this.session;
    if (!session) return;
    const step = stepExit(this.#exit, fact);
    this.#exit = step.exit;
    const decision = step.decision;
    switch (decision.kind) {
      case "stay":
        return;
      case "end":
        this.#end(decision.reason, decision.atMs);
        return;
      case "unloading":
        this.#port.post({
          type: "unloading",
          session_id: session.sessionId,
          call_seen_at_ms: decision.callSeenAtMs,
        });
        return;
    }
  }

  /** The worker's word on this session: whether it captures. */
  setRecording(recording: Recording): void {
    if (recording === this.recording) return;
    this.recording = recording;
    for (const key of this.#liveUtterances) this.#cutUtterances.add(key);
    this.#liveUtterances = new Set();
    switch (recording) {
      // The roster held back while not capturing goes out with the resume.
      case "capturing":
        this.#roster.resume();
        return;
      case "stopped":
        return;
      // The host refuses every event of the session, so what waits for the worker can go.
      case "declined":
      case "unjudged":
        if (this.session) this.#port.dropSession(this.session.sessionId);
        this.follow({ kind: "capture_refused" });
        return;
    }
  }

  /** The worker ended the session while the page was away. A new one starts on the next check. */
  dropSession(): void {
    this.session?.drop();
    this.call = { kind: "idle" };
    this.follow({ kind: "session_dropped" });
  }

  onReading(origin: ReadSource, reading: Reading): void {
    if (reading.kind === "roster") {
      this.#roster.takeHookRoster(reading.participants);
      return;
    }
    const session = this.session;
    if (!session) return;
    if (reading.kind === "caption") {
      const key = `${reading.deviceId}/${reading.utteranceId}`;
      if (this.#cutUtterances.has(key)) return;
      this.#liveUtterances.add(key);
      // The policy hears of channel captions during a stop too, or it would start the DOM reader.
      this.follow({ kind: "caption_read", origin, atMs: Date.now() });
      if (this.recording !== "capturing" || this.captionSource.source !== origin) return;
      session.send(captionLine(reading));
      return;
    }
    // Meet replays a call's chat after a reload, some of it maybe with no sent time, so a chat
    // this session saw before, sent or held back, is never judged again by when it came.
    if (!session.noteChat(reading.messageId) || this.recording !== "capturing") return;
    session.send(chatLine(reading));
  }

  /** The once-a-second check. */
  check(nowMs: number): void {
    const isInCall = findIconButton(selectors.leaveCallIcon) !== null;
    this.#followLeaveButton(isInCall, nowMs);
    // While the controls are gone they would read as captions off.
    const session = this.session;
    if (!session || !isInCall) return;
    if (nowMs - session.session.last_seen_ms >= STORE_SESSION_EVERY_MS) session.store(nowMs);
    // A refused call needs no captions turned on, no health and no heartbeat.
    if (isRefused(this.recording)) return;
    const control = this.controlReader.read();
    const decision = this.follow({
      kind: "tick",
      atMs: nowMs,
      isCapturing: this.recording === "capturing",
      isCaptionsOn: control.isOn,
      isCaptionsUnavailable: control.isUnavailable,
      isMenuControl: control.kind === "menu",
    });
    this.presser.noteControl(control, captionsTextCode(control.tooltip));
    if (decision.isChannelsReopenDue) {
      this.follow({ kind: "channels_reopen_requested" });
      this.presser.reopenChannels();
    } else if (decision.isCaptionsRequestDue && this.presser.press(nowMs, control)) {
      this.follow({ kind: "captions_requested", atMs: nowMs });
    }
    this.#roster.readDomIfDue(nowMs, session.pageStartedMs);
    this.captionLook.follow(session.sessionId, this.captionSource, nowMs);
    this.reportHealth();
    if (nowMs - this.#lastHeartbeatMs >= SESSION_HEARTBEAT_MS) {
      this.#lastHeartbeatMs = nowMs;
      session.send(heartbeat(nowMs));
    }
  }

  reportHealth(): void {
    const session = this.session;
    if (!session || isRefused(this.recording)) return;
    const reading = healthReading(this.captionSource, this.controlReader.read());
    const key = JSON.stringify(reading);
    if (key === this.#lastHealthKey) return;
    this.#lastHealthKey = key;
    session.send(health(Date.now(), reading));
  }

  #followLeaveButton(isInCall: boolean, nowMs: number): void {
    if (isInCall && this.call.kind === "idle") this.#begin(nowMs);
    else if (isInCall)
      this.#followExit({
        kind: "controls_seen",
        isDialogShown: isLeaveDialogShown(this.#exit.dialogsAtLeave),
      });
    else this.#followExit({ kind: "controls_missing", nowMs });
  }

  #begin(nowMs: number): void {
    // The worker tells a resumed stopped or refused session again; a new session records.
    this.recording = "capturing";
    const session = TabSession.begin(this.#port, nowMs);
    this.call = { kind: "in_call", session };
    this.#exit = inCall;
    this.#lastHealthKey = "";
    this.#lastHeartbeatMs = nowMs;
    this.presser.reset();
    // The last call's "unavailable" text would read as this call's notice.
    this.controlReader.forget();
    this.#roster.beginCall();
    this.follow({ kind: "call_began", atMs: session.pageStartedMs });
    this.captionLook.begin(session.sessionId);
    // The hook may have opened its channels before the page showed the call controls.
    postToPage({ t: "listen" });
  }

  // Decision 55: `left` and `kicked` are final, so each rests on a fact Meet or the person gave,
  // never on how soon the controls vanished.
  #end(reason: "left" | "kicked" | "page_unload", atMs: number): void {
    this.session?.end(reason, atMs);
    this.call = { kind: "idle" };
    this.follow({ kind: "call_ended" });
    this.#exit = inCall;
    this.#roster.endCall();
  }
}
