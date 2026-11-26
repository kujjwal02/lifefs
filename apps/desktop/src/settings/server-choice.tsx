// Which server the app uses from its next launch: the one it runs on this Mac, or a remote one
// with the two tokens it needs. Tokens are saved on this Mac in files only you can read and never
// come back to this window.
import { Button, Field, Input, Segmented, Skeleton } from "@lifefs/ui";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { type SyntheticEvent, useRef, useState } from "react";
import {
  type ChosenServer,
  commands,
  type ServerChoiceInput,
  type ServerChoiceView,
} from "../gen/bindings";
import { failureMessage } from "../server/api";
import type { RowStatus } from "./row-status";
import { SettingError, SettingRow } from "./rows";
import { serverChoiceKey, useServerChoice } from "./server-choice-query";

type ServerKind = ChosenServer["kind"];

/** `readChoice` reads the form when the request goes out, so the typed tokens never sit in the
 * mutation's variables or the mutation cache. */
function useSaveServerChoice(readChoice: () => ServerChoiceInput) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => commands.setServerChoice(readChoice()),
    onSuccess: (view) => {
      client.setQueryData(serverChoiceKey, view);
    },
  });
}

/** When the saved choice applies, in one sentence. */
function takesEffectLine(view: ServerChoiceView): string {
  switch (view.takes_effect) {
    case "in_effect":
      return "lifefs uses this server now.";
    case "restart_needed":
      return "Saved. Quit lifefs and open it again to use it.";
    case "environment_overrides":
      return view.in_use.kind === "environment"
        ? `Saved. ${view.in_use.variable} names ${view.in_use.base_url} in the shell that started lifefs, so lifefs keeps using that until it starts without it.`
        : "Saved. A server named in the shell that started lifefs stays in use until lifefs starts without it.";
  }
}

/** A stored remote choice whose token files went missing cannot connect. */
function choiceStatus(choice: ChosenServer): RowStatus {
  switch (choice.kind) {
    case "local":
      return "on";
    case "remote":
      return choice.tokens === "stored" ? "on" : "needs_you";
  }
}

function choiceSubtitle(choice: ChosenServer): string {
  switch (choice.kind) {
    case "local":
      return "The server on this Mac. It starts and stops with the app.";
    case "remote":
      return choice.tokens === "stored"
        ? `${choice.url}. Its tokens are saved on this Mac in a file only you can read.`
        : `${choice.url}. Its token files are missing. Paste the tokens again.`;
  }
}

/** The tokens are typed fresh on each save; the form never shows a stored one. */
function RemoteFields({
  url,
  onUrlChange,
}: {
  readonly url: string;
  readonly onUrlChange: (url: string) => void;
}) {
  return (
    <>
      <Field label="Server address" hint="https, or http to this Mac only.">
        {(control) => (
          <Input
            {...control}
            name="url"
            type="url"
            required
            autoComplete="off"
            spellCheck={false}
            placeholder="https://lifefs.example.com"
            value={url}
            onChange={(event) => {
              onUrlChange(event.target.value);
            }}
          />
        )}
      </Field>
      <Field label="Device token" hint="Opens the menu, Settings and background uploads.">
        {(control) => (
          <Input {...control} name="device_token" type="password" required autoComplete="off" />
        )}
      </Field>
      <Field label="Main window token" hint="Opens the main window's meetings and chat.">
        {(control) => (
          <Input
            {...control}
            name="main_window_token"
            type="password"
            required
            autoComplete="off"
          />
        )}
      </Field>
    </>
  );
}

function fieldText(form: FormData, name: string): string {
  const value = form.get(name);
  return typeof value === "string" ? value : "";
}

function ChoiceForm({ view }: { readonly view: ServerChoiceView }) {
  const form = useRef<HTMLFormElement>(null);
  const [kind, setKind] = useState<ServerKind>(view.choice.kind);
  const [url, setUrl] = useState(view.choice.kind === "remote" ? view.choice.url : "");
  const save = useSaveServerChoice((): ServerChoiceInput => {
    if (kind === "local" || form.current === null) return { kind: "local" };
    const fields = new FormData(form.current);
    return {
      kind: "remote",
      url: url.trim(),
      device_token: fieldText(fields, "device_token"),
      main_window_token: fieldText(fields, "main_window_token"),
    };
  });
  const onSubmit = (event: SyntheticEvent<HTMLFormElement, SubmitEvent>) => {
    event.preventDefault();
    save.mutate(undefined, {
      onSettled: () => {
        // Typed tokens leave the page whether the save worked or not.
        form.current?.reset();
      },
    });
  };
  return (
    <form
      ref={form}
      onSubmit={onSubmit}
      className="flex flex-col gap-3 px-3 py-2.5"
      aria-label="Server choice"
    >
      <Segmented<ServerKind>
        label="Server"
        value={kind}
        options={[
          { value: "local", label: "This Mac" },
          { value: "remote", label: "Remote" },
        ]}
        onValueChange={setKind}
        className="self-start"
      />
      {kind === "remote" ? <RemoteFields url={url} onUrlChange={setUrl} /> : null}
      <div className="flex items-center gap-3">
        <Button type="submit" size="sm" variant="primary" isPending={save.isPending}>
          Save
        </Button>
        <p aria-live="polite" className="text-caption text-muted">
          {save.isSuccess ? takesEffectLine(save.data) : null}
        </p>
      </div>
      <SettingError message={save.isError ? failureMessage(save.error) : null} />
    </form>
  );
}

/** The saved choice, then the form that changes it. */
export function ServerChoiceSetting() {
  const choice = useServerChoice();
  if (!isTauri()) {
    return (
      <SettingRow title="Server choice" subtitle="Open Settings in the lifefs app to change it." />
    );
  }
  if (choice.isError) {
    return (
      <SettingRow
        title="Server choice"
        detail={<SettingError message={failureMessage(choice.error)} />}
      />
    );
  }
  if (choice.data === undefined) {
    return <SettingRow title="Server choice" subtitle={<Skeleton className="mt-1 h-3 w-48" />} />;
  }
  const isInEffect = choice.data.takes_effect === "in_effect";
  return (
    <>
      <SettingRow
        title="Saved choice"
        status={choiceStatus(choice.data.choice)}
        subtitle={
          isInEffect
            ? choiceSubtitle(choice.data.choice)
            : `${choiceSubtitle(choice.data.choice)} ${takesEffectLine(choice.data)}`
        }
      />
      <ChoiceForm view={choice.data} />
    </>
  );
}
