// Counts a frozen meeting-capture backup for switch-over stage S0 (docs/port/cutover.md).
// The phase 1 import must match the counts file this writes (decision 27).
// Usage: bun scripts/mc-counts.ts <clone-dir> <jobs-backup.sqlite> <counts.json>
// Output holds counts and schema names only. Captions, chat and titles never reach it.
import { Database } from "bun:sqlite";
import { readdir } from "node:fs/promises";
import { join } from "node:path";
import { z } from "zod";

const meetLineSchema = z.object({
  seq: z.number().optional(),
  event: z.object({ kind: z.string() }),
});
const huddleLineSchema = z.object({ event: z.string() });
const countRowSchema = z.array(z.object({ label: z.string(), rows: z.number() }));

type Tally = Record<string, number>;

interface LineTally {
  readonly byType: Tally;
  readonly withoutType: number;
  readonly unparsable: number;
  readonly withoutSeq: number;
}

const [cloneDir, jobsBackupPath, countsPath] = process.argv.slice(2);
if (cloneDir === undefined || jobsBackupPath === undefined || countsPath === undefined) {
  console.error("usage: bun scripts/mc-counts.ts <clone-dir> <jobs-backup.sqlite> <counts.json>");
  process.exit(2);
}

function addTo(tally: Tally, key: string): void {
  tally[key] = (tally[key] ?? 0) + 1;
}

function sortedTally(tally: Tally): Tally {
  return Object.fromEntries(Object.entries(tally).sort(([a], [b]) => a.localeCompare(b)));
}

async function namesIn(dir: string, suffix: string): Promise<string[]> {
  const entries = await readdir(dir, { withFileTypes: true });
  return entries
    .filter((entry) => entry.isFile() && entry.name.endsWith(suffix))
    .map((entry) => entry.name)
    .sort();
}

// `typeOf` returns the line's type name, or null when the line parses but has none.
async function tallyLines(
  paths: readonly string[],
  typeOf: (line: unknown) => { type: string; isMissingSeq: boolean } | null,
): Promise<LineTally> {
  const byType: Tally = {};
  let withoutType = 0;
  let unparsable = 0;
  let withoutSeq = 0;
  for (const path of paths) {
    const text = await Bun.file(path).text();
    for (const line of text.split("\n")) {
      if (line.trim() === "") continue;
      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch {
        unparsable += 1;
        continue;
      }
      const typed = typeOf(parsed);
      if (typed === null) {
        withoutType += 1;
        continue;
      }
      addTo(byType, typed.type);
      if (typed.isMissingSeq) withoutSeq += 1;
    }
  }
  return { byType: sortedTally(byType), withoutType, unparsable, withoutSeq };
}

async function countMeet(dir: string) {
  const logs = await namesIn(dir, ".jsonl");
  const rejoinFiles = await namesIn(dir, ".rejoin");
  const lines = await tallyLines(
    logs.map((name) => join(dir, name)),
    (line) => {
      const parsed = meetLineSchema.safeParse(line);
      return parsed.success
        ? { type: parsed.data.event.kind, isMissingSeq: parsed.data.seq === undefined }
        : null;
    },
  );
  return {
    log_files: logs.length,
    lines_by_kind: lines.byType,
    lines_without_kind: lines.withoutType,
    lines_without_seq: lines.withoutSeq,
    unparsable_lines: lines.unparsable,
    rejoin_files_skipped: rejoinFiles.length,
  };
}

async function countHuddles(dir: string) {
  const logs = await namesIn(dir, ".jsonl");
  const lines = await tallyLines(
    logs.map((name) => join(dir, name)),
    (line) => {
      const parsed = huddleLineSchema.safeParse(line);
      // Huddle schema 1 has no `seq` field, so no huddle line can miss one.
      return parsed.success ? { type: parsed.data.event, isMissingSeq: false } : null;
    },
  );
  return {
    log_files: logs.length,
    lines_by_event: lines.byType,
    lines_without_event: lines.withoutType,
    unparsable_lines: lines.unparsable,
  };
}

// Mirrors `Meeting::state` in meeting-capture `crates/jobs/src/state.rs`: a failure wins, then a
// scheduled extraction, then the finished step.
const JOB_STATE_SQL = `
  CASE
    WHEN failure IS NOT NULL THEN 'failed-' || coalesce(failure_kind, 'uninferred')
    WHEN next_extraction_at_ms IS NOT NULL THEN 'extraction-pending'
    WHEN finished_step = 'written' AND extraction_json IS NULL THEN 'written-without-notes'
    WHEN finished_step = 'written' THEN 'written-with-notes'
    ELSE finished_step
  END`;

function countJobs(path: string) {
  const db = new Database(path, { readonly: true });
  try {
    const tallyBy = (labelSql: string): Tally => {
      const rows = countRowSchema.parse(
        db
          .query(`SELECT ${labelSql} AS label, count(*) AS rows FROM meetings GROUP BY label`)
          .all(),
      );
      return sortedTally(Object.fromEntries(rows.map(({ label, rows: n }) => [label, n])));
    };
    const byState = tallyBy(JOB_STATE_SQL);
    return {
      rows: Object.values(byState).reduce((sum, n) => sum + n, 0),
      by_state: byState,
      by_input_kind: tallyBy("input_kind"),
    };
  } finally {
    db.close();
  }
}

async function countCalls(dir: string) {
  const entries = await readdir(dir, { withFileTypes: true });
  const folders = entries.filter((entry) => entry.isDirectory()).map((entry) => entry.name);
  const huddleFolders = folders.filter((name) => name.endsWith("-slack-huddle"));
  let sttFolders = 0;
  for (const name of folders) {
    const inner = await readdir(join(dir, name), { withFileTypes: true });
    if (inner.some((entry) => entry.isDirectory() && entry.name === "stt")) sttFolders += 1;
  }
  return {
    folders: folders.length,
    meet_folders: folders.length - huddleFolders.length,
    huddle_folders: huddleFolders.length,
    stt_cache_folders: sttFolders,
  };
}

const counts = {
  counted_at_utc: new Date().toISOString(),
  clone_dir: cloneDir,
  jobs_backup: jobsBackupPath,
  meet: await countMeet(join(cloneDir, "browser-calls")),
  huddle: await countHuddles(join(cloneDir, "huddles")),
  // mc input that lifefs does not import (decision 41). The importer counts it too.
  skipped_legacy: {
    payload_files: (await namesIn(join(cloneDir, "payloads"), ".json")).length,
  },
  jobs: countJobs(jobsBackupPath),
  calls: await countCalls(join(cloneDir, "calls")),
};

const rendered = `${JSON.stringify(counts, null, 2)}\n`;
await Bun.write(countsPath, rendered);
process.stdout.write(rendered);
console.error(`wrote ${countsPath}`);
