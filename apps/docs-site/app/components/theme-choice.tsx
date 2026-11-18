// The reader's theme: follow the system, or pin light or dark. A pinned choice lives in
// localStorage and lands on <html data-theme> before first paint.
import { IconDeviceDesktop, IconMoon, IconSun } from "@tabler/icons-react";
import { useSyncExternalStore } from "react";

const STORAGE_KEY = "lifefs-docs-theme";
const CHOICES = ["system", "light", "dark"] as const;
type ThemeChoice = (typeof CHOICES)[number];

export const THEME_INIT_SCRIPT = `try{var t=localStorage.getItem("${STORAGE_KEY}");if(t==="light"||t==="dark")document.documentElement.dataset.theme=t}catch(e){}`;

const ICONS = { system: IconDeviceDesktop, light: IconSun, dark: IconMoon } as const;
const LABELS = { system: "System theme", light: "Light theme", dark: "Dark theme" } as const;

function subscribe(onChange: () => void): () => void {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributeFilter: ["data-theme"] });
  return () => {
    observer.disconnect();
  };
}

function storedChoice(): ThemeChoice {
  const stored = document.documentElement.getAttribute("data-theme");
  return stored === "light" || stored === "dark" ? stored : "system";
}

function applyChoice(choice: ThemeChoice): void {
  const root = document.documentElement;
  if (choice === "system") {
    root.removeAttribute("data-theme");
    localStorage.removeItem(STORAGE_KEY);
    return;
  }
  root.setAttribute("data-theme", choice);
  localStorage.setItem(STORAGE_KEY, choice);
}

const STEP_BY_KEY: Readonly<Record<string, number>> = {
  ArrowRight: 1,
  ArrowDown: 1,
  ArrowLeft: -1,
  ArrowUp: -1,
};

/** Radio group keys: arrows move the choice and the focus, wrapping at the ends. */
function moveChoice(event: React.KeyboardEvent<HTMLButtonElement>, current: ThemeChoice): void {
  const step = STEP_BY_KEY[event.key];
  if (step === undefined) {
    return;
  }
  event.preventDefault();
  const index = (CHOICES.indexOf(current) + step + CHOICES.length) % CHOICES.length;
  const next = CHOICES[index];
  if (next === undefined) {
    return;
  }
  applyChoice(next);
  const target = event.currentTarget.parentElement?.children[index];
  if (target instanceof HTMLElement) {
    target.focus();
  }
}

export function ThemeChoiceControl() {
  // The server renders "system"; the stored choice arrives after hydration.
  const choice = useSyncExternalStore(subscribe, storedChoice, (): ThemeChoice => "system");
  return (
    <div
      role="radiogroup"
      aria-label="Theme"
      className="flex w-fit gap-0.5 rounded-lg bg-tint p-0.5"
    >
      {CHOICES.map((option) => {
        const Icon = ICONS[option];
        const isChosen = option === choice;
        return (
          <button
            key={option}
            type="button"
            role="radio"
            aria-checked={isChosen}
            tabIndex={isChosen ? 0 : -1}
            onKeyDown={(event) => {
              moveChoice(event, option);
            }}
            aria-label={LABELS[option]}
            title={LABELS[option]}
            onClick={() => {
              applyChoice(option);
            }}
            className={`grid size-7 place-items-center rounded-md transition-colors duration-(--duration-press) ease-(--ease-out) ${
              isChosen ? "bg-surface text-ink shadow-control" : "text-muted hover:text-ink"
            }`}
          >
            <Icon size={15} stroke={1.75} aria-hidden="true" />
          </button>
        );
      })}
    </div>
  );
}
