// Catches a render error so a broken screen shows a way out, not a blank window.
import { Button, Empty } from "@lifefs/ui";
import { IconAlertTriangle } from "@tabler/icons-react";
import type { ReactNode } from "react";
import { ErrorBoundary } from "react-error-boundary";

interface CrashBoundaryProps {
  /** What crashed, in the owner's words, such as "This screen" or "Settings". */
  readonly subject: string;
  /** Reports the crash where a log can hold it. */
  readonly onCrash: () => void;
  readonly children: ReactNode;
}

export function CrashBoundary({ subject, onCrash, children }: CrashBoundaryProps) {
  return (
    <ErrorBoundary fallback={<CrashNotice subject={subject} />} onError={onCrash}>
      {children}
    </ErrorBoundary>
  );
}

function CrashNotice({ subject }: { readonly subject: string }) {
  return (
    // An alert, so a screen reader hears that the screen it was in is gone.
    <div role="alert" className="px-6">
      <Empty
        icon={<IconAlertTriangle aria-hidden />}
        title={`${subject} stopped working`}
        action={
          <Button
            size="sm"
            onClick={() => {
              window.location.reload();
            }}
          >
            Reload window
          </Button>
        }
      >
        Something in lifefs failed while drawing it. Reload the window to try again. Saved meetings
        and notes are on the server; note edits you have not saved are lost.
      </Empty>
    </div>
  );
}
