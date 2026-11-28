import "./app.css";
import { UiProvider } from "@lifefs/ui";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { type Backends, backendsFor } from "./backends";
import { InspectorWindow } from "./inspector/inspector-window";
import { ZoneHeadingProvider } from "./inspector/zone-heading";
import { MainWindow } from "./main-window/main-window";
import { ServerProvider } from "./server/provider";
import { useAppearance } from "./shell/appearance";
import { CrashBoundary } from "./shell/crash-boundary";
import { type Route, routeFrom } from "./shell/route";
import { ShownZoneProvider } from "./shell/shown-zone";
import { reportCrash } from "./shell/webview-failure";
import { SettingsWindow } from "./settings/settings-window";

function Page({ route, backends }: { readonly route: Route; readonly backends: Backends }) {
  // Every desktop window is a normal window; the menu bar menu is native.
  useAppearance("main");
  switch (route.window) {
    case "settings":
      return <SettingsWindow initialPane={route.pane} initialRow={route.row} />;
    case "inspector":
      return (
        <ZoneHeadingProvider>
          <InspectorWindow initialJobId={route.jobId} />
        </ZoneHeadingProvider>
      );
    case "main":
      return <MainWindow initialView={route.view} library={backends.library} />;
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
          <CrashBoundary subject="This window" onCrash={reportCrash}>
            <Page route={route} backends={backends} />
          </CrashBoundary>
        </ShownZoneProvider>
      </ServerProvider>
    </UiProvider>
  </StrictMode>,
);
