// The imported recording reply as the player reads it: the files on this Mac, the Drive copies
// it can stream or open, and the Drive copies whose id meeting-capture recorded wrongly.
import type { components } from "@lifefs/api-client";
import type { DriveCopy, ImportedRecording, MediaFile } from "./schema";

type Schemas = components["schemas"];

function importedFileOf(view: Schemas["ImportedFileView"]): MediaFile {
  return { role: view.role, relative_path: view.relative_path, segment: view.segment ?? null };
}

export function importedRecordingOf(view: Schemas["ImportedRecordingView"]): ImportedRecording {
  const onMac: MediaFile[] = [];
  const driveCopies: DriveCopy[] = [];
  const unreadable: MediaFile[] = [];
  for (const file of view.files) {
    switch (file.place.kind) {
      case "mac":
        onMac.push(importedFileOf(file));
        break;
      case "drive":
        driveCopies.push({ file: importedFileOf(file), drive_url: file.place.drive_url });
        break;
      case "mac_and_drive":
        onMac.push(importedFileOf(file));
        driveCopies.push({ file: importedFileOf(file), drive_url: file.place.drive_url });
        break;
      case "drive_unreadable":
        unreadable.push(importedFileOf(file));
        break;
      case "mac_and_drive_unreadable":
        onMac.push(importedFileOf(file));
        unreadable.push(importedFileOf(file));
        break;
    }
  }
  return {
    on_mac: { files: onMac },
    drive_copies: driveCopies,
    unreadable_drive_copies: unreadable,
  };
}
