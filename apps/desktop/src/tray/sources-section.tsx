import { Badge } from "@lifefs/ui";
import { useSourcesHealth } from "../server/queries";
import { connectionBadge, sourceName } from "../sources";
import { TrayQuiet, TrayReadError, TrayRow, TraySection, TraySkeleton } from "./parts";

/** Each source with its health, as the server reports it. */
export function SourcesSection() {
  const sources = useSourcesHealth();
  return (
    <TraySection title="Sources">
      {sources.isPending ? <TraySkeleton rows={3} label="Loading sources" /> : null}
      <TrayReadError query={sources} />
      {sources.data?.length === 0 ? <TrayQuiet>No sources are set up yet.</TrayQuiet> : null}
      {sources.data?.map((health) => {
        const badge = connectionBadge(health.connection);
        return (
          <TrayRow
            key={health.source}
            name={sourceName(health.source)}
            state={<Badge tone={badge.tone}>{badge.word}</Badge>}
          />
        );
      })}
    </TraySection>
  );
}
