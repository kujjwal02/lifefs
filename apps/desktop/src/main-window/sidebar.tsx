// The sidebar: the palette button, the three sections and the Ask toggle.
import { Kbd, NavItem } from "@lifefs/ui";
import {
  IconCalendarEvent,
  IconMessageCircle,
  IconNotes,
  IconSearch,
  IconUsers,
} from "@tabler/icons-react";
import type { ReactNode } from "react";
import type { MainView } from "./view";

/** The Ask panel is one state, never a flag that can disagree with the layout. */
export type AskPanelState = "closed" | "open";

export const sections = [
  {
    view: "today",
    title: "Today",
    commandKey: "1",
    icon: <IconCalendarEvent aria-hidden />,
  },
  {
    view: "meetings",
    title: "Meetings",
    commandKey: "2",
    icon: <IconNotes aria-hidden />,
  },
  { view: "people", title: "People", commandKey: "3", icon: <IconUsers aria-hidden /> },
] as const satisfies readonly {
  view: MainView["view"];
  title: string;
  commandKey: string;
  icon: ReactNode;
}[];

/** The section a view belongs to, for the sidebar highlight. A meeting sits under Meetings. */
function sectionOf(view: MainView): (typeof sections)[number]["view"] {
  switch (view.view) {
    case "today":
    case "people":
      return view.view;
    case "meetings":
    case "meeting":
    case "call":
      return "meetings";
  }
}

export function Sidebar({
  current,
  askPanel,
  onShow,
  onToggleAsk,
  onOpenPalette,
}: {
  readonly current: MainView;
  readonly askPanel: AskPanelState;
  readonly onShow: (view: MainView) => void;
  readonly onToggleAsk: () => void;
  readonly onOpenPalette: () => void;
}) {
  const shownSection = sectionOf(current);
  return (
    <nav
      aria-label="lifefs"
      className="flex flex-col gap-0.5 border-r border-line bg-subtle/60 px-2 pt-10 pb-3"
    >
      <NavItem
        icon={<IconSearch aria-hidden />}
        label="Commands"
        trailing={<Kbd>⌘K</Kbd>}
        onClick={onOpenPalette}
        className="mb-2 bg-tint"
      />
      {sections.map((section) => (
        <NavItem
          key={section.view}
          icon={section.icon}
          label={section.title}
          state={section.view === shownSection ? "page" : "other_page"}
          onClick={() => {
            onShow({ view: section.view });
          }}
        />
      ))}
      <div className="flex-1" />
      <NavItem
        icon={<IconMessageCircle aria-hidden />}
        label="Ask"
        trailing={<Kbd>⌘J</Kbd>}
        state={askPanel === "open" ? "pressed" : "unpressed"}
        onClick={onToggleAsk}
      />
    </nav>
  );
}
