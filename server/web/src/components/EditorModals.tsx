// Mission Editor dialogs: the retail Save-As fork dialog (also reused
// for stem/title renames) and the new-mission creation dialog.

import { useState } from "react";
import { api } from "../api";
import type { CatalogMission, CatalogTerrain } from "../types";

/** Retail fork dialog — the only path that can touch a retail mission.
 *  Names the custom clone before replaying the pending edit. `rename`
 *  mode reuses it for stem/title edits on custom missions. */
export function SaveAsModal({
  sourceStem,
  sourceTitle,
  rename,
  onCancel,
  onSaved,
  onError,
}: {
  sourceStem: string;
  sourceTitle: string;
  rename?: boolean;
  onCancel: () => void;
  onSaved: (stem: string, title: string) => Promise<void>;
  onError: (msg: string) => void;
}) {
  const [stem, setStem] = useState(rename ? sourceStem : `${sourceStem.slice(0, 6)}E1`);
  const [title, setTitle] = useState(
    rename || !sourceTitle ? sourceTitle || `${sourceStem} (copy)` : `${sourceTitle} (copy)`,
  );
  const [busy, setBusy] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const save = async () => {
    if (!/^[A-Z0-9_-]{4,8}$/i.test(stem)) {
      return setFormError("stem must be 4-8 ASCII letters/digits");
    }
    setBusy(true);
    setFormError(null);
    try {
      await onSaved(stem.toUpperCase(), title);
    } catch (error) {
      setFormError(error instanceof Error ? error.message : "save failed");
    } finally {
      setBusy(false);
    }
  };

  // The backdrop closes on press, not click — a text-selection drag that
  // starts inside a field and ends on the backdrop must not dismiss.
  return (
    <div
      className="fixed inset-0 z-20 flex items-center justify-center bg-black/60"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onCancel();
      }}
    >
      <div className="w-96 space-y-3 rounded border border-neutral-700 bg-neutral-900 p-4" onClick={(event) => event.stopPropagation()}>
        <h3 className="font-semibold">{rename ? "Rename mission" : "Save as new custom mission"}</h3>
        {!rename && (
          <p className="text-xs text-neutral-400">
            <b>{sourceStem}</b> is a retail mission — retail files are never modified. Your edit will be
            applied to this copy instead.
          </p>
        )}
        <label className="block text-xs">
          file stem (4-8 chars)
          <input className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm" value={stem} onChange={(event) => setStem(event.target.value)} autoFocus />
        </label>
        <label className="block text-xs">
          title
          <input className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm" value={title} onChange={(event) => setTitle(event.target.value)} />
        </label>
        {formError && <p className="text-xs text-red-400">{formError}</p>}
        <div className="flex justify-end gap-2">
          <button onClick={onCancel} className="rounded border border-neutral-700 px-3 py-1 text-xs">
            {rename ? "Cancel" : "Cancel edit"}
          </button>
          <button disabled={busy} onClick={() => void save()} className="rounded bg-emerald-600 px-3 py-1 text-xs font-semibold disabled:opacity-50">
            {rename ? "Rename" : "Save copy & apply edit"}
          </button>
        </div>
      </div>
    </div>
  );
}

export function NewMissionModal({
  terrains,
  retail,
  onClose,
  onCreated,
  onError,
}: {
  terrains: CatalogTerrain[];
  retail: CatalogMission[];
  onClose: () => void;
  onCreated: (id: string) => void;
  onError: (msg: string) => void;
}) {
  const [stem, setStem] = useState("CUST01");
  const [title, setTitle] = useState("New Mission");
  const [terrain, setTerrain] = useState(terrains[0]?.stem ?? "");
  const [clone, setClone] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const create = async () => {
    if (!/^[A-Z0-9_-]{4,8}$/i.test(stem)) {
      return setFormError("stem must be 4-8 ASCII letters/digits");
    }
    if (!clone && !terrain) {
      return setFormError("pick a terrain set (or clone a retail mission)");
    }
    setBusy(true);
    setFormError(null);
    try {
      const createdMission = await api.createMission({
        stem: stem.toUpperCase(),
        title,
        terrain: clone ? undefined : terrain,
        clone: clone || undefined,
      });
      onCreated(createdMission.id);
    } catch (error) {
      setFormError(error instanceof Error ? error.message : "create failed");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-20 flex items-center justify-center bg-black/60"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="w-96 space-y-3 rounded border border-neutral-700 bg-neutral-900 p-4" onClick={(event) => event.stopPropagation()}>
        <h3 className="font-semibold">New Mission</h3>
        <label className="block text-xs">
          file stem (4-8 chars)
          <input className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm" value={stem} onChange={(event) => setStem(event.target.value)} />
        </label>
        <label className="block text-xs">
          title
          <input className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm" value={title} onChange={(event) => setTitle(event.target.value)} />
        </label>
        <label className="block text-xs">
          clone a retail mission (optional — overrides terrain)
          <select className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm" value={clone} onChange={(event) => setClone(event.target.value)}>
            <option value="">— blank mission —</option>
            {retail.map((mission) => (
              <option key={mission.stem} value={mission.stem}>{mission.stem} — {mission.title}</option>
            ))}
          </select>
        </label>
        <label className={`block text-xs ${clone ? "opacity-40" : ""}`}>
          terrain set
          <select
            className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm"
            value={terrain}
            onChange={(event) => setTerrain(event.target.value)}
            disabled={!!clone}
          >
            {terrains.map((terrainOption) => (
              <option key={terrainOption.stem} value={terrainOption.stem}>{terrainOption.stem} ({terrainOption.width}×{terrainOption.height})</option>
            ))}
          </select>
        </label>
        {formError && <p className="text-xs text-red-400">{formError}</p>}
        <div className="flex justify-end gap-2">
          <button onClick={onClose} className="rounded border border-neutral-700 px-3 py-1 text-xs">Cancel</button>
          <button disabled={busy} onClick={() => void create()} className="rounded bg-emerald-600 px-3 py-1 text-xs font-semibold disabled:opacity-50">
            Create
          </button>
        </div>
      </div>
    </div>
  );
}
