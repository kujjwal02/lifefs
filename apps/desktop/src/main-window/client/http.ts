// The library, people and ask routes over HTTP, through the same token and fetch as the tray.
import { z } from "zod";
import { act, parse, read, request, send } from "../../server/http";
import type { LibraryApi, LibraryClient, SendTurn } from "./api";
import { chat, type ChatEvent, chatEvent } from "./schema";
import {
  callMediaOf,
  callMediaView,
  exportedNoteOf,
  exportView,
  meetingDetailOf,
  meetingDetailView,
  meetingListView,
  meetingPageOf,
  noteOf,
  noteView,
  peopleView,
  personOf,
  personView,
  speakersOf,
  speakersView,
  transcriptPageOf,
  transcriptPageView,
} from "./wire";

const segment = encodeURIComponent;

/** Rows per page of the meetings list and lines per page of a transcript. */
const PAGE_MEETINGS = 50;
const PAGE_LINES = 500;

function httpLibraryApi(): LibraryApi {
  const meetingPath = (meetingId: string) => `/meetings/${segment(meetingId)}`;
  return {
    meetings: async ({ page, query }, signal) => {
      const offset = (page - 1) * PAGE_MEETINGS;
      const search = query === "" ? "" : `&q=${segment(query)}`;
      const path = `/meetings?limit=${String(PAGE_MEETINGS)}&offset=${String(offset)}${search}`;
      return meetingPageOf(await read(path, meetingListView, signal), page, PAGE_MEETINGS);
    },
    meeting: async ({ meetingId }, signal) =>
      meetingDetailOf(await read(meetingPath(meetingId), meetingDetailView, signal)),
    meetingForCall: async ({ folderName }, signal) =>
      meetingDetailOf(
        await read(`/meetings/by-call-folder/${segment(folderName)}`, meetingDetailView, signal),
      ),
    transcript: async ({ meetingId, afterSeq }, signal) => {
      const offset = afterSeq === null ? 0 : afterSeq + 1;
      const path = `${meetingPath(meetingId)}/transcript?offset=${String(offset)}&limit=${String(PAGE_LINES)}`;
      return transcriptPageOf(await read(path, transcriptPageView, signal));
    },
    deleteMeeting: ({ meetingId }) => act("DELETE", meetingPath(meetingId)),
    note: async ({ meetingId }, signal) =>
      noteOf(await read(`${meetingPath(meetingId)}/note`, noteView, signal)),
    editNote: async ({ meetingId, expectedRevision, oldText, newText }) =>
      noteOf(
        parse(
          noteView,
          await send("POST", `${meetingPath(meetingId)}/note/edits`, {
            expected_revision: expectedRevision,
            old_text: oldText,
            new_text: newText,
          }),
        ),
      ),
    exportNote: async ({ meetingId }) =>
      exportedNoteOf(
        parse(exportView, await send("POST", `${meetingPath(meetingId)}/export`, undefined)),
      ),
    callMedia: async ({ callId }, signal) =>
      callMediaOf(await read(`/calls/${segment(callId)}/media`, callMediaView, signal)),
    people: async (_params, signal) => (await read("/people", peopleView, signal)).map(personOf),
    createPerson: async ({ name }) =>
      personOf(parse(personView, await send("POST", "/people", { display_name: name }))),
    forgetVoice: ({ personId }) => act("DELETE", `/people/${segment(personId)}/voice`),
    meetingSpeakers: async ({ meetingId }, signal) =>
      speakersOf(await read(`${meetingPath(meetingId)}/speakers`, speakersView, signal)),
    assignSpeaker: ({ meetingId, speaker, personId, voice }) =>
      act("POST", `${meetingPath(meetingId)}/speakers/${String(speaker)}/assign`, {
        person_id: personId,
        remember_voice: voice === "remember" ? "remember" : "do_not_remember",
      }),
    mergeSpeakers: ({ meetingId, fromSpeaker, intoSpeaker }) =>
      act("POST", `${meetingPath(meetingId)}/speakers/merge`, {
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
  const named = z.record(z.string(), z.unknown()).safeParse(fields);
  if (!named.success) return null;
  const parsed = chatEvent.safeParse({ ...named.data, event: name });
  // A keep-alive or an event kind this build does not know is skipped, not fatal.
  return parsed.success ? parsed.data : null;
}

const sendTurn: SendTurn = async ({ chatId, text }, onEvent, signal) => {
  const response = await request(
    "POST",
    `/chats/${segment(chatId)}/turns`,
    { question: text },
    signal,
  );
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
