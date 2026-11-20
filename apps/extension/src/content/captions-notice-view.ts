// Draws the captions notice (decision 92) inside the Meet page. A closed shadow root keeps Meet's
// styles and scripts out of it, and an adopted style sheet is not inline style, so Meet's content
// security policy does not block it. The notice never takes focus: the C key must reach Meet.
import type { NoticeAction, NoticeReason } from "./caption-notice";

const HOST_TAG = "lifefs-captions-notice";

const COPY: Record<NoticeReason, { readonly title: string; readonly body: readonly Node[] }> = {
  turn_on: {
    title: "Turn on captions for lifefs",
    body: [
      text("lifefs could not turn them on by itself. Press "),
      key("C"),
      text(", or the captions button in the call controls."),
    ],
  },
  refused: {
    title: "Meet has captions off for this call",
    body: [
      text("Meet refused them, so turning them on by hand will not help. "),
      text("lifefs records this call without Meet's captions."),
    ],
  },
};

// Meet's call screen is dark in every theme, so the notice takes the dark values of the
// `packages/ui/src/tokens.css` roles. A shadow root cannot read the extension's token sheet, so
// the roles are restated here under the same names.
const STYLE = `
:host { all: initial; position: fixed; inset-block-start: 16px; inset-inline: 0;
  display: flex; justify-content: center; pointer-events: none; z-index: 2147483647;
  color-scheme: dark; --surface: #1d1d20; --subtle: #26262a; --ink: #ececef; --muted: #a1a1aa;
  --line: #2e2e33; --control-line: #6c6c75; --accent: #8f9bff; --warning: #f0b13a;
  --ease-out: cubic-bezier(0.23, 1, 0.32, 1);
  --font-ui: -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
  --font-code: ui-monospace, "SF Mono", SFMono-Regular, Menlo, monospace; }
.notice { pointer-events: auto; box-sizing: border-box; inline-size: min(380px, 100vw - 32px);
  display: grid; grid-template-columns: 20px 1fr; column-gap: 10px; row-gap: 4px;
  padding: 14px 16px; border-radius: 12px; border: 1px solid var(--line);
  background: var(--surface); color: var(--ink); font: 400 13px/20px var(--font-ui);
  box-shadow: 0 18px 48px -16px #000000b3, 0 1px 2px #00000066;
  -webkit-font-smoothing: antialiased; }
svg { grid-row: 1; inline-size: 20px; block-size: 22px; color: var(--warning); }
.title { grid-column: 2; margin: 0; font-size: 15px; line-height: 22px; font-weight: 600;
  text-wrap: balance; }
.body { grid-column: 2; margin: 0; color: var(--muted); text-wrap: pretty; }
kbd { font: 500 12px/18px var(--font-code); color: var(--ink); padding: 0 5px;
  border-radius: 4px; border: 1px solid var(--control-line); background: var(--subtle); }
button { grid-column: 2; justify-self: start; margin-block-start: 8px; block-size: 28px;
  padding: 0 12px; border-radius: 6px; border: 1px solid var(--control-line);
  background: var(--subtle); color: var(--ink); font: 500 13px/1 var(--font-ui);
  cursor: pointer; user-select: none; transition: background-color 120ms var(--ease-out),
  transform 120ms var(--ease-out); }
button:hover { background: color-mix(in oklab, var(--ink) 9%, var(--subtle)); }
button:active { transform: scale(0.97); }
button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
::selection { background: color-mix(in oklab, var(--accent) 40%, transparent); }
@media (prefers-reduced-motion: reduce) { button { transition: none; }
  button:active { transform: none; } }
`;

function text(value: string): Text {
  return document.createTextNode(value);
}

function key(label: string): HTMLElement {
  const element = document.createElement("kbd");
  element.textContent = label;
  return element;
}

// A captions box with two C marks, drawn at the notice's stroke weight.
function captionsIcon(): SVGSVGElement {
  const namespace = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(namespace, "svg");
  svg.setAttribute("viewBox", "0 0 20 20");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.5");
  svg.setAttribute("stroke-linecap", "round");
  for (const shape of [
    "M4.5 4.5h11a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-11a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2Z",
    "M8.6 8.4a1.9 1.9 0 1 0 0 3.2",
    "M13.6 8.4a1.9 1.9 0 1 0 0 3.2",
  ]) {
    const path = document.createElementNS(namespace, "path");
    path.setAttribute("d", shape);
    svg.append(path);
  }
  return svg;
}

function isMotionReduced(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export class CaptionsNoticeView {
  readonly #onDismiss: () => void;
  #host: HTMLElement | undefined;

  constructor(onDismiss: () => void) {
    this.#onDismiss = onDismiss;
  }

  /** Makes the page match the policy's action. */
  follow(action: NoticeAction): void {
    switch (action.kind) {
      case "keep":
        return;
      case "show":
        this.#show(action.reason);
        return;
      case "remove":
        this.#remove();
        return;
    }
  }

  #show(reason: NoticeReason): void {
    this.#host?.remove();
    const host = document.createElement(HOST_TAG);
    const root = host.attachShadow({ mode: "closed" });
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(STYLE);
    root.adoptedStyleSheets = [sheet];
    const copy = COPY[reason];
    const notice = document.createElement("section");
    notice.className = "notice";
    notice.setAttribute("role", "status");
    const title = document.createElement("p");
    title.className = "title";
    title.textContent = copy.title;
    const body = document.createElement("p");
    body.className = "body";
    body.append(...copy.body.map((node) => node.cloneNode(true)));
    const dismiss = document.createElement("button");
    dismiss.type = "button";
    dismiss.textContent = "Hide for this call";
    dismiss.addEventListener("click", () => {
      this.#onDismiss();
    });
    root.append(notice);
    document.body.append(host);
    this.#host = host;
    // A screen reader announces a status region's change, not a region that arrives full.
    requestAnimationFrame(() => {
      notice.append(captionsIcon(), title, body, dismiss);
    });
    const rise = isMotionReduced() ? "0" : "-8px";
    notice.animate(
      [
        { opacity: 0, transform: `translateY(${rise})` },
        { opacity: 1, transform: "translateY(0)" },
      ],
      { duration: 320, easing: "cubic-bezier(.32,.72,0,1)" },
    );
  }

  #remove(): void {
    const host = this.#host;
    this.#host = undefined;
    if (!host) return;
    const fade = host.animate([{ opacity: 1 }, { opacity: 0 }], {
      duration: isMotionReduced() ? 0 : 200,
      easing: "cubic-bezier(.23,1,.32,1)",
    });
    fade.onfinish = () => {
      host.remove();
    };
  }
}
