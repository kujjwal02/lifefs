import { cn } from "@lifefs/ui";
import { useId } from "react";
import type { ActionItemView } from "../client/schema";
import { useCallLines } from "./citation-chip";
import { NoteRow, NoteRows, NoteSection } from "./note-rows";
import { colourOfName } from "./speaker-colours";

/** The items of one owner, or of nobody. */
type OwnerGroup =
  | { readonly kind: "owner"; readonly name: string; readonly items: ActionItemView[] }
  | { readonly kind: "unassigned"; readonly items: ActionItemView[] };

/**
 * Groups items by owner in the order owners first appear, matching names in any case. Items with
 * no owner go last.
 */
function byOwner(items: readonly ActionItemView[]): OwnerGroup[] {
  const owners = new Map<string, Extract<OwnerGroup, { kind: "owner" }>>();
  const unassigned: ActionItemView[] = [];
  for (const item of items) {
    const name = item.owner?.trim() ?? "";
    if (name === "") {
      unassigned.push(item);
      continue;
    }
    const key = name.toLowerCase();
    const group = owners.get(key) ?? { kind: "owner", name, items: [] };
    group.items.push(item);
    owners.set(key, group);
  }
  const groups: OwnerGroup[] = [...owners.values()];
  if (unassigned.length > 0) groups.push({ kind: "unassigned", items: unassigned });
  return groups;
}

/** An owner's initial in their speaker colour; a dashed ring for items nobody owns. */
function OwnerAvatar({ group }: { readonly group: OwnerGroup }) {
  const { colours } = useCallLines();
  switch (group.kind) {
    case "owner":
      return (
        <span
          aria-hidden
          className={cn(
            "grid size-4.5 place-items-center rounded-full text-[0.6875rem] leading-none font-bold text-surface",
            colourOfName(colours, group.name).fill,
          )}
        >
          {group.name.slice(0, 1).toUpperCase()}
        </span>
      );
    case "unassigned":
      return (
        <span aria-hidden className="size-4.5 rounded-full border border-dashed border-control" />
      );
  }
}

function OwnerItems({ group }: { readonly group: OwnerGroup }) {
  const headingId = useId();
  return (
    <div role="group" aria-labelledby={headingId} className="mt-2 first:mt-0">
      <h4 id={headingId} className="flex items-center gap-1.5 py-1 text-caption font-semibold">
        <OwnerAvatar group={group} />
        {group.kind === "owner" ? group.name : "Unassigned"}
      </h4>
      <NoteRows>
        {group.items.map((item, index) => (
          // The notes never change in place, so a row's place is its identity.
          <NoteRow
            key={index}
            glyph="•"
            detail={item.due === null ? [] : [`due ${item.due}`]}
            cites={item.cites}
          >
            {item.task}
          </NoteRow>
        ))}
      </NoteRows>
    </div>
  );
}

/** Action items under their owner, each owner in the colour the transcript gives them. */
export function ActionItems({ items }: { readonly items: readonly ActionItemView[] }) {
  return (
    <NoteSection title="Action items" count={items.length}>
      {byOwner(items).map((group) => (
        <OwnerItems
          key={group.kind === "owner" ? `owner:${group.name.toLowerCase()}` : "unassigned"}
          group={group}
        />
      ))}
    </NoteSection>
  );
}
