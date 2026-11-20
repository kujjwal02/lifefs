// The meeting code of a Meet address, which the desktop takes as the call key that names the
// call folder. The content script and the tab video read it by this one rule, so the video lands
// in the folder of the call the captions started.

// Meet serves calls at /<code> and at /meet/<code>.
const MEETING_CODE_PATTERN = /^(?:\/meet)?\/([a-z]{3}-[a-z]{4}-[a-z]{3})(?:\/|$)/;

/** The code in a Meet path; any other path, such as a nickname, is its own key. */
export function meetingCodeOfPath(pathname: string): string {
  const match = MEETING_CODE_PATTERN.exec(pathname);
  if (match?.[1]) return match[1];
  return pathname.replace(/^\/+|\/+$/g, "") || "unknown";
}
