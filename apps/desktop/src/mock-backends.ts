// The mock engine for both backends. Only `backends.ts` imports this, and only in a dev build.
import { scenarioFromQuery } from "@lifefs/ui/mock";
import type { Backends } from "./backends";
import { mockLibraryClient } from "./main-window/client/mock";
import { mockServerApi } from "./server/mock";

export function mockBackends(query: string): Backends {
  const scenario = scenarioFromQuery(query);
  return { server: mockServerApi(scenario), library: mockLibraryClient(scenario) };
}
