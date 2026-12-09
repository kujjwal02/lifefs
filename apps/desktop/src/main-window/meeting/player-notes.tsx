// The lines under a playing file: which stem plays, and whether its files leave this Mac. Also
// the notices where no file plays: a restore from Drive, or a link to an imported Drive copy.
import { Button, Notice } from "@lifefs/ui";
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands as appCommands } from "../../gen/bindings";
import { keptNoteText, keptNotes, type KeptSubject } from "../../media-kept";
import { useOpenSettings } from "../../open-settings";
import { useShownTimes } from "../../shell/shown-zone";
import { failureMessage } from "../../server/api";
import type { KeptFragments } from "../client/schema";
import { type PlayedClock, sideWords } from "./played-file";
import type {
  DriveFallback,
  DriveLink,
  PlayableLocalFiles,
  PlayerMedia,
  RestoreTarget,
} from "./player-media";
import type { Removal } from "./removal";

/** Says the purge took the files off this Mac, with a restore when Drive keeps a copy. */
export function RemovedNotice({
  media,
  focusPlayer,
}: {
  readonly media: Extract<PlayerMedia, { kind: "removed" }>;
  readonly focusPlayer: () => void;
}) {
  if (media.restore === null) return <Notice>{media.reason}</Notice>;
  return <RestoreNotice reason={media.reason} target={media.restore} focusPlayer={focusPlayer} />;
}

/** The notice of a Drive file that would not stream, and the line that says why it would not. */
export function DriveFallbackNotice({
  fallback,
  why,
  focusPlayer,
}: {
  readonly fallback: DriveFallback;
  readonly why: string;
  readonly focusPlayer: () => void;
}) {
  return (
    <div className="flex flex-col gap-1.5">
      {fallback.kind === "removed" ? (
        <RemovedNotice media={fallback} focusPlayer={focusPlayer} />
      ) : (
        <DriveNotice reason={fallback.reason} copies={fallback.copies} />
      )}
      <p className="text-caption text-muted">{why}</p>
    </div>
  );
}

/** Says which stem plays and offers the whole call, whose clock the transcript follows. */
export function StemNote({
  clock,
  onPlayWholeCall,
}: {
  readonly clock: PlayedClock;
  readonly onPlayWholeCall: () => void;
}) {
  switch (clock.kind) {
    case "call":
      return null;
    case "stem":
      return (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p className="text-caption text-muted">
            Playing segment {clock.segment} of {sideWords(clock.side)}, as the link asked. The
            transcript does not follow a single segment.
          </p>
          <Button size="sm" variant="ghost" onClick={onPlayWholeCall}>
            Play the whole call
          </Button>
        </div>
      );
  }
}

/** Opens Settings on Storage. Outside the app there is no window, so nothing shows. */
function OpenStorageSettings() {
  const settings = useOpenSettings();
  // Outside the app there is no Settings window to open.
  if (!isTauri()) return null;
  return (
    <>
      <Button
        size="sm"
        variant="ghost"
        onClick={() => {
          settings.openPane("storage");
        }}
      >
        Open Settings
      </Button>
      {settings.errorMessage === null ? null : (
        <span role="alert" className="text-caption text-danger">
          {settings.errorMessage}
        </span>
      )}
    </>
  );
}

function dueText(removal: Removal): string {
  switch (removal) {
    case "all_media":
      return "These files are marked for removal from this Mac. The Drive archive keeps a copy.";
    case "video_only":
      return "This call's video is marked for removal from this Mac. Google Drive holds no copy; the audio stays.";
  }
}

/** Says when the files on show are due to leave this Mac. */
function DueLine({
  localFiles,
  removal,
}: {
  readonly localFiles: PlayableLocalFiles;
  readonly removal: Removal;
}) {
  const times = useShownTimes();
  switch (localFiles.local_files) {
    case "on_disk":
    case "kept":
      return null;
    case "delete_due":
      return <p className="text-caption text-muted">{dueText(removal)}</p>;
    case "video_deleted":
      return (
        <p className="text-caption text-muted">
          The video was deleted from this Mac on {times.date(localFiles.deleted_at)}. The audio
          stays here.
        </p>
      );
  }
}

