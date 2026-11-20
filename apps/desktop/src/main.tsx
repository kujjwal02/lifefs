import "./app.css";
import { UiProvider } from "@lifefs/ui";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { type Backends, backendsFor } from "./backends";
import { InspectorWindow } from "./inspector/inspector-window";
import { MainWindow } from "./main-window/main-window";
import { ServerProvider } from "./server/provider";
import { useAppearance } from "./shell/appearance";
import { type Route, routeFrom, windowKind } from "./shell/route";
import { SettingsWindow } from "./settings/settings-window";
import { TrayPopover } from "./tray/tray-popover";

function Page({ route, backends }: { readonly route: Route; readonly backends: Backends }) {
  useAppearance(windowKind(route));
  switch (route.window) {
    case "tray":
      return <TrayPopover />;
    case "settings":
      return <SettingsWindow initialPane={route.pane} />;
    case "inspector":
      return <InspectorWindow initialJobId={route.jobId} />;
    case "main":
      return <MainWindow initialView={route.view} library={backends.library} />;
  }
}

const root = document.getElementById("root");
if (root === null) throw new Error("index.html has no #root");
const backends = await backendsFor(window.location.search);
createRoot(root).render(
  <StrictMode>
    <UiProvider>
      <ServerProvider api={backends.server}>
        <Page route={routeFrom(window.location.search)} backends={backends} />
      </ServerProvider>
    </UiProvider>
  </StrictMode>,
);
