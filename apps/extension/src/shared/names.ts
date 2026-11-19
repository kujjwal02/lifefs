// Every name the extension shares with Chrome, the Meet page or the desktop app. lifefs names
// differ from meeting-capture's, so the two extensions never read each other's events, ports,
// storage or page hook guard when both sit in one Chrome profile.

/** The native messaging host the desktop app registers. */
export const HOST_NAME = "app.lifefs.host";
/**
 * The native protocol version sent in `hello`. It must equal `PROTOCOL_VERSION` in
 * `crates/native-host/src/message.rs`: the worker refuses a host on another version.
 */
export const PROTOCOL_VERSION = 4;

export const TAB_PORT_NAME = "lifefs-meet-tab";
export const POPUP_PORT_NAME = "lifefs-meet-popup";

/** CustomEvent names between the page hook (MAIN world) and the content script. */
export const PAGE_EVENT = "lifefs-meet:page";
export const CONTENT_EVENT = "lifefs-meet:content";
export const HOOK_READY_EVENT = "lifefs-meet:hook-ready";

/** The window property that stops a second copy of the page hook in one page. */
export const HOOK_GUARD = "__lifefsMeetHookInstalled";

/** The sessionStorage key of the tab's call session. */
export const TAB_SESSION_KEY = "lifefs-meet-session";
/** Prefix of the tab's unstored events in sessionStorage: `<prefix><session_id>:<n>`. */
export const TAB_OUTBOX_PREFIX = "lifefs-meet-outbox:";

/** The `<html>` attribute that hides Meet's caption panel. */
export const HIDE_CAPTIONS_ATTRIBUTE = "data-lifefs-meet-hide-captions";

export const MEET_ORIGIN = "https://meet.google.com/";
export const MEET_TABS = "https://meet.google.com/*";

/** A page that unloads mid-call, or a stopped call, has this long to resume its session. */
export const RESUME_WINDOW_MS = 5 * 60 * 1000;

/**
 * Chrome documents no order between a tab's port disconnect and `tabs.onRemoved`. A removal this
 * soon after the port closed is the close of a tab that still showed the call.
 */
export const CLOSE_ORDER_WINDOW_MS = 2000;
