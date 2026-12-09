// The buttons that open an imported recording's Drive copies in the browser.
import type { DriveCopy, MediaFile } from "../client/schema";
import { sideWords } from "./played-file";

/** A button that opens one Drive copy in the browser. */
export interface DriveLink {
  readonly label: string;
  readonly url: string;
}

/** The video when Drive has it; otherwise each stem, which mc kept apart for calls with no video. */
export function driveLinks(copies: readonly DriveCopy[]): DriveLink[] {
  const video = copies.find((copy) => copy.file.role === "call_video");
  if (video !== undefined) return [{ label: "Open in Drive", url: video.drive_url }];
  return copies.map((copy) => ({ label: stemLabel(copy.file), url: copy.drive_url }));
}

function stemLabel(file: MediaFile): string {
  const side = sideWords(file.role === "local_stem" ? "local" : "remote");
  // Only the video has no segment, and a video copy gets its own label above.
  return file.segment === null
    ? `Open ${side} in Drive`
    : `Open segment ${String(file.segment)} of ${side} in Drive`;
}
