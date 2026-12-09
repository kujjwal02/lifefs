import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import {
  evaluateRun,
  MEETING_JOBS_MS,
  NOTE_DEADLINE_MS,
  runEvidence,
  type CheckOutcome,
  type RunEvidence,
} from "./checks";
import { driveHuddle, runSpike, type HuddleOptions } from "./huddle";
import {
  checkQuotes,
  meetingIdOfNote,
  waitForMeetingSettled,
  observationStats,
  reprocess,
  requireSubcommands,
} from "./lifefs-cli";
import { step } from "./log";
import { driveMeet } from "./meet";
import { readCallEvents, readDesktopLog, videoFragmentCount } from "./app-evidence";
import { type ChatSend, evaluateAppRun } from "./meet-app-checks";
import { pointHostAtWrapper, startOwnApp, type OwnApp } from "./own-app";
import { waitForNote } from "./notes";
import { reportFolder, writeReport } from "./report";
import { renderSpeechParts } from "./audio";

const USAGE = `usage: bun tools/e2e/src/main.ts <command> [options]

commands
  meet            run the Meet end-to-end check
  meet-app        as meet, on a dev app the run builds and starts itself: also checks chat
                  timing, stop and resume, tab video and its shortcut, and the caption box
  huddle          run the Slack huddle end-to-end check
  huddle-spike    try to start and join a huddle in Slack web, print the finding
  audio           render the spoken script to WAV files (no accounts needed)
  assert <file>   evaluate a saved evidence JSON file (no accounts needed)

options
  --host-profile <name>   patchrome profile signed in as the owner (default lifefs-host)
  --bot-profile <name>    patchrome debug profile signed in as the test account (default lifefs-bot)
  --extension-id <id>     id of the loaded lifefs extension (meet-app)
  --browser-data-dir <p>  user data folder of the host profile's Chrome (meet-app)
  --notes-dir <path>      notes folder (default ~/Documents/lifefs/Meetings, or $LIFEFS_NOTES_DIR)
  --owner-url <url>       Slack conversation URL for the owner (huddle)
  --bot-url <url>         Slack conversation URL for the bot (huddle)
  --solo                  meet: the host speaks the script alone (no bot account)
  --app-data-dir <path>   meet --solo: the running app's data folder; adds the meet-app checks
                          (chat, popup Stop and Resume, video shortcut and fragments)`;

const COMMANDS = ["meet", "meet-app", "huddle", "huddle-spike", "audio", "assert"] as const;
type Command = (typeof COMMANDS)[number];

function parseCommand(word: string | undefined): Command {
  const command = COMMANDS.find((candidate) => candidate === word);
  if (!command)
    throw new Error(`unknown command "${word ?? ""}". Valid commands: ${COMMANDS.join(", ")}.`);
  return command;
}

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    "host-profile": { type: "string", default: "lifefs-host" },
    "bot-profile": { type: "string", default: "lifefs-bot" },
    "notes-dir": { type: "string" },
    "extension-id": { type: "string" },
    "browser-data-dir": { type: "string" },
    "owner-url": { type: "string" },
    "bot-url": { type: "string" },
    solo: { type: "boolean", default: false },
    "app-data-dir": { type: "string" },
    help: { type: "boolean", default: false },
  },
});

const repoRoot = resolve(import.meta.dirname, "../../..");
const startedAt = new Date();
const runId = startedAt.toISOString().replace(/[-:]/g, "").slice(0, 15);
const workFolder = join(reportFolder(repoRoot, startedAt), `work-${runId}`);
const notesDir =
  values["notes-dir"] ??
  process.env["LIFEFS_NOTES_DIR"] ??
  join(homedir(), "Documents/lifefs/Meetings");

function requireOption(
  name: "owner-url" | "bot-url" | "extension-id" | "browser-data-dir",
): string {
  const value = values[name];
  if (!value) throw new Error(`--${name} is required for this command.`);
  return value;
}

function huddleOptions(): HuddleOptions {
  return {
    runId,
    ownerProfile: values["host-profile"],
    botProfile: values["bot-profile"],
    conversationUrl: requireOption("owner-url"),
    botConversationUrl: requireOption("bot-url"),
    workFolder,
  };
}

