// The meeting page's side inset, 24 px. A scroll box runs to the window's edge, so its scrollbar
// sits there, then pads its content back in by the same amount. The three must stay equal.

/** Pads every state of the page in from the window's edge. */
export const pageInsetClass = "px-6";

/** A scroll box inside the inset page that runs to the window's edge. */
export const edgeScrollClass = "-mx-6 px-6";

/** An absolute panel inside the inset page that runs to the window's edge. */
export const edgePanelClass = "-inset-x-6 px-6";
