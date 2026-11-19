// The tab's call: finds call start and end, runs the caption source policy and the DOM reader it
// picks, forwards readings as events, and sends health and roster changes. While the call is
// stopped or paused it sends no content (caption, chat, roster) but keeps its heartbeat, so the
// server keeps the call open (decision 54).
import {
  type CallEvent,
  captionLine,
  chatLine,
  health,
  heartbeat,
  roster,
  type RosterParticipant,
  titled,
} from "../shared/call-events";
import type { Reading } from "../shared/page-messages";
import { postToPage } from "../shared/page-messages";
import type { Capture, TitleDelivery } from "../shared/tab-messages";
import {
  type CaptionFact,
  type CaptionSourceState,
  decide,
  initialCaptionSource,
} from "./caption-source";
import { CaptionsControlReader, isCaptionBoxShown } from "./captions-control";
import { CaptionsPresser, type HeldTelemetry } from "./captions-press";
import { DomCaptions, readDomRoster } from "./dom-readers";
import { captionsTextCode, findIconButton, selectors } from "./selectors";
import { meetingTitle, TabSession } from "./tab-session";
import type { WorkerPort } from "./worker-port";

const LEAVE_GRACE_MS = 3000;
// A press of Leave counts only when the call controls vanish this soon after it. A tick runs each
// second, so the vanish is seen up to a second late. A cancelled "End call for everyone" dialog or
// a failed leave must not turn a later drop into a final `left`.
const LEAVE_PRESS_WINDOW_MS = 5000;
const ROSTER_WAIT_MS = 30_000;
const DOM_ROSTER_EVERY_MS = 10_000;
const STORE_SESSION_EVERY_MS = 5000;
// The server ends a call that got no line for 5 min. A heartbeat each minute keeps a silent,
// stopped or paused meeting open while the tab is in it.
const HEARTBEAT_EVERY_MS = 60_000;

/** The page's call. The leave button can vanish for a moment; the call ends after a grace. */
type LeaveButton =
  | { readonly kind: "present" }
  | { readonly kind: "missing"; readonly sinceMs: number };
type LeavePress = { readonly kind: "none" } | { readonly kind: "pressed"; readonly atMs: number };
type TabCall =
  | { readonly kind: "idle" }
  | { readonly kind: "in_call"; readonly session: TabSession; readonly leaveButton: LeaveButton };

export type Recording = Capture;
type RosterSource = "dom" | "channel";

export class CallTracker {
  readonly controlReader = new CaptionsControlReader();
  readonly presser: CaptionsPresser;
  readonly domCaptions: DomCaptions;
  readonly #port: WorkerPort;
  call: TabCall = { kind: "idle" };
  captionSource: CaptionSourceState = initialCaptionSource;
  recording: Recording = "capturing";
  // The worker keeps this per session, so a reload, a Stop or a pause that ended unheard cannot
  // lose it. The tab sends `titled` at each entry to capturing while it reads "owed".
  #title: TitleDelivery = "owed";
  // Lines seen since the last stop or resume, and the lines a stop or resume cut. A cut line that
  // grows on would mix words from both sides of the change, so it is dropped.
  #liveUtterances = new Set<string>();
  readonly #cutUtterances = new Set<string>();
  #isSelfRemoved = false;
  // The call controls vanish for other reasons too, so only a recent press explains a vanish.
  #leavePress: LeavePress = { kind: "none" };
  #selfName = "";
  #rosterSource: RosterSource = "dom";
  #channelRoster: readonly RosterParticipant[] = [];
  #lastRosterKey = "";
  #lastHealthKey = "";
  #lastDomRosterMs = 0;
  #lastHeartbeatMs = 0;

