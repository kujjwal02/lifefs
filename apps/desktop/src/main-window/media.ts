// URLs of call media on this Mac. The `lifefs-media` protocol (src-tauri `media_protocol.rs`)
// serves a file of a call folder and answers Range requests, so the player can seek.
import { convertFileSrc } from "@tauri-apps/api/core";

export const MEDIA_PROTOCOL = "lifefs-media";

/** The URL of one file in a call folder, for `<video src>` or `<audio src>`. */
export function mediaUrl(callFolder: string, relativePath: string): string {
  return convertFileSrc(`${callFolder}/${relativePath}`, MEDIA_PROTOCOL);
}
