// A browser-level DevTools connection to a patchrome profile's Chrome. `patchrome cdp` talks to a
// tab, and what it sets lasts only for that one command; some calls are browser-level
// (`Extensions.loadUnpacked`), and some must last the whole run (`Browser.grantPermissions`).
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { z } from "zod";

export const chromeUserDataDir = (profile: string): string =>
  join(homedir(), ".cache/patchrome", profile, "chrome-profile");

const devtoolsReply = z.object({
  id: z.number().optional(),
  result: z.unknown().optional(),
  error: z.object({ message: z.string() }).optional(),
});
type DevToolsReply = z.infer<typeof devtoolsReply>;

const noReply = z.object({});

export class BrowserDevTools {
  private nextId = 1;
  private readonly waiting = new Map<number, (reply: DevToolsReply) => void>();

  private constructor(private readonly socket: WebSocket) {
    socket.onmessage = (event) => {
      const reply = devtoolsReply.parse(JSON.parse(String(event.data)));
      if (reply.id !== undefined) this.waiting.get(reply.id)?.(reply);
    };
  }

  // The profile's Chrome must be running: any patchrome command on the profile starts it.
  static async connect(profile: string): Promise<BrowserDevTools> {
    const [port, path] = readFileSync(
      join(chromeUserDataDir(profile), "DevToolsActivePort"),
      "utf8",
    )
      .trim()
      .split("\n");
    const socket = new WebSocket(`ws://127.0.0.1:${port ?? ""}${path ?? ""}`);
    await new Promise<void>((done, fail) => {
      socket.onopen = () => {
        done();
      };
      socket.onerror = () => {
        fail(new Error(`the ${profile} Chrome's DevTools endpoint refused the socket`));
      };
    });
    return new BrowserDevTools(socket);
  }

