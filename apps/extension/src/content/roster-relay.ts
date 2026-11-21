// The call's roster: the page hook's roster once it streams one, else the DOM's, read every 10 s
// after the first 30 s of the call. A roster goes to the session only when it changed and only
// while the call records: roster names are content, which a stopped or refused call must not send.
import {
  type ParticipantReading,
  type RosterParticipant,
  roster,
  rosterParticipants,
} from "../shared/call-events";
import { readDomRoster } from "./dom-readers";
import type { TabSession } from "./tab-session";

const ROSTER_WAIT_MS = 30_000;
const DOM_ROSTER_EVERY_MS = 10_000;

/** Where the call's roster comes from. The hook's roster wins once it arrives. */
type RosterSource = "dom" | "channel";

/** The session a roster goes to, while the call records. */
type RecordingSessionLookup = () => TabSession | undefined;

export class RosterRelay {
  readonly #recordingSession: RecordingSessionLookup;
  #source: RosterSource = "dom";
  #channelRoster: readonly RosterParticipant[] = [];
  #lastSentKey = "";
  #lastDomReadMs = 0;
  #selfName = "";

  constructor(recordingSession: RecordingSessionLookup) {
    this.#recordingSession = recordingSession;
  }

  /** The user's own name, as the hook's roster gave it. The DOM caption reader needs it. */
  get selfName(): string {
    return this.#selfName;
  }

  takeHookRoster(participantReadings: readonly ParticipantReading[]): void {
    const participants = rosterParticipants(participantReadings);
    this.#source = "channel";
    this.#selfName = participants.find((p) => p.is_self)?.name ?? this.#selfName;
    this.#channelRoster = participants;
    this.#send(participants);
  }

  /** A call began: the hook may have sent its roster before the call controls showed. */
  beginCall(): void {
    this.#lastSentKey = "";
    if (this.#channelRoster.length > 0) this.#send(this.#channelRoster);
  }

  /** The hook's roster belongs to the call that ended, so the next call must not send it. */
  endCall(): void {
    this.#channelRoster = [];
  }

  /** Recording resumed: the roster held back while it was stopped goes out now. */
  resume(): void {
    this.#lastSentKey = "";
    this.#send(this.#source === "channel" ? this.#channelRoster : readDomRoster());
  }

  /** Reads the DOM roster when the hook sent none and a read is due. */
  readDomIfDue(nowMs: number, pageStartedMs: number): void {
    const isRosterLate = nowMs - pageStartedMs >= ROSTER_WAIT_MS;
    const isDomReadDue = nowMs - this.#lastDomReadMs >= DOM_ROSTER_EVERY_MS;
    if (this.#source !== "dom" || !isRosterLate || !isDomReadDue) return;
    this.#lastDomReadMs = nowMs;
    this.#send(readDomRoster());
  }

  #send(participants: readonly RosterParticipant[]): void {
    const session = this.#recordingSession();
    if (!session || participants.length === 0) return;
    const key = JSON.stringify(participants);
    if (key === this.#lastSentKey) return;
    this.#lastSentKey = key;
    session.send(roster(Date.now(), participants));
  }
}
