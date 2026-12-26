// Lobbies tab (spec §5 view 2): lobby list, create modal with mission
// picker (retail + custom, 1–10 players incl. solo-on-server, join
// password, modifiers), live detail panel fed by /ws/lobbies.

import { useEffect, useMemo, useRef, useState } from "react";
import { api, openLobbyWs } from "../api";
import type { CatalogMission, CatalogUnit, GameplayTuning, LobbyDefaults, LobbyEntityPosition, LobbyKillFeedEntry, LobbyPlayerPosition, LobbyState, MissionDocument, MissionInfo, TuningGroup } from "../types";
import {
  buildMissionMarkers,
  buildMissionPolylines,
  buildMissionUnits,
  liveMapUnits,
  missionContentFocus,
} from "../mapModel";
import TacticalMapCanvas from "../components/TacticalMapCanvas";

interface Props {
  retail: CatalogMission[];
  custom: MissionInfo[];
  onError: (message: string) => void;
}

/** Lobby state badge — Waiting (amber), Running (emerald). */
function StateBadge({ lobby }: { lobby: LobbyState }) {
  const badgeClass = lobby.state === "running"
    ? "bg-emerald-900 text-emerald-200"
    : "bg-amber-900 text-amber-200";
  const badgeLabel = lobby.state === "running" ? "Running" : "Waiting";
  return (
    <span className={`rounded px-1.5 py-0.5 text-[10px] font-semibold ${badgeClass}`}>{badgeLabel}</span>
  );
}

/** Weapon-category tokens in the `modifiers.tuning` wire shape — a checked
 *  box means the category is SUPPRESSED for that group. */
const TUNING_WEAPONS: [string, string][] = [
  ["cannon", "Cannon"],
  ["rockets", "Rockets"],
  ["stingers", "Stingers"],
  ["hellfires", "Hellfires"],
  ["sidewinders", "Sidewinders"],
  ["artillery", "Artillery"],
  ["ground_missiles", "Ground missiles"],
];

type TuningSideKey = "player" | "allies" | "enemies";

const TUNING_SIDES: [TuningSideKey, string][] = [
  ["player", "Player (all human helicopters)"],
  ["allies", "Allies (friendly NPCs)"],
  ["enemies", "Enemies (hostile NPCs)"],
];

const STOCK_GROUP: TuningGroup = { health: 100, range: 100, ammo: 100, weapons: [] };

function stockTuning(): GameplayTuning {
  return { player: { ...STOCK_GROUP }, allies: { ...STOCK_GROUP }, enemies: { ...STOCK_GROUP }, enemy_count: 100 };
}

function playerCountDefault(value: number | undefined, fallback: number): number {
  return value !== undefined && Number.isInteger(value) && value >= 1 && value <= 10 ? value : fallback;
}

const DEATH_POLICY_LABELS: Record<string, string> = {
  manual_respawn: "Infinite Respawns",
  spectate_until_wipe: "Spectate Until Wipe",
  hardcore_wipe: "Hardcore Wipe",
};

function normalizeDeathPolicy(value: unknown): string {
  return typeof value === "string" && Object.prototype.hasOwnProperty.call(DEATH_POLICY_LABELS, value)
    ? value
    : "manual_respawn";
}

function deathPolicyLabel(value: string | undefined): string {
  return DEATH_POLICY_LABELS[normalizeDeathPolicy(value)];
}

/** The mission header byte is the gameplay authority: lobby modes are
 *  selectors over compatible missions, never mission-conversion flags. */
function lobbyModeForMissionType(missionType: number): string {
  return missionType === 1 ? "melee" : "coop";
}

function missionMatchesMode(missionType: number, mode: string): boolean {
  return lobbyModeForMissionType(missionType) === mode;
}

function missionsForMode<T extends { mission_type: number }>(missions: T[], mode: string): T[] {
  return missions.filter((mission) => missionMatchesMode(mission.mission_type, mode));
}

function missionTypeForRef(retail: CatalogMission[], custom: MissionInfo[], missionRef: string): number | null {
  if (missionRef.startsWith("retail:")) {
    const stem = missionRef.slice("retail:".length);
    return retail.find((mission) => mission.stem === stem)?.mission_type ?? null;
  }
  if (missionRef.startsWith("custom:")) {
    const id = missionRef.slice("custom:".length);
    return custom.find((mission) => mission.id === id)?.mission_type ?? null;
  }
  return null;
}

/** Create-dialog state seeded from the server's last-used lobby defaults.
 *  Name, mission, and password always start clean; reusable gameplay and
 *  session choices carry forward. */
function createFormState(defaults: LobbyDefaults | null) {
  const modifiers = defaults?.modifiers ?? {};
  const mode = defaults?.mode === "melee" ? "melee" : "coop";
  const deathPolicy = normalizeDeathPolicy(modifiers.death_policy);
  return {
    name: "New Lobby",
    mode,
    min_players: playerCountDefault(defaults?.min_players, 1),
    max_players: playerCountDefault(defaults?.max_players, 10),
    join_password: "",
    mission: "",
    infinite_ammo: modifiers.infinite_ammo === true,
    invulnerable_players: modifiers.invulnerable_players === true,
    death_policy: deathPolicy,
    enhanced_rockets: defaults?.enhanced_rockets === true,
    enhanced_cannon: defaults?.enhanced_cannon === true,
    enhanced_hellfires: defaults?.enhanced_hellfires === true,
    allow_enhanced_render_distance: defaults?.allow_enhanced_render_distance === true,
    allow_aircraft_selection: defaults?.allow_aircraft_selection === true,
  };
}

