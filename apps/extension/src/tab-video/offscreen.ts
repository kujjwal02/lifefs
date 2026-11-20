// Offscreen document entry: answers the worker's start, stop and status.
import { errorText } from "./encoder-pick";
import { start, status, stop } from "./offscreen-capture";
import { type StartReply, workerToOffscreenSchema } from "./offscreen-messages";

chrome.runtime.onMessage.addListener((raw: unknown, sender, reply: (answer: unknown) => void) => {
  if (sender.id !== chrome.runtime.id) return undefined;
  const parsed = workerToOffscreenSchema.safeParse(raw);
  if (!parsed.success) return undefined;
  const message = parsed.data;
  switch (message.type) {
    case "start":
      start({
        streamId: message.stream_id,
        sessionId: message.session_id,
        meetingCode: message.meeting_code,
        captureId: message.capture_id,
      }).then(
        () => {
          reply({ kind: "started" } satisfies StartReply);
        },
        (error: unknown) => {
          reply({ kind: "refused", error: errorText(error) } satisfies StartReply);
        },
      );
      return true;
    case "stop":
      void stop(message.reason).then(() => {
        reply({ kind: "stopped" });
      });
      return true;
    case "status":
      reply(status());
      return undefined;
  }
});
