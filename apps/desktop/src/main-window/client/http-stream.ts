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

export function streamRoutes(): Pick<LibraryApi, "streamTicket" | "renewStreamTicket"> {
  return {
    streamTicket: async (target, signal) => {
      const client = await lifefsClient();
      const sent = client.POST("/meetings/{meeting_id}/media/{file}/ticket", {
        params: mediaFilePath(target),
        signal: signal ?? null,
      });
      const reply = await replyOf(sent);
      const { base_url: baseUrl } = await commands.serverConnection();
      return streamTicketOf(reply, baseUrl);
    },
    renewStreamTicket: async ({ ticket, ...target }, signal) => {
      const client = await lifefsClient();
      const sent = client.POST("/meetings/{meeting_id}/media/{file}/ticket/renewal", {
        params: mediaFilePath(target),
        body: { ticket },
        signal: signal ?? null,
      });
      // 404: the ticket expired or the server restarted, so the caller asks a new one.
      if ((await sent).response.status === 404) return { kind: "gone" };
      return { kind: "renewed", expiresAt: (await replyOf(sent)).expires_at };
    },
  };
}
