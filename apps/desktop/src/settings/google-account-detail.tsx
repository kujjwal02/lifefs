// One Google account's uses, its place in the calendar match order and its removal, shown under
// its row when the row is open.
import { Button, Confirm, Switch } from "@lifefs/ui";
import { useState } from "react";
import { useOpenSettings } from "../open-settings";
import { failureMessage } from "../server/api";
import { useSetAccountUse, useSetMatchOrder } from "../server/google-queries";
import type { GoogleAccount, GoogleUse, UseHealth } from "../server/schema";
import { googleUseFix, googleUseName, googleUseProblem } from "./google-account-words";
import type { GoogleSignIn } from "./google-sign-in";
import { googleUseStatus } from "./row-status";
import { SettingError } from "./rows";
import { StatusBadge } from "./status-badge";

function googleUseHint(use: GoogleUse): string {
  switch (use) {
    case "calendar":
      return "Names calls from this account's events.";
    case "drive_playback":
      return "Plays recordings this account holds in Drive.";
  }
}

/** Why a switch did not finish: the call failed, or it needs a sign-in this app cannot run here. */
function useChangeProblem(
  change: ReturnType<typeof useSetAccountUse>,
  signIn: GoogleSignIn,
): string | null {
  if (change.isError) return failureMessage(change.error);
  const needsSignIn = change.data?.outcome === "needs_sign_in";
  return needsSignIn && signIn.canSignIn.kind === "server_elsewhere"
    ? signIn.canSignIn.reason
    : null;
}

function UseRow({
  email,
  use,
  health,
  signIn,
}: {
  readonly email: string;
  readonly use: GoogleUse;
  readonly health: UseHealth;
  readonly signIn: GoogleSignIn;
}) {
  const change = useSetAccountUse();
  const problem = googleUseProblem(use, health);
  return (
    <div className="flex flex-col gap-1">
      <Switch
        label={
          <span className="flex items-center gap-2">
            {googleUseName(use)}
            <StatusBadge status={googleUseStatus(health)} />
          </span>
        }
        hint={problem === null ? googleUseHint(use) : `${problem} ${googleUseFix(health)}`}
        checked={health.health !== "off"}
        isPending={change.isPending}
        onCheckedChange={(isOn) => {
          change.mutate(
            { email, use, turn: isOn ? "on" : "off" },
            {
              onSuccess: (reply) => {
                // The grant lacks the use's scope: Google adds it to the same account.
                if (reply.outcome === "needs_sign_in" && signIn.canSignIn.kind === "yes") {
                  signIn.begin({
                    target: { kind: "account", email },
                    uses: reply.uses,
                    scopesOnly: reply.scopes_only,
                  });
                }
              },
            },
          );
        }}
      />
      <SettingError message={useChangeProblem(change, signIn)} />
    </div>
  );
}

/** The order with the account at `from` moved one place toward `to`. */
function movedOrder(emails: readonly string[], from: number, to: number): string[] {
  const order = [...emails];
  const [moved] = order.splice(from, 1);
  if (moved !== undefined) order.splice(to, 0, moved);
  return order;
}

function MatchOrder({
  email,
  emails,
}: {
  readonly email: string;
  readonly emails: readonly string[];
}) {
  const reorder = useSetMatchOrder();
  const place = emails.indexOf(email);
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span className="font-medium">
            Calendar match order{" "}
            <span className="tabular-nums text-muted">
              {String(place + 1)} of {String(emails.length)}
            </span>
          </span>
          <span className="text-caption text-pretty text-muted">
            When two accounts hold the same event, the higher one names the call.
          </span>
        </div>
        <div className="flex shrink-0 gap-2">
          <Button
            size="sm"
            variant="tinted"
            disabled={place <= 0}
            isPending={reorder.isPending}
            onClick={() => {
              reorder.mutate(movedOrder(emails, place, place - 1));
            }}
          >
            Move up
          </Button>
          <Button
            size="sm"
            variant="tinted"
            disabled={place >= emails.length - 1}
            isPending={reorder.isPending}
            onClick={() => {
              reorder.mutate(movedOrder(emails, place, place + 1));
            }}
          >
            Move down
          </Button>
        </div>
      </div>
      <SettingError message={reorder.isError ? failureMessage(reorder.error) : null} />
    </div>
  );
}

function removeDescription(
  email: string,
  isKeeper: boolean,
  sharesGrantWithMeetingCapture: boolean,
): string {
  const sharedNote = sharesGrantWithMeetingCapture
    ? " meeting-capture may use this account's sign-in too. If it does, Google also ends meeting-capture's access, and meeting-capture needs a new sign-in."
    : "";
  const keeper = isKeeper
    ? " It keeps recordings now, so the copy to Drive turns off until you choose another account in Storage."
    : "";
  return `lifefs revokes its access at Google and stops reading ${email}'s calendar and Drive. Meetings, events and notes it already brought in stay.${sharedNote}${keeper}`;
}

function KeeperNote() {
  const openSettings = useOpenSettings();
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-4">
        <span className="text-caption text-pretty text-muted">
          New recordings are copied to this account's Drive. Choose the account in Storage.
        </span>
        <Button
          size="sm"
          variant="tinted"
          onClick={() => {
            openSettings.openPane("storage");
          }}
        >
          Open Storage
        </Button>
      </div>
      <SettingError message={openSettings.errorMessage} />
    </div>
  );
}

function RemoveAccount({
  email,
  isKeeper,
  sharesGrantWithMeetingCapture,
  onRemove,
}: {
  readonly email: string;
  readonly isKeeper: boolean;
  readonly sharesGrantWithMeetingCapture: boolean;
  readonly onRemove: () => void;
}) {
  const [isConfirming, setIsConfirming] = useState(false);
  return (
    <>
      <Button
        size="sm"
        variant="quiet"
        className="self-start text-danger"
        onClick={() => {
          setIsConfirming(true);
        }}
      >
        Remove account
      </Button>
      <Confirm
        open={isConfirming}
        onOpenChange={setIsConfirming}
        title={`Remove ${email}?`}
        description={removeDescription(email, isKeeper, sharesGrantWithMeetingCapture)}
        action="Remove account"
        tone="danger"
        onConfirm={onRemove}
      />
    </>
  );
}

export function GoogleAccountDetail({
  account,
  emails,
  isKeeper,
  signIn,
  onRemove,
}: {
  readonly account: GoogleAccount;
  /** Every account's email in match order. */
  readonly emails: readonly string[];
  readonly isKeeper: boolean;
  readonly signIn: GoogleSignIn;
  readonly onRemove: () => void;
}) {
  return (
    <div className="flex flex-col gap-3 border-t border-line pt-3">
      <UseRow email={account.email} use="calendar" health={account.calendar} signIn={signIn} />
      <UseRow
        email={account.email}
        use="drive_playback"
        health={account.drive_playback}
        signIn={signIn}
      />
      {isKeeper ? <KeeperNote /> : null}
      {emails.length > 1 ? <MatchOrder email={account.email} emails={emails} /> : null}
      <RemoveAccount
        email={account.email}
        isKeeper={isKeeper}
        sharesGrantWithMeetingCapture={account.shares_grant_with_meeting_capture}
        onRemove={onRemove}
      />
    </div>
  );
}
