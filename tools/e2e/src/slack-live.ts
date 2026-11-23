// `just live-slack`: the Slack huddle live pass on this Mac. It borrows Slack, the mic input and
// Meeting Capture, and gives each back on every exit path. It runs against the `just dev` stack.
// Usage: bun tools/e2e/src/slack-live.ts (the recipe sets LIFEFS_AX_BIN and LIFEFS_TARGET_DIR).

import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { step } from "./log";
import { loadLocalConfig, type LocalConfig } from "./slack-live/config";
import { Ledger, StepFailure } from "./slack-live/ledger";
import { quitMc, routeSpeechToMic } from "./slack-live/mac";
import { HUDDLE_STEPS, runHuddle } from "./slack-live/main-huddle";
import { closeOutbox } from "./slack-live/outbox";
import { preflight, preflightChecks } from "./slack-live/preflight";
import { Restorer } from "./slack-live/restore";
import { closeDatabase } from "./slack-live/server";

const PLAN = ["preflight", "borrow the Mac", ...HUDDLE_STEPS] as const;

function requiredEnv(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is unset: run the pass through \`just live-slack\``);
  return value;
}

interface PassSetup {
  readonly repoRoot: string;
  readonly targetDir: string;
  readonly runDir: string;
  readonly config: LocalConfig;
}

async function runPass(ledger: Ledger, restorer: Restorer, setup: PassSetup): Promise<void> {
  const { repoRoot, targetDir, config } = setup;
  await ledger.run("preflight", async (evidence) => {
    const desktopBinary = join(targetDir, "debug/lifefs-desktop");
    const checked = await preflight(preflightChecks(repoRoot, desktopBinary));
    evidence.push(...checked.lines);
    if (!checked.isPassing) throw new Error("a preflight check failed; the Mac is untouched");
  });
  await ledger.run("borrow the Mac", async (evidence) => {
    const hadMc = await quitMc(restorer);
    evidence.push(hadMc ? "quit Meeting Capture" : "Meeting Capture was not running");
    evidence.push(`system input was "${await routeSpeechToMic(restorer)}", now BlackHole`);
  });
  await runHuddle(ledger, config, restorer);
}

async function main(): Promise<number> {
  const repoRoot = requiredEnv("LIFEFS_REPO_ROOT");
  const targetDir = requiredEnv("LIFEFS_TARGET_DIR");
  const runDir = join(
    repoRoot,
    ".scratch/live-slack",
    new Date().toISOString().replaceAll(":", ""),
  );
  await mkdir(runDir, { recursive: true });
  const config = await loadLocalConfig(repoRoot);
  const ledger = new Ledger();
  const restorer = new Restorer();
  restorer.restoreOnSignal();
  let restoreFailures: string[] = [];
  try {
    await runPass(ledger, restorer, { repoRoot, targetDir, runDir, config });
  } catch (error) {
    if (!(error instanceof StepFailure)) throw error;
  } finally {
    restoreFailures = await restorer.restore();
    closeOutbox();
    await closeDatabase();
    ledger.skipRest(PLAN);
    const reportPath = join(runDir, "report.md");
    await Bun.write(reportPath, ledger.markdown(restoreFailures));
    step(`report: ${reportPath}`);
  }
  return ledger.isPassing && restoreFailures.length === 0 ? 0 : 1;
}

process.exit(await main());
