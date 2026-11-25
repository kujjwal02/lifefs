import { PaneHeading } from "./rows";

/** The readiness checklist. Its steps are derived from live state (decision 109). */
export function SetupPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Set up lifefs" />
    </div>
  );
}
