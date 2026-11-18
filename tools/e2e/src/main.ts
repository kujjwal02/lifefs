import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { evaluateRun, NOTE_DEADLINE_MS, runEvidence, type RunEvidence } from "./checks";
import { driveHuddle, runSpike, type HuddleOptions } from "./huddle";
import { checkQuotes, observationStats, reprocess, requireSubcommands } from "./lifefs-cli";
import { step } from "./log";
import { driveMeet } from "./meet";
import { waitForNote } from "./notes";
import { reportFolder, writeReport } from "./report";
import { renderSpeechParts } from "./audio";

const USAGE = `usage: bun tools/e2e/src/main.ts <command> [options]

commands
  meet            run the Meet end-to-end check
  huddle          run the Slack huddle end-to-end check
  huddle-spike    try to start and join a huddle in Slack web, print the finding
  audio           render the spoken script to WAV files (no accounts needed)
  assert <file>   evaluate a saved evidence JSON file (no accounts needed)

options
  --host-profile <name>   patchrome profile signed in as the owner (default lifefs-host)
  --bot-profile <name>    patchrome debug profile signed in as the test account (default lifefs-bot)
  --notes-dir <path>      notes folder (default ~/Documents/lifefs/Meetings, or $LIFEFS_NOTES_DIR)
  --owner-url <url>       Slack conversation URL for the owner (huddle)
  --bot-url <url>         Slack conversation URL for the bot (huddle)`;

const COMMANDS = ["meet", "huddle", "huddle-spike", "audio", "assert"] as const;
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
    "owner-url": { type: "string" },
    "bot-url": { type: "string" },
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

function requireOption(name: "owner-url" | "bot-url"): string {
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
  call: { callCode: string; callEndedAtUtc: string; rejoinCount: number },
): Promise<boolean> {
  step("waiting for the note");
  const notes = await waitForNote(notesDir, startedAt.getTime(), NOTE_DEADLINE_MS);
  const note = notes[0];
  const stats = await observationStats(kind, startedAt.toISOString());
  const quotes = note ? await checkQuotes(note.path) : { checked: 0, failed: 0 };
  const rewrite = note ? await reprocess(note.path) : { bytes_written: -1 };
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
  };
  return report(evidence);
}

async function report(evidence: RunEvidence): Promise<boolean> {
  const outcomes = evaluateRun(evidence);
  for (const check of outcomes)
    step(`${check.isPassing ? "pass" : "FAIL"}  ${check.name}: ${check.detail}`);
  const path = await writeReport(reportFolder(repoRoot, startedAt), evidence, outcomes);
  step(`report ${path}`);
  return outcomes.every((check) => check.isPassing);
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
      return finishRun(
        "meet",
        await driveMeet({
          runId,
          hostProfile: values["host-profile"],
          botProfile: values["bot-profile"],
          workFolder,
        }),
      );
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
