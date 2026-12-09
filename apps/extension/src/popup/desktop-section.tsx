// The popup's desktop app section: is the app reachable, and what it has not saved yet.
import { LiveBadge } from "./live-badge";
import type { LinkStatus } from "../shared/native-messages";
import { sinceLabel } from "./time-labels";

interface DesktopProps {
  readonly link: LinkStatus | undefined;
  readonly unackedLines: number;
  readonly isInCall: boolean;
  readonly nowMs: number;
}

function linkBadge(link: LinkStatus | undefined) {
  switch (link?.kind) {
    case undefined:
    case "connecting":
      return <LiveBadge tone="working">Connecting</LiveBadge>;
    case "connected":
      return <LiveBadge tone="success">Connected</LiveBadge>;
    case "not_reachable":
      return <LiveBadge tone="danger">Not reachable</LiveBadge>;
    case "protocol_mismatch":
      return <LiveBadge tone="danger">Update needed</LiveBadge>;
  }
}

function lineLabel(count: number): string {
  return count === 1 ? "1 line" : `${String(count)} lines`;
}

function SentLine({ link, unackedLines, nowMs }: Omit<DesktopProps, "isInCall">) {
  if (link?.kind === "connected") {
    const sent = unackedLines === 0 ? "All" : `all but ${lineLabel(unackedLines)}`;
    return (
      <p className="text-body text-muted">
        Sent to desktop: <span className="text-ink">{sent}</span> ·{" "}
        {sinceLabel(link.last_ack_ms, nowMs)} ago
      </p>
    );
  }
  return (
    <>
      <p className="text-body text-muted">
        Not sent yet: <span className="tabular-nums text-ink">{lineLabel(unackedLines)}</span>
      </p>
      <p className="text-caption text-muted">
        Lines stay in the extension queue until the desktop app saves them, so a dropped connection
        loses no lines.
      </p>
    </>
  );
}

// The versions show only here and in the debug report: a matching pair needs no row.
function versionNote(link: LinkStatus | undefined) {
  if (link?.kind !== "protocol_mismatch") return null;
  const older = link.host_protocol < link.extension_protocol ? "desktop app" : "extension";
  return (
    <>
      <p className="text-caption text-muted">
        The desktop app and this extension speak different versions, so no lines are sent. Update
        the {older}. Lines stay in the extension queue until they match.
      </p>
      <p className="text-caption text-muted">
        Extension{" "}
        <span className="tabular-nums text-ink">{chrome.runtime.getManifest().version}</span>,
        protocol <span className="tabular-nums text-ink">{link.extension_protocol}</span>. Desktop
        app protocol <span className="tabular-nums text-ink">{link.host_protocol}</span>.
      </p>
    </>
  );
}

export function DesktopSection(props: DesktopProps) {
  return (
    <section className="flex flex-col gap-1.5 border-t border-line pt-3" aria-label="Desktop app">
      <p className="flex items-center justify-between text-body text-ink">
        <span>Desktop app</span>
        {linkBadge(props.link)}
      </p>
      {versionNote(props.link)}
      {props.isInCall && (
        <SentLine link={props.link} unackedLines={props.unackedLines} nowMs={props.nowMs} />
      )}
    </section>
  );
}
