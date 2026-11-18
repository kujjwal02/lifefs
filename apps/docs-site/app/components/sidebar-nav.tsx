// The page list. The active page carries a pill that glides between entries on navigation.
import { motion } from "motion/react";
import { Link } from "react-router";
import type { NavGroup } from "@/lib/page-data.server";
import { usePathname } from "./use-pathname";
import { transitions } from "@lifefs/ui";

export function SidebarNav({
  nav,
  onNavigate,
}: {
  readonly nav: readonly NavGroup[];
  readonly onNavigate?: () => void;
}) {
  const pathname = usePathname();
  return (
    <nav aria-label="Pages" className="flex flex-col gap-6 text-[14px]">
      {nav.map((group) => (
        <div key={group.title}>
          <h2 className="mb-1.5 px-2.5 text-[12px] font-semibold text-muted">{group.title}</h2>
          <ul className="flex flex-col gap-px">
            {group.links.map((link) => {
              const isActive = pathname === link.url;
              return (
                <li key={link.url}>
                  <Link
                    to={link.url}
                    prefetch="intent"
                    onClick={onNavigate}
                    aria-current={isActive ? "page" : undefined}
                    className="relative block rounded-md px-2.5 py-1.5"
                  >
                    {isActive && (
                      <motion.span
                        layoutId="sidebar-active"
                        aria-hidden="true"
                        className="absolute inset-0 rounded-md bg-tint-strong"
                        transition={transitions.panel}
                      />
                    )}
                    <span
                      className={`relative transition-colors duration-(--duration-press) ease-(--ease-out) ${
                        isActive ? "font-medium text-ink" : "text-muted hover:text-ink"
                      }`}
                    >
                      {link.title}
                    </span>
                  </Link>
                </li>
              );
            })}
          </ul>
        </div>
      ))}
    </nav>
  );
}
