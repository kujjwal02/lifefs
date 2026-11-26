// The toolbar popup: the active tab's call, the desktop app link, Stop or Resume, and a debug
// report.
import { applyShell, Button, Field, Textarea, UiProvider } from "@lifefs/ui";
import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { CallSection } from "./call-section";
import { debugReport } from "./debug-report";
import { DesktopSection } from "./desktop-section";
import { ReportAnnouncement } from "./live-badge";
import { type PopupView, usePopupView } from "./popup-state";

/** "shown" when the clipboard refused: the report shows in a field for a manual copy. */
type ReportState =
  | { readonly kind: "idle" }
  | { readonly kind: "copied" }
  | { readonly kind: "shown"; readonly report: string };

function StopButton({
  view,
  send,
}: {
  readonly view: PopupView;
  readonly send: ReturnType<typeof usePopupView>[1];
}) {
  const tab = view.tab;
  if (tab.kind !== "meet" || tab.status.kind !== "in_call") return <span />;
  let isStopped: boolean;
  switch (tab.status.capture) {
    case "capturing":
      isStopped = false;
      break;
    case "stopped":
      isStopped = true;
      break;
    // The host refused the call at its start, so there is nothing to stop or resume.
    case "declined":
    case "unjudged":
      return <span />;
  }
  return (
    <Button
      variant={isStopped ? "primary" : "secondary"}
      size="sm"
      onClick={() => {
        send({ type: isStopped ? "resume_recording" : "stop_recording", tab_id: tab.tabId });
      }}
    >
      {isStopped ? "Resume" : "Stop"}
    </Button>
  );
}

function Popup() {
  const [view, send] = usePopupView();
  const [report, setReport] = useState<ReportState>({ kind: "idle" });
  const nowMs = view.readAtMs;
  useEffect(() => {
    applyShell(document.documentElement, { window: "popup", theme: view.appearance });
  }, [view.appearance]);
  const isInCall = view.tab.kind === "meet" && view.tab.status.kind === "in_call";
  const copyReport = () => {
    const text = debugReport(view);
    navigator.clipboard.writeText(text).then(
      () => {
        setReport({ kind: "copied" });
      },
      () => {
        setReport({ kind: "shown", report: text });
      },
    );
  };
  return (
    <main className="flex w-[360px] flex-col gap-3 bg-ground p-4 text-ink">
      <header className="flex items-center gap-2">
        <span
          aria-hidden="true"
          className="grid size-6 place-items-center rounded-sm bg-accent text-caption font-semibold text-on-accent"
        >
          lf
        </span>
        <h1 className="text-title font-semibold">lifefs</h1>
      </header>
      <CallSection tab={view.tab} video={view.video} errors={view.errors} nowMs={nowMs} />
      <DesktopSection
        link={view.link}
        unackedLines={view.unackedLines}
        isInCall={isInCall}
        nowMs={nowMs}
      />
      <footer className="flex items-center justify-between border-t border-line pt-3">
        <StopButton view={view} send={send} />
        <Button variant="quiet" size="sm" onClick={copyReport}>
          {report.kind === "copied" ? "Report copied" : "Debug report"}
        </Button>
        <ReportAnnouncement isCopied={report.kind === "copied"} />
      </footer>
      {report.kind === "shown" && (
        <Field label="Debug report: copy it from here">
          {(control) => (
            <Textarea
              {...control}
              readOnly
              value={report.report}
              className="font-mono text-caption"
            />
          )}
        </Field>
      )}
    </main>
  );
}

const rootElement = document.getElementById("root");
if (rootElement) {
  createRoot(rootElement).render(
    <UiProvider>
      <Popup />
    </UiProvider>,
  );
}
