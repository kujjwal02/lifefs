// Which panes hold a `needs_you` row, for the dots in the Settings nav. Each pane exports the
// hook that lists its rows' statuses, from the same mapping its rows show, so a dot and a badge
// never disagree.
import type { SettingsPane } from "../gen/bindings";
import { settingsPanes } from "../shell/route";
import { useAccountsStatuses } from "./accounts-pane";
import { useStorageStatuses } from "./drive-copy-rows";
import { useGeneralStatuses } from "./general-pane";
import { useNotesStatuses } from "./notes-pane";
import { useRecordingStatuses } from "./recording-pane";
import { hasNeedsYou, type RowStatus } from "./row-status";
import { useAdvancedStatuses } from "./server-choice";
import { useSetupStatuses } from "./setup-pane";

/** Each pane's row statuses. A pane with no status rows lists none. */
function usePaneStatuses(): Readonly<Record<SettingsPane, readonly RowStatus[]>> {
  return {
    setup: useSetupStatuses(),
    accounts: useAccountsStatuses(),
    recording: useRecordingStatuses(),
    notes: useNotesStatuses(),
    storage: useStorageStatuses(),
    general: useGeneralStatuses(),
    advanced: useAdvancedStatuses(),
  };
}

/** The panes whose rows include one that needs the user. */
export function usePanesNeedingYou(): ReadonlySet<SettingsPane> {
  const statuses = usePaneStatuses();
  return new Set(settingsPanes.filter((pane) => hasNeedsYou(statuses[pane])));
}
