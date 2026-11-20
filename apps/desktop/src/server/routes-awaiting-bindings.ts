import type { components } from "@lifefs/api-client";

/**
 * Routes merged on the server whose `openapi.json` is not regenerated yet, typed from their
 * handlers. Integration regenerates the bindings, then deletes this module and its use in
 * `transport.ts`.
 */
/** The refusals every route declares, as the generated routes type them. */
interface Refusal {
  headers: Record<string, unknown>;
  content: { "application/json": components["schemas"]["ApiError"] };
}

export interface RoutesAwaitingBindings {
  /** B9's `mark_meeting_speaker_unknown` in `crates/server/src/routes/speakers.rs`. */
  "/meetings/{id}/speakers/{speaker}/mark-unknown": {
    parameters: { query?: never; header?: never; path?: never; cookie?: never };
    get?: never;
    put?: never;
    post: {
      parameters: {
        query?: never;
        header?: never;
        path: { id: string; speaker: number };
        cookie?: never;
      };
      requestBody?: never;
      responses: {
        200: {
          headers: Record<string, unknown>;
          content: { "application/json": components["schemas"]["SpeakerView"][] };
        };
        401: Refusal;
        403: Refusal;
        404: Refusal;
        422: Refusal;
        503: Refusal;
      };
    };
    delete?: never;
    options?: never;
    head?: never;
    patch?: never;
    trace?: never;
  };
}