// The page shows one call, so the lead names what stays rather than which call.
function keptLead(subject: KeptSubject): string {
  switch (subject) {
    case "recording":
      return "Kept on this Mac:";
    case "video_fragments":
      return "Kept on this Mac: video fragments.";
  }
}

/**
 * Says when the files on show are due to leave this Mac, and why the last purge or fragment
 * release kept files here (decisions 79 and 128).
 */
export function RemovalNote({
  localFiles,
  keptFragments,
  removal,
}: {
  readonly localFiles: PlayableLocalFiles;
  readonly keptFragments: KeptFragments;
  readonly removal: Removal;
}) {
  const times = useShownTimes();
  const notes = keptNotes(localFiles, keptFragments);
  return (
    <>
      <DueLine localFiles={localFiles} removal={removal} />
      {notes.length === 0 ? null : (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <div className="flex flex-col gap-1">
            {notes.map((note) => (
              <p key={note.subject} className="text-caption text-muted">
                <span className="font-medium text-ink">{keptLead(note.subject)}</span>{" "}
                {keptNoteText(note)}{" "}
                <span className="tabular-nums">Kept {times.stamp(note.keptAt)}</span>
              </p>
            ))}
          </div>
          <OpenStorageSettings />
        </div>
      )}
    </>
  );
}

/**
 * Says the purge took the files off this Mac and offers them back from Drive. A long video takes
 * a while to download, so the line under the notice says what runs. When the files are back the
 * player reads the record again and shows them, and this notice and its button go: focus moves
 * to the player, which stays.
 */
function RestoreNotice({
  reason,
  target,
  focusPlayer,
}: {
  readonly reason: string;
  readonly target: RestoreTarget;
  readonly focusPlayer: () => void;
}) {
  const restore = useMutation({
    mutationFn: () => appCommands.restoreCallMedia(target.callFolder, target.mediaAt),
    onSuccess: () => {
      focusPlayer();
      target.onRestored();
    },
  });
  return (
    <div className="flex flex-col gap-1.5">
      <Notice
        action={
          <Button
            size="sm"
            variant="tinted"
            isPending={restore.isPending}
            onClick={() => {
              restore.mutate();
            }}
          >
            {restore.isError ? "Try again" : "Restore from Drive"}
          </Button>
        }
      >
        {reason}
      </Notice>
      <p role="status" className="text-caption text-muted">
        {restoreProgress(restore.status)}
      </p>
      {restore.isError ? (
        <p role="alert" className="text-caption text-danger">
          The restore stopped. {failureMessage(restore.error)}
        </p>
      ) : null}
    </div>
  );
}

/**
 * Says meeting-capture's purge took an imported recording off this Mac, with a button per Drive
 * copy. The app opens the copy in the browser: the main window shows only the app's own pages.
 */
export function DriveNotice({
  reason,
  copies,
}: {
  readonly reason: string;
  readonly copies: readonly DriveLink[];
}) {
  const open = useMutation({
    mutationFn: (copy: DriveLink) => appCommands.openDriveCopy(copy.url),
  });
  // Outside the app no command can open the browser.
  const buttons = isTauri()
    ? copies.map((copy) => (
        <Button
          key={copy.url}
          size="sm"
          variant="tinted"
          isPending={open.isPending && open.variables.url === copy.url}
          onClick={() => {
            open.mutate(copy);
          }}
        >
          {copy.label}
        </Button>
      ))
    : [];
  const [onlyButton] = buttons;
  return (
    <div className="flex flex-col gap-1.5">
      <Notice action={buttons.length === 1 ? onlyButton : undefined}>{reason}</Notice>
      {buttons.length > 1 ? <div className="flex flex-wrap gap-2">{buttons}</div> : null}
      {open.isError ? (
        <p role="alert" className="text-caption text-danger">
          {/* With several buttons, the line names the copy that did not open. */}
          {buttons.length > 1 ? `${open.variables.label}: ` : null}
          {failureMessage(open.error)}
        </p>
      ) : null}
    </div>
  );
}

function restoreProgress(status: "idle" | "pending" | "success" | "error"): string {
  switch (status) {
    case "idle":
    case "error":
      return "";
    case "pending":
      return "Downloading the recording from Google Drive. A long call can take a few minutes.";
    case "success":
      return "The recording is back on this Mac. Loading it.";
  }
}