  constructor(port: WorkerPort, telemetry: HeldTelemetry) {
    this.#port = port;
    this.presser = new CaptionsPresser(telemetry);
    this.domCaptions = new DomCaptions(
      (reading) => {
        this.onReading("dom", reading);
      },
      () => this.#selfName,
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
    if (step.decision.reportsHealth) this.reportHealth();
    return step.decision;
  }

  /** Forces the next health check to send, as a restarted app has none. */
  forgetHealth(): void {
    this.#lastHealthKey = "";
  }

  noteSelfRemoved(): void {
    this.#isSelfRemoved = true;
  }

  noteLeavePressed(nowMs: number): void {
    if (this.call.kind === "in_call") this.#leavePress = { kind: "pressed", atMs: nowMs };
  }

  /** The worker's word on this session: whether it captures, and whether the app has the title. */
  setRecording(recording: Recording, title: TitleDelivery): void {
    this.#title = title;
    if (recording !== this.recording) {
      this.recording = recording;
      for (const key of this.#liveUtterances) this.#cutUtterances.add(key);
      this.#liveUtterances = new Set();
      // The roster held back while not capturing goes out with the resume.
      if (recording === "capturing") {
        this.#lastRosterKey = "";
        this.#sendRoster(this.#rosterSource === "channel" ? this.#channelRoster : readDomRoster());
      }
    }
    // Also with no change of state: a reloaded tab already reads "capturing".
    if (recording === "capturing") this.#sendTitleIfOwed();
  }

  /** The worker ended the session while the page was away. A new one starts on the next check. */
  dropSession(): void {
    this.session?.drop();
    this.call = { kind: "idle" };
    this.follow({ kind: "session_dropped" });
  }

  onReading(origin: "channel" | "dom", reading: Reading): void {
    if (reading.kind === "roster") {
      const participants = reading.participants.map((p) => ({
        device_id: p.deviceId,
        name: p.name,
        is_self: p.isSelf,
      }));
      this.#rosterSource = "channel";
      this.#selfName = participants.find((p) => p.is_self)?.name ?? this.#selfName;
      this.#channelRoster = participants;
      this.#sendRoster(participants);
      return;
    }
    const session = this.session;
    if (!session) return;
    if (reading.kind === "caption") {
      const key = `${reading.deviceId}/${reading.utteranceId}`;
      if (this.#cutUtterances.has(key)) return;
      this.#liveUtterances.add(key);
      // The policy hears of channel captions during a stop too, or it would start the DOM reader.
      if (origin === "channel") this.follow({ kind: "channel_caption", atMs: Date.now() });
      if (this.recording !== "capturing" || this.captionSource.source !== origin) return;
      session.send(captionLine(reading));
      return;
    }
    if (this.recording !== "capturing") return;
    session.send(chatLine(reading));
  }

  /** The once-a-second check. */
  check(nowMs: number): void {
    const isInCall = findIconButton(selectors.leaveCallIcon) !== null;
    this.#followLeaveButton(isInCall, nowMs);
    // While the leave grace runs, the call controls are gone and would read as captions off.
    const session = this.session;
    if (!session || !isInCall) return;
    if (nowMs - session.session.last_seen_ms >= STORE_SESSION_EVERY_MS) session.store(nowMs);
    const control = this.controlReader.read();
    const decision = this.follow({
      kind: "tick",
      atMs: nowMs,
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
    const isRosterLate = nowMs - session.pageStartedMs >= ROSTER_WAIT_MS;
    const isDomRosterDue = nowMs - this.#lastDomRosterMs >= DOM_ROSTER_EVERY_MS;
    if (this.#rosterSource === "dom" && isRosterLate && isDomRosterDue) {
      this.#lastDomRosterMs = nowMs;
      this.#sendRoster(readDomRoster());
    }
    this.reportHealth();
    if (nowMs - this.#lastHeartbeatMs >= HEARTBEAT_EVERY_MS) {
      this.#lastHeartbeatMs = nowMs;
      session.send(heartbeat(nowMs));
    }
  }

  reportHealth(): void {
    const session = this.session;
    if (!session) return;
    const source = this.captionSource;
    const control = this.controlReader.read();
    const reading = {
      source: source.source,
      captionsOn: control.isOn,
      captionBoxShown: isCaptionBoxShown(),
      captionsUnavailable: control.isUnavailable,
      captionFramesFailing: source.frames === "failing",
      parseFailures: source.parseFailures,
      detail: source.detail,
    };
    const key = JSON.stringify(reading);
    if (key === this.#lastHealthKey) return;
    this.#lastHealthKey = key;
    session.send(health(Date.now(), reading));
  }

  #followLeaveButton(isInCall: boolean, nowMs: number): void {
    if (isInCall) {
      if (this.call.kind === "idle") this.#begin(nowMs);
      else this.call = { ...this.call, leaveButton: { kind: "present" } };
      return;
    }
    if (this.call.kind === "idle") return;
    const leave = this.call.leaveButton;
    const sinceMs = leave.kind === "missing" ? leave.sinceMs : nowMs;
    this.call = { ...this.call, leaveButton: { kind: "missing", sinceMs } };
    if (nowMs - sinceMs >= LEAVE_GRACE_MS) this.#end(this.#endReason(sinceMs));
  }

  #begin(nowMs: number): void {
    // The worker tells a resumed stopped session again; a new session records.
    this.recording = "capturing";
    this.#title = "owed";
    const session = TabSession.begin(this.#port, nowMs);
    this.call = { kind: "in_call", session, leaveButton: { kind: "present" } };
    this.#lastRosterKey = "";
    this.#lastHealthKey = "";
    this.#lastHeartbeatMs = nowMs;
    this.presser.reset();
    // The last call's "unavailable" text would read as this call's notice.
    this.controlReader.forget();
    if (this.#channelRoster.length > 0) this.#sendRoster(this.#channelRoster);
    // A resumed session waits for the worker's word, which says if the app holds the title.
    if (!session.isResumed) this.#sendTitleIfOwed();
    this.follow({ kind: "call_began", atMs: session.pageStartedMs });
    // The hook may have opened its channels before the page showed the call controls.
    postToPage({ t: "listen" });
  }

  // Decision 55: `left` is final, so it needs a press shortly before the controls vanished. Controls that vanish with no press (a
  // lost connection page, a meeting Meet ended) are a drop, which may rejoin.
  #endReason(vanishedAtMs: number): "left" | "kicked" | "page_unload" {
    if (this.#isSelfRemoved) return "kicked";
    const press = this.#leavePress;
    if (press.kind === "none") return "page_unload";
    const sincePressMs = vanishedAtMs - press.atMs;
    return sincePressMs >= 0 && sincePressMs <= LEAVE_PRESS_WINDOW_MS ? "left" : "page_unload";
  }

  #end(reason: "left" | "kicked" | "page_unload"): void {
    this.session?.end(reason);
    this.call = { kind: "idle" };
    this.follow({ kind: "call_ended" });
    this.#isSelfRemoved = false;
    this.#leavePress = { kind: "none" };
    // The hook's roster belongs to the call that ended; the next call's `#begin` must not send it.
    this.#channelRoster = [];
  }

  // The host stores the start of a call that began or ran while paused without its title, which
  // can name people. It cannot tell the tab, so every session owes the title until the app acks
  // a `titled` event, and the paused host refuses one until capture records.
  #sendTitleIfOwed(): void {
    const session = this.session;
    if (!session || this.#title === "delivered") return;
    const title = meetingTitle(session.session.meeting_code) || session.session.title;
    if (title !== "") session.send(titled(Date.now(), title));
  }

  #sendRoster(participants: readonly RosterParticipant[]): void {
    const session = this.session;
    // Roster names are content, which a stop or a pause must not send.
    if (!session || participants.length === 0 || this.recording !== "capturing") return;
    const key = JSON.stringify(participants);
    if (key === this.#lastRosterKey) return;
    this.#lastRosterKey = key;
    const event: CallEvent = roster(Date.now(), participants);
    session.send(event);
  }
}
