// App shell: session gate → tabbed SPA (Lobbies / Mission Editor / Settings).

import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import type { CatalogMission, CatalogTerrain, CatalogUnit, MissionInfo, SetupStatus } from "./types";
import Gate from "./views/Gate";
import Lobbies from "./views/Lobbies";
import Editor from "./views/Editor";
import Settings from "./views/Settings";

type Tab = "lobbies" | "editor" | "play" | "settings";

export default function App() {
  const [status, setStatus] = useState<SetupStatus | null>(null);
  const [authed, setAuthed] = useState<boolean | null>(null);
  const [tab, setTab] = useState<Tab>("lobbies");
  // The Play iframe lazy-mounts on first visit: the wasm bundle is tens of
  // megabytes and must not load until the user actually opens the tab. Once
  // mounted it stays mounted like every other view, so tabbing away and back
  // does not reset a running game.
  const [playMounted, setPlayMounted] = useState(false);
  useEffect(() => {
    if (tab === "play") setPlayMounted(true);
  }, [tab]);
  const [retail, setRetail] = useState<CatalogMission[]>([]);
  const [custom, setCustom] = useState<MissionInfo[]>([]);
  const [units, setUnits] = useState<CatalogUnit[]>([]);
  const [terrains, setTerrains] = useState<CatalogTerrain[]>([]);
  const [error, setError] = useState<string | null>(null);

  const onError = useCallback((message: string) => setError(message), []);

  const refreshLibrary = useCallback(() => {
    api.missions().then((missionsResponse) => {
      setRetail(missionsResponse.retail);
      setCustom(missionsResponse.custom);
    }).catch(() => undefined);
    api.catalogUnits().then((catalogResponse) => setUnits(catalogResponse.units)).catch(() => undefined);
    api.catalogTerrains().then((catalogResponse) => setTerrains(catalogResponse.terrains)).catch(() => undefined);
  }, []);

  const checkAuth = useCallback(async () => {
    try {
      const statusResponse = await api.setupStatus();
      setStatus(statusResponse);
      await api.me();
      setAuthed(true);
      refreshLibrary();
    } catch {
      setAuthed(false);
    }
  }, [refreshLibrary]);

  useEffect(() => {
    void checkAuth();
  }, [checkAuth]);

  if (authed === null) {
    return <div className="flex h-full items-center justify-center text-neutral-500">…</div>;
  }
  if (!authed || status?.needs_setup) {
    return (
      <Gate
        status={status ?? { auth_required: false, assets_present: false, asset_dir: null, needs_setup: true }}
        authed={authed}
        onDone={() => void checkAuth()}
      />
    );
  }

  return (
    <div className="flex h-full flex-col">
      <header className="flex items-center gap-4 border-b border-neutral-800 px-4 py-2">
        <span className="text-sm font-bold text-emerald-400">Comanche Gold</span>
        <nav className="flex gap-1 text-xs">
          {(
            [
              ["lobbies", "Lobbies"],
              ["editor", "Mission Editor"],
              ["play", "Play"],
              ["settings", "Settings & MCP"],
            ] as const
          ).map(([tabId, tabLabel]) => (
            <button
              key={tabId}
              onClick={() => setTab(tabId)}
              className={`rounded px-3 py-1 ${
                tab === tabId ? "bg-emerald-700 text-white" : "text-neutral-400 hover:text-neutral-200"
              }`}
            >
              {tabLabel}
            </button>
          ))}
        </nav>
        <div className="flex-1" />
        {status && !status.auth_required && (
          <span className="text-xs text-amber-400">admin auth disabled</span>
        )}
        {!status?.assets_present && (
          <span className="text-xs text-amber-400">assets missing — setup mode</span>
        )}
        {status?.auth_required && (
          <button
            onClick={() => void api.logout().then(() => setAuthed(false))}
            className="rounded border border-neutral-700 px-2 py-1 text-xs text-neutral-400"
          >
            log out
          </button>
        )}
      </header>

      {error && (
        <div className="flex items-center justify-between bg-red-950/70 px-4 py-1 text-xs text-red-300">
          {error}
          <button onClick={() => setError(null)} className="text-red-400">✕</button>
        </div>
      )}

      {/* All views stay mounted — switching tabs preserves editor state
          (open mission, selection, palette) instead of remounting. */}
      <main className="min-h-0 flex-1">
        <div className={tab === "lobbies" ? "h-full" : "hidden"}>
          <Lobbies retail={retail} custom={custom} onError={onError} />
        </div>
        <div className={tab === "editor" ? "h-full" : "hidden"}>
          <Editor
            retail={retail}
            custom={custom}
            units={units}
            terrains={terrains}
            onError={onError}
            onLobbyLaunched={() => setTab("lobbies")}
            onLibraryChanged={refreshLibrary}
          />
        </div>
        <div className={tab === "play" ? "h-full" : "hidden"}>
          {playMounted && (
            <iframe src="/play/index.html" title="Play" className="h-full w-full border-0" />
          )}
        </div>
        <div className={tab === "settings" ? "h-full" : "hidden"}>
          <Settings status={status} onError={onError} />
        </div>
      </main>
    </div>
  );
}
