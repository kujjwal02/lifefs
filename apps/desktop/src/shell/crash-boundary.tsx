// Catches a render error so a broken screen shows a way out, not a blank window. React has no
// hook for this and no error boundary library is a dependency, so it is the one class component.
import { Button, Empty } from "@lifefs/ui";
import { IconAlertTriangle } from "@tabler/icons-react";
import { Component, type ReactNode } from "react";

type CrashState = { readonly status: "rendering" } | { readonly status: "crashed" };

interface CrashBoundaryProps {
  /** What crashed, in the owner's words, such as "This screen" or "Settings". */
  readonly subject: string;
  readonly children: ReactNode;
}

export class CrashBoundary extends Component<CrashBoundaryProps, CrashState> {
  override state: CrashState = { status: "rendering" };

  static getDerivedStateFromError(): CrashState {
    return { status: "crashed" };
  }

  override render(): ReactNode {
    switch (this.state.status) {
      case "rendering":
        return this.props.children;
      case "crashed":
        return (
          <div className="px-6">
            <Empty
              icon={<IconAlertTriangle aria-hidden />}
              title={`${this.props.subject} stopped working`}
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
              Something in lifefs failed while drawing it. Reload the window to try again. Saved
              meetings and notes are on the server; note edits you have not saved are lost.
            </Empty>
          </div>
        );
    }
  }
}