  // `sessionId` sends to a target attached with `Target.attachToTarget` and `flatten: true`.
  async send<Reply extends z.ZodType>(
    method: string,
    replyShape: Reply,
    params: object = {},
    sessionId?: string,
  ): Promise<z.infer<Reply>> {
    const id = this.nextId++;
    const reply = await new Promise<DevToolsReply>((done) => {
      this.waiting.set(id, done);
      this.socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
    this.waiting.delete(id);
    if (reply.error) throw new Error(`${method}: ${reply.error.message}`);
    return replyShape.parse(reply.result);
  }

  async grantMedia(origin: string): Promise<void> {
    await this.send("Browser.grantPermissions", noReply, {
      origin,
      permissions: ["audioCapture", "videoCapture"],
    });
  }

  close(): void {
    this.socket.close();
  }
}

// An extension loaded with `Extensions.loadUnpacked` lasts only until Chrome restarts, and the
// patchrome daemon restarts Chrome on a new release or a `login`. So every run loads it again.
// An unpacked extension's id comes from its folder path, so it is the same on every load.
export async function loadExtension(
  devtools: BrowserDevTools,
  extensionDir: string,
): Promise<string> {
  const loaded = await devtools.send("Extensions.loadUnpacked", z.object({ id: z.string() }), {
    path: extensionDir,
  });
  return loaded.id;
}

const targetList = z.object({
  targetInfos: z.array(z.object({ targetId: z.string(), type: z.string(), url: z.string() })),
});

const evaluation = z.object({
  result: z.object({ value: z.unknown().optional() }),
  exceptionDetails: z
    .object({
      text: z.string(),
      exception: z.object({ description: z.string().optional() }).optional(),
    })
    .optional(),
});

// One tab, attached over a browser-level connection. What it sets lasts while the connection is
// open, unlike `patchrome cdp`, whose session ends with its command.
export class TabDevTools {
  private constructor(
    private readonly devtools: BrowserDevTools,
    private readonly sessionId: string,
  ) {}

  // Attaches to the tab at `markerUrl`, a URL no other tab has.
  static async attach(devtools: BrowserDevTools, markerUrl: string): Promise<TabDevTools> {
    const target = await TabDevTools.attachFirst(devtools, "page", markerUrl);
    if (!target) throw new Error(`no tab is at ${markerUrl}`);
    return target;
  }

  // Attaches to the first target of `type` whose URL starts with `urlPrefix`, if one is open:
  // an extension's worker, or its toolbar popup, which has no tab for patchrome to reach.
  static async attachFirst(
    devtools: BrowserDevTools,
    type: "page" | "service_worker",
    urlPrefix: string,
    ignoredTargetIds: readonly string[] = [],
  ): Promise<TabDevTools | undefined> {
    const matches = (await TabDevTools.targetIds(devtools, type, urlPrefix)).filter(
      (targetId) => !ignoredTargetIds.includes(targetId),
    );
    // Two matches, such as two tabs on one Meet call, would make the pick arbitrary.
    if (matches.length > 1) {
      throw new Error(`${String(matches.length)} ${type} targets start with ${urlPrefix}`);
    }
    const [targetId] = matches;
    if (targetId === undefined) return undefined;
    const { sessionId } = await devtools.send(
      "Target.attachToTarget",
      z.object({ sessionId: z.string() }),
      { targetId, flatten: true },
    );
    if (type === "page") await devtools.send("Page.enable", noReply, {}, sessionId);
    return new TabDevTools(devtools, sessionId);
  }

  // The ids of the open targets of `type` whose URL starts with `urlPrefix`.
  static async targetIds(
    devtools: BrowserDevTools,
    type: "page" | "service_worker",
    urlPrefix: string,
  ): Promise<string[]> {
    const { targetInfos } = await devtools.send("Target.getTargets", targetList);
    return targetInfos
      .filter((target) => target.type === type && target.url.startsWith(urlPrefix))
      .map((target) => target.targetId);
  }

  // Ends this session. An attached session keeps an extension worker alive, which would hide
  // the worker restarts a real browser makes.
  async detach(): Promise<void> {
    await this.devtools.send("Target.detachFromTarget", noReply, { sessionId: this.sessionId });
  }

  // Runs `source` before any page script on every page the tab loads.
  async addInitScript(source: string): Promise<void> {
    await this.devtools.send(
      "Page.addScriptToEvaluateOnNewDocument",
      z.object({ identifier: z.string() }),
      { source },
      this.sessionId,
    );
  }

  // Raises the tab and its window. A toolbar popup over a window in the background closes at
  // once, and Patchrome's Chrome is not the focused app.
  async bringToFront(): Promise<void> {
    await this.devtools.send("Page.bringToFront", noReply, {}, this.sessionId);
  }

  // Types `text` into the focused field as one input event, as an IME commit does.
  async insertText(text: string): Promise<void> {
    await this.devtools.send("Input.insertText", noReply, { text }, this.sessionId);
  }

  // Presses and releases Enter as trusted key events.
  async pressEnter(): Promise<void> {
    const key = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 };
    await this.devtools.send(
      "Input.dispatchKeyEvent",
      noReply,
      { type: "keyDown", text: "\r", ...key },
      this.sessionId,
    );
    await this.devtools.send(
      "Input.dispatchKeyEvent",
      noReply,
      { type: "keyUp", ...key },
      this.sessionId,
    );
  }

  // Evaluates `expression` in the page as a user gesture: `patchrome eval` gives none.
  async evaluateAsGesture(expression: string): Promise<unknown> {
    const reply = await this.devtools.send(
      "Runtime.evaluate",
      evaluation,
      { expression, userGesture: true, awaitPromise: true, returnByValue: true },
      this.sessionId,
    );
    if (reply.exceptionDetails) {
      const details = reply.exceptionDetails;
      throw new Error(`${expression}: ${details.exception?.description ?? details.text}`);
    }
    return reply.result.value;
  }
}
