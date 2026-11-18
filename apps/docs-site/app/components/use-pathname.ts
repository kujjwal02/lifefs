import { useLocation } from "react-router";

/**
 * The current path without a trailing slash. Prerender requests carry one and browser URLs do
 * not, so comparing raw paths would differ between server and client markup (React error #418).
 */
export function usePathname(): string {
  const { pathname } = useLocation();
  return pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;
}
