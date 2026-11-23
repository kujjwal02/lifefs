// Child processes. A command that cannot start names the tool, so preflight can say what is missing.

export interface Ran {
  readonly stdout: string;
  readonly stderr: string;
  readonly exitCode: number;
}

export async function run(
  command: readonly string[],
  options: { readonly env?: Record<string, string>; readonly cwd?: string } = {},
): Promise<Ran> {
  let child;
  try {
    child = Bun.spawn([...command], {
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, ...options.env },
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
  return { stdout, stderr, exitCode };
}

/** Runs the command and gives its stdout; a non-zero exit is an error with its stderr. */
export async function output(
  command: readonly string[],
  options: { readonly env?: Record<string, string>; readonly cwd?: string } = {},
): Promise<string> {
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
  const ran = await run(["pgrep", "-f", pattern]);
  return ran.stdout
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map(Number);
}
