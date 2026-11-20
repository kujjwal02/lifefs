// Which server each window talks to. A release build always talks to the real server: the mock
// engine is imported only in a dev build, so `mock.ts` and its worlds never reach the bundle.
import type { LibraryClient } from "./main-window/client/api";
import { httpLibraryClient } from "./main-window/client/http";
import type { ServerApi } from "./server/api";
import { httpServerApi } from "./server/http";

export interface Backends {
  /** The tray, Settings and the inspector. */
  readonly server: ServerApi;
  /** The main window's library, people and ask routes. */
  readonly library: LibraryClient;
}

/** `?scenario=` swaps both for the mock engine, for screenshots and design review. */
export async function backendsFor(query: string): Promise<Backends> {
  if (import.meta.env.DEV && new URLSearchParams(query).has("scenario")) {
    const { mockBackends } = await import("./mock-backends");
    return mockBackends(query);
  }
  return { server: httpServerApi(), library: httpLibraryClient() };
}
