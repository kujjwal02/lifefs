// What the pass changed on the Mac, undone on every exit path: a pass that stops, fails or gets
// Ctrl-C leaves the mic input, mc and the dev stack as they were.

import { step } from "../log";

interface Undo {
  readonly what: string;
  readonly undo: () => Promise<void>;
}

export class Restorer {
  private readonly undos: Undo[] = [];
  private restoring: Promise<string[]> | undefined;

  /** Adds an undo. Undos run newest first. */
  push(what: string, undo: () => Promise<void>): void {
    this.undos.push({ what, undo });
  }

  /**
   * Runs every undo once, each on its own, and gives the ones that failed. A second caller, such
   * as the signal handler beside the pass's own exit, gets the same run.
   */
  restore(): Promise<string[]> {
    this.restoring ??= this.runUndos();
    return this.restoring;
  }

  private async runUndos(): Promise<string[]> {
    const failed: string[] = [];
    for (const { what, undo } of [...this.undos].reverse()) {
      try {
        await undo();
        step(`restored: ${what}`);
      } catch (error) {
        const reason = error instanceof Error ? error.message : String(error);
        failed.push(`${what}: ${reason}`);
        step(`RESTORE FAILED: ${what}: ${reason}`);
      }
    }
    return failed;
  }

  /** Restores, then exits, on Ctrl-C or a kill. */
  restoreOnSignal(): void {
    const exitCodes = { SIGINT: 130, SIGTERM: 143, SIGHUP: 129 } as const;
    for (const [signal, exitCode] of Object.entries(exitCodes)) {
      // `on`, not `once`: a second Ctrl-C must not kill the restore half way.
      process.on(signal, () => {
        step(`${signal}: restoring before exit`);
        void this.restore().finally(() => process.exit(exitCode));
      });
    }
  }
}
