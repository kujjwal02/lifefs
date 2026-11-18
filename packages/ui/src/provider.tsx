import { MotionConfig } from "motion/react";
import { Tooltip as TooltipPrimitive } from "radix-ui";
import type { ReactNode } from "react";

/**
 * Wrap each app root once. Motion honours the OS reduced-motion setting and tooltips share one
 * open delay, so moving between triggers shows the next tooltip at once.
 */
export function UiProvider({ children }: { readonly children: ReactNode }) {
  return (
    <MotionConfig reducedMotion="user">
      <TooltipPrimitive.Provider delayDuration={400} skipDelayDuration={300}>
        {children}
      </TooltipPrimitive.Provider>
    </MotionConfig>
  );
}
