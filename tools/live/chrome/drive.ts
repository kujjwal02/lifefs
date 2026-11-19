// The Chrome side of the meet-chrome scenario. It starts headless Chrome with the built
// extension and the kit's native host, serves the fake Meet page for meet.google.com, and acts
// on tabs on command. The kit writes one JSON command per line on
// stdin; the driver answers each with one JSON line on stdout. It prints ids and counts only.
//
// Usage: bun tools/live/chrome/drive.ts <run-dir> <host-launcher> <extension-dist> <chrome>
import { mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { spawn as nodeSpawn } from "node:child_process";
import type { Readable, Writable } from "node:stream";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { spawnSync } from "bun";

const EXTENSION_ID = "cgificjpdmkmkalgdmikmpfncgmgcflm";
const HOST_NAME = "app.lifefs.host";
const CALL_LIMIT_MS = 30_000;

const [runDir, hostLauncher, extensionDist, chromePath] = process.argv.slice(2);
if (!runDir || !hostLauncher || !extensionDist || !chromePath) {
  throw new Error("usage: drive.ts <run-dir> <host-launcher> <extension-dist> <chrome>");
}
const fakePage = readFileSync(join(import.meta.dir, "fake-meet.html"));

// Chrome reads per-profile native host manifests from <user-data-dir>/NativeMessagingHosts.
const profileDir = join(runDir, "chrome-profile");
mkdirSync(join(profileDir, "NativeMessagingHosts"), { recursive: true });
writeFileSync(
  join(profileDir, "NativeMessagingHosts", `${HOST_NAME}.json`),
  JSON.stringify({
    name: HOST_NAME,
    description: "lifefs live kit host",
    path: hostLauncher,
    type: "stdio",
    allowed_origins: [`chrome-extension://${EXTENSION_ID}/`],
  }),
);

// The fake page is served over HTTPS on a local port, and Chrome resolves meet.google.com to it.
// CDP Fetch interception paused navigations without sending requestPaused on this build.
const certFile = join(runDir, "fake-meet-cert.pem");
const keyFile = join(runDir, "fake-meet-key.pem");
const minted = spawnSync(
  [
    "openssl",
    "req",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-days",
    "1",
    "-subj",
    "/CN=meet.google.com",
    "-keyout",
    keyFile,
    "-out",
    certFile,
  ],
  { stdout: "ignore", stderr: "ignore" },
);
if (!minted.success) throw new Error("openssl could not make the fake page certificate");
const fakeServer = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  tls: { cert: Bun.file(certFile), key: Bun.file(keyFile) },
  fetch: () => new Response(fakePage, { headers: { "Content-Type": "text/html; charset=utf-8" } }),
});

// Branded Chrome ignores --load-extension, so the extension goes in through CDP
// Extensions.loadUnpacked, which needs the pipe transport: commands on fd 3, replies on fd 4,
// each message ended by a NUL byte. Playwright's Chromium build hangs on its first page here.
const chrome = nodeSpawn(
  chromePath,
  [
    "--headless=new",
    `--user-data-dir=${profileDir}`,
    "--remote-debugging-pipe",
    "--enable-unsafe-extension-debugging",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-gpu",
    "--no-sandbox",
    `--host-resolver-rules=MAP meet.google.com 127.0.0.1:${fakeServer.port}`,
    "--ignore-certificate-errors",
    "--no-proxy-server",
    "about:blank",
  ],
  { stdio: ["ignore", "ignore", openSync(join(runDir, "chrome-stderr.log"), "w"), "pipe", "pipe"] },
);
const toChrome = chrome.stdio[3] as Writable;
const fromChrome = chrome.stdio[4] as Readable;

async function until<T>(
  what: string,
  limitMs: number,
  probe: () => Promise<T | undefined>,
): Promise<T> {
  const deadline = Date.now() + limitMs;
  for (;;) {
    const found = await probe();
    if (found !== undefined) return found;
    if (Date.now() > deadline) throw new Error(`waited ${limitMs} ms for ${what}`);
    await Bun.sleep(250);
  }
}

type Message = {
  id?: number;
  method?: string;
  params?: any;
  result?: any;
  error?: any;
  sessionId?: string;
};
let nextId = 1;
const waiting = new Map<
  number,
  { resolve: (value: any) => void; reject: (error: Error) => void }
>();
let pending = "";
/** Per CDP session, the waiter for its page's DOMContentLoaded. */
const domReady = new Map<string, () => void>();
fromChrome.on("data", (chunk: Buffer) => {
  pending += chunk.toString("utf8");
  let end = pending.indexOf("\0");
  while (end >= 0) {
    const message: Message = JSON.parse(pending.slice(0, end));
    pending = pending.slice(end + 1);
    end = pending.indexOf("\0");
    if (message.method === "Page.domContentEventFired" && message.sessionId) {
      domReady.get(message.sessionId)?.();
      continue;
    }
    if (message.id === undefined) continue;
    const waiter = waiting.get(message.id);
    waiting.delete(message.id);
    if (message.error) waiter?.reject(new Error(`${message.error.message}`));
    else waiter?.resolve(message.result);
  }
});

function send(method: string, params: object = {}, sessionId?: string): Promise<any> {
  const id = nextId++;
  toChrome.write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
  return new Promise((resolve, reject) => {
    waiting.set(id, { resolve, reject });
    setTimeout(() => {
      if (waiting.delete(id)) reject(new Error(`${method} got no answer in 15 s`));
    }, 15_000);
  });
}

