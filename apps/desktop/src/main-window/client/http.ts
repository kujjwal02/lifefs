// The library, people and ask routes through the generated client, with the tray's token and
// fetch. Every call passes the caller's abort signal on.
import { EventSourceParserStream } from "eventsource-parser/stream";
import { lifefsClient, replyOf } from "../../server/transport";
import type { LibraryApi, LibraryClient, SendTurn } from "./api";
import { streamRoutes } from "./http-stream";
import { importedRecordingOf } from "./imported-wire";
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
  "meetings" | "meeting" | "meetingForCall" | "transcript" | "callMedia" | "importedRecording"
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
    callMedia: async ({ callId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { call_id: callId } };
      return callMediaOf(
        await replyOf(client.GET("/calls/{call_id}/media", { params, signal: signal ?? null })),
      );
    },
    importedRecording: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const sent = client.GET("/meetings/{meeting_id}/imported-recording", {
        params: meeting(meetingId),
        signal: signal ?? null,
      });
      return importedRecordingOf(await replyOf(sent));
    },
  };
}

const meetingPath = (meetingId: string) => ({ path: { meeting_id: meetingId } });

/** A delete hides the meeting; a restore within 30 days shows it again. */
function deletionRoutes(): Pick<LibraryApi, "deleteMeeting" | "restoreMeeting"> {
  const meeting = meetingPath;
  return {
    deleteMeeting: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      await replyOf(client.DELETE("/meetings/{meeting_id}", { params, signal: signal ?? null }));
      return null;
    },
    restoreMeeting: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      const sent = client.POST("/meetings/{meeting_id}/restore", {
        params,
        signal: signal ?? null,
      });
      await replyOf(sent);
      return null;
    },
  };
}

/** The typed notes and the owner's own notes. Their views are the screen types as they are. */
function notesRoutes(): Pick<LibraryApi, "meetingNotes" | "ownerNotes" | "saveOwnerNotes"> {
  const meeting = meetingPath;
  return {
    meetingNotes: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      return replyOf(
        client.GET("/meetings/{meeting_id}/notes", { params, signal: signal ?? null }),
      );
    },
    ownerNotes: async ({ meetingId }, signal) => {
      const client = await lifefsClient();
      const params = meeting(meetingId);
      return replyOf(
        client.GET("/meetings/{meeting_id}/owner-notes", { params, signal: signal ?? null }),
      );
    },
    saveOwnerNotes: async ({ meetingId, expectedRevision, markdown }, signal) => {
      const client = await lifefsClient();
      const body = { expected_revision: expectedRevision, markdown };
      const params = meeting(meetingId);
      const sent = client.POST("/meetings/{meeting_id}/owner-notes", {
        params,
        body,
        signal: signal ?? null,
      });
      return replyOf(sent);
    },
  };
}

function noteRoutes(): Pick<LibraryApi, "note" | "exportNote"> {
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

/** Every route the other groups leave, so a new operation fails the typecheck until it is sent. */
type PeopleOperation = Exclude<
  keyof LibraryApi,
  | keyof ReturnType<typeof meetingRoutes>
  | keyof ReturnType<typeof deletionRoutes>
  | keyof ReturnType<typeof noteRoutes>
  | keyof ReturnType<typeof notesRoutes>
  | keyof ReturnType<typeof chatRoutes>
  | keyof ReturnType<typeof streamRoutes>
>;

function peopleRoutes(): Pick<LibraryApi, PeopleOperation> {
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
    assignSpeaker: async ({ meetingId, speaker, personId, voice, namingLine }, signal) => {
      const client = await lifefsClient();
      const params = { path: { id: meetingId, speaker } };
      const remember = voice === "remember" ? "remember" : "do_not_remember";
      const body = {
        person_id: personId,
        remember_voice: remember,
        naming_line: namingLine,
      } as const;
      const path = "/meetings/{id}/speakers/{speaker}/assign";
      await replyOf(client.POST(path, { params, body, signal: signal ?? null }));
      return null;
    },
    markSpeakerUnknown: async ({ meetingId, speaker }, signal) => {
      const client = await lifefsClient();
      const params = { path: { id: meetingId, speaker } };
      const path = "/meetings/{id}/speakers/{speaker}/mark-unknown";
      await replyOf(client.POST(path, { params, signal: signal ?? null }));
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

const sendTurn: SendTurn = async ({ chatId, text }, onEvent, signal) => {
  const client = await lifefsClient();
  const params = { path: { chat_id: chatId } };
  const body = { question: text };
  const stream = await replyOf(
    client.POST("/chats/{chat_id}/turns", { params, body, signal, parseAs: "stream" }),
  );
  if (stream === null) return;
  const reader = stream
    .pipeThrough(new TextDecoderStream())
    // A malformed SSE field ends the turn with an error rather than dropping part of the answer.
    .pipeThrough(new EventSourceParserStream({ onError: "terminate" }))
    .getReader();
  // A bad event ends the loop early. Cancelling closes the response body, as a Stop's abort does,
  // so the connection does not stay open for a turn nobody reads.
  try {
    for (let read = await reader.read(); !read.done; read = await reader.read()) {
      onEvent(chatEventOf(read.value.data));
    }
  } finally {
    await reader.cancel();
  }
};

export function httpLibraryClient(): LibraryClient {
  return {
    api: {
      ...meetingRoutes(),
      ...deletionRoutes(),
      ...noteRoutes(),
      ...notesRoutes(),
      ...peopleRoutes(),
      ...chatRoutes(),
      ...streamRoutes(),
    },
    sendTurn,
  };
}
