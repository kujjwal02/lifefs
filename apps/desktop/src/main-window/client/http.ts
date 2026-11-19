// The library, people and ask routes over HTTP, through the same token and fetch as the tray.
import { act, parse, read, request, send } from "../../server/http";
import type { LibraryApi, LibraryClient, SendTurn } from "./api";
import {
  callMedia,
  chat,
  type ChatEvent,
  chatEvent,
  exportedNote,
  meetingDetail,
  meetingPage,
  meetingSpeakers,
  note,
  people,
  person,
  transcriptPage,
} from "./schema";

const segment = encodeURIComponent;

function httpLibraryApi(): LibraryApi {
  return {
    meetings: ({ page, query }, signal) =>
      read(`/meetings?page=${String(page)}&query=${segment(query)}`, meetingPage, signal),
    meeting: ({ meetingId }, signal) => read(`/meetings/${segment(meetingId)}`, meetingDetail, signal),
    meetingForCall: ({ folderName }, signal) =>
      read(`/meetings/by-call-folder/${segment(folderName)}`, meetingDetail, signal),
    transcript: ({ meetingId, afterSeq }, signal) =>
      read(
        `/meetings/${segment(meetingId)}/transcript${afterSeq === null ? "" : `?after_seq=${String(afterSeq)}`}`,
        transcriptPage,
        signal,
      ),
    deleteMeeting: ({ meetingId }) => act("DELETE", `/meetings/${segment(meetingId)}`),
    note: ({ meetingId }, signal) => read(`/meetings/${segment(meetingId)}/note`, note, signal),
    editNote: async ({ meetingId, expectedRevision, oldText, newText }) =>
      parse(
        note,
        await send("POST", `/meetings/${segment(meetingId)}/note/edits`, {
          expected_revision: expectedRevision,
          old_text: oldText,
          new_text: newText,
        }),
      ),
    exportNote: async ({ meetingId }) =>
      parse(exportedNote, await send("POST", `/meetings/${segment(meetingId)}/export`, undefined)),
    callMedia: ({ callId }, signal) => read(`/calls/${segment(callId)}/media`, callMedia, signal),
    people: (_params, signal) => read("/people", people, signal),
    createPerson: async ({ name }) => parse(person, await send("POST", "/people", { name })),
    forgetVoice: ({ personId }) => act("DELETE", `/people/${segment(personId)}/voice`),
    meetingSpeakers: ({ meetingId }, signal) =>
      read(`/meetings/${segment(meetingId)}/speakers`, meetingSpeakers, signal),
    assignSpeaker: ({ meetingId, speaker, personId, voice }) =>
      act("POST", `/meetings/${segment(meetingId)}/speakers/${String(speaker)}/assign`, {
        person_id: personId,
        remember_voice: voice === "remember",
      }),
    mergeSpeakers: ({ meetingId, fromSpeaker, intoSpeaker }) =>
      act("POST", `/meetings/${segment(meetingId)}/speakers/merge`, {
        from: fromSpeaker,
        into: intoSpeaker,
      }),
    createChat: async () => parse(chat, await send("POST", "/chats", undefined)),
    cancelTurn: ({ chatId }) => act("DELETE", `/chats/${segment(chatId)}/turns/current`),
  };
}

/** One `event:` and `data:` block of a server-sent stream, as a chat event. */
function chatEventFrom(block: string): ChatEvent | null {
  let name = "";
  const dataLines: string[] = [];
  for (const line of block.split("\n")) {
    if (line.startsWith("event:")) name = line.slice("event:".length).trim();
    else if (line.startsWith("data:")) dataLines.push(line.slice("data:".length).trimStart());
  }
  if (name === "") return null;
  const fields: unknown = dataLines.length === 0 ? {} : JSON.parse(dataLines.join("\n"));
  const parsed = chatEvent.safeParse({ ...(fields as object), event: name });
  // A keep-alive or an event kind this build does not know is skipped, not fatal.
  return parsed.success ? parsed.data : null;
}

const sendTurn: SendTurn = async ({ chatId, text }, onEvent, signal) => {
  const response = await request("POST", `/chats/${segment(chatId)}/turns`, { text }, signal);
  const reader = response.body?.pipeThrough(new TextDecoderStream()).getReader();
  if (reader === undefined) return;
  let pending = "";
  for (;;) {
    const chunk = await reader.read();
    if (chunk.done) return;
    pending += chunk.value.replaceAll("\r\n", "\n");
    let boundary = pending.indexOf("\n\n");
    while (boundary !== -1) {
      const event = chatEventFrom(pending.slice(0, boundary));
      pending = pending.slice(boundary + 2);
      if (event !== null) onEvent(event);
      boundary = pending.indexOf("\n\n");
    }
  }
};

export function httpLibraryClient(): LibraryClient {
  return { api: httpLibraryApi(), sendTurn };
}