/** Percentage choices: health/range 25–400 step 25; ammo adds 0. */
function percentOptions(allowZero: boolean): number[] {
  const options: number[] = [];
  if (allowZero) options.push(0);
  for (let percent = 25; percent <= 400; percent += 25) options.push(percent);
  return options;
}

/** Admin editor for the lobby's START-locked gameplay tuning profile.
 *  Edits are drafted locally and pushed as one validated PUT; the server
 *  clears every ready flag on save so players reconfirm under the new
 *  effective profile. */
function TuningEditor({
  tuning,
  disabled,
  onSave,
}: {
  tuning: GameplayTuning;
  disabled: boolean;
  onSave: (tuningProfile: GameplayTuning) => Promise<void>;
}) {
  const [draft, setDraft] = useState<GameplayTuning>({ ...stockTuning(), ...tuning });
  const [saving, setSaving] = useState(false);
  const [collapsed, setCollapsed] = useState(true);
  useEffect(() => setDraft({ ...stockTuning(), ...tuning }), [tuning]);

  const setGroup = (tuningSide: TuningSideKey, patch: Partial<TuningGroup>) =>
    setDraft((tuningDraft) => ({ ...tuningDraft, [tuningSide]: { ...tuningDraft[tuningSide], ...patch } }));

  const toggleWeapon = (tuningSide: TuningSideKey, weaponToken: string, suppressed: boolean) =>
    setDraft((tuningDraft) => {
      const currentWeapons = tuningDraft[tuningSide].weapons;
      const nextWeapons = suppressed ? [...currentWeapons, weaponToken] : currentWeapons.filter((candidateToken) => candidateToken !== weaponToken);
      return { ...tuningDraft, [tuningSide]: { ...tuningDraft[tuningSide], weapons: nextWeapons } };
    });

  const isStock =
    JSON.stringify(draft.player) === JSON.stringify(STOCK_GROUP) &&
    JSON.stringify(draft.allies) === JSON.stringify(STOCK_GROUP) &&
    JSON.stringify(draft.enemies) === JSON.stringify(STOCK_GROUP) &&
    draft.enemy_count === 100;

  return (
    <div className="space-y-2 rounded border border-neutral-800 bg-neutral-950/60 p-2 text-xs">
      <div className="flex items-center justify-between">
        <button
          type="button"
          onClick={() => setCollapsed((collapsedState) => !collapsedState)}
          className="font-semibold text-neutral-300 hover:text-white"
          title={collapsed ? "Show gameplay tuning" : "Hide gameplay tuning"}
        >
          {collapsed ? "▸" : "▾"} Gameplay tuning
        </button>
        <span className="text-neutral-500">fixed at START · edit clears ready</span>
      </div>
      {!collapsed && (
        <>
      <label className="flex items-center justify-between gap-2 rounded border border-neutral-800 p-2">
        <span>
          <span className="block font-semibold text-neutral-400">Enemy count</span>
          <span className="block text-[10px] text-neutral-500">
            initial hostile placements · above 100% replicates a spread subset nearby
          </span>
        </span>
        <select
          className="rounded border border-neutral-700 bg-neutral-800 px-1 py-0.5"
          value={draft.enemy_count}
          disabled={disabled}
          onChange={(event) => setDraft((tuningDraft) => ({ ...tuningDraft, enemy_count: Number(event.target.value) }))}
        >
          {percentOptions(false).map((percent) => (
            <option key={percent} value={percent}>{percent === 100 ? "100 (stock)" : String(percent)}</option>
          ))}
        </select>
      </label>
      {TUNING_SIDES.map(([tuningSide, sideLabel]) => {
        const tuningGroup = draft[tuningSide];
        return (
          <div key={tuningSide} className="rounded border border-neutral-800 p-2">
            <div className="mb-1 font-semibold text-neutral-400">{sideLabel}</div>
            <div className="mb-1 grid grid-cols-3 gap-2">
              {(
                [
                  ["health", "Health %", false],
                  ["range", "Range %", false],
                  ["ammo", "Ammo %", true],
                ] as [keyof TuningGroup, string, boolean][]
              ).map(([tuningKey, fieldLabel, allowZero]) => (
                <label key={tuningKey} className="block">
                  <span className="block truncate text-neutral-500">{fieldLabel}</span>
                  <select
                    className="mt-0.5 w-full rounded border border-neutral-700 bg-neutral-800 px-1 py-0.5"
                    value={tuningGroup[tuningKey] as number}
                    disabled={disabled}
                    onChange={(event) => setGroup(tuningSide, { [tuningKey]: Number(event.target.value) })}
                  >
                    {percentOptions(allowZero).map((percent) => (
                      <option key={percent} value={percent}>{percent === 100 ? "100 (stock)" : String(percent)}</option>
                    ))}
                  </select>
                </label>
              ))}
            </div>
            <div className="flex flex-wrap gap-x-3 gap-y-0.5">
              {TUNING_WEAPONS.map(([weaponToken, weaponLabel]) => (
                <label key={weaponToken} className="flex items-center gap-1" title={`Suppress ${weaponLabel} for ${sideLabel}`}>
                  <input
                    type="checkbox"
                    checked={tuningGroup.weapons.includes(weaponToken)}
                    disabled={disabled}
                    onChange={(event) => toggleWeapon(tuningSide, weaponToken, event.target.checked)}
                  />
                  no {weaponLabel.toLowerCase()}
                </label>
              ))}
            </div>
          </div>
        );
      })}
      <div className="flex items-center gap-2">
        <button
          disabled={disabled || saving}
          onClick={() => {
            setSaving(true);
            void onSave(draft).finally(() => setSaving(false));
          }}
          className="rounded bg-emerald-600 px-2 py-1 font-semibold disabled:opacity-50"
        >
          {saving ? "Saving…" : "Apply tuning"}
        </button>
        <button
          disabled={disabled || saving || isStock}
          onClick={() => {
            setSaving(true);
            void onSave(stockTuning()).finally(() => setSaving(false));
          }}
          className="rounded border border-neutral-700 px-2 py-1 disabled:opacity-50"
          title="Reset every group to stock"
        >
          Reset to stock
        </button>
        {isStock && <span className="text-neutral-500">current: stock</span>}
      </div>
        </>
      )}
    </div>
  );
}

