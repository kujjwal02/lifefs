// Cmd+K search over the static index. A native modal dialog sits in the top layer, so the
// backdrop covers the whole page, the TOC rail included.
import { IconSearch } from "@tabler/icons-react";
import { useStaticSearch } from "fumadocs-core/search/client";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import type { NavGroup } from "@/lib/page-data.server";
import { type SearchRow, type SectionTitles, searchRows } from "./search-rows";
import { SearchFooter, SearchResults, type SearchStatus } from "./search-results";
import { loadSectionTitles } from "./section-titles";

interface SearchDialogProps {
  readonly isOpen: boolean;
  readonly onClose: () => void;
  readonly nav: readonly NavGroup[];
}

function pageRows(nav: readonly NavGroup[]): SearchRow[] {
  return nav.flatMap((group) =>
    group.links.map((link) => ({
      id: link.url,
      url: link.url,
      kind: "page" as const,
      text: link.title,
      path: "",
    })),
  );
}

/** Section titles arrive once per visit. Until then, hits show their page only. */
function useSectionTitles(): SectionTitles {
  const [titles, setTitles] = useState<SectionTitles>({});
  useEffect(() => {
    let isMounted = true;
    void loadSectionTitles().then((loaded) => {
      if (isMounted) {
        setTitles(loaded);
      }
    });
    return () => {
      isMounted = false;
    };
  }, []);
  return titles;
}

const SEARCH_SOURCE = { from: "/api/search" } as const;

function searchStatus(error: Error | undefined, isLoading: boolean): SearchStatus {
  if (error !== undefined) {
    return "failed";
  }
  return isLoading ? "loading" : "ready";
}

function SearchPanel({ onClose, nav }: Omit<SearchDialogProps, "isOpen">) {
  const { search, onSearchChange, isLoading, data, error } = useStaticSearch(SEARCH_SOURCE);
  const sections = useSectionTitles();
  const [selected, setSelected] = useState(0);
  const navigate = useNavigate();
  const query = search.trim();
  const records = data?.items.flatMap((item) => (item.type === "table" ? item.rows : [item])) ?? [];
  const rows = query === "" ? pageRows(nav) : searchRows(records, sections, query);
  const active = rows[Math.min(selected, rows.length - 1)];

  const open = (row: SearchRow) => {
    onClose();
    void navigate(row.url);
  };
  const onKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (step !== 0) {
      event.preventDefault();
      setSelected(
        (rows.length + Math.min(selected, rows.length - 1) + step) % Math.max(rows.length, 1),
      );
    } else if (event.key === "Enter" && active !== undefined) {
      event.preventDefault();
      open(active);
    }
  };

  return (
    <>
      <div className="flex items-center gap-2.5 border-b border-hairline px-4">
        <IconSearch size={17} stroke={1.75} className="shrink-0 text-muted" aria-hidden="true" />
        <input
          role="combobox"
          aria-expanded="true"
          aria-controls="search-results"
          aria-activedescendant={active === undefined ? undefined : `search-row-${active.id}`}
          aria-label="Search docs"
          value={search}
          onChange={(event) => {
            setSelected(0);
            onSearchChange(event.target.value);
          }}
          onKeyDown={onKeyDown}
          placeholder="Search the docs"
          className="h-12 w-full bg-transparent text-[15px] outline-none placeholder:text-muted"
        />
      </div>
      <SearchResults
        query={query}
        rows={rows}
        activeId={active?.id}
        status={searchStatus(error, isLoading && data === undefined)}
        onHover={(index) => {
          setSelected(index);
        }}
        onOpen={open}
      />
      <SearchFooter />
    </>
  );
}

export function SearchDialog({ isOpen, onClose, nav }: SearchDialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current;
    if (element === null) {
      return;
    }
    if (isOpen && !element.open) {
      element.showModal();
    } else if (!isOpen && element.open) {
      element.close();
    }
  }, [isOpen]);
  return (
    <dialog
      ref={dialog}
      onClose={onClose}
      aria-label="Search docs"
      // Light dismiss: a click on the backdrop closes the dialog where the browser supports it.
      {...{ closedby: "any" }}
      className="sheet-dialog m-0 mx-auto mt-[12vh] w-[min(560px,calc(100vw-2rem))] overflow-hidden rounded-xl border border-hairline bg-surface p-0 text-ink shadow-float"
    >
      {/* showModal() focuses the first field, so the panel renders before the dialog opens. */}
      {isOpen && <SearchPanel onClose={onClose} nav={nav} />}
    </dialog>
  );
}
