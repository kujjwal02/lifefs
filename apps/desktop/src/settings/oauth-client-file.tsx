// The `client_secret_*.json` that Google Cloud downloads for an OAuth client. The secret goes
// from the file to its input only.
import { Button } from "@lifefs/ui";
import { useRef } from "react";
import { z } from "zod";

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
 * an `installed` entry; the refusal names the field that is wrong.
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
      problem: 'The file has no "installed" entry. Create the client with type Desktop app.',
    };
  }
  const clientId = textField(installed, "client_id");
  if (clientId === null) {
    return { outcome: "refused", problem: 'The file has no "client_id" in its "installed" entry.' };
  }
  const clientSecret = textField(installed, "client_secret");
  if (clientSecret === null) {
    return {
      outcome: "refused",
      problem: 'The file has no "client_secret" in its "installed" entry.',
    };
  }
  return { outcome: "desktop", clientId, clientSecret };
}

/** Fills the two fields from Google's download. The secret goes to its input only. */
export function ClientFileButton({
  onLoaded,
  onProblem,
}: {
  /** Gets the id and secret of a Desktop app client file. */
  readonly onLoaded: (clientId: string, clientSecret: string) => void;
  readonly onProblem: (problem: string) => void;
}) {
  const picker = useRef<HTMLInputElement>(null);
  const load = async (file: File) => {
    const parsed = readClientFile(await file.text());
    switch (parsed.outcome) {
      case "refused":
        onProblem(parsed.problem);
        return;
      case "desktop":
        onLoaded(parsed.clientId, parsed.clientSecret);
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
    </>
  );
}
