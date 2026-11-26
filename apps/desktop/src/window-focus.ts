// Reads a fact again when the window regains focus. System Settings changes a grant while a
// lifefs window stays visible, so a query's own focus check misses it.
import { useEffect } from "react";

export function useRefetchOnWindowFocus(refetch: () => void): void {
  useEffect(() => {
    window.addEventListener("focus", refetch);
    return () => {
      window.removeEventListener("focus", refetch);
    };
  }, [refetch]);
}
