import { scenarioFromQuery } from "@lifefs/ui/mock";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import type { ServerApi } from "./api";
import { httpServerApi } from "./http";
import { mockServerApi } from "./mock";
import { ServerApiContext } from "./queries";

/** `?scenario=` swaps the server for the mock engine, for screenshots and design review. */
function serverApiFor(query: string): ServerApi {
  return new URLSearchParams(query).has("scenario")
    ? mockServerApi(scenarioFromQuery(query))
    : httpServerApi();
}

export function ServerProvider({ children }: { readonly children: ReactNode }) {
  const [api] = useState(() => serverApiFor(window.location.search));
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: { queries: { retry: 1, staleTime: 2_000, refetchOnWindowFocus: true } },
      }),
  );
  return (
    <QueryClientProvider client={client}>
      <ServerApiContext value={api}>{children}</ServerApiContext>
    </QueryClientProvider>
  );
}
