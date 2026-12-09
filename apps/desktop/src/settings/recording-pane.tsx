// What lifefs records: Meet in Chrome, Slack huddles and call audio, each with the macOS
// permissions it needs under it, then the models and language that turn call audio into text.
import { Fragment } from "react";
import { failureMessage } from "../server/api";
import { useSourcesHealth } from "../server/queries";
import type { SourceHealth } from "../server/schema";
import { sourceName, sourcePurpose } from "../sources";
import { CallLanguageSetting } from "./call-language";
import { ExtensionRow, useExtensionStatuses } from "./extension-row";
import { ModelSetSetting, useModelStatuses } from "./model-sets";
import { type PermissionNeed, PermissionNeeds, permissionStatuses } from "./permission-rows";
import { usePermissionRows } from "./permissions-query";
import { RowAnchor } from "./row-anchor";
import { type RowStatus, sourceStatus } from "./row-status";
import { LoadedPreferenceSwitch } from "./preference-switch";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import { healthOf, SourceSwitch } from "./source-switch";

/** The sources this pane lists, in its order. Google Calendar sits in Accounts. */
const recordedSources = ["meet", "slack-huddle", "call-audio"] as const;
type RecordedSource = (typeof recordedSources)[number];

function needsOf(source: RecordedSource): readonly PermissionNeed[] {
  switch (source) {
    case "meet":
      return [
        {
          permission: "accessibility",
          purpose: "The key press that starts Meet tab video",
          refusedReason: "Meet tab video needs a click. Turn on lifefs in System Settings.",
          importance: "optional",
        },
      ];
    case "slack-huddle":
      return [
        {
          permission: "accessibility",
          purpose: "Reads the huddle captions, and opens the Captions tab when a huddle starts",
          refusedReason: "Huddle captions are not read. Turn on lifefs in System Settings.",
          // The huddle reader reads captions through it, so a refusal matters while huddles record.
          importance: "while_next_call_asks",
        },
        {
          permission: "screen_recording",
          purpose: "Huddle video",
          refusedReason: "Huddle video is not recorded. Turn on lifefs in System Settings.",
          // The huddle still records its audio and captions without its video (decision 149).
          importance: "optional",
        },
      ];
    case "call-audio":
      // Call audio follows the pause of every device source, so a refusal matters only while
      // the next call records audio.
      return [
        {
          permission: "microphone",
          purpose: "Your voice in calls",
          refusedReason: "Your voice is not recorded. Turn on lifefs in System Settings.",
          importance: "while_next_call_asks",
        },
        {
          permission: "system_audio",
          purpose: "The other people in a call",
          refusedReason:
            "The other people in a call are not recorded. Turn on lifefs in System Settings.",
          importance: "while_next_call_asks",
        },
      ];
  }
}

function isRecorded(health: SourceHealth): health is SourceHealth & { source: RecordedSource } {
  return recordedSources.some((source) => source === health.source);
}

/** Every Recording row's status, for the pane's Needs you dot. */
export function useRecordingStatuses(): RowStatus[] {
  const sources = useSourcesHealth().data ?? [];
  const permissions = usePermissionRows().data;
  const models = useModelStatuses();
  const extension = useExtensionStatuses();
  return [
    ...sources.filter(isRecorded).map((health) => sourceStatus(health.connection)),
    ...permissionStatuses(permissions, recordedSources.flatMap(needsOf)),
    ...models,
    ...extension,
  ];
}

/**
 * A source the server has not reported yet still lists its permissions: macOS answers them
 * without the server.
 */
function SourceRow({
  source,
  health,
}: {
  readonly source: RecordedSource;
  readonly health: SourceHealth | undefined;
}) {
  const needs = <PermissionNeeds needs={needsOf(source)} />;
  if (health === undefined) {
    return (
      <div className="flex flex-col">
        <SettingRow title={sourceName(source)} subtitle={sourcePurpose(source)} />
        {needs}
      </div>
    );
  }
  return <SourceSwitch health={health}>{needs}</SourceSwitch>;
}

export function RecordingPane() {
  const sources = useSourcesHealth();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Recording">What lifefs records, and what macOS lets it use.</PaneHeading>
      <div className="flex flex-col gap-2">
        <SettingList label="Recorded sources">
          {recordedSources.map((source) => (
            <Fragment key={source}>
              <RowAnchor row={source}>
                <SourceRow source={source} health={healthOf(sources.data, source)} />
              </RowAnchor>
              {/* The extension is how Meet reaches the app, so its row sits under Meet's. */}
              {source === "meet" ? (
                <>
                  <RowAnchor row="chrome-extension">
                    <ExtensionRow />
                  </RowAnchor>
                  <LoadedPreferenceSwitch
                    setting="meet_hide_captions"
                    label="Hide Meet captions"
                    hint="lifefs still reads them. Meet's caption box stays hidden, so it covers no shared screen."
                  />
                </>
              ) : null}
              {source === "slack-huddle" ? (
                <LoadedPreferenceSwitch
                  setting="slack_auto_start_captions"
                  label="Start huddle captions automatically"
                  hint={
                    "Needs Slack's \"Automatically turn on captions when you're in a huddle\" " +
                    "(Slack preferences, Audio & video). Applies from the next huddle."
                  }
                />
              ) : null}
            </Fragment>
          ))}
        </SettingList>
        <SettingError
          message={
            sources.isError
              ? `The sources' status did not load. ${failureMessage(sources.error)}`
              : null
          }
        />
      </div>
      <PaneHeading title="Transcription" className="mt-2">
        Turns call audio into text on this Mac.
      </PaneHeading>
      <RowAnchor row="speech-model">
        <ModelSetSetting set="speech" purpose="Writes the transcript." />
      </RowAnchor>
      <ModelSetSetting set="speakers" purpose="Optional. Tells the speakers of a call apart." />
      <CallLanguageSetting />
    </div>
  );
}
