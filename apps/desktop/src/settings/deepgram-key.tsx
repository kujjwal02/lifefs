// The Deepgram key (decision 109): the server stores it and forwards speech to Deepgram, so the
// key is typed here once and never shown again.
import { Button, Input } from "@lifefs/ui";
import { useQuery } from "@tanstack/react-query";
import { type SyntheticEvent, useRef } from "react";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import type { ApiKeyState } from "../server/schema";
import { useApiKeys, useClearApiKey, useSetApiKey } from "../server/settings-queries";
import { callRouteKey } from "./local-models-query";
import { usePreferences } from "./preferences";
import type { RowStatus } from "./row-status";
import { SettingError, SettingRow } from "./rows";

/** The key's name in the server's routes. */
const KEY_NAME = "transcription_api_key";

/**
 * Whether the call language sends every window to Deepgram. Unknown while the app has not read
 * the language, and outside the app, where there is no language to read.
 */
function useCallLanguageNeedsDeepgram(): boolean {
  const language = usePreferences().data?.call_language;
  const route = useQuery({
    queryKey: language === undefined ? ["call-route", "unknown"] : callRouteKey(language),
    queryFn: () =>
      language === undefined ? Promise.resolve(null) : commands.callLanguageRoute(language),
    enabled: language !== undefined,
  });
  return route.data === "deepgram";
}

function keyStatus(state: ApiKeyState, isNeeded: boolean): RowStatus {
  switch (state) {
    case "set":
      return "on";
    case "unreadable":
      return "needs_you";
    case "not_set":
      return isNeeded ? "needs_you" : "not_set_up";
  }
}

/** The Deepgram row's status, for the pane's Needs you dot. */
export function useDeepgramStatus(): RowStatus | undefined {
  const state = useApiKeys().data?.[KEY_NAME];
  const isNeeded = useCallLanguageNeedsDeepgram();
  return state === undefined ? undefined : keyStatus(state, isNeeded);
}

function reason(state: ApiKeyState, isNeeded: boolean): string {
  switch (state) {
    case "set":
      return "Saved. The key stays on your server and is never shown again.";
    case "unreadable":
      return "The saved key cannot be read on this server. Enter it again.";
    case "not_set":
      return isNeeded
        ? "Your call language goes to Deepgram, so calls wait until you save a key."
        : "Optional now. Calls in Hindi or Several languages, and speech this Mac could not transcribe, need it.";
  }
}

function KeyForm({ hasKey }: { readonly hasKey: boolean }) {
  // The key text lives in the input only. It is read when the request is sent and cleared once
  // the server has it, so no React state or query cache holds it.
  const input = useRef<HTMLInputElement>(null);
  const save = useSetApiKey(KEY_NAME, () => input.current?.value ?? "");
  const submit = (event: SyntheticEvent) => {
    event.preventDefault();
    if (input.current?.value === "") return;
    save.mutate(undefined, {
      onSuccess: () => {
        if (input.current !== null) input.current.value = "";
      },
    });
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-1">
      <div className="flex items-center gap-2">
        <Input
          ref={input}
          type="password"
          aria-label="Deepgram key"
          placeholder={hasKey ? "Paste a new key to replace it" : "Paste your Deepgram key"}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          className="min-w-0 flex-1"
        />
        <Button type="submit" size="sm" variant="primary" isPending={save.isPending}>
          Save
        </Button>
      </div>
      <SettingError message={save.isError ? failureMessage(save.error) : null} />
    </form>
  );
}

export function DeepgramKeyRow() {
  const keys = useApiKeys();
  const remove = useClearApiKey(KEY_NAME);
  const isNeeded = useCallLanguageNeedsDeepgram();
  const state = keys.data?.[KEY_NAME];
  const hasKey = state === "set" || state === "unreadable";
  return (
    <SettingRow
      title="Deepgram key"
      status={state === undefined ? undefined : keyStatus(state, isNeeded)}
      subtitle={
        keys.isError
          ? failureMessage(keys.error)
          : state === undefined
            ? "Checking…"
            : reason(state, isNeeded)
      }
      control={
        hasKey ? (
          <Button
            size="sm"
            variant="tinted"
            isPending={remove.isPending}
            onClick={() => {
              remove.mutate();
            }}
          >
            Remove
          </Button>
        ) : undefined
      }
      detail={
        <>
          {state === undefined ? null : <KeyForm hasKey={hasKey} />}
          <SettingError message={remove.isError ? failureMessage(remove.error) : null} />
        </>
      }
    />
  );
}