async function finishRun(
  kind: "meet" | "huddle",
  call: { callCode: string; callEndedAtUtc: string; rejoinCount: number; isSolo?: boolean },
  extraOutcomes: () => CheckOutcome[] = () => [],
): Promise<boolean> {
  step("waiting for the note");
  const firstNotes = await waitForNote(notesDir, startedAt.getTime(), NOTE_DEADLINE_MS);
  const firstNote = firstNotes[0];
  const meetingId = firstNote ? meetingIdOfNote(firstNote.text) : undefined;
  let settled: CheckOutcome | undefined;
  if (meetingId) {
    step("waiting for the meeting's media and jobs");
    settled = await waitForMeetingSettled(meetingId, MEETING_JOBS_MS).then(
      () => ({ name: "meeting media and jobs settled", isPassing: true, detail: "settled" }),
      (error: unknown) => ({
        name: "meeting media and jobs settled",
        isPassing: false,
        detail: error instanceof Error ? error.message : String(error),
      }),
    );
  }
  const isSettled = settled?.isPassing === true;
  // The audio's extraction can write the note again, so the checks read it after the jobs.
  const notes = meetingId
    ? await waitForNote(notesDir, startedAt.getTime(), NOTE_DEADLINE_MS)
    : firstNotes;
  const note = notes[0];
  const stats = await observationStats(kind, startedAt.toISOString());
  const quotes = meetingId ? await checkQuotes(meetingId) : { checked: 0, failed: 0 };
  // Reprocess refuses a meeting with open jobs; -1 fails the reprocess check with the run's report.
  const rewrite = meetingId && isSettled ? await reprocess(meetingId) : { bytes_written: -1 };
  const evidence: RunEvidence = {
    kind,
    runId,
    ...call,
    noteCount: notes.length,
    noteWrittenAtUtc: note?.writtenAtUtc ?? null,
    noteText: note?.text ?? "",
    observationCount: stats.count,
    lastSeq: stats.last_seq,
    failedQuotes: quotes.failed,
    reprocessBytesWritten: rewrite.bytes_written,
    isSolo: call.isSolo ?? false,
  };
  return report(evidence, [...(settled ? [settled] : []), ...extraOutcomes()]);
}

async function report(
  evidence: RunEvidence,
  extraOutcomes: readonly CheckOutcome[] = [],
): Promise<boolean> {
  const outcomes = [...evaluateRun(evidence), ...extraOutcomes];
  for (const check of outcomes)
    step(`${check.isPassing ? "pass" : "FAIL"}  ${check.name}: ${check.detail}`);
  const path = await writeReport(reportFolder(repoRoot, startedAt), evidence, outcomes);
  step(`report ${path}`);
  return outcomes.every((check) => check.isPassing);
}

// The checks that read the app's own data folder: chat, Stop and Resume, tab video.
function appOutcomes(
  dataFolder: string,
  chat: ChatSend,
  hasPressTypedText: boolean,
): CheckOutcome[] {
  return evaluateAppRun({
    chat,
    events: readCallEvents(dataFolder, startedAt.toISOString()),
    desktopLog: readDesktopLog(dataFolder, startedAt.toISOString()),
    videoFragmentCount: videoFragmentCount(join(dataFolder, "calls")),
    hasPressTypedText,
  });
}

async function runMeetOnOwnApp(): Promise<boolean> {
  const extensionId = requireOption("extension-id");
  const app: OwnApp = await startOwnApp(repoRoot, workFolder);
  try {
    await pointHostAtWrapper(app.hostWrapperPath, requireOption("browser-data-dir"));
    const chatText = `e2e chat ${runId}`;
    const call = await driveMeet({
      runId,
      hostProfile: values["host-profile"],
      botProfile: values["bot-profile"],
      workFolder,
      ownApp: { extensionId, chatText },
    });
    const { chat, hasPressTypedText, ...callFacts } = call;
    if (!chat || hasPressTypedText === undefined) {
      throw new Error("the driver did not record the chat send and the shortcut check");
    }
    return await finishRun("meet", callFacts, () =>
      appOutcomes(app.dataFolder, chat, hasPressTypedText),
    );
  } finally {
    app.stop();
  }
}

async function runMeet(): Promise<boolean> {
  const appDataDir = values["app-data-dir"];
  if (appDataDir !== undefined && !values.solo)
    throw new Error("--app-data-dir needs --solo; a bot run checks its own app with meet-app");
  const chatText = `e2e chat ${runId}`;
  const call = await driveMeet({
    runId,
    hostProfile: values["host-profile"],
    botProfile: values["bot-profile"],
    workFolder,
    isSolo: values.solo,
    ...(appDataDir === undefined ? {} : { soloAppChecks: { chatText } }),
  });
  const { chat, hasPressTypedText, ...callFacts } = call;
  if (appDataDir === undefined) return finishRun("meet", callFacts);
  if (!chat || hasPressTypedText === undefined) {
    throw new Error("the driver did not record the chat send and the shortcut check");
  }
  return finishRun("meet", callFacts, () => appOutcomes(appDataDir, chat, hasPressTypedText));
}

async function run(command: Command): Promise<boolean> {
  switch (command) {
    case "audio":
      step(`wrote ${(await renderSpeechParts(workFolder)).join(", ")}`);
      return true;
    case "assert": {
      const file = positionals[1];
      if (!file) throw new Error("assert needs an evidence JSON file.");
      return report(runEvidence.parse(await Bun.file(file).json()));
    }
    case "huddle-spike":
      console.log(JSON.stringify(await runSpike(huddleOptions()), null, 2));
      return true;
    case "meet":
      await requireSubcommands();
      return runMeet();
    case "meet-app":
      await requireSubcommands();
      return runMeetOnOwnApp();
    case "huddle":
      await requireSubcommands();
      return finishRun("huddle", await driveHuddle(huddleOptions()));
  }
}

if (values.help || positionals.length === 0) {
  console.log(USAGE);
} else {
  Promise.resolve()
    .then(() => run(parseCommand(positionals[0])))
    .then((isPassing) => process.exit(isPassing ? 0 : 1))
    .catch((error: unknown) => {
      console.error(`e2e stopped: ${error instanceof Error ? error.message : String(error)}`);
      process.exit(2);
    });
}
