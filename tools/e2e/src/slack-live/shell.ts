// Child processes. A command that cannot start names the tool, so preflight can say what is missing.
// Every child has a timeout: a hung lifefs-ax, say or osascript must not overrun the pass's deadlines.

import { PGREP_MS } from "./timers";

export interface Ran {
  readonly stdout: string;
  readonly stderr: string;
  readonly exitCode: number;
}

export interface RunOptions {
  /** The child is killed at this age and the run throws. */
  readonly timeoutMs: number;
  readonly env?: Record<string, string>;
  readonly cwd?: string;
}

export async function run(command: readonly string[], options: RunOptions): Promise<Ran> {
  let child;
  try {
    child = Bun.spawn([...command], {
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, ...options.env },
      timeout: options.timeoutMs,
      killSignal: "SIGKILL",
      ...(options.cwd === undefined ? {} : { cwd: options.cwd }),
    });
  } catch {
    throw new Error(`cannot start ${command[0] ?? "(none)"}: is it installed and on PATH?`);
  }
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  // Only the spawn timeout sends SIGKILL here. Bun sets `killed` after a normal exit too, so the
  // signal is the proof.
  if (child.signalCode === "SIGKILL") {
    throw new Error(
      `${command.join(" ").slice(0, 200)} ran past its ${String(options.timeoutMs)} ms timeout and was killed`,
    );
  }
  return { stdout, stderr, exitCode };
}

/** Runs the command and gives its stdout; a non-zero exit is an error with its stderr. */
export async function output(command: readonly string[], options: RunOptions): Promise<string> {
  const ran = await run(command, options);
  if (ran.exitCode !== 0) {
    throw new Error(
      `${command.join(" ")} exited ${String(ran.exitCode)}: ${ran.stderr.trim().slice(0, 300)}`,
    );
  }
  return ran.stdout;
}

/** The pids whose full command line matches the pattern, as `pgrep -f` gives them. */
export async function pidsOf(pattern: string): Promise<number[]> {
  const ran = await run(["pgrep", "-f", pattern], { timeoutMs: PGREP_MS });
  return ran.stdout
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map(Number);
}