export default function Lobbies({ retail, custom, onError }: Props) {
  const [lobbies, setLobbies] = useState<LobbyState[]>([]);
  const [selected, setSelected] = useState<number | null>(null);
  const [showCreate, setShowCreate] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  // Synchronous in-flight guard: `creating` state only disables the button
  // after a re-render, so a fast double-click could otherwise POST twice.
  const creatingRef = useRef(false);
  const [lobbyDefaults, setLobbyDefaults] = useState<LobbyDefaults | null>(null);
  const [useSavedTuning, setUseSavedTuning] = useState(true);
  const [createForm, setCreateForm] = useState(() => createFormState(null));

  const refresh = () => {
    api
      .lobbies()
      .then((lobbiesResponse) => setLobbies(lobbiesResponse.lobbies))
      .catch((error) => onError(String(error.message ?? error)));
  };

  const openCreate = () => {
    void api
      .settings()
      .then((settings) => {
        setLobbyDefaults(settings.lobby_defaults);
        setUseSavedTuning(true);
        setCreateForm(createFormState(settings.lobby_defaults));
        setCreateError(null);
        setShowCreate(true);
      })
      .catch((error) => onError(String(error.message ?? error)));
  };

  useEffect(() => {
    refresh();
    const ws = openLobbyWs((lobbyEvent) => {
      if (lobbyEvent.type === "lobby_list") setLobbies(lobbyEvent.lobbies as LobbyState[]);
      else if (lobbyEvent.type === "lobby") {
        const lobbyState = lobbyEvent as unknown as LobbyState;
        setLobbies((currentLobbies) => {
          const lobbyIndex = currentLobbies.findIndex((lobby) => lobby.lobby_id === lobbyState.lobby_id);
          if (lobbyIndex < 0) return [...currentLobbies, lobbyState];
          const nextLobbies = [...currentLobbies];
          nextLobbies[lobbyIndex] = lobbyState;
          return nextLobbies;
        });
      } else if (lobbyEvent.type === "player_positions") {
        const lobbyId = typeof lobbyEvent.lobby_id === "number" ? lobbyEvent.lobby_id : null;
        if (lobbyId !== null && Array.isArray(lobbyEvent.positions)) {
          const positions = lobbyEvent.positions as LobbyPlayerPosition[];
          setLobbies((currentLobbies) => currentLobbies.map((lobby) =>
            lobby.lobby_id === lobbyId ? { ...lobby, positions } : lobby,
          ));
        }
      } else if (lobbyEvent.type === "entity_positions") {
        const lobbyId = typeof lobbyEvent.lobby_id === "number" ? lobbyEvent.lobby_id : null;
        if (lobbyId !== null && Array.isArray(lobbyEvent.entities)) {
          // Same merge the server's cache applies: full emissions replace,
          // delta entries upsert live objects and remove dead ones. A lobby
          // snapshot racing ahead of in-flight deltas can briefly revert
          // movers; the ten-second full resync is the repair for either form.
          const delta = lobbyEvent.entities as LobbyEntityPosition[];
          const full = lobbyEvent.full === true;
          setLobbies((currentLobbies) => currentLobbies.map((lobby) => {
            if (lobby.lobby_id !== lobbyId) return lobby;
            if (full) return { ...lobby, entities: delta.filter((entity) => entity.alive) };
            const merged = new Map((lobby.entities ?? []).map((entity) => [entity.id, entity]));
            for (const entity of delta) {
              if (entity.alive) merged.set(entity.id, entity);
              else merged.delete(entity.id);
            }
            return { ...lobby, entities: [...merged.values()] };
          }));
        }
      } else if (lobbyEvent.type === "kill_feed") {
        const lobbyId = typeof lobbyEvent.lobby_id === "number" ? lobbyEvent.lobby_id : null;
        if (lobbyId !== null && Array.isArray(lobbyEvent.entries)) {
          const entries = lobbyEvent.entries as LobbyKillFeedEntry[];
          setLobbies((currentLobbies) => currentLobbies.map((lobby) => {
            if (lobby.lobby_id !== lobbyId) return lobby;
            const merged = [...(lobby.kill_feed ?? []), ...entries];
            return { ...lobby, kill_feed: merged.slice(-25) };
          }));
        }
      }
    });
    return () => ws.close();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const detail = useMemo(() => lobbies.find((lobby) => lobby.lobby_id === selected) ?? null, [lobbies, selected]);
  const [nameDraft, setNameDraft] = useState("");
  const [sessionEdit, setSessionEdit] = useState<{ mode: string; mission: string } | null>(null);
  useEffect(() => {
    setNameDraft(detail?.name ?? "");
  }, [detail?.lobby_id, detail?.name]);
  useEffect(() => {
    setSessionEdit(null);
  }, [detail?.lobby_id]);

  // Live map data: the `.AI` catalog resolves placement categories/icons,
  // and the mission document itself (`retail:` and `custom:` refs both
  // resolve server-side) supplies static placement blips + routes. Live
  // entity telemetry, when the lobby snapshot carries it, overlays on top.
  const [catalogUnits, setCatalogUnits] = useState<CatalogUnit[]>([]);
  const [missionDoc, setMissionDoc] = useState<MissionDocument | null>(null);

  useEffect(() => {
    api
      .catalogUnits()
      .then((catalogResponse) => setCatalogUnits(catalogResponse.units))
      .catch(() => setCatalogUnits([]));
  }, []);

  useEffect(() => {
    if (!detail?.mission_ref) {
      setMissionDoc(null);
      return;
    }
    let isMounted = true;
    api.getMission(detail.mission_ref).then(
      (missionDocument) => isMounted && setMissionDoc(missionDocument),
      () => isMounted && setMissionDoc(null),
    );
    return () => {
      isMounted = false;
    };
  }, [detail?.mission_ref]);

  const liveTerrain = useMemo(() => {
    if (!detail) return null;
    if (detail.mission_ref.startsWith("retail:")) {
      const missionStem = detail.mission_ref.slice(7);
      const retailMission = retail.find((mission) => mission.stem === missionStem);
      return retailMission ? api.terrainMapUrl(retailMission.terrain_set) : null;
    }
    const colorMapName = missionDoc?.header.color_map ?? "";
    const suffixIndex = colorMapName.toLowerCase().indexOf("_c.pcx");
    return suffixIndex > 0 ? api.terrainMapUrl(colorMapName.slice(0, suffixIndex)) : null;
  }, [detail, retail, missionDoc]);

  const connectedPlayerCount = Math.max(1, Math.min(10, detail?.roster.length ?? 1));
  const running = detail?.state === "running";
  const mapUnits = useMemo(
    () => [
      // While the epoch runs, mobile placements (aircraft/vehicles/player
      // spawns) are represented by the live telemetry layer instead — the
      // static spawn markers only mislead once units move or die. Structures,
      // ordnance placements, and everything immobile stay on the static layer.
      ...buildMissionUnits(missionDoc, catalogUnits, {
        playerCount: connectedPlayerCount,
        includeCategory: running
          ? (category) => category !== "aircraft" && category !== "vehicle" && category !== "player"
          : undefined,
      }),
      ...liveMapUnits(detail),
    ],
    [missionDoc, catalogUnits, detail, connectedPlayerCount, running],
  );
  const mapPolylines = useMemo(() => buildMissionPolylines(missionDoc), [missionDoc]);
  const mapMarkers = useMemo(() => buildMissionMarkers(missionDoc), [missionDoc]);
  const mapFocus = useMemo(
    () => missionContentFocus(missionDoc, { playerCount: connectedPlayerCount }),
    [missionDoc, connectedPlayerCount],
  );

  const create = async () => {
    if (!createForm.mission) {
      setCreateError("pick a mission");
      return;
    }
    if (createForm.min_players < 1 || createForm.max_players > 10 || createForm.min_players > createForm.max_players) {
      setCreateError("players: 1 ≤ min ≤ max ≤ 10");
      return;
    }
    if (creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    setCreateError(null);
    try {
      const created = await api.createLobby({
        name: createForm.name,
        mode: createForm.mode,
        min_players: createForm.min_players,
        max_players: createForm.max_players,
        join_password: createForm.join_password || undefined,
        mission: createForm.mission,
        modifiers: {
          ...(lobbyDefaults?.modifiers ?? {}),
          infinite_ammo: createForm.infinite_ammo,
          invulnerable_players: createForm.invulnerable_players,
          death_policy: createForm.death_policy,
        },
        gameplay_tuning: lobbyDefaults?.gameplay_tuning
          ? ((useSavedTuning ? lobbyDefaults.gameplay_tuning : stockTuning()) as unknown as Record<string, unknown>)
          : undefined,
        enhanced_rockets: createForm.enhanced_rockets,
        enhanced_cannon: createForm.enhanced_cannon,
        enhanced_hellfires: createForm.enhanced_hellfires,
        allow_enhanced_render_distance: createForm.allow_enhanced_render_distance,
        allow_aircraft_selection: createForm.allow_aircraft_selection,
      });
      setShowCreate(false);
      setSelected(created.id);
      onError(""); // clear any stale global error
      refresh();
    } catch (error) {
      setCreateError(error instanceof Error ? error.message : "create failed");
    } finally {
      creatingRef.current = false;
      setCreating(false);
    }
  };

  const createRetail = missionsForMode(retail, createForm.mode);
  const createCustom = missionsForMode(custom, createForm.mode);
  const editMode = sessionEdit?.mode ?? detail?.mode ?? "coop";
  const editRetail = missionsForMode(retail, editMode);
  const editCustom = missionsForMode(custom, editMode);
  const editMission = sessionEdit?.mission ?? detail?.mission_ref ?? "";
  const sessionEditDirty = detail != null && sessionEdit != null
    && (sessionEdit.mode !== detail.mode || sessionEdit.mission !== detail.mission_ref);

  const changeCreateMode = (mode: string) => {
    setCreateForm((form) => {
      const missionType = form.mission ? missionTypeForRef(retail, custom, form.mission) : null;
      const missionCompatible = missionType != null && missionMatchesMode(missionType, mode);
      return { ...form, mode, mission: missionCompatible ? form.mission : "" };
    });
  };

  const changeSessionMode = (mode: string) => {
    if (!detail) return;
    const currentMission = sessionEdit?.mission ?? detail.mission_ref;
    const missionType = missionTypeForRef(retail, custom, currentMission);
    const missionCompatible = missionType != null && missionMatchesMode(missionType, mode);
    setSessionEdit({ mode, mission: missionCompatible ? currentMission : "" });
  };

  const changeSessionMission = (mission: string) => {
    if (!detail) return;
    const nextEdit = { mode: editMode, mission };
    setSessionEdit(nextEdit);
    if (!mission) return;
    void api
      .updateLobby(detail.lobby_id, nextEdit)
      .then(() => {
        setSessionEdit(null);
        refresh();
      })
      .catch((error) => onError(String(error instanceof Error ? error.message : error)));
  };

  return (
    <div className="flex h-full gap-3 p-3">
      <div className="w-80 shrink-0 space-y-2 overflow-y-auto">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-semibold text-neutral-300">Lobbies</h2>
          <button
            onClick={openCreate}
            className="rounded bg-emerald-600 px-3 py-1 text-xs font-semibold hover:bg-emerald-500"
          >
            + Create Lobby
          </button>
        </div>
        {lobbies.length === 0 && <p className="text-xs text-neutral-500">No lobbies. Create one to host a session.</p>}
        {lobbies.map((lobby) => (
          <button
            key={lobby.lobby_id}
            onClick={() => setSelected(lobby.lobby_id)}
            className={`block w-full rounded border p-2 text-left text-xs ${
              selected === lobby.lobby_id ? "border-emerald-500 bg-neutral-800" : "border-neutral-800 bg-neutral-900"
            }`}
          >
            <div className="flex justify-between">
              <span className="font-semibold">{lobby.name}</span>
              <StateBadge lobby={lobby} />
            </div>
            <div className="mt-1 text-neutral-400">
              {lobby.mode} · modern · {lobby.roster.length}/{lobby.max_players} players · {lobby.mission_ref}
              {lobby.password ? " · 🔒" : ""}
            </div>
          </button>
        ))}
      </div>

      <div className="flex-1 overflow-y-auto rounded border border-neutral-800 bg-neutral-900 p-3">
        {!detail ? (
          <p className="text-xs text-neutral-500">Select a lobby.</p>
        ) : (
          <div className="flex h-full min-h-0 flex-col space-y-3">
            <div className="flex items-center justify-between">
              <h3 className="flex items-center gap-2 text-base font-bold">
                #{detail.lobby_id} {detail.name}
                <StateBadge lobby={detail} />
              </h3>
              <div className="space-x-2 text-xs">
                {detail.state !== "running" && (() => {
                  // Mirrors the server's start_threshold_met: clients see
                  // START blocked until every joined player is ready and
                  // the roster reaches min_players. This button stays
                  // enabled — the admin force-start ignores the gate — but
                  // the indicator shows why clients cannot start yet.
                  const readyCount = detail.roster.filter((rosterEntry) => rosterEntry.ready).length;
                  const syncCount = detail.roster.filter((rosterEntry) => rosterEntry.mission_synced === true).length;
                  const allSynced = detail.roster.every((rosterEntry) => rosterEntry.mission_synced === true);
                  const startThresholdMet =
                    detail.roster.length >= Math.max(detail.min_players, 1) &&
                    detail.roster.every((rosterEntry) => rosterEntry.ready);
                  return (
                    <span
                      className={startThresholdMet && allSynced ? "text-emerald-400" : "text-amber-400"}
                      title={
                        allSynced
                          ? startThresholdMet
                            ? "All players ready and synchronized — clients can START"
                            : "Clients see START blocked until everyone readies"
                          : "Force-start is blocked until every player verifies the current mission bundle"
                      }
                    >
                      {syncCount}/{detail.roster.length} synced · {readyCount}/{detail.roster.length} ready
                      {startThresholdMet && allSynced ? "" : allSynced ? " — force start available" : " — synchronizing"}
                    </span>
                  );
                })()}
                {detail.state !== "running" ? (
                  <button
                    disabled={detail.roster.some((rosterEntry) => rosterEntry.mission_synced !== true)}
                    onClick={() => void api.startLobby(detail.lobby_id).then(refresh).catch((error) => onError(String(error.message ?? error)))}
                    className="rounded bg-emerald-600 px-2 py-1 disabled:cursor-not-allowed disabled:opacity-40"
                    title="Force-starts without waiting for READY, but never before every player verifies the current mission bundle"
                  >
                    Launch / Start
                  </button>
                ) : (
                  <button onClick={() => void api.stopLobby(detail.lobby_id).then(refresh)} className="rounded bg-amber-600 px-2 py-1">
                    Stop
                  </button>
                )}
                <button
                  onClick={() => void api.restartLobby(detail.lobby_id).then(refresh)}
                  className="rounded border border-sky-700 px-2 py-1 text-sky-300"
                  title="Restart: stops the epoch, refreshes the mission bundle (custom missions pick up edits), and returns to Waiting — players re-ready for a fresh tick-0 start"
                >
                  Restart Mission
                </button>
                <button onClick={() => void api.deleteLobby(detail.lobby_id).then(() => { setSelected(null); refresh(); })} className="rounded bg-red-700 px-2 py-1">
                  Delete
                </button>
              </div>
            </div>
            {detail.state === "waiting" && (
              <div className="flex items-center gap-2 text-xs">
                <span className="text-neutral-500">name:</span>
                <input
                  className="w-64 rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                  value={nameDraft}
                  maxLength={48}
                  onChange={(event) => setNameDraft(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key !== "Enter") return;
                    const trimmedName = nameDraft.trim();
                    if (!trimmedName || trimmedName === detail.name) return;
                    void api
                      .updateLobby(detail.lobby_id, { name: trimmedName })
                      .then(refresh)
                      .catch((error) => onError(String(error.message ?? error)));
                  }}
                />
                <button
                  disabled={!nameDraft.trim() || nameDraft.trim() === detail.name}
                  onClick={() =>
                    void api
                      .updateLobby(detail.lobby_id, { name: nameDraft.trim() })
                      .then(refresh)
                      .catch((error) => onError(String(error.message ?? error)))
                  }
                  className="rounded border border-neutral-700 px-2 py-1 disabled:opacity-40"
                  title="Rename the waiting lobby; connected clients and the live list update without disconnecting"
                >
                  Rename
                </button>
              </div>
            )}
            <table className="w-full text-xs">
              <thead>
                <tr className="text-left text-neutral-500">
                  <th>slot</th><th>player</th><th>mission sync</th><th>ready</th><th></th>
                </tr>
              </thead>
              <tbody>
                {detail.roster.map((rosterEntry) => (
                  <tr key={rosterEntry.slot} className="border-t border-neutral-800">
                    <td className="py-1">{rosterEntry.slot}</td>
                    <td>{rosterEntry.name}</td>
                    <td
                      className={rosterEntry.mission_synced === true ? "text-emerald-400" : "text-amber-400"}
                      title={rosterEntry.mission_sync_error ?? (rosterEntry.mission_synced === true ? "current mission bundle verified" : "waiting for bundle verification")}
                    >
                      {rosterEntry.mission_synced === true ? "✓ synced" : rosterEntry.mission_sync_error ? "failed" : "syncing"}
                      {rosterEntry.mission_sync_error && (
                        <div className="max-w-64 truncate text-[10px] text-red-400">{rosterEntry.mission_sync_error}</div>
                      )}
                    </td>
                    <td>{rosterEntry.ready ? "✓" : "…"}</td>
                    <td>
                      <button
                        onClick={() => void api.kickPlayer(detail.lobby_id, rosterEntry.slot).then(refresh)}
                        className="text-red-400 hover:underline"
                      >
                        kick
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            {detail.state === "waiting" && (
              <div
                className="flex flex-wrap items-center gap-2 text-xs"
                title="Pick the mode first, then a mission whose header supports it. Applying a mission/mode change clears every player's ready flag."
              >
                <span className="text-neutral-500">mode:</span>
                <select
                  className="rounded border border-neutral-700 bg-neutral-800 px-1 py-0.5"
                  value={editMode}
                  onChange={(event) => changeSessionMode(event.target.value)}
                >
                  <option value="coop">co-op</option>
                  <option value="melee">melee</option>
                </select>
                <span className="text-neutral-500">mission:</span>
                <select
                  className="rounded border border-neutral-700 bg-neutral-800 px-1 py-0.5"
                  value={editMission}
                  onChange={(event) => changeSessionMission(event.target.value)}
                >
                  <option value="">— pick {editMode === "melee" ? "melee" : "co-op"} mission —</option>
                  <optgroup label="Retail">
                    {editRetail.map((mission) => (
                      <option key={mission.stem} value={`retail:${mission.stem}`}>
                        {mission.stem} — {mission.title}
                      </option>
                    ))}
                  </optgroup>
                  <optgroup label="Custom">
                    {editCustom.map((missionInfo) => (
                      <option key={missionInfo.id} value={`custom:${missionInfo.id}`}>
                        {missionInfo.stem} — {missionInfo.title}
                      </option>
                    ))}
                  </optgroup>
                </select>
                {sessionEditDirty && (
                  <button
                    onClick={() => setSessionEdit(null)}
                    className="rounded border border-neutral-700 px-2 py-0.5"
                  >
                    Cancel
                  </button>
                )}
                {sessionEdit && !sessionEdit.mission && (
                  <span className="text-amber-400">choose a compatible mission</span>
                )}
              </div>
            )}
            <div className="flex items-center gap-2 text-xs" title="What happens when a player dies — fixed at START, editable while Waiting">
              <span className="text-neutral-500">respawn rule:</span>
              {detail.state === "waiting" ? (
                <select
                  className="rounded border border-neutral-700 bg-neutral-800 px-1 py-0.5"
                  value={normalizeDeathPolicy(detail.death_policy)}
                  onChange={(event) =>
                    void api
                      .updateLobby(detail.lobby_id, { death_policy: event.target.value })
                      .then(refresh)
                      .catch((error) => onError(String(error.message ?? error)))
                  }
                >
                  <option value="manual_respawn">Infinite Respawns</option>
                  <option value="spectate_until_wipe">Spectate Until Wipe</option>
                  <option value="hardcore_wipe">Hardcore Wipe</option>
                </select>
              ) : (
                <span className="text-neutral-400">{deathPolicyLabel(detail.death_policy)}</span>
              )}
            </div>
            <div className="flex items-center gap-4 text-xs" title="Enhancements are fixed at START — editable only while Waiting">
              <span className="text-neutral-500">enhancements:</span>
              {detail.state === "waiting" ? (
                <>
                  <label className="flex items-center gap-1">
                    <input
                      type="checkbox"
                      checked={detail.enhanced_rockets ?? false}
                      onChange={(event) =>
                        void api
                          .updateLobby(detail.lobby_id, { enhanced_rockets: event.target.checked })
                          .then(refresh)
                          .catch((error) => onError(String(error.message ?? error)))
                      }
                    />
                    enhanced rockets
                  </label>
                  <label className="flex items-center gap-1">
                    <input
                      type="checkbox"
                      checked={detail.enhanced_cannon ?? false}
                      onChange={(event) =>
                        void api
                          .updateLobby(detail.lobby_id, { enhanced_cannon: event.target.checked })
                          .then(refresh)
                          .catch((error) => onError(String(error.message ?? error)))
                      }
                    />
                    enhanced cannon
                  </label>
                  <label className="flex items-center gap-1">
                    <input
                      type="checkbox"
                      checked={detail.enhanced_hellfires ?? false}
                      onChange={(event) =>
                        void api
                          .updateLobby(detail.lobby_id, { enhanced_hellfires: event.target.checked })
                          .then(refresh)
                          .catch((error) => onError(String(error.message ?? error)))
                      }
                    />
                    enhanced hellfires
                  </label>
                  <label className="flex items-center gap-1">
                    <input
                      type="checkbox"
                      checked={detail.allow_enhanced_render_distance ?? false}
                      onChange={(event) =>
                        void api
                          .updateLobby(detail.lobby_id, {
                            allow_enhanced_render_distance: event.target.checked,
                          })
                          .then(refresh)
                          .catch((error) => onError(String(error.message ?? error)))
                      }
                    />
                    allow enhanced render distance
                  </label>
                  <label className="flex items-center gap-1">
                    <input
                      type="checkbox"
                      checked={detail.allow_aircraft_selection ?? false}
                      onChange={(event) =>
                        void api
                          .updateLobby(detail.lobby_id, {
                            allow_aircraft_selection: event.target.checked,
                          })
                          .then(refresh)
                          .catch((error) => onError(String(error.message ?? error)))
                      }
                    />
                    allow aircraft selection
                  </label>
                </>
              ) : (
                <span className="text-neutral-400">
                  {(detail.enhanced_rockets ?? false) ? "enhanced rockets" : "stock rockets"}
                  {" · "}
                  {(detail.enhanced_cannon ?? false) ? "enhanced cannon" : "stock cannon"}
                  {" · "}
                  {(detail.enhanced_hellfires ?? false) ? "enhanced hellfires" : "stock hellfires"}
                  {" · "}
                  {(detail.allow_enhanced_render_distance ?? false)
                    ? "render distance permitted"
                    : "render distance stock"}
                  {" · "}
                  {(detail.allow_aircraft_selection ?? false)
                    ? "aircraft selection"
                    : "comanche only"}
                </span>
              )}
            </div>
            <TuningEditor
              tuning={detail.gameplay_tuning ?? stockTuning()}
              disabled={detail.state !== "waiting"}
              onSave={async (tuningProfile) => {
                try {
                  await api.updateLobby(detail.lobby_id, { gameplay_tuning: tuningProfile as unknown as Record<string, unknown> });
                  refresh();
                } catch (error) {
                  onError(String(error instanceof Error ? error.message : error));
                }
              }}
            />
            <div className="text-xs text-neutral-500">
              modern · outbound drops {detail.outbound_drops ?? 0}
              {detail.modern_stats
                ? ` · epoch t${detail.modern_stats.tick} updates ${detail.modern_stats.update_packets}/${detail.modern_stats.update_bytes}B, resyncs ${detail.modern_stats.resync_requests}, input drops ${detail.modern_stats.input_drops}, overruns ${detail.modern_stats.tick_overruns}`
                : ""}{" "}
              · map tiers for {connectedPlayerCount} connected player{connectedPlayerCount === 1 ? "" : "s"}
            </div>
            {running && (detail.kill_feed?.length ?? 0) > 0 && (
              <div className="max-h-28 shrink-0 overflow-y-auto rounded border border-neutral-800 bg-neutral-950 p-2 font-mono text-[11px] leading-4">
                {[...(detail.kill_feed ?? [])].reverse().map((entry, index) => {
                  const attackerName = entry.attacker_wingman === true
                    ? "Griffin 2-7"
                    : entry.attacker_player != null
                      ? detail.roster.find((rosterEntry) => rosterEntry.slot === entry.attacker_player)?.name ?? `p${entry.attacker_player}`
                      : "AI";
                  const victimName = entry.victim_wingman === true
                    ? "Griffin 2-7"
                    : entry.victim_player != null
                      ? detail.roster.find((rosterEntry) => rosterEntry.slot === entry.victim_player)?.name ?? `p${entry.victim_player}`
                      : missionDoc?.ai_types[entry.victim_type_index] ?? `unit#${entry.victim_type_index}`;
                  const playerInvolved = entry.victim_player != null || entry.attacker_player != null;
                  return (
                    <div
                      key={`${entry.tick}-${index}`}
                      className={entry.victim_player != null ? "text-red-300" : playerInvolved ? "text-neutral-300" : "text-neutral-500"}
                    >
                      <span className="text-neutral-600">t{entry.tick}</span>{" "}
                      {attackerName} <span className="text-neutral-600">▸</span> {victimName}
                    </div>
                  );
                })}
              </div>
            )}
            <TacticalMapCanvas
              terrainUrl={liveTerrain}
              units={mapUnits}
              polylines={mapPolylines}
              markers={mapMarkers}
              mode="live"
              focus={mapFocus}
              focusKey={detail.mission_ref}
              className="min-h-0 flex-1 rounded border border-neutral-800"
            />
          </div>
        )}
      </div>

      {showCreate && (
        <div
          className="fixed inset-0 z-20 flex items-center justify-center bg-black/60"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) setShowCreate(false);
          }}
        >
          <div className="w-96 space-y-3 rounded border border-neutral-700 bg-neutral-900 p-4" onClick={(event) => event.stopPropagation()}>
            <h3 className="font-semibold">Create Lobby</h3>
            <input
              className="w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm"
              value={createForm.name}
              onChange={(event) => setCreateForm({ ...createForm, name: event.target.value })}
            />
            <div className="grid grid-cols-3 gap-2 text-xs">
              <label className="block">
                <span className="block truncate text-neutral-400">mode</span>
                <select className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1" value={createForm.mode} onChange={(event) => changeCreateMode(event.target.value)}>
                  <option value="coop">co-op</option>
                  <option value="melee">melee</option>
                </select>
              </label>
              <label className="block">
                <span className="block truncate text-neutral-400" title="1 = solo-on-server">min players</span>
                <input type="number" min={1} max={10} className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1" value={createForm.min_players} onChange={(event) => setCreateForm({ ...createForm, min_players: Number(event.target.value) })} />
              </label>
              <label className="block">
                <span className="block truncate text-neutral-400">max players</span>
                <input type="number" min={1} max={10} className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1" value={createForm.max_players} onChange={(event) => setCreateForm({ ...createForm, max_players: Number(event.target.value) })} />
              </label>
            </div>
            <select
              className="w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm"
              value={createForm.mission}
              onChange={(event) => setCreateForm({ ...createForm, mission: event.target.value })}
              title="Only missions whose header matches the selected mode are listed"
            >
              <option value="">— pick {createForm.mode === "melee" ? "melee" : "co-op"} mission —</option>
              <optgroup label="Retail">
                {createRetail.map((mission) => (
                  <option key={mission.stem} value={`retail:${mission.stem}`}>
                    {mission.stem} — {mission.title}
                  </option>
                ))}
              </optgroup>
              <optgroup label="Custom">
                {createCustom.map((missionInfo) => (
                  <option key={missionInfo.id} value={`custom:${missionInfo.id}`}>
                    {missionInfo.stem} — {missionInfo.title}
                  </option>
                ))}
              </optgroup>
            </select>
            <p className="text-[10px] text-neutral-500">min 1 = solo-on-server session</p>
            <input
              className="w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-sm"
              placeholder="join password (optional)"
              value={createForm.join_password}
              onChange={(event) => setCreateForm({ ...createForm, join_password: event.target.value })}
            />
            <div className="flex gap-4 text-xs">
              <label className="flex items-center gap-1">
                <input type="checkbox" checked={createForm.infinite_ammo} onChange={(event) => setCreateForm({ ...createForm, infinite_ammo: event.target.checked })} />
                infinite ammo
              </label>
              <label className="flex items-center gap-1">
                <input type="checkbox" checked={createForm.invulnerable_players} onChange={(event) => setCreateForm({ ...createForm, invulnerable_players: event.target.checked })} />
                invulnerable
              </label>
            </div>
            <div className="space-y-1 text-xs" title="Non-oracle enhancements — off keeps stock oracle behavior for every peer">
              <label className="flex items-center gap-1">
                <input
                  type="checkbox"
                  checked={createForm.enhanced_rockets}
                  onChange={(event) => setCreateForm({ ...createForm, enhanced_rockets: event.target.checked })}
                />
                enhanced rockets
                <span className="text-neutral-500">(gameplay — all players need a capable client)</span>
              </label>
              <label className="flex items-center gap-1">
                <input
                  type="checkbox"
                  checked={createForm.enhanced_cannon}
                  onChange={(event) => setCreateForm({ ...createForm, enhanced_cannon: event.target.checked })}
                />
                enhanced cannon
                <span className="text-neutral-500">(gameplay — all players need a capable client)</span>
              </label>
              <label className="flex items-center gap-1">
                <input
                  type="checkbox"
                  checked={createForm.enhanced_hellfires}
                  onChange={(event) => setCreateForm({ ...createForm, enhanced_hellfires: event.target.checked })}
                />
                enhanced hellfires
                <span className="text-neutral-500">(gameplay — all players need a capable client)</span>
              </label>
              <label className="flex items-center gap-1">
                <input
                  type="checkbox"
                  checked={createForm.allow_enhanced_render_distance}
                  onChange={(event) => setCreateForm({ ...createForm, allow_enhanced_render_distance: event.target.checked })}
                />
                allow enhanced render distance
                <span className="text-neutral-500">(visual permission — each client still opts in locally)</span>
              </label>
              <label className="flex items-center gap-1">
                <input
                  type="checkbox"
                  checked={createForm.allow_aircraft_selection}
                  onChange={(event) => setCreateForm({ ...createForm, allow_aircraft_selection: event.target.checked })}
                />
                allow aircraft selection
                <span className="text-neutral-500">(gameplay — off means everyone flies the Comanche)</span>
              </label>
            </div>
            {lobbyDefaults?.gameplay_tuning && (
              <label className="flex items-start gap-2 rounded border border-neutral-800 p-2 text-xs" title="The last lobby's health/range/ammo/weapon tuning is remembered as a server-side default. Turning it off creates this lobby stock and makes stock the new default.">
                <input
                  type="checkbox"
                  className="mt-0.5"
                  checked={useSavedTuning}
                  onChange={(event) => setUseSavedTuning(event.target.checked)}
                />
                <span>
                  use saved gameplay tuning
                  <span className="block text-[10px] text-neutral-500">health/range/ammo/weapon tweaks from the last lobby</span>
                </span>
              </label>
            )}
            <label className="block text-xs" title="What happens when a player dies — locked into the server simulation at mission start">
              <span className="block truncate text-neutral-400">respawn rule</span>
              <select
                className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                value={createForm.death_policy}
                onChange={(event) => setCreateForm({ ...createForm, death_policy: event.target.value })}
              >
                <option value="manual_respawn">Infinite Respawns</option>
                <option value="spectate_until_wipe">Spectate Until Wipe</option>
                <option value="hardcore_wipe">Hardcore Wipe</option>
              </select>
            </label>
            {createError && <p className="text-xs text-red-400">{createError}</p>}
            <div className="flex justify-end gap-2">
              <button onClick={() => setShowCreate(false)} className="rounded border border-neutral-700 px-3 py-1 text-xs">Cancel</button>
              <button disabled={creating} onClick={() => void create()} className="rounded bg-emerald-600 px-3 py-1 text-xs font-semibold disabled:opacity-50">
                {creating ? "Creating…" : "Create"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
