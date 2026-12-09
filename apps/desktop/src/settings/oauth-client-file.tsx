// Loads the Google OAuth client from the `client_secret_*.json` file Google Cloud downloads.
import { Button } from "@lifefs/ui";
import { type RefObject, useRef, useState } from "react";
import { z } from "zod";
import { SettingError } from "./rows";

type ClientFile =
  | { readonly outcome: "desktop"; readonly clientId: string; readonly clientSecret: string }
  | { readonly outcome: "refused"; readonly problem: string };

const clientTextSchema = z.string().trim().min(1);

/** The `installed` entry, unread: each field is read alone so a refusal names the wrong one. */
const clientFileSchema = z.object({ installed: z.unknown() });

function textField(entry: unknown, field: "client_id" | "client_secret"): string | null {
  const read = z.object({ [field]: clientTextSchema }).safeParse(entry);
  return read.success ? (read.data[field] ?? null) : null;
}

/**
 * Reads the `client_secret_*.json` that Google Cloud downloads. Only a Desktop app client has
 * an `installed` entry; the refusal says which file to fetch instead.
 */
function readClientFile(text: string): ClientFile {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return {
      outcome: "refused",
      problem: "This file is not JSON. Pick the file Google Cloud downloaded.",
    };
  }
  const file = clientFileSchema.safeParse(parsed);
  const installed = file.success ? file.data.installed : undefined;
  if (installed === undefined) {
    return {
      outcome: "refused",
      problem:
        "This file is not for a Desktop app client. Create an OAuth client of type Desktop app and load its file.",
    };
  }
  const clientId = textField(installed, "client_id");
  if (clientId === null) {
    return {
      outcome: "refused",
      problem: "This file holds no client ID. Download the file from Google Cloud again.",
    };
  }
  const clientSecret = textField(installed, "client_secret");
  if (clientSecret === null) {
    return {
      outcome: "refused",
      problem: "This file holds no client secret. Download the file from Google Cloud again.",
    };
  }
  return { outcome: "desktop", clientId, clientSecret };
}

/** The last file the owner picked, as the line under the file button reports it. */
type FileLoad =
  | { readonly kind: "none" }
  | { readonly kind: "refused"; readonly problem: string }
  | { readonly kind: "loaded"; readonly fileName: string };

// The secret input is a password field, so a good load changes nothing the owner can see; this
// line says it worked and that Save client is still needed.
function FileLoadLine({ fileLoad }: { readonly fileLoad: FileLoad }) {
  switch (fileLoad.kind) {
    case "none":
      return null;
    case "refused":
      return <SettingError message={fileLoad.problem} />;
    case "loaded":
      return (
        <p role="status" className="text-caption text-muted">
          Loaded the client from {fileLoad.fileName}. Save client to use it.
        </p>
      );
  }
}

/** Fills the two fields from Google's download. The secret goes to its input only. A file
 * problem shows under this button, not on the Client ID field the owner did not type. */
export function ClientFileButton({
  idInput,
  secretInput,
  saveButton,
}: {
  readonly idInput: RefObject<HTMLInputElement | null>;
  readonly secretInput: RefObject<HTMLInputElement | null>;
  readonly saveButton: RefObject<HTMLButtonElement | null>;
}) {
  const picker = useRef<HTMLInputElement>(null);
  const [fileLoad, setFileLoad] = useState<FileLoad>({ kind: "none" });
  const load = async (file: File) => {
    let text: string;
    try {
      text = await file.text();
    } catch {
      setFileLoad({ kind: "refused", problem: "lifefs could not read this file. Pick it again." });
      return;
    }
    const parsed = readClientFile(text);
    switch (parsed.outcome) {
      case "refused":
        setFileLoad({ kind: "refused", problem: parsed.problem });
        return;
      case "desktop":
        if (idInput.current !== null) idInput.current.value = parsed.clientId;
        if (secretInput.current !== null) secretInput.current.value = parsed.clientSecret;
        setFileLoad({ kind: "loaded", fileName: file.name });
        saveButton.current?.focus();
        return;
    }
  };
  return (
    <>
      <input
        ref={picker}
        type="file"
        accept="application/json,.json"
        aria-label="Google client file"
        hidden
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = "";
          if (file !== undefined) void load(file);
        }}
      />
      <Button
        size="sm"
        variant="tinted"
        className="self-start"
        onClick={() => {
          picker.current?.click();
        }}
      >
        Load the downloaded file
      </Button>
      <FileLoadLine fileLoad={fileLoad} />
    </>
  );
}
