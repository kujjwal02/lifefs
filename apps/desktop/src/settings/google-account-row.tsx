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
  usesNeedingSignIn,
} from "./google-account-words";
import { GoogleAccountDetail } from "./google-account-detail";
import { type GoogleSignIn, isSignInFor } from "./google-sign-in";
import { googleAccountStatus } from "./row-status";
import { SettingRow } from "./rows";
import { SignInProgress } from "./sign-in-progress";

function problemLine(account: GoogleAccount): string | null {
  const problems = accountUses(account)
    .map(([use, health]) => googleUseProblem(use, health))
    .filter((problem) => problem !== null);
  return problems.length === 0 ? null : problems.join(" ");
}

function AccountSubtitle({
  account,
  isKeeper,
}: {
  readonly account: GoogleAccount;
  readonly isKeeper: boolean;
}) {
  const problem = problemLine(account);
  return (
    <>
      {accountSummary(account, isKeeper)}
      {problem === null ? null : (
        <>
          <br />
          {problem}
        </>
      )}
    </>
  );
}

function RowControl({
  account,
  isNeedingYou,
  isOpen,
  detailId,
  signIn,
  onToggle,
}: {
  readonly account: GoogleAccount;
  readonly isNeedingYou: boolean;
  readonly isOpen: boolean;
  readonly detailId: string;
  readonly signIn: GoogleSignIn;
  readonly onToggle: () => void;
}) {
  return (
    <>
      {isNeedingYou ? (
        <Button
          size="sm"
          variant="primary"
          isPending={
            isSignInFor(signIn, { kind: "account", email: account.email }) &&
            (signIn.stage.stage === "starting" || signIn.stage.stage === "waiting")
          }
          onClick={() => {
            signIn.begin({
              target: { kind: "account", email: account.email },
              uses: usesNeedingSignIn(account),
            });
          }}
        >
          Sign in again
        </Button>
      ) : null}
      <IconButton
        label={isOpen ? `Hide ${account.email}` : `Show ${account.email}`}
        icon={
          <IconChevronDown
            aria-hidden
            className={
              isOpen
                ? "rotate-180 transition-transform motion-reduce:transition-none"
                : "transition-transform motion-reduce:transition-none"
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
}: {
  readonly account: GoogleAccount;
  readonly emails: readonly string[];
  readonly isKeeper: boolean;
  readonly signIn: GoogleSignIn;
  readonly onRemove: () => void;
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
      subtitle={<AccountSubtitle account={account} isKeeper={isKeeper} />}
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
