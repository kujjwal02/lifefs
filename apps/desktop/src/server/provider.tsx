import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import type { ServerApi } from "./api";
import { ServerApiContext } from "./queries";

/** Server state for every window. `api` is the real server or, in a dev build, the mock. */
export function ServerProvider({
  api,
  children,
}: {
  readonly api: ServerApi;
  readonly children: ReactNode;
}) {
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
