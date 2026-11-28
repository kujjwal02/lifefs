import "./app.css";
import { UiProvider } from "@lifefs/ui";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { type Backends, backendsFor } from "./backends";
import { InspectorWindow } from "./inspector/inspector-window";
import { reportCrash } from "./main-window/app-log";
import { MainWindow } from "./main-window/main-window";
import { ServerProvider } from "./server/provider";
import { useAppearance } from "./shell/appearance";
import { CrashBoundary } from "./shell/crash-boundary";
import { type Route, routeFrom } from "./shell/route";
import { ShownZoneProvider } from "./shell/shown-zone";
import { SettingsWindow } from "./settings/settings-window";

function Page({ route, backends }: { readonly route: Route; readonly backends: Backends }) {
  // Every desktop window is a normal window; the menu bar menu is native.
  useAppearance("main");
  switch (route.window) {
    case "settings":
      return <SettingsWindow initialPane={route.pane} initialRow={route.row} />;
    case "inspector":
      return <InspectorWindow initialJobId={route.jobId} />;
    case "main":
      return <MainWindow initialView={route.view} library={backends.library} />;
  }
}

/** Only the main window may log through the app; Settings and the inspector have no grant. */
function windowCrashReport(route: Route): () => void {
  switch (route.window) {
    case "main":
      return reportCrash;
    case "settings":
    case "inspector":
      return () => undefined;
  }
}

const route = routeFrom(window.location.search);
const root = document.getElementById("root");
if (root === null) throw new Error("index.html has no #root");
const backends = await backendsFor(window.location.search);
createRoot(root).render(
  <StrictMode>
    <UiProvider>
      <ServerProvider api={backends.server}>
        <ShownZoneProvider>
          <CrashBoundary subject="This window" onCrash={windowCrashReport(route)}>
            <Page route={route} backends={backends} />
          </CrashBoundary>
        </ShownZoneProvider>
      </ServerProvider>
    </UiProvider>
  </StrictMode>,
);
