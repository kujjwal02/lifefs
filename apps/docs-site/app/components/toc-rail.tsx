// "On this page": the headings of the current page, with the one in view marked.
import { AnchorProvider, TOCItem, type TOCItemType, useActiveAnchor } from "fumadocs-core/toc";
import { motion } from "motion/react";
import { transitions } from "@lifefs/ui";

function TocList({ toc }: { readonly toc: readonly TOCItemType[] }) {
  const activeId = useActiveAnchor();
  return (
    <ul className="relative border-l border-hairline">
      {toc.map((item) => {
        const isActive = activeId === item.url.slice(1);
        return (
          <li key={item.url} className="relative">
            {isActive && (
              // One layoutId: the marker slides to the heading in view.
              <motion.span
                layoutId="toc-marker"
                aria-hidden="true"
                className="absolute top-0 -left-px h-full w-px bg-accent"
                transition={transitions.change}
              />
            )}
            <TOCItem
              href={item.url}
              className={`block py-1 leading-snug transition-colors duration-(--duration-press) ease-(--ease-out) ${
                isActive ? "text-ink" : "text-muted hover:text-ink"
              }`}
              style={{ paddingLeft: `${String(12 + (item.depth - 2) * 12)}px` }}
            >
              {item.title}
            </TOCItem>
          </li>
        );
      })}
    </ul>
  );
}

export function TocRail({ toc }: { readonly toc: TOCItemType[] }) {
  if (toc.length === 0) {
    return <div className="max-xl:hidden" />;
  }
  return (
    <aside
      aria-label="On this page"
      className="sticky top-0 h-dvh overflow-y-auto pt-14 pb-10 text-[13px] max-xl:hidden"
    >
      <p className="mb-3 text-[12px] font-semibold text-ink">On this page</p>
      <AnchorProvider toc={toc} single>
        <TocList toc={toc} />
      </AnchorProvider>
    </aside>
  );
}
