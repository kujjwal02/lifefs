// The Chrome side of the meet-chrome scenario. It starts headless Chrome with the built
// extension and the kit's native host, serves the fake Meet page for meet.google.com, and acts
// on tabs on command. The kit writes one JSON command per line on
// stdin; the driver answers each with one JSON line on stdout. It prints ids and counts only.
//
// Usage: bun tools/live/chrome/drive.ts <run-dir> <host-launcher> <extension-dist> <chrome>
import { mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { spawnSync } from "bun";
import { z } from "zod";
import { Cdp } from "./cdp";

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

// Playwright's Chromium build hangs on its first page on the VM, so the kit uses Google Chrome.
const cdp = new Cdp(
  chromePath,
  [
    "--headless=new",
    `--user-data-dir=${profileDir}`,
    "--enable-unsafe-extension-debugging",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-gpu",
    "--no-sandbox",
    `--host-resolver-rules=MAP meet.google.com 127.0.0.1:${String(fakeServer.port)}`,
    "--ignore-certificate-errors",
    "--no-proxy-server",
    "about:blank",
  ],
  openSync(join(runDir, "chrome-stderr.log"), "w"),
);

async function until<T>(
  what: string,
  limitMs: number,
  probe: () => Promise<T | undefined>,
): Promise<T> {
  const deadline = Date.now() + limitMs;
  for (;;) {
    const found = await probe();
    if (found !== undefined) return found;
    if (Date.now() > deadline) throw new Error(`waited ${String(limitMs)} ms for ${what}`);
    await Bun.sleep(250);
  }
}

await cdp.send(undefined, "Security.setIgnoreCertificateErrors", { ignore: true });
const loaded = await cdp.send(undefined, "Extensions.loadUnpacked", { path: extensionDist });
if (loaded.id !== EXTENSION_ID) throw new Error(`the extension loaded as ${loaded.id}`);

/** Runs `expression` in a target and returns its value, which the caller's schema reads. */
async function evaluate(
  sessionId: string,
  expression: string,
  isPromise = false,
): Promise<unknown> {
  const answer = await cdp.send(sessionId, "Runtime.evaluate", {
    expression,
    awaitPromise: isPromise,
    returnByValue: true,
  });
  if (answer.exceptionDetails) throw new Error("evaluate threw");
  return answer.result.value;
}

const bookSchema = z.object({
  sessions: z.array(z.object({ session_id: z.string(), last_seq: z.number(), phase: z.string() })),
  queued: z.record(z.string(), z.number()),
});
type Book = z.infer<typeof bookSchema>;
const tabSessionSchema = z.object({ session_id: z.string(), meeting_code: z.string() });
const commandSchema = z.discriminatedUnion("command", [
  z.object({ command: z.literal("open"), tab: z.string(), code: z.string() }),
  z.object({ command: z.enum(["session", "leave", "reload", "crash", "close"]), tab: z.string() }),
  z.object({ command: z.enum(["book", "quit"]) }),
]);

/** Tab name to its target and CDP session. */
const tabs = new Map<string, { targetId: string; sessionId: string }>();

async function open(tab: string, code: string) {
  // A worker that has not started yet holds no sessions.
  const noBook: Book = { sessions: [], queued: {} };
  const known = new Set((await book().catch(() => noBook)).sessions.map((s) => s.session_id));
  const { targetId } = await cdp.send(undefined, "Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp.send(undefined, "Target.attachToTarget", {
    targetId,
    flatten: true,
  });
  tabs.set(tab, { targetId, sessionId });
  // Page.navigate answers only once the page loads, and the fake page never stops loading
  // while the extension holds it. An evaluate in a tab that has not committed the Meet document
  // can hang for good, so the join is read from the worker: the tab opened a new session.
  void cdp
    .send(sessionId, "Page.navigate", { url: `https://meet.google.com/${code}` })
    .catch(() => undefined);
  await until("the tab to open a session in the worker", CALL_LIMIT_MS, async () => {
    const sessions = (await book().catch(() => noBook)).sessions;
    return sessions.some((session) => !known.has(session.session_id)) ? true : undefined;
  });
  return { target: targetId.slice(0, 8) };
}

function tabOf(tab: string) {
  const found = tabs.get(tab);
  if (!found) throw new Error(`no tab ${tab}`);
  return found;
}

async function worker(): Promise<string> {
  const { targetInfos } = await cdp.send(undefined, "Target.getTargets");
  const target = targetInfos.find(
    (info) =>
      info.type === "service_worker" && info.url.startsWith(`chrome-extension://${EXTENSION_ID}/`),
  );
  if (!target) throw new Error("the extension's service worker is not running");
  const { sessionId } = await cdp.send(undefined, "Target.attachToTarget", {
    targetId: target.targetId,
    flatten: true,
  });
  return sessionId;
}

/** The worker's book: per session, its last seq and phase, and how many lines wait for an ack. */
async function book(): Promise<Book> {
  const value = await evaluate(
    await worker(),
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
  return bookSchema.parse(value);
}

async function tabSession(tab: string) {
  return until("the tab's session", CALL_LIMIT_MS, async () => {
    const stored = await Promise.race([
      evaluate(tabOf(tab).sessionId, `sessionStorage.getItem("lifefs-meet-session")`).catch(
        () => null,
      ),
      Bun.sleep(2_000).then(() => null),
    ]);
    if (typeof stored !== "string") return undefined;
    return tabSessionSchema.parse(JSON.parse(stored));
  });
}

async function run(line: string): Promise<unknown> {
  const command = commandSchema.parse(JSON.parse(line));
  switch (command.command) {
    case "open":
      return open(command.tab, command.code);
    case "session":
      return tabSession(command.tab);
    case "leave":
      return evaluate(
        tabOf(command.tab).sessionId,
        `document.getElementById("leave").click(), "pressed"`,
      );
    case "reload":
      return cdp.send(tabOf(command.tab).sessionId, "Page.reload");
    case "crash":
      return cdp.send(tabOf(command.tab).sessionId, "Page.crash").catch(() => "crashed");
    case "close":
      await cdp.send(undefined, "Target.closeTarget", { targetId: tabOf(command.tab).targetId });
      tabs.delete(command.tab);
      return "closed";
    case "book":
      return book();
    case "quit":
      cdp.close();
      return "quit";
  }
}

// Bun's `console` line reader blocks the event loop on a pipe, so CDP replies would wait.
for await (const line of createInterface({ input: process.stdin })) {
  if (line.trim() === "") continue;
  try {
    const answer = await run(line);
    console.log(JSON.stringify({ ok: true, answer: answer ?? null }));
    if (answer === "quit") break;
  } catch (error) {
    console.log(JSON.stringify({ ok: false, error: String(error) }));
  }
}
process.exit(0);
