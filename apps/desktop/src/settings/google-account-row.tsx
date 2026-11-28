// One signed-in Google account: email, status, what it is used for and its one fix. The row
// opens to show the account's uses, match order and removal.
import { Button, IconButton } from "@lifefs/ui";
import { IconChevronDown } from "@tabler/icons-react";
import { useId, useState } from "react";
import type { GoogleAccount } from "../server/schema";
import {
  accountSummary,
  accountUses,
  googleUseProblem,
  isClientRefused,
  usesNeedingSignIn,
} from "./google-account-words";
import { GoogleAccountDetail } from "./google-account-detail";
import { type GoogleSignIn, isSignInFor } from "./google-sign-in";
import { googleAccountStatus } from "./row-status";
import { SettingRow } from "./rows";
import { SignInProgress } from "./sign-in-progress";
import { useShownTimes } from "../shell/shown-zone";

function problemLine(account: GoogleAccount): string | null {
  const problems = accountUses(account)
    .map(([use, health]) => googleUseProblem(use, health))
    .filter((problem) => problem !== null);
  return problems.length === 0 ? null : problems.join(" ");
}

function AccountSubtitle({
  account,
  isKeeper,
  signIn,
}: {
  readonly account: GoogleAccount;
  readonly isKeeper: boolean;
  readonly signIn: GoogleSignIn;
}) {
  const times = useShownTimes();
  const problem = problemLine(account);
  const { canSignIn } = signIn;
  const elsewhereReason =
    canSignIn.kind === "server_elsewhere" && !isClientRefused(account) ? canSignIn.reason : null;
  return (
    <>
      {accountSummary(account, isKeeper, times)}
      {problem === null ? null : (
        <>
          <br />
          {problem}
          {elsewhereReason === null ? null : ` ${elsewhereReason}`}
        </>
      )}
    </>
  );
}

/** The one fix of an account that needs the user. */
function FixButton({
  account,
  signIn,
  onChangeClient,
}: {
  readonly account: GoogleAccount;
  readonly signIn: GoogleSignIn;
  readonly onChangeClient: () => void;
}) {
  if (isClientRefused(account)) {
    return (
      <Button size="sm" variant="primary" onClick={onChangeClient}>
        Change client
      </Button>
    );
  }
  return (
    <Button
      size="sm"
      variant="primary"
      disabled={signIn.canSignIn.kind === "server_elsewhere"}
      isPending={
        isSignInFor(signIn, { kind: "account", email: account.email }) &&
        (signIn.stage.stage === "starting" || signIn.stage.stage === "waiting")
      }
      onClick={() => {
        signIn.begin({
          target: { kind: "account", email: account.email },
          uses: usesNeedingSignIn(account),
          scopesOnly: [],
        });
      }}
    >
      Sign in again
    </Button>
  );
}

function RowControl({
  account,
  isNeedingYou,
  isOpen,
  detailId,
  signIn,
  onToggle,
  onChangeClient,
}: {
  readonly account: GoogleAccount;
  readonly isNeedingYou: boolean;
  readonly isOpen: boolean;
  readonly detailId: string;
  readonly signIn: GoogleSignIn;
  readonly onToggle: () => void;
  readonly onChangeClient: () => void;
}) {
  return (
    <>
      {isNeedingYou ? (
        <FixButton account={account} signIn={signIn} onChangeClient={onChangeClient} />
      ) : null}
      <IconButton
        label={isOpen ? `Hide ${account.email}` : `Show ${account.email}`}
        icon={
          <IconChevronDown
            aria-hidden
            className={
              isOpen
                ? "rotate-180 transition-transform duration-(--duration-change) ease-(--ease-out) motion-reduce:transition-none"
                : "transition-transform duration-(--duration-change) ease-(--ease-out) motion-reduce:transition-none"
            }
          />
        }
        size="sm"
        variant="ghost"
        aria-expanded={isOpen}
        aria-controls={detailId}
        onClick={onToggle}
      />
    </>
  );
}

export function GoogleAccountRow({
  account,
  emails,
  isKeeper,
  signIn,
  onRemove,
  onChangeClient,
}: {
  readonly account: GoogleAccount;
  readonly emails: readonly string[];
  readonly isKeeper: boolean;
  readonly signIn: GoogleSignIn;
  readonly onRemove: () => void;
  readonly onChangeClient: () => void;
}) {
  const [isOpen, setIsOpen] = useState(false);
  const detailId = useId();
  const status = googleAccountStatus(account);
  const target = { kind: "account", email: account.email } as const;
  const isSigningIn = signIn.stage.stage !== "idle" && isSignInFor(signIn, target);
  return (
    <SettingRow
      title={<span className="break-all">{account.email}</span>}
      status={status}
      subtitle={<AccountSubtitle account={account} isKeeper={isKeeper} signIn={signIn} />}
      control={
        <RowControl
          account={account}
          isNeedingYou={status === "needs_you"}
          isOpen={isOpen}
          detailId={detailId}
          signIn={signIn}
          onToggle={() => {
            setIsOpen(!isOpen);
          }}
          onChangeClient={onChangeClient}
        />
      }
      detail={
        isOpen || isSigningIn ? (
          <div id={detailId} className="flex flex-col gap-2">
            <SignInProgress signIn={signIn} target={target} />
            {isOpen ? (
              <GoogleAccountDetail
                account={account}
                emails={emails}
                isKeeper={isKeeper}
                signIn={signIn}
                onRemove={onRemove}
              />
            ) : null}
          </div>
        ) : undefined
      }
    />
  );
}
