// The native link's lifecycle: closed, connecting, welcomed, or waiting to retry with backoff.
// `stepLink` is pure; the port object rides along as an opaque value.

/**
 * Whether a welcomed link may take a new tab event. A new port first replays every unacked
 * event in seq order; an event sent before that replay would reach the host ahead of older
 * ones, and the host stores rows in arrival order (a `titled` ahead of its `call_started`).
 */
export type EventOrder = "replay_owed" | "in_order";

const BACKOFF_MIN_MS = 1000;
const BACKOFF_MAX_MS = 60_000;

export type NativeLink<Port> =
  | { readonly kind: "closed"; readonly backoffMs: number }
  | { readonly kind: "retry_wait"; readonly backoffMs: number }
  | { readonly kind: "connecting"; readonly port: Port; readonly backoffMs: number }
  | {
      readonly kind: "welcomed";
      readonly port: Port;
      readonly appVersion: string;
      readonly events: EventOrder;
    };

export type LinkEvent<Port> =
  /** connectNative returned a port. */
  | { readonly kind: "opened"; readonly port: Port }
  /** connectNative threw. */
  | { readonly kind: "open_failed" }
  | { readonly kind: "welcomed"; readonly appVersion: string }
  /** Every unacked event went out on the welcomed port, oldest seq first. */
  | { readonly kind: "replayed" }
  /** The host speaks another protocol version than the extension. */
  | { readonly kind: "protocol_mismatch"; readonly hostProtocol: number }
  /** The port closed, or the host said the app did not start. */
  | { readonly kind: "lost" }
  | { readonly kind: "retry_due" }
  /** Nothing left to send: the worker closes the port so the host can exit. */
  | { readonly kind: "idle" };

export type LinkEffect =
  | { readonly kind: "schedule_retry"; readonly delayMs: number }
  | { readonly kind: "note_reachable"; readonly appVersion: string }
  | { readonly kind: "note_not_reachable" }
  | { readonly kind: "note_protocol_mismatch"; readonly hostProtocol: number }
  | { readonly kind: "disconnect" }
  /** Close the port just opened: the link already has one. */
  | { readonly kind: "disconnect_opened" };

export const initialLink = { kind: "closed", backoffMs: BACKOFF_MIN_MS } as const;

function backoffOf<Port>(link: NativeLink<Port>): number {
  return link.kind === "welcomed" ? BACKOFF_MIN_MS : link.backoffMs;
}

function retryAfter<Port>(link: NativeLink<Port>, effects: LinkEffect[]) {
  const delayMs = backoffOf(link);
  effects.push({ kind: "schedule_retry", delayMs });
  return {
    link: { kind: "retry_wait", backoffMs: Math.min(delayMs * 2, BACKOFF_MAX_MS) } as const,
    effects,
  };
}

export function stepLink<Port>(
  link: NativeLink<Port>,
  event: LinkEvent<Port>,
): { readonly link: NativeLink<Port>; readonly effects: readonly LinkEffect[] } {
  switch (event.kind) {
    case "opened":
      // A second open while one is under way would leak a host process.
      if (link.kind !== "closed") return { link, effects: [{ kind: "disconnect_opened" }] };
      return {
        link: { kind: "connecting", port: event.port, backoffMs: backoffOf(link) },
        effects: [],
      };
    case "open_failed":
      return retryAfter(link, [{ kind: "note_not_reachable" }]);
    case "welcomed":
      if (link.kind !== "connecting") return { link, effects: [] };
      return {
        link: {
          kind: "welcomed",
          port: link.port,
          appVersion: event.appVersion,
          events: "replay_owed",
        },
        effects: [{ kind: "note_reachable", appVersion: event.appVersion }],
      };
    case "replayed":
      if (link.kind !== "welcomed") return { link, effects: [] };
      return { link: { ...link, events: "in_order" }, effects: [] };
    case "protocol_mismatch":
      // Retries wait the backoff, so an app update is found without a restart of Chrome.
      if (link.kind !== "connecting") return { link, effects: [] };
      return retryAfter(link, [
        { kind: "note_protocol_mismatch", hostProtocol: event.hostProtocol },
      ]);
    case "lost": {
      if (link.kind === "closed" || link.kind === "retry_wait") return { link, effects: [] };
      // A port closed before welcome means the host or the app is missing.
      const effects: LinkEffect[] =
        link.kind === "connecting" ? [{ kind: "note_not_reachable" }] : [];
      return retryAfter(link, effects);
    }
    case "retry_due":
      return link.kind === "retry_wait"
        ? { link: { kind: "closed", backoffMs: link.backoffMs }, effects: [] }
        : { link, effects: [] };
    case "idle":
      if (link.kind !== "welcomed" && link.kind !== "connecting") return { link, effects: [] };
      return {
        link: { kind: "closed", backoffMs: BACKOFF_MIN_MS },
        effects: [{ kind: "disconnect" }],
      };
  }
}
