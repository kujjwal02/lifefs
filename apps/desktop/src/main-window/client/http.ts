// The library, people and ask routes through the generated client, with the tray's token and
// fetch. Every call passes the caller's abort signal on.
import { lifefsClient, replyOf } from "../../server/transport";
import type { LibraryApi, LibraryClient, SendTurn } from "./api";
import {
  callMediaOf,
  chatEventOf,
  exportedNoteOf,
  meetingDetailOf,
  meetingPageOf,
  noteOf,
  personOf,
  speakerOf,
  transcriptPageOf,
} from "./wire";

/** Rows per page of the meetings list and lines per page of a transcript. */
const PAGE_MEETINGS = 50;
const PAGE_LINES = 500;

function meetingRoutes(): Pick<
  LibraryApi,
  "meetings" | "meeting" | "meetingForCall" | "transcript" | "deleteMeeting" | "callMedia"
> {
  const meeting = meetingPath;
  return {
    meetings: async ({ page, query: text }, signal) => {
      const query = { limit: PAGE_MEETINGS, offset: (page - 1) * PAGE_MEETINGS };
      const params = { query: text === "" ? query : { ...query, q: text } };
      const client = await lifefsClient();
      const view = await replyOf(client.GET("/meetings", { params, signal: signal ?? null }));
      return meetingPageOf(view, page, PAGE_MEETINGS);
    },
    meeting: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      return meetingDetailOf(
        await replyOf(client.GET("/meetings/{meeting_id}", { params, signal: signal ?? null })),
      );
    },
    meetingForCall: async ({ folderName }, signal) => {
      const client = await lifefsClient();
      const params = { path: { folder: folderName } };
      const sent = client.GET("/meetings/by-call-folder/{folder}", {
        params,
        signal: signal ?? null,
      });
      return meetingDetailOf(await replyOf(sent));
    },
    transcript: async ({ meetingId, afterSeq }, signal) => {
      const client = await lifefsClient();
      const query = { offset: afterSeq === null ? 0 : afterSeq + 1, limit: PAGE_LINES };
      const params = { ...meeting(meetingId), query };
      const sent = client.GET("/meetings/{meeting_id}/transcript", {
        params,
        signal: signal ?? null,
      });
      return transcriptPageOf(await replyOf(sent));
    },
    deleteMeeting: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      await replyOf(client.DELETE("/meetings/{meeting_id}", { params, signal: signal ?? null }));
      return null;
    },
    callMedia: async ({ callId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { call_id: callId } };
      return callMediaOf(
        await replyOf(client.GET("/calls/{call_id}/media", { params, signal: signal ?? null })),
      );
    },
  };
}

const meetingPath = (meetingId: string) => ({ path: { meeting_id: meetingId } });

function noteRoutes(): Pick<LibraryApi, "note" | "editNote" | "exportNote"> {
  const meeting = meetingPath;
  return {
    note: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      return noteOf(
        await replyOf(
          client.GET("/meetings/{meeting_id}/note", { params, signal: signal ?? null }),
        ),
      );
    },
    editNote: async ({ meetingId, expectedRevision, oldText, newText }, signal) => {
      const client = await lifefsClient();
      const body = { expected_revision: expectedRevision, old_text: oldText, new_text: newText };
      const params = meeting(meetingId);
      const sent = client.POST("/meetings/{meeting_id}/note/edits", {
        params,
        body,
        signal: signal ?? null,
      });
      return noteOf(await replyOf(sent));
    },
    exportNote: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      const sent = client.POST("/meetings/{meeting_id}/export", { params, signal: signal ?? null });
      return exportedNoteOf(await replyOf(sent));
    },
  };
}

function chatRoutes(): Pick<LibraryApi, "createChat" | "cancelTurn"> {
  return {
    createChat: async (_params, signal) => {
      const client = await lifefsClient();
      return { id: (await replyOf(client.POST("/chats", { signal: signal ?? null }))).id };
    },
    cancelTurn: async ({ chatId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { chat_id: chatId } };
      const sent = client.DELETE("/chats/{chat_id}/turns/current", {
        params,
        signal: signal ?? null,
      });
      // 409 means no turn runs now: it ended before the stop arrived.
      if ((await sent).response.status === 409) return "ended";
      await replyOf(sent);
      return "stopping";
    },
  };
}