await send("Security.setIgnoreCertificateErrors", { ignore: true });
const loaded = await send("Extensions.loadUnpacked", { path: extensionDist });
if (loaded.id !== EXTENSION_ID) throw new Error(`the extension loaded as ${loaded.id}`);

async function evaluate(sessionId: string, expression: string, isPromise = false): Promise<any> {
  const answer = await send(
    "Runtime.evaluate",
    { expression, awaitPromise: isPromise, returnByValue: true },
    sessionId,
  );
  if (answer.exceptionDetails) throw new Error("evaluate threw");
  return answer.result.value;
}

/** Tab name to its target and CDP session. */
const tabs = new Map<string, { targetId: string; sessionId: string }>();

async function open(tab: string, code: string) {
  // A worker that has not started yet holds no sessions.
  const known = new Set(
    (await book().catch(() => ({ sessions: [] }))).sessions.map(
      (session: { session_id: string }) => session.session_id,
    ),
  );
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  tabs.set(tab, { targetId, sessionId });
  // Page.navigate answers only once the page loads, and the fake page never stops loading
  // while the extension holds it. An evaluate sent before the Meet document commits waits on
  // the blank one and holds the session's later evaluates, so polling starts after 3 s.
  void send("Page.navigate", { url: `https://meet.google.com/${code}` }, sessionId).catch(
    () => undefined,
  );
  await Bun.sleep(3_000);
  // An evaluate in a tab that has not committed the Meet document can hang for good, so the
  // join is read from the worker: the tab's content script has opened a new session.
  await until("the tab to open a session in the worker", CALL_LIMIT_MS, async () => {
    const sessions: { session_id: string }[] = (await book().catch(() => ({ sessions: [] })))
      .sessions;
    const fresh = sessions.find((session) => !known.has(session.session_id));
    return fresh ? true : undefined;
  });
  return { target: targetId.slice(0, 8) };
}

function tabOf(tab: string) {
  const found = tabs.get(tab);
  if (!found) throw new Error(`no tab ${tab}`);
  return found;
}

async function worker(): Promise<string> {
  const { targetInfos } = await send("Target.getTargets");
  const target = targetInfos.find(
    (info: any) =>
      info.type === "service_worker" && info.url.startsWith(`chrome-extension://${EXTENSION_ID}/`),
  );
  if (!target) throw new Error("the extension's service worker is not running");
  const { sessionId } = await send("Target.attachToTarget", {
    targetId: target.targetId,
    flatten: true,
  });
  return sessionId;
}

/** The worker's book: per session, its last seq, state and how many lines still wait for an ack. */
async function book() {
  const sessionId = await worker();
  return evaluate(
    sessionId,
    `chrome.storage.local.get(null).then((all) => {
       const queued = {};
       for (const key of Object.keys(all)) {
         const match = /^q:(.+):(\\d+)$/.exec(key);
         if (match) queued[match[1]] = (queued[match[1]] ?? 0) + 1;
       }
       const raw = all.sessions ?? {};
       const sessions = Object.entries(raw.sessions ?? raw).map(([id, s]) => ({
         session_id: id, last_seq: s.lastSeq, phase: s.phase,
       }));
       return { sessions, queued };
     })`,
    true,
  );
}

async function tabSession(tab: string) {
  return until("the tab's session", CALL_LIMIT_MS, async () => {
    const answer = await Promise.race([
      send(
        "Runtime.evaluate",
        { expression: `sessionStorage.getItem("lifefs-meet-session")`, returnByValue: true },
        tabOf(tab).sessionId,
      ).catch(() => null),
      Bun.sleep(2_000).then(() => null),
    ]);
    const stored = answer?.result?.value;
    if (typeof stored !== "string") return undefined;
    const parsed = JSON.parse(stored);
    return { session_id: parsed.session_id as string, meeting_code: parsed.meeting_code as string };
  });
}

const commands: Record<string, (args: any) => Promise<unknown>> = {
  open: ({ tab, code }) => open(tab, code),
  session: ({ tab }) => tabSession(tab),
  leave: ({ tab }) =>
    evaluate(tabOf(tab).sessionId, `document.getElementById("leave").click(), "pressed"`),
  reload: ({ tab }) => send("Page.reload", {}, tabOf(tab).sessionId),
  crash: ({ tab }) => send("Page.crash", {}, tabOf(tab).sessionId).catch(() => "crashed"),
  close: async ({ tab }) => {
    await send("Target.closeTarget", { targetId: tabOf(tab).targetId });
    tabs.delete(tab);
    return "closed";
  },
  book: () => book(),
  quit: async () => {
    chrome.kill();
    return "quit";
  },
};

// Bun's `console` line reader blocks the event loop on a pipe, so CDP events would wait.
for await (const line of createInterface({ input: process.stdin })) {
  if (line.trim() === "") continue;
  const { command, ...args } = JSON.parse(line);
  const run = commands[command];
  try {
    if (!run) throw new Error(`unknown command ${command}`);
    const answer = await run(args);
    console.log(JSON.stringify({ ok: true, answer: answer ?? null }));
  } catch (error) {
    console.log(JSON.stringify({ ok: false, error: String(error) }));
  }
  if (command === "quit") break;
}
process.exit(0);
