import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { SCRIPT_PARTS } from "./script";

const SPEECH_VOICE = "Samantha";
const SAMPLE_RATE_HZ = 16000;

async function runTool(command: string, args: readonly string[]): Promise<void> {
  const child = Bun.spawn([command, ...args], { stdout: "ignore", stderr: "pipe" });
  const exitCode = await child.exited;
  if (exitCode !== 0) {
    throw new Error(
      `${command} failed (exit ${exitCode.toString()}): ${await new Response(child.stderr).text()}`,
    );
  }
}

// One WAV per script part, made with macOS `say` so Meet hears real speech, not a tone.
export async function renderSpeechParts(folder: string): Promise<string[]> {
  await mkdir(folder, { recursive: true });
  const wavPaths: string[] = [];
  for (const [index, sentences] of SCRIPT_PARTS.entries()) {
    const aiffPath = join(folder, `part-${index.toString()}.aiff`);
    const wavPath = join(folder, `part-${index.toString()}.wav`);
    await runTool("say", ["-v", SPEECH_VOICE, "-o", aiffPath, sentences.join(" ")]);
    await runTool("afconvert", [
      "-f",
      "WAVE",
      "-d",
      `LEI16@${String(SAMPLE_RATE_HZ)}`,
      aiffPath,
      wavPath,
    ]);
    wavPaths.push(wavPath);
  }
  return wavPaths;
}

export async function fakeMicScript(wavPaths: readonly string[]): Promise<string> {
  const template = await Bun.file(new URL("./browser/fake-mic.js", import.meta.url)).text();
  const encoded = await Promise.all(
    wavPaths.map(async (path) =>
      Buffer.from(await Bun.file(path).arrayBuffer()).toString("base64"),
    ),
  );
  // The name also stands in the file's `global` comment, so only the assignment is filled.
  const slot = "const parts = __SPEECH_PARTS__;";
  if (!template.includes(slot)) throw new Error(`fake-mic.js lost its "${slot}" line`);
  return template.replace(slot, `const parts = ${JSON.stringify(encoded)};`);
}
