// The Drive stream ticket routes. The `<video>` element fetches the stream itself, so the ticket
// in its URL stands for the device token.
import { commands } from "../../gen/bindings";
import { lifefsClient, replyOf } from "../../server/transport";
import type { LibraryApi } from "./api";
import type { StreamTarget } from "./schema";
import { streamTicketOf } from "./wire";

// openapi-fetch encodes each path parameter, so the relative path goes in raw.
const mediaFilePath = ({ meetingId, relativePath }: StreamTarget) => ({
  path: { meeting_id: meetingId, file: relativePath },
});

/** The hosts the main window's CSP `media-src` names. An IPv6 literal is no CSP host source. */
const MEDIA_HOSTS: ReadonlySet<string> = new Set(["127.0.0.1", "localhost"]);

/** Whether a `<video>` in this window may load from the server: loopback over plain http. */
function isMediaReachable(baseUrl: string): boolean {
  if (!URL.canParse(baseUrl)) return false;
  const server = new URL(baseUrl);
  return server.protocol === "http:" && MEDIA_HOSTS.has(server.hostname);
}

export function streamRoutes(): Pick<LibraryApi, "streamTicket" | "renewStreamTicket"> {
  return {
    streamTicket: async (target, signal) => {
      const { base_url: baseUrl } = await commands.serverConnection();
      // A ticket costs a Drive read, and the CSP would block its stream anyway.
      if (!isMediaReachable(baseUrl)) return { kind: "unavailable", failure: "remote_server" };
      const client = await lifefsClient();
      const sent = client.POST("/meetings/{meeting_id}/media/{file}/ticket", {
        params: mediaFilePath(target),
        signal: signal ?? null,
      });
      return streamTicketOf(await replyOf(sent), baseUrl);
    },
    renewStreamTicket: async ({ ticket, ...target }, signal) => {
      const client = await lifefsClient();
      const sent = client.POST("/meetings/{meeting_id}/media/{file}/ticket/renewal", {
        params: mediaFilePath(target),
        body: { ticket },
        signal: signal ?? null,
      });
      // 404: the ticket expired, the server restarted or the meeting is gone, so the caller asks
      // a new one. Any other failure throws, and the caller reports it.
      if ((await sent).response.status === 404) return { kind: "gone" };
      return { kind: "renewed", expiresAt: (await replyOf(sent)).expires_at };
    },
  };
}
