// The result list and the key hints under it.
import { IconArrowDown, IconArrowUp, IconCornerDownLeft, IconFileText } from "@tabler/icons-react";
import { useHighlightQuery } from "fumadocs-core/search/client";
import { useEffect, useRef } from "react";
import type { SearchRow } from "./search-rows";

/** Where the last search stands. A failed index fetch says so instead of showing no results. */
export type SearchStatus = "loading" | "failed" | "ready";

interface SearchResultsProps {
  readonly query: string;
  readonly rows: readonly SearchRow[];
  readonly activeId: string | undefined;
  readonly status: SearchStatus;
  readonly onHover: (index: number) => void;
  readonly onOpen: (row: SearchRow) => void;
}

function RowContent({ row }: { readonly row: SearchRow }) {
  if (row.kind === "page") {
    return (
      <span className="flex items-center gap-2 font-medium">
        <IconFileText size={15} stroke={1.75} className="shrink-0 text-muted" aria-hidden="true" />
        {row.text}
      </span>
    );
  }
  return (
    <span className="block pl-[23px]">
      <span className="block text-[12px] text-muted">{row.path}</span>
      <span className="mt-0.5 line-clamp-2 block text-[13.5px] leading-snug">{row.text}</span>
    </span>
  );
}

function Message({ children }: { readonly children: React.ReactNode }) {
  return <p className="px-4 py-8 text-center text-[13.5px] text-muted">{children}</p>;
}

interface ResultOptionProps {
  readonly row: SearchRow;
  readonly isActive: boolean;
  readonly isGroupStart: boolean;
  readonly onHover: () => void;
  readonly onOpen: (row: SearchRow) => void;
}

// A real link: middle click and copy link work. The input keeps focus and drives the selection
// through aria-activedescendant, so rows stay out of the tab order.
function ResultOption({ row, isActive, isGroupStart, onHover, onOpen }: ResultOptionProps) {
  return (
    <a
      href={row.url}
      id={`search-row-${row.id}`}
      role="option"
      tabIndex={-1}
      aria-selected={isActive}
      onMouseMove={onHover}
      onClick={(event) => {
        if (event.metaKey || event.ctrlKey || event.shiftKey) {
          return;
        }
        event.preventDefault();
        onOpen(row);
      }}
      className={`block rounded-lg px-2.5 py-2 text-[14px] ${isGroupStart ? "mt-1.5" : ""} ${
        isActive ? "bg-tint-strong" : ""
      }`}
    >
      <RowContent row={row} />
    </a>
  );
}

export function SearchResults({
  query,
  rows,
  activeId,
  status,
  onHover,
  onOpen,
}: SearchResultsProps) {
  const highlight = useHighlightQuery(query);
  const list = useRef<HTMLDivElement>(null);
  const attachList = (element: HTMLDivElement | null) => {
    list.current = element;
    return highlight(element);
  };
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [activeId]);
  if (status === "failed") {
    return <Message>Search could not load. Reload the page and try again.</Message>;
  }
  if (status === "loading") {
    return <Message>Searching</Message>;
  }
  if (query !== "" && rows.length === 0) {
    return <Message>{`No results for "${query}". Try a shorter word.`}</Message>;
  }
  return (
    <div className="max-h-[min(420px,55vh)] overflow-y-auto overscroll-contain p-1.5">
      {query === "" && (
        <p className="px-2.5 pt-1.5 pb-1 text-[12px] font-semibold text-muted">Pages</p>
      )}
      {/* A new key per result set: highlights do not follow changed text. */}
      <div
        key={`${query}:${String(rows.length)}`}
        id="search-results"
        role="listbox"
        aria-label="Results"
        ref={attachList}
      >
        {rows.map((row, index) => (
          <ResultOption
            key={row.id}
            row={row}
            isActive={row.id === activeId}
            isGroupStart={row.kind === "page" && index > 0 && query !== ""}
            onHover={() => {
              onHover(index);
            }}
            onOpen={onOpen}
          />
        ))}
      </div>
    </div>
  );
}

function Key({ children }: { readonly children: React.ReactNode }) {
  return (
    <kbd className="inline-grid h-5 min-w-5 place-items-center rounded border border-hairline bg-surface px-1 font-mono text-[11px] text-muted">
      {children}
    </kbd>
  );
}

export function SearchFooter() {
  return (
    <div className="flex items-center gap-4 border-t border-hairline bg-ground px-4 py-2 text-[12px] text-muted">
      <span className="flex items-center gap-1.5">
        <Key>
          <IconArrowUp size={12} stroke={2} aria-label="Up" />
        </Key>
        <Key>
          <IconArrowDown size={12} stroke={2} aria-label="Down" />
        </Key>
        to move
      </span>
      <span className="flex items-center gap-1.5">
        <Key>
          <IconCornerDownLeft size={12} stroke={2} aria-label="Enter" />
        </Key>
        to open
      </span>
      <span className="flex items-center gap-1.5">
        <Key>esc</Key>
        to close
      </span>
    </div>
  );
}
