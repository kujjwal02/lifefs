// The typed client for the lifefs server. `src/gen/schema.d.ts` is generated from the
// repository's `openapi.json` by `bun run generate`; never edit it by hand.
import createClient from "openapi-fetch";
import type { components, paths } from "./gen/schema";

export type { components, paths };

type Schemas = components["schemas"];
export type ApiError = Schemas["ApiError"];
export type ErrorCode = Schemas["ErrorCode"];
export type Health = Schemas["Health"];
export type ObservationUpload = Schemas["ObservationUpload"];
export type ObservationReceipt = Schemas["ObservationReceipt"];
export type SearchResults = Schemas["SearchResults"];
export type SearchHit = Schemas["SearchHitView"];

export type LifefsClient = ReturnType<typeof createClient<paths>>;

/** A client that sends `token` (`lfs_...`) as the bearer on every request. */
export function createLifefsClient(baseUrl: string, token: string): LifefsClient {
  return createClient<paths>({ baseUrl, headers: { Authorization: `Bearer ${token}` } });
}
