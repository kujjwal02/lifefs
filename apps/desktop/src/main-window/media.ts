// URLs of call media on this Mac. The `lifefs-media` protocol (src-tauri `media_protocol.rs`)
// serves a file of a call folder and answers Range requests, so the player can seek.
import { convertFileSrc, isTauri } from "@tauri-apps/api/core";

const MEDIA_PROTOCOL = "lifefs-media";

/**
 * The URL of one file in a call folder, for `<video src>` or `<audio src>`. `null` in a plain
 * browser, such as a `?scenario=` design review, where no media protocol exists.
 */
export function mediaUrl(callFolder: string, relativePath: string): string | null {
  if (!isTauri()) return null;
  return convertFileSrc(`${callFolder}/${relativePath}`, MEDIA_PROTOCOL);
}
