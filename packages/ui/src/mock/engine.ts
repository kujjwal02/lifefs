// The mock engine lets every screen run in a plain browser with synthetic data: no server,
// no disk, no devices. Each app supplies a typed handler per operation; the engine owns latency,
// the loading and error scenarios, and copying data so screens cannot mutate fixtures.

/** Which world the mock shows. Pick one with `?scenario=` in the URL. */
export type Scenario = "populated" | "empty" | "loading" | "error";

/** Scenarios whose data comes from handlers. The engine fakes the other two itself. */
export type DataScenario = Extract<Scenario, "populated" | "empty">;

export const scenarios: readonly Scenario[] = ["populated", "empty", "loading", "error"];

/**
 * Reads `?scenario=` from a URL query string. No parameter means "populated".
 * An unknown value throws, so a typo never silently shows the wrong world.
 */
export function scenarioFromQuery(query: string): Scenario {
  const requested = new URLSearchParams(query).get("scenario");
  if (requested === null) return "populated";
  const known = scenarios.find((scenario) => scenario === requested);
  if (known === undefined) {
    throw new Error(`scenario: "${requested}" is not one of ${scenarios.join(", ")}`);
  }
  return known;
}

/** One operation's input and output, as the API client types it. */
export interface Operation {
  readonly params: unknown;
  readonly output: unknown;
}

/**
 * One handler per operation. A missing handler fails the typecheck, so the mock covers the
 * whole API as it grows.
 */
export type MockHandlers<Ops extends { [K in keyof Ops]: Operation }> = {
  readonly [K in keyof Ops]: (
    params: Ops[K]["params"],
  ) => Ops[K]["output"] | Promise<Ops[K]["output"]>;
};

export type MockErrorCode = "unavailable" | "not_found" | "conflict" | "invalid";

/** Thrown by handlers for expected failures, and by the engine in the "error" scenario. */
export class MockError extends Error {
  override readonly name = "MockError";

  constructor(
    readonly code: MockErrorCode,
    message: string,
  ) {
    super(message);
  }
}

export interface MockEngineOptions<Ops extends { [K in keyof Ops]: Operation }> {
  readonly scenario: Scenario;
  /** Builds the handlers and their fixture state once, for "populated" or "empty". */
  readonly handlers: (scenario: DataScenario) => MockHandlers<Ops>;
  /** Delay per call, so loading states are visible. */
  readonly latencyMs?: number;
}

export interface MockEngine<Ops extends { [K in keyof Ops]: Operation }> {
  readonly scenario: Scenario;
  call<K extends keyof Ops>(
    operation: K,
    params: Ops[K]["params"],
    signal?: AbortSignal,
  ): Promise<Ops[K]["output"]>;
}

function abortReason(signal: AbortSignal | undefined): Error {
  return signal?.reason instanceof Error
    ? signal.reason
    : new DOMException("Aborted", "AbortError");
}

function wait(delayMs: number, signal: AbortSignal | undefined): Promise<void> {
  return new Promise((resolve, reject) => {
    const abort = () => {
      clearTimeout(timer);
      reject(abortReason(signal));
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", abort);
      resolve();
    }, delayMs);
    signal?.addEventListener("abort", abort, { once: true });
  });
}

/** "loading" holds every call until the caller aborts it. */
function waitForever(signal: AbortSignal | undefined): Promise<never> {
  return new Promise((_resolve, reject) => {
    signal?.addEventListener(
      "abort",
      () => {
        reject(abortReason(signal));
      },
      { once: true },
    );
  });
}

/** Creates a deterministic in-memory engine for one scenario. */
export function createMockEngine<Ops extends { [K in keyof Ops]: Operation }>(
  options: MockEngineOptions<Ops>,
): MockEngine<Ops> {
  const { scenario, latencyMs = 40 } = options;
  const handlers: MockHandlers<Ops> | undefined =
    scenario === "populated" || scenario === "empty" ? options.handlers(scenario) : undefined;

  return {
    scenario,
    async call(operation, params, signal) {
      if (handlers === undefined) {
        if (scenario === "loading") return waitForever(signal);
        await wait(latencyMs, signal);
        throw new MockError("unavailable", "The server is not reachable. Reconnect to try again.");
      }
      await wait(latencyMs, signal);
      const handler = handlers[operation];
      // Copies both ways, so neither the screen nor the fixture can change the other's data.
      return structuredClone(await handler(structuredClone(params)));
    },
  };
}
