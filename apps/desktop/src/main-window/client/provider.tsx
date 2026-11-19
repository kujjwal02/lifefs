import { scenarioFromQuery } from "@lifefs/ui/mock";
import { type ReactNode, useState } from "react";
import type { LibraryClient } from "./api";
import { httpLibraryClient } from "./http";
import { mockLibraryClient } from "./mock";
import { LibraryClientContext } from "./queries";

/** `?scenario=` swaps the server for the mock engine, as it does for the tray and Settings. */
function libraryClientFor(query: string): LibraryClient {
  return new URLSearchParams(query).has("scenario")
    ? mockLibraryClient(scenarioFromQuery(query))
    : httpLibraryClient();
}

export function LibraryProvider({ children }: { readonly children: ReactNode }) {
  const [client] = useState(() => libraryClientFor(window.location.search));
  return <LibraryClientContext value={client}>{children}</LibraryClientContext>;
}
