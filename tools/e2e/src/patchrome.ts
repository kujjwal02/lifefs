import { mkdtemp, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

export interface PageNode {
  readonly role: string;
  readonly name: string;
  readonly ref: string;
}

export type ProfileKind = "stealth" | "debug";

// One patchrome session on one profile. Every call goes through `npx -y patchrome@latest`.
export class Browser {
  private snapshotFolder: string | undefined;

  constructor(
    readonly label: string,
    private readonly profile: string,
    private readonly session: string,
  ) {}

  async run(...args: string[]): Promise<string> {
    const child = Bun.spawn(
      [
        "npx",
        "-y",
        "patchrome@latest",
        "--profile",
        this.profile,
        "--session",
        this.session,
        ...args,
      ],
      { stdout: "pipe", stderr: "pipe" },
    );
    const [stdout, stderr, exitCode] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    if (exitCode !== 0) {
      throw new Error(
        `patchrome ${args.slice(0, 2).join(" ")} (${this.label}) failed: ${stderr.trim() || stdout.trim()}`,
      );
    }
    return stdout;
  }

  async nodes(): Promise<PageNode[]> {
    this.snapshotFolder ??= await mkdtemp(join(tmpdir(), "lifefs-e2e-"));
    const path = join(this.snapshotFolder, `${this.label}.txt`);
    await this.run("snapshot", "--out", path);
    const lines = (await readFile(path, "utf8")).split("\n");
    return lines.flatMap((line) => {
      const match = /(\w+) "([^"]*)"[^\n]*?\[ref=(\w+)\]/.exec(line);
      const [, role, name, ref] = match ?? [];
      return role && name !== undefined && ref ? [{ role, name, ref }] : [];
    });
  }

  async find(
    pattern: RegExp,
    roles: readonly string[] = ["button", "menuitem"],
  ): Promise<PageNode | undefined> {
    return (await this.nodes()).find(
      (node) => roles.includes(node.role) && pattern.test(node.name),
    );
  }

  async clickIfShown(pattern: RegExp): Promise<boolean> {
    const node = await this.find(pattern);
    if (!node) return false;
    await this.run("click", `@${node.ref}`, "--timeout-ms", "5000");
    return true;
  }

  async close(): Promise<void> {
    await this.run("session", "close").catch(() => "");
  }
}