function peopleRoutes(): Omit<
  LibraryApi,
  | keyof ReturnType<typeof meetingRoutes>
  | keyof ReturnType<typeof noteRoutes>
  | keyof ReturnType<typeof chatRoutes>
> {
  return {
    people: async (_params, signal) => {
      const client = await lifefsClient();
      return (await replyOf(client.GET("/people", { signal: signal ?? null }))).map(personOf);
    },
    createPerson: async ({ name }, signal) => {
      const client = await lifefsClient();
      const body = { display_name: name };
      return personOf(await replyOf(client.POST("/people", { body, signal: signal ?? null })));
    },
    forgetVoice: async ({ personId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { id: personId } };
      await replyOf(client.DELETE("/people/{id}/voice", { params, signal: signal ?? null }));
      return null;
    },
    meetingSpeakers: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { id: meetingId } };
      const sent = client.GET("/meetings/{id}/speakers", { params, signal: signal ?? null });
      return (await replyOf(sent)).map(speakerOf);
    },
    assignSpeaker: async ({ meetingId, speaker, personId, voice }, signal) => {
      const client = await lifefsClient();
      const params = { path: { id: meetingId, speaker } };
      const remember = voice === "remember" ? "remember" : "do_not_remember";
      const body = { person_id: personId, remember_voice: remember } as const;
      const path = "/meetings/{id}/speakers/{speaker}/assign";
      await replyOf(client.POST(path, { params, body, signal: signal ?? null }));
      return null;
    },
    mergeSpeakers: async ({ meetingId, fromSpeaker, intoSpeaker }, signal) => {
      const client = await lifefsClient();
      const params = { path: { id: meetingId } };
      const body = { from: fromSpeaker, into: intoSpeaker };
      await replyOf(
        client.POST("/meetings/{id}/speakers/merge", { params, body, signal: signal ?? null }),
      );
      return null;
    },
  };
}

/** The data lines of one SSE block, joined; `null` for a block with none, such as a comment. */
function blockData(block: string): string | null {
  const dataLines = block
    .split("\n")
    .filter((line) => line.startsWith("data:"))
    .map((line) => line.slice("data:".length).trimStart());
  return dataLines.length === 0 ? null : dataLines.join("\n");
}

/** Reports every complete block in `pending` and returns the text after the last one. */
function drainBlocks(pending: string, onBlock: (block: string) => void): string {
  let rest = pending;
  for (let boundary = rest.indexOf("\n\n"); boundary !== -1; boundary = rest.indexOf("\n\n")) {
    onBlock(rest.slice(0, boundary));
    rest = rest.slice(boundary + 2);
  }
  return rest;
}

const sendTurn: SendTurn = async ({ chatId, text }, onEvent, signal) => {
  const client = await lifefsClient();
  const params = { path: { chat_id: chatId } };
  const body = { question: text };
  const stream = await replyOf(
    client.POST("/chats/{chat_id}/turns", { params, body, signal, parseAs: "stream" }),
  );
  const onBlock = (block: string) => {
    const data = blockData(block);
    const event = data === null ? null : chatEventOf(data);
    if (event !== null) onEvent(event);
  };
  if (stream === null) return;
  const reader = stream.pipeThrough(new TextDecoderStream()).getReader();
  let pending = "";
  for (;;) {
    const chunk = await reader.read();
    if (chunk.done) {
      // The last block may end without a blank line after it.
      if (pending.trim() !== "") onBlock(pending);
      return;
    }
    pending = drainBlocks(pending + chunk.value.replaceAll("\r\n", "\n"), onBlock);
  }
};

export function httpLibraryClient(): LibraryClient {
  return {
    api: { ...meetingRoutes(), ...noteRoutes(), ...peopleRoutes(), ...chatRoutes() },
    sendTurn,
  };
}
