// Chrome DevTools Protocol over `--remote-debugging-pipe`: commands on fd 3, replies on fd 4,
// each message ended by a NUL byte. The pipe is the only transport that allows
// Extensions.loadUnpacked, and branded Chrome ignores --load-extension.
import { type ChildProcess, spawn } from "node:child_process";
import { Readable, Writable } from "node:stream";
import type { ProtocolMapping } from "devtools-protocol/types/protocol-mapping";
import { z } from "zod";

type Commands = ProtocolMapping.Commands;
export type Reply<M extends keyof Commands> = Commands[M]["returnType"];

const ANSWER_LIMIT_MS = 15_000;

const envelopeSchema = z.object({
  id: z.number().optional(),
  result: z.unknown().optional(),
  error: z.object({ message: z.string() }).optional(),
});

interface Waiter {
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
}

export class Cdp {
  readonly #process: ChildProcess;
  readonly #toChrome: Writable;
  readonly #waiting = new Map<number, Waiter>();
  #nextId = 1;
  #pending = "";

  constructor(chromePath: string, flags: readonly string[], stderrFd: number) {
    this.#process = spawn(chromePath, ["--remote-debugging-pipe", ...flags], {
      stdio: ["ignore", "ignore", stderrFd, "pipe", "pipe"],
    });
    const [, , , toChrome, fromChrome] = this.#process.stdio;
    if (!(toChrome instanceof Writable) || !(fromChrome instanceof Readable)) {
      throw new Error("Chrome's debugging pipe did not open");
    }
    this.#toChrome = toChrome;
    fromChrome.on("data", (chunk: Buffer) => {
      this.#read(chunk.toString("utf8"));
    });
  }

  /** Sends one command, in a target's session when `sessionId` is given. */
  send<M extends keyof Commands>(
    sessionId: string | undefined,
    method: M,
    ...params: Commands[M]["paramsType"]
  ): Promise<Reply<M>> {
    const id = this.#nextId++;
    const message = { id, method, params: params[0] ?? {}, sessionId };
    this.#toChrome.write(`${JSON.stringify(message)}\0`);
    return new Promise((resolve, reject) => {
      this.#waiting.set(id, {
        resolve: (result) => {
          // The protocol fixes each command's reply shape, and devtools-protocol types it.
          // eslint-disable-next-line @typescript-eslint/consistent-type-assertions -- reply typed by the protocol
          resolve(result as Reply<M>);
        },
        reject,
      });
      setTimeout(() => {
        if (this.#waiting.delete(id)) reject(new Error(`${method} got no answer in 15 s`));
      }, ANSWER_LIMIT_MS);
    });
  }

  close(): void {
    this.#process.kill();
  }

  #read(text: string): void {
    this.#pending += text;
    let end = this.#pending.indexOf("\0");
    while (end >= 0) {
      const envelope = envelopeSchema.parse(JSON.parse(this.#pending.slice(0, end)));
      this.#pending = this.#pending.slice(end + 1);
      end = this.#pending.indexOf("\0");
      if (envelope.id === undefined) continue;
      const waiter = this.#waiting.get(envelope.id);
      this.#waiting.delete(envelope.id);
      if (envelope.error) waiter?.reject(new Error(envelope.error.message));
      else waiter?.resolve(envelope.result);
    }
  }
}
