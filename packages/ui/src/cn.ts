import { type ClassValue, clsx } from "clsx";
import { extendTailwindMerge } from "tailwind-merge";

// tailwind-merge does not read our @theme. Without this, `text-body` (a size) and `text-ink`
// (a colour) look like the same group and one of them is dropped.
const merge = extendTailwindMerge({
  extend: { theme: { text: ["caption", "body", "title", "heading", "display"] } },
});

/** Joins class names and lets later Tailwind utilities override earlier ones. */
export function cn(...classes: ClassValue[]): string {
  return merge(clsx(classes));
}
