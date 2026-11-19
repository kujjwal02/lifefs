import { Button } from "@lifefs/ui";
import { IconPlugConnectedX, IconRefresh } from "@tabler/icons-react";
import { useQueryClient } from "@tanstack/react-query";
import { commands } from "../gen/bindings";
import { failureMessage, ServerFailure } from "../server/api";
import { useLiveCalls, useRecentNotes, useSourcesHealth } from "../server/queries";

/** The first failure that stops every read, or `null`. Other failures stay in their section. */
export function useServerFailure(): Error | null {
  const calls = useLiveCalls();
  const sources = useSourcesHealth();
  const notes = useRecentNotes();
  return [calls.error, sources.error, notes.error].find(isServerWide) ?? null;
}

function isServerWide(failure: Error | null): failure is Error {
  if (!(failure instanceof ServerFailure)) return false;
  switch (failure.kind) {
    case "no_token":
    case "token_file_exposed":
    case "refused":
    case "unreachable":
      return true;
    case "not_built":
    case "not_found":
    case "bad_reply":
      return false;
  }
}

function needsToken(failure: Error): boolean {
  if (!(failure instanceof ServerFailure)) return false;
  switch (failure.kind) {
    case "no_token":
    case "token_file_exposed":
    case "refused":
      return true;
    case "unreachable":
    case "not_built":
    case "not_found":
    case "bad_reply":
      return false;
  }
}

/** Replaces the popover's sections while the server cannot answer, with one way to recover. */
export function ServerNotice({ failure }: { readonly failure: Error }) {
  const client = useQueryClient();
  const retry = async () => {
    // A token file that still has no token shows up as the same notice after the reread.
    if (needsToken(failure)) await commands.reconnectServer().catch(() => null);
    await client.invalidateQueries();
  };
  return (
    <section
      role="alert"
      className="flex flex-1 flex-col items-start gap-2 border-b border-line px-3 pt-4 pb-3.5"
    >
      <IconPlugConnectedX size={20} aria-hidden className="text-muted" />
      <h2 className="text-title font-semibold">lifefs cannot reach its server</h2>
      <p className="text-muted">{failureMessage(failure)}</p>
      <Button size="sm" className="mt-1" onClick={() => void retry()}>
        <IconRefresh aria-hidden />
        {needsToken(failure) ? "Reconnect" : "Try again"}
      </Button>
    </section>
  );
}
