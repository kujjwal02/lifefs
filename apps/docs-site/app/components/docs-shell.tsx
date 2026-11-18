// The page frame: the sidebar on wide screens, a top bar with a menu sheet on narrow ones, and
// one search dialog that Cmd+K opens from anywhere.
import { IconMenu2, IconSearch } from "@tabler/icons-react";
import { type ReactNode, useEffect, useState } from "react";
import { Link } from "react-router";
import type { NavGroup } from "@/lib/page-data.server";
import { MenuSheet } from "./menu-sheet";
import { SearchDialog } from "./search/search-dialog";
import { SidebarNav } from "./sidebar-nav";
import { ThemeChoiceControl } from "./theme-choice";

function Brand() {
  return (
    <Link to="/" className="flex items-baseline gap-1.5">
      <span className="font-display text-[1.35rem] leading-none font-[560] tracking-[-0.015em]">
        lifefs
      </span>
      <span className="text-[13px] text-muted">docs</span>
    </Link>
  );
}

function SearchTrigger({ onOpen }: { readonly onOpen: () => void }) {
  return (
    <button
      type="button"
      onClick={onOpen}
      className="flex h-9 w-full items-center gap-2 rounded-lg border border-hairline bg-surface px-3 text-[13.5px] text-muted shadow-control transition-colors duration-(--duration-press) ease-(--ease-out) hover:border-control hover:text-ink"
    >
      <IconSearch size={15} stroke={1.75} aria-hidden="true" />
      <span className="flex-1 text-left">Search</span>
      <kbd className="font-mono text-[11px]">⌘K</kbd>
    </button>
  );
}

/** At most one overlay is open: Cmd+K over the menu replaces it with search. */
type Overlay = "none" | "search" | "menu";

function useSearchShortcut(setOverlay: (update: (overlay: Overlay) => Overlay) => void): void {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOverlay((overlay) => (overlay === "search" ? "none" : "search"));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [setOverlay]);
}

interface MobileBarProps {
  readonly onSearch: () => void;
  readonly onMenu: () => void;
}

/** The top bar below the lg breakpoint, where the sidebar is hidden. */
function MobileBar({ onSearch, onMenu }: MobileBarProps) {
  return (
    <header className="sticky top-0 z-10 flex h-14 items-center gap-3 border-b border-hairline bg-surface/90 px-5 backdrop-blur-md lg:hidden">
      <Brand />
      <button
        type="button"
        onClick={onSearch}
        aria-label="Search"
        className="ml-auto grid size-9 place-items-center rounded-lg text-muted hover:text-ink"
      >
        <IconSearch size={18} stroke={1.75} aria-hidden="true" />
      </button>
      <button
        type="button"
        onClick={onMenu}
        aria-label="Menu"
        className="grid size-9 place-items-center rounded-lg text-muted hover:text-ink"
      >
        <IconMenu2 size={18} stroke={1.75} aria-hidden="true" />
      </button>
    </header>
  );
}

interface DocsShellProps {
  readonly nav: readonly NavGroup[];
  readonly children: ReactNode;
}

export function DocsShell({ nav, children }: DocsShellProps) {
  const [overlay, setOverlay] = useState<Overlay>("none");
  const openSearch = () => {
    setOverlay("search");
  };
  const closeOverlay = () => {
    setOverlay("none");
  };
  useSearchShortcut(setOverlay);
  return (
    <>
      <MobileBar
        onSearch={openSearch}
        onMenu={() => {
          setOverlay("menu");
        }}
      />
      <div className="mx-auto grid max-w-[1440px] gap-x-12 px-5 sm:px-8 lg:grid-cols-[232px_minmax(0,1fr)] xl:grid-cols-[232px_minmax(0,1fr)_208px]">
        <aside className="sticky top-0 flex h-dvh flex-col gap-6 py-8 max-lg:hidden">
          <Brand />
          <SearchTrigger onOpen={openSearch} />
          <div className="-mx-2.5 min-h-0 flex-1 overflow-y-auto px-px">
            <SidebarNav nav={nav} />
          </div>
          <ThemeChoiceControl />
        </aside>
        {children}
      </div>
      <MenuSheet isOpen={overlay === "menu"} onClose={closeOverlay}>
        <SidebarNav nav={nav} onNavigate={closeOverlay} />
        <div className="mt-8">
          <ThemeChoiceControl />
        </div>
      </MenuSheet>
      <SearchDialog isOpen={overlay === "search"} onClose={closeOverlay} nav={nav} />
    </>
  );
}
