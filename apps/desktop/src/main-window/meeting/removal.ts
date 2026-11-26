// Which files a purge of a call's media takes off this Mac, from its media state.
import type { CallMedia } from "../client/schema";

/**
 * What a removal of the files on show takes: every file, with a Drive copy kept, or the video
 * alone with no Drive copy while its audio stays (decision 112).
 */
export type Removal = "all_media" | "video_only";

export function removalOf(state: CallMedia["state"]): Removal {
  switch (state) {
    case "video_purge_due":
    case "video_purge_kept":
    case "video_purged":
      return "video_only";
    case "stems":
    case "finalizing":
    case "finalized":
    case "archived":
    case "purge_due":
    case "purge_kept":
    case "purged":
    case "finalize_failed":
      return "all_media";
  }
}
