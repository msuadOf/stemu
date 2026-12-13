import { RuntimeAlerts } from "./app/RuntimeDiagnostics.tsx";
import { startRuntimeLog } from "./app/runtime-log.ts";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Provider } from "react-redux";
import { store } from "./store/store";
import App from "./App.tsx";
import { createSessionStartup } from "./host/session-startup.ts";
import { TRADING_E2E_MODE } from "./host/runtime-mode.ts";
import { createBrowserCredentialStore } from "./host/credential-storage.ts";
import { localPreferenceStorage, sessionPreferenceStorage } from "./host/browser-storage.ts";
import { platformSaveFiles } from "./host/save-file-platform.ts";
import { createSaveFileCommands } from "./save/save-file.ts";
import { readLegacyBrowserSave } from "./host/startup-save-storage.ts";
import { RenderErrorBoundary } from "./app/RenderErrorBoundary.tsx";

const persistence = {
  createCredentialStore: createBrowserCredentialStore,
  saveFiles: createSaveFileCommands(platformSaveFiles),
  readLegacy: readLegacyBrowserSave,
  watchlistStorage: localPreferenceStorage,
  pauseStorage: sessionPreferenceStorage,
};

const startup = createSessionStartup(TRADING_E2E_MODE);

export function renderApp(root: HTMLElement): void {
  startRuntimeLog(window);
  createRoot(root).render(
    <StrictMode>
      <RuntimeAlerts />
      <RenderErrorBoundary>
        <Provider store={store}>
          <App persistence={persistence} startup={startup} />
        </Provider>
      </RenderErrorBoundary>
    </StrictMode>,
  );
}
