// Mission Editor tab (spec §5 view 3): left unit palette (click →
// drop-to-place on the map), center <TacticalMapCanvas mode="edit"/>,
// right inspector tabs, top toolbar (Validate / Sim Smoke / Save /
// Launch Lobby / zip+pff export), live MCP-activity toast feed via
// /ws/editor/<id>. Retail missions are read-only on the server — the
// first edit silently forks to a new custom mission (Save-As).

import { useEffect, useMemo, useRef, useState } from "react";
import { api, openEditorWs } from "../api";
import TacticalMapCanvas from "../components/TacticalMapCanvas";
import { SelectionPanel } from "../components/SelectionPanel";
import { NewMissionModal, SaveAsModal } from "../components/EditorModals";
import { PreviewImg, UnitDescription } from "../components/UnitPreview";
import {
  UNIT_COLORS,
  buildMissionMarkers,
  buildMissionPolylines,
  buildMissionUnits,
  missionContentFocus,
  placementLoadsForPlayerCount,
  wrapDelta,
  wrapWorld,
} from "../mapModel";
import {
  CELL_TO_OBJ,
  cellToPos,
  npcRouteLetter,
  splitTriggerRules,
  unitGroupName,
} from "../missionFormat";
import type {
  AuditEntry,
  CatalogMission,
  CatalogTerrain,
  CatalogUnit,
  HeaderDoc,
  MissionDocument,
  MissionInfo,
  NpcRouteDoc,
  ValidationReport,
  WaypointDoc,
} from "../types";

interface Props {
  retail: CatalogMission[];
  custom: MissionInfo[];
  units: CatalogUnit[];
  terrains: CatalogTerrain[];
  onError: (message: string) => void;
  onLobbyLaunched: () => void;
  onLibraryChanged: () => void;
}

/** The heightfield (and its 1024-px color map) repeats every 1024 cells
 *  across the 8192-cell torus — one map pixel is one terrain cell, and one
 *  cell is 2^19 object-position units (position-units spec). World-torus
 *  geometry, team resolution, and retail icon URLs live in ../mapModel;
 *  the wire-format encodings (team bits, route byte, positions, angles,
 *  group letters, trigger rules) live in ../missionFormat. */

const TABS = ["Selection", "Atmosphere", "Loadout", "Routes/Waypoints", "Groups", "Triggers", "Briefing", "Log"] as const;
const ROUTE_LETTERS = "bcdefghijklmnop".split("");
const CATEGORIES = ["player", "aircraft", "vehicle", "structure", "ordnance", "other"] as const;

export default function Editor({ retail, custom, units, terrains, onError, onLobbyLaunched, onLibraryChanged }: Props) {
  const [missionId, setMissionId] = useState<string | null>(null);
  const [doc, setDoc] = useState<MissionDocument | null>(null);
  const [selectedIds, setSelectedIds] = useState<ReadonlySet<number>>(new Set());
  const [tab, setTab] = useState<(typeof TABS)[number]>("Selection");
  const [paletteFilter, setPaletteFilter] = useState("");
  const [paletteCat, setPaletteCat] = useState<string>("all");
  const [placing, setPlacing] = useState<string | null>(null);
  const [stamp, setStamp] = useState(false);
  const [adding, setAdding] = useState<"wp" | `route:${string}` | null>(null);
  const [hiddenCats, setHiddenCats] = useState<Set<string>>(new Set());
  const [hideRoutes, setHideRoutes] = useState(false);
  const [depthMap, setDepthMap] = useState(false);
  /** Player-count preview for the `.POS` cumulative tier gates. Null is
   *  the lossless editor view: every tier at once. */
  const [tierPlayerCount, setTierPlayerCount] = useState<number | null>(1);
  const [report, setReport] = useState<ValidationReport | null>(null);
  const [toasts, setToasts] = useState<{ id: number; text: string }[]>([]);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState<string | null>(null);
  const [showNew, setShowNew] = useState(false);
  const [showRename, setShowRename] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [forkOps, setForkOps] = useState<Record<string, unknown>[] | null>(null);
  const [ruleDrafts, setRuleDrafts] = useState<Record<number, string>>({});
  const [routeLetter, setRouteLetter] = useState("j");
  const [paletteW, setPaletteW] = useState(224);
  const [inspW, setInspW] = useState(288);
  const [dirty, setDirty] = useState(false);
  const [audit, setAudit] = useState<AuditEntry[]>([]);
  const toastId = useRef(0);
  /** Last emitted display position per draggable element — drag deltas
   *  convert to true-cell deltas so the repeat segment is preserved. */
  const unitDisplayPositions = useRef(new Map<number, [number, number]>());
  const markerDisplayPositions = useRef(new Map<string, [number, number]>());

  /** Column resizer: drag a 1-px divider between palette/map/inspector. */
  const startDrag = (mouseEvent: React.MouseEvent, side: "palette" | "inspector") => {
    mouseEvent.preventDefault();
    const startX = mouseEvent.clientX;
    const startWidth = side === "palette" ? paletteW : inspW;
    const onMove = (moveEvent: MouseEvent) => {
      const nextWidth = Math.max(160, Math.min(560, startWidth + (side === "palette" ? 1 : -1) * (moveEvent.clientX - startX)));
      (side === "palette" ? setPaletteW : setInspW)(nextWidth);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const toast = (text: string) => {
    const id = ++toastId.current;
    setToasts((currentToasts) => [...currentToasts.slice(-4), { id, text }]);
    setTimeout(() => setToasts((currentToasts) => currentToasts.filter((toastEntry) => toastEntry.id !== id)), 6000);
  };

  const flash = (text: string) => {
    setStatus(text);
    setTimeout(() => setStatus((currentStatus) => (currentStatus === text ? null : currentStatus)), 4000);
  };

  // Retail mission stems double as palette carriers (`<STEM>_PAL.PCX`);
  // retail `.MIS` music letters group the playlist choices by usage.
  const paletteOptions = useMemo(() => retail.map((catalogMission) => catalogMission.stem), [retail]);
  const musicByLetter = useMemo(() => {
    const missionsByLetter = new Map<string, CatalogMission[]>();
    for (const catalogMission of retail) {
      const letter = catalogMission.music.trim().charAt(0).toUpperCase();
      if (!letter) continue;
      const missionList = missionsByLetter.get(letter) ?? [];
      missionList.push(catalogMission);
      missionsByLetter.set(letter, missionList);
    }
    return missionsByLetter;
  }, [retail]);

  const loadDoc = async (targetMissionId: string, opts?: { keepDirty?: boolean; keepSelection?: boolean }) => {
    try {
      const missionDoc = await api.getMission(targetMissionId);
      setDoc(missionDoc);
      setMissionId(targetMissionId);
      if (!opts?.keepSelection) setSelectedIds(new Set());
      setReport(null);
      setPlacing(null);
      setAdding(null);
      setRuleDrafts({});
      if (!opts?.keepDirty) setDirty(false);
    } catch (error) {
      onError(error instanceof Error ? error.message : "load failed");
    }
  };

  /** Pull the server's audit feed (ops, saves, undos) for this mission. */
  const refreshLog = async () => {
    if (!missionId) {
      setAudit([]);
      return;
    }
    try {
      const auditResponse = await api.audit();
      const bareMissionId = missionId.replace(/^custom:/, "");
      setAudit(auditResponse.entries.filter((entry) => entry.subject === missionId || entry.subject === bareMissionId));
    } catch {
      setAudit([]);
    }
  };

  /** Undo one edit — the server keeps a per-mission snapshot stack. */
  const doUndo = async () => {
    const targetMissionId = missionId;
    if (!targetMissionId || targetMissionId.startsWith("retail:")) {
      flash("nothing to undo");
      return;
    }
    try {
      await api.undoMission(targetMissionId);
      setDirty(true);
      await loadDoc(targetMissionId, { keepDirty: true, keepSelection: true });
      void refreshLog();
    } catch (error) {
      flash(error instanceof Error ? error.message : "undo failed");
    }
  };

  // Esc cancels place/add modes and clears the current selection.
  // Ctrl+Z (outside text fields) undoes the last server-side edit.
  // Delete/Backspace removes every selected placement.
  useEffect(() => {
    const onKey = (keyboardEvent: KeyboardEvent) => {
      if (keyboardEvent.key === "Escape") {
        setPlacing(null);
        setAdding(null);
        setSelectedIds(new Set());
      }
      if ((keyboardEvent.key === "Delete" || keyboardEvent.key === "Backspace") && selectedIds.size > 0) {
        const targetElement = keyboardEvent.target as HTMLElement | null;
        if (targetElement && (targetElement.tagName === "INPUT" || targetElement.tagName === "TEXTAREA" || targetElement.tagName === "SELECT" || targetElement.isContentEditable)) {
          return; // let the field handle its own delete
        }
        keyboardEvent.preventDefault();
        deleteSelected();
      }
      if ((keyboardEvent.key === "z" || keyboardEvent.key === "Z") && (keyboardEvent.ctrlKey || keyboardEvent.metaKey) && !keyboardEvent.shiftKey) {
        const targetElement = keyboardEvent.target as HTMLElement | null;
        if (targetElement && (targetElement.tagName === "INPUT" || targetElement.tagName === "TEXTAREA" || targetElement.tagName === "SELECT" || targetElement.isContentEditable)) {
          return; // let the field's own undo win
        }
        keyboardEvent.preventDefault();
        void doUndo();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [missionId, selectedIds]);

  // The Log tab shows the server's audit feed for the open mission.
  useEffect(() => {
    if (tab === "Log") void refreshLog();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, missionId]);

  // Live MCP diff feed for the open mission.
  useEffect(() => {
    if (!missionId) return;
    const ws = openEditorWs(missionId, (websocketMessage) => {
      if (websocketMessage.type === "edit") {
        const diff = websocketMessage.diff as { op?: string; summary?: string } | undefined;
        const actor = String(websocketMessage.actor ?? "?");
        toast(`${actor}: ${diff?.summary ?? diff?.op ?? "edit"}`);
        void loadDoc(missionId, { keepDirty: true, keepSelection: true });
      } else if (websocketMessage.type === "deleted") {
        toast("mission deleted");
        setDoc(null);
        setMissionId(null);
      }
    });
    return () => ws.close();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [missionId]);

  const terrainStem = useMemo(() => {
    const colorMapName = doc?.header.color_map ?? "";
    const colorMapIndex = colorMapName.toLowerCase().indexOf("_c.pcx");
    return colorMapIndex > 0 ? colorMapName.slice(0, colorMapIndex) : null;
  }, [doc]);

  const sendOp = async (missionOp: Record<string, unknown>, requestedMissionId?: string) => {
    const targetMissionId = requestedMissionId ?? missionId;
    if (!targetMissionId) return;
    if (targetMissionId.startsWith("retail:")) {
      // Retail missions are read-only: ask where to save the forked copy,
      // then replay the op(s) against the new custom mission.
      setForkOps([missionOp]);
      return;
    }
    try {
      const opResponse = await api.missionOp(targetMissionId, missionOp);
      if (opResponse.mission_id !== targetMissionId) {
        // Server-side Save-As fork (defense in depth).
        toast(`edited retail → saved as custom "${opResponse.mission_id}"`);
        setMissionId(opResponse.mission_id);
        onLibraryChanged();
        setDirty(true);
        await loadDoc(opResponse.mission_id);
      } else {
        setDirty(true);
        // The /ws/editor broadcast echoes this op back — one activity entry.
        await loadDoc(targetMissionId, { keepDirty: true, keepSelection: true });
      }
      void refreshLog();
    } catch (error) {
      onError(error instanceof Error ? error.message : "op failed");
    }
  };

  /** Apply several ops in order. On a retail mission the whole batch forks
   *  once — the Save-As dialog replays every op against the new copy. */
  const sendOps = async (missionOps: Record<string, unknown>[]) => {
    if (missionOps.length === 0) return;
    if (missionId?.startsWith("retail:")) {
      setForkOps(missionOps);
      return;
    }
    for (const missionOp of missionOps) await sendOp(missionOp);
  };

  /** Delete every selected placement (Delete key / multi-select panel). */
  const deleteSelected = () => {
    if (!doc || selectedIds.size === 0) return;
    const deleteOps = [...selectedIds].map((unitId) => ({ op: "delete_unit", id: unitId }));
    setSelectedIds(new Set());
    void sendOps(deleteOps);
  };

  // ---- map primitives ---------------------------------------------------

  const mapUnits = useMemo(() => {
    const displayedPositions = new Map<number, [number, number]>();
    const missionUnits = buildMissionUnits(doc, units, {
      includeCategory: (category) => !hiddenCats.has(category),
      playerCount: tierPlayerCount,
      onPlaced: (unitId, cellX, cellY) => displayedPositions.set(unitId, [cellX, cellY]),
    });
    unitDisplayPositions.current = displayedPositions;
    return missionUnits;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc, units, hiddenCats, tierPlayerCount]);

  const tierPlacementCounts = useMemo(() => {
    const total = doc?.placements.length ?? 0;
    const visible = tierPlayerCount == null
      ? total
      : (doc?.placements.filter((placement) => placementLoadsForPlayerCount(placement, tierPlayerCount)).length ?? 0);
    return { visible, total };
  }, [doc, tierPlayerCount]);

  const polylines = useMemo(
    () => buildMissionPolylines(doc, { hide: hideRoutes }),
    [doc, hideRoutes],
  );

  const markers = useMemo(() => {
    const missionMarkers = buildMissionMarkers(doc, { hide: hideRoutes, draggable: !placing });
    const displayedPositions = new Map<string, [number, number]>();
    for (const marker of missionMarkers) {
      if (marker.id != null) displayedPositions.set(marker.id, [marker.x, marker.y]);
    }
    markerDisplayPositions.current = displayedPositions;
    return missionMarkers;
  }, [doc, hideRoutes, placing]);

  /** Content bounds in world cells — the canvas fits this on open. */
  const focus = useMemo(() => missionContentFocus(doc, { playerCount: tierPlayerCount }), [doc, tierPlayerCount]);

  // ---- toolbar actions --------------------------------------------------

  const doValidate = async (simSmoke: boolean) => {
    if (!missionId) return;
    setBusy(true);
    try {
      const validationResponse = await api.validateMission(missionId, simSmoke);
      setReport(validationResponse);
      toast(validationResponse.ok ? `validate OK (${validationResponse.warnings} warnings)` : `validate: ${validationResponse.errors} errors`);
    } catch (error) {
      onError(error instanceof Error ? error.message : "validate failed");
    } finally {
      setBusy(false);
    }
  };

  const doSave = async () => {
    if (!missionId || !doc) return;
    setBusy(true);
    try {
      if (missionId.startsWith("retail:")) {
        // Retail is read-only — PUT forks a Save-As copy.
        const forkResponse = await api.putMission(missionId, doc);
        toast(`saved as new custom mission "${forkResponse.id}"`);
        setMissionId(forkResponse.id);
        onLibraryChanged();
        await loadDoc(forkResponse.id);
      } else {
        const saveResponse = await api.saveMission(missionId);
        flash(`Saved — ${saveResponse.saved.length} bundle files written`);
        setDirty(false);
        onLibraryChanged();
      }
    } catch (error) {
      onError(error instanceof Error ? error.message : "save failed");
    } finally {
      setBusy(false);
    }
  };

  const doLaunch = async () => {
    if (!missionId || !doc) return;
    try {
      await api.createLobby({
        name: `${doc.stem} lobby`,
        mode: doc.header.mission_type === 1 ? "melee" : "coop",
        min_players: 1,
        max_players: 10,
        mission: missionId.startsWith("retail:") ? missionId : `custom:${missionId}`,
      });
      toast("lobby launched");
      onLobbyLaunched();
    } catch (error) {
      onError(error instanceof Error ? error.message : "launch failed");
    }
  };

  const doDeleteMission = async () => {
    if (!missionId || missionId.startsWith("retail:")) return;
    try {
      await api.deleteMission(missionId);
      setConfirmDelete(false);
      setDoc(null);
      setMissionId(null);
      setSelectedIds(new Set());
      setReport(null);
      setDirty(false);
      onLibraryChanged();
    } catch (error) {
      onError(error instanceof Error ? error.message : "delete failed");
    }
  };

  const onMoveUnit = (unitId: number, pointX: number, pointY: number) => {
    if (!doc) return;
    // Delta against the last display position — the placement's true
    // 8192-torus cell (and its repeat segment) is preserved. The same
    // delta applies to every selected unit: the canvas only starts a
    // group drag when the grabbed unit is already in the selection.
    const previousPosition = unitDisplayPositions.current.get(unitId) ?? [pointX, pointY];
    const deltaX = wrapDelta(Math.round(pointX) - Math.round(previousPosition[0]));
    const deltaY = wrapDelta(Math.round(pointY) - Math.round(previousPosition[1]));
    if (deltaX === 0 && deltaY === 0) return;
    setDoc({
      ...doc,
      placements: doc.placements.map((placement) =>
        selectedIds.has(placement.id)
          ? { ...placement, x: (placement.x + deltaX * CELL_TO_OBJ) | 0, z: (placement.z + deltaY * CELL_TO_OBJ) | 0 }
          : placement,
      ),
    });
  };

  const commitMove = (draggedUnitId: number) => {
    if (!doc) return;
    // Commit every selected placement at its dragged position — a group
    // drag moves them all, a single drag just its one unit.
    const selectedPlacementIds = selectedIds.size > 0 ? selectedIds : new Set([draggedUnitId]);
    const ops = [...selectedPlacementIds]
      .map((placementId) => doc.placements.find((placement) => placement.id === placementId))
      .filter((placement): placement is NonNullable<typeof placement> => placement != null)
      .map((placement) => ({ op: "move_unit", id: placement.id, x: placement.x, z: placement.z }));
    void sendOps(ops);
  };

  const onMoveMarker = (markerId: string, pointX: number, pointY: number) => {
    if (!doc) return;
    // Delta in tile space applied to the true cell — dragging across a
    // segment boundary moves the waypoint onto the next repeat.
    const previousPosition = markerDisplayPositions.current.get(markerId) ?? [pointX, pointY];
    const deltaX = wrapDelta(Math.round(pointX) - Math.round(previousPosition[0]));
    const deltaY = wrapDelta(Math.round(pointY) - Math.round(previousPosition[1]));
    if (markerId.startsWith("wp:")) {
      const waypointIndex = Number(markerId.slice(3));
      setDoc({
        ...doc,
        player_waypoints: doc.player_waypoints.map((waypoint, pointIndex) =>
          pointIndex === waypointIndex ? { ...waypoint, x: waypoint.x + deltaX, y: waypoint.y + deltaY } : waypoint,
        ),
      });
    } else if (markerId.startsWith("rt:")) {
      const [, letter, pointIndexText] = markerId.split(":");
      const routePointIndex = Number(pointIndexText);
      setDoc({
        ...doc,
        npc_routes: doc.npc_routes.map((routeDoc) =>
          routeDoc.letter === letter
            ? { ...routeDoc, points: routeDoc.points.map((point, pointIndex) => (pointIndex === routePointIndex ? ([point[0] + deltaX, point[1] + deltaY] as [number, number]) : point)) }
            : routeDoc,
        ),
      });
    }
  };

  const commitMarker = (markerId: string) => {
    if (!doc) return;
    if (markerId.startsWith("wp:")) {
      void sendOp({ op: "set_player_waypoints", waypoints: doc.player_waypoints });
    } else if (markerId.startsWith("rt:")) {
      const letter = markerId.split(":")[1];
      const routeDoc = doc.npc_routes.find((route) => route.letter === letter);
      void sendOp({ op: "set_npc_route", letter, points: routeDoc?.points ?? [] });
    }
  };

  const onMapClick = (pointX: number, pointY: number) => {
    if (!doc) return;
    // Clicks arrive in raw tile coordinates — clicking a terrain repeat
    // writes the absolute cell of that repeat's segment.
    const cellX = wrapWorld(Math.round(pointX));
    const cellY = wrapWorld(Math.round(pointY));
    if (placing) {
      void sendOp({
        op: "place_unit",
        type_index: 0,
        unit_type: placing,
        x: cellToPos(cellX),
        z: cellToPos(cellY),
        snap: true,
        unit_group: 2,
      });
      if (!stamp) setPlacing(null);
      return;
    }
    if (adding === "wp") {
      const waypointNumber = doc.player_waypoints.length + 1;
      void sendOp({
        op: "set_player_waypoints",
        waypoints: [...doc.player_waypoints, { name: `WP${waypointNumber}`, x: cellX, y: cellY }],
      });
      return; // stay in add mode for consecutive waypoints
    }
    if (adding?.startsWith("route:")) {
      const letter = adding.slice(6);
      const routeDoc = doc.npc_routes.find((route) => route.letter === letter);
      void sendOp({ op: "set_npc_route", letter, points: [...(routeDoc?.points ?? []), [cellX, cellY]] });
      return;
    }
    setSelectedIds(new Set());
  };

  // ---- waypoint / route inspectors ---------------------------------------

  const route: NpcRouteDoc | undefined = doc?.npc_routes.find((routeDoc) => routeDoc.letter === routeLetter);
  const setPlayerWaypoints = (waypoints: WaypointDoc[]) =>
    void sendOp({ op: "set_player_waypoints", waypoints });
  const setNpcRoute = (letter: string, points: [number, number][]) =>
    void sendOp({ op: "set_npc_route", letter, points });
  const setWind = (segments: MissionDocument["wind_segments"]) =>
    void sendOp({ op: "set_wind", segments });

  const filteredUnits = useMemo(() => {
    const normalizedFilter = paletteFilter.toLowerCase();
    return units.filter(
      (catalogUnit) =>
        !normalizedFilter ||
        catalogUnit.stem.toLowerCase().includes(normalizedFilter) ||
        catalogUnit.display_name.toLowerCase().includes(normalizedFilter) ||
        catalogUnit.category.includes(normalizedFilter) ||
        catalogUnit.move_verb.toLowerCase().includes(normalizedFilter),
    );
  }, [units, paletteFilter]);

  /** Palette categories present in the catalog, in canonical order. */
  const paletteCats = useMemo(() => {
    const presentCategories = new Set(units.map((catalogUnit) => catalogUnit.category));
    const knownCategories = CATEGORIES.filter((category) => presentCategories.has(category));
    const extraCategories = [...presentCategories].filter((category) => !(CATEGORIES as readonly string[]).includes(category)).sort();
    return [...knownCategories, ...extraCategories];
  }, [units]);

  /** Palette entries grouped by category (or the single filtered one). */
  const paletteGroups = useMemo(() => {
    const categoryOrder = (category: string) => {
      const categoryIndex = (CATEGORIES as readonly string[]).indexOf(category);
      return categoryIndex < 0 ? CATEGORIES.length : categoryIndex;
    };
    const groups = new Map<string, CatalogUnit[]>();
    for (const catalogUnit of filteredUnits) {
      if (paletteCat !== "all" && catalogUnit.category !== paletteCat) continue;
      const categoryUnits = groups.get(catalogUnit.category) ?? [];
      categoryUnits.push(catalogUnit);
      groups.set(catalogUnit.category, categoryUnits);
    }
    return [...groups.entries()].sort(([firstCategory], [secondCategory]) => categoryOrder(firstCategory) - categoryOrder(secondCategory));
  }, [filteredUnits, paletteCat]);

  const selectedUnitId = selectedIds.size === 1 ? [...selectedIds][0] : null;
  const selectedPlacement = selectedUnitId == null ? null : doc?.placements.find((placement) => placement.id === selectedUnitId) ?? null;
  const [openGroup, setOpenGroup] = useState<number | null>(null);

  /** Groups with placements, an NPC route block, or trigger-script references. */
  const groupRows = (() => {
    if (!doc) return [];
    const GROUP_OP_VERBS = new Set([
      "aliv", "alive", "inta", "intact", "dest", "destroyed", "kill", "killed",
      "atta", "attacked", "sees", "wayp", "waypoint",
      "elim", "eliminate", "vapo", "vaporize", "rout", "route", "seta", "setai",
    ]);
    const refs = new Map<string, number>();
    for (const line of doc.trigger_sections[0] ?? []) {
      const parts = line.split(",").map((part) => part.trim());
      const verb = (parts[0] ?? "").toLowerCase();
      if (verb === "enco" || verb === "encounter") {
        for (const groupOperand of [parts[1], parts[2]]) {
          if (groupOperand && /^[A-Z]{1,2}$/.test(groupOperand)) refs.set(groupOperand, (refs.get(groupOperand) ?? 0) + 1);
        }
      } else if (GROUP_OP_VERBS.has(verb)) {
        const groupOperand = parts[1];
        if (groupOperand && /^[A-Z]{1,2}$/.test(groupOperand)) refs.set(groupOperand, (refs.get(groupOperand) ?? 0) + 1);
      }
    }
    const rows = [];
    for (let groupIndex = 0; groupIndex < 64; groupIndex++) {
      const members = doc.placements.filter((placement) => placement.unit_group === groupIndex);
      const name = unitGroupName(groupIndex);
      const routeLetter = npcRouteLetter(groupIndex);
      const routeDoc = routeLetter ? doc.npc_routes.find((route) => route.letter === routeLetter) : undefined;
      const refCount = name ? refs.get(name) ?? 0 : 0;
      if (!members.length && !routeDoc && !refCount) continue;
      const tally = new Map<string, number>();
      for (const memberPlacement of members) {
        const typeName = doc.ai_types[memberPlacement.type_index] ?? "?";
        tally.set(typeName, (tally.get(typeName) ?? 0) + 1);
      }
      const types = [...tally.entries()].map(([typeName, typeCount]) => (typeCount > 1 ? `${typeCount}× ${typeName}` : typeName)).join(", ");
      rows.push({ groupIndex, name, members, route: routeDoc, refCount, types });
    }
    return rows;
  })();

  return (
    <div className="flex h-full flex-col">
      {/* toolbar */}
      <div className="flex items-center gap-2 border-b border-neutral-800 px-3 py-2 text-xs">
        <select
          className="rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
          value={missionId ?? ""}
          onChange={(event) => (event.target.value ? void loadDoc(event.target.value) : null)}
          title="Open a custom mission or browse a retail mission (retail is read-only — first edit forks a copy)"
        >
          <option value="">— open mission —</option>
          <optgroup label="Custom">
            {custom.map((customMission) => (
              <option key={customMission.id} value={customMission.id}>{customMission.stem} — {customMission.title}</option>
            ))}
          </optgroup>
          <optgroup label="Retail (read-only — edits fork a copy)">
            {retail.map((retailMission) => (
              <option key={retailMission.stem} value={`retail:${retailMission.stem}`}>{retailMission.stem} — {retailMission.title}</option>
            ))}
          </optgroup>
        </select>
        <button
          className="rounded border border-neutral-700 px-2 py-1"
          onClick={() => setShowNew(true)}
        >
          + New
        </button>
        {missionId?.startsWith("retail:") && (
          <span className="rounded bg-amber-900/60 px-2 py-0.5 text-amber-300">
            retail — first edit saves a copy
          </span>
        )}
        {missionId && !missionId.startsWith("retail:") && (
          <>
            <button
              className="rounded border border-neutral-700 px-2 py-1"
              title="Rename this custom mission (stem + title)"
              onClick={() => setShowRename(true)}
            >
              Rename…
            </button>
            <button
              className="rounded border border-red-900 px-2 py-1 text-red-300"
              title="Permanently delete this custom mission"
              onClick={() => setConfirmDelete(true)}
            >
              Delete…
            </button>
          </>
        )}
        {missionId && doc && (
          <label
            className="ml-2 flex items-center gap-1 text-neutral-400"
            title="Mission-header multiplayer type. The lobby uses this byte to decide whether the mission is co-op or melee; editing a retail mission forks a custom copy."
          >
            <span>type</span>
            <select
              className="rounded border border-neutral-700 bg-neutral-800 px-1 py-1 text-neutral-200"
              value={doc.header.mission_type}
              onChange={(event) => void sendOp({ op: "set_mission_meta", mission_type: Number(event.target.value) }).then(() => onLibraryChanged())}
            >
              <option value={0}>co-op</option>
              <option value={1}>melee</option>
            </select>
          </label>
        )}
        <label
          className="ml-2 flex items-center gap-1 text-neutral-400"
          title="Preview the cumulative .POS placement tiers loaded at each player count. All tiers is the lossless unfiltered editor view."
        >
          <span>preview</span>
          <select
            className="rounded border border-neutral-700 bg-neutral-800 px-1 py-1 text-neutral-200"
            value={tierPlayerCount == null ? "all" : String(tierPlayerCount)}
            onChange={(event) => setTierPlayerCount(event.target.value === "all" ? null : Number(event.target.value))}
          >
            {Array.from({ length: 10 }, (_, playerIndex) => playerIndex + 1).map((playerCount) => (
              <option key={playerCount} value={playerCount}>
                {playerCount} player{playerCount === 1 ? "" : "s"}
              </option>
            ))}
            <option value="all">all tiers</option>
          </select>
          <span className="min-w-12 text-right text-neutral-500" title="visible placements / total placements">
            {tierPlacementCounts.visible}/{tierPlacementCounts.total}
          </span>
        </label>
        <div className="flex-1" />
        {status && <span className="text-emerald-400">{status}</span>}
        <button
          disabled={!missionId || busy}
          onClick={() => void doValidate(false)}
          className="rounded bg-sky-700 px-3 py-1 font-semibold disabled:opacity-40"
          title="Static checks: type references, routes, trigger compile, terrain files"
        >
          Validate
        </button>
        <button
          disabled={!missionId || busy}
          onClick={() => void doValidate(true)}
          className="rounded bg-sky-900 px-3 py-1 disabled:opacity-40"
          title="Static checks + a 300-tick headless simulation run — catches spawn crashes and runtime misconfiguration"
        >
          + Sim Smoke
        </button>
        <button
          disabled={!missionId || busy || (!dirty && !missionId?.startsWith("retail:"))}
          onClick={() => void doSave()}
          className={`rounded px-3 py-1 font-semibold disabled:opacity-40 ${
            dirty || missionId?.startsWith("retail:") ? "bg-emerald-600 hover:bg-emerald-500" : "bg-neutral-700 text-neutral-400"
          }`}
          title={
            missionId?.startsWith("retail:")
              ? "Save a custom copy of this retail mission"
              : dirty
                ? "Unsaved changes — writes mission.json + the loose .MIS/.POS bundle to disk"
                : "No unsaved changes"
          }
        >
          {missionId?.startsWith("retail:") ? "Save a Copy…" : dirty ? "Save to Server" : "Saved"}
        </button>
        <button
          disabled={!missionId || missionId.startsWith("retail:")}
          onClick={() => void doUndo()}
          className="rounded border border-neutral-700 px-2 py-1 disabled:opacity-40"
          title="Undo the most recent edit (Ctrl+Z) — the server keeps one snapshot per op, 64 deep"
        >
          ↶ Undo
        </button>
        <button
          disabled={!missionId}
          onClick={() => void doLaunch()}
          className="rounded bg-amber-700 px-3 py-1 disabled:opacity-40"
          title="Create a lobby hosting this mission"
        >
          Launch Lobby
        </button>
        <a
          className={`rounded border border-neutral-700 px-2 py-1 ${missionId ? "" : "pointer-events-none opacity-40"}`}
          href={missionId ? api.exportZipUrl(missionId) : "#"}
          download
          title="Download the loose .MIS/.POS/.INF/.JIM/.ORD bundle as zip"
        >
          .zip
        </a>
        <a
          className={`rounded border border-neutral-700 px-2 py-1 ${missionId ? "" : "pointer-events-none opacity-40"}`}
          href={missionId ? api.exportPffUrl(missionId) : "#"}
          download
          title="Download a PFF archive containing the mission bundle"
        >
          .pff
        </a>
      </div>

      <div className="flex min-h-0 flex-1">
        {/* left: palette */}
        <div className="flex shrink-0 flex-col border-r border-neutral-800" style={{ width: paletteW }}>
          <input
            className="m-2 rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-xs"
            placeholder="filter units…"
            value={paletteFilter}
            onChange={(event) => setPaletteFilter(event.target.value)}
          />
          <div className="flex flex-wrap gap-1 px-2 pb-1" title="Show only one layer's placeable objects">
            {["all", ...paletteCats, "routes"].map((paletteCategory) => (
              <button
                key={paletteCategory}
                onClick={() => setPaletteCat(paletteCategory)}
                className={`rounded px-1.5 py-0.5 text-[10px] ${
                  paletteCat === paletteCategory ? "bg-emerald-800 text-white" : "bg-neutral-800 text-neutral-400 hover:text-neutral-200"
                }`}
              >
                {paletteCategory}
              </button>
            ))}
          </div>
          {placing && (
            <div className="mx-2 mb-1 rounded border border-emerald-700 bg-emerald-950/60 px-2 py-1 text-xs text-emerald-300">
              Click the map to place <b>{placing}</b>
              <label className="ml-2 cursor-pointer">
                <input
                  type="checkbox"
                  className="mr-1 align-middle"
                  checked={stamp}
                  onChange={(event) => setStamp(event.target.checked)}
                />
                stamp
              </label>
              <button className="float-right text-neutral-400" title="cancel (Esc)" onClick={() => setPlacing(null)}>✕</button>
            </div>
          )}
          {adding && (
            <div className="mx-2 mb-1 rounded border border-sky-700 bg-sky-950/60 px-2 py-1 text-xs text-sky-300">
              Click the map to append {adding === "wp" ? "a player waypoint" : `a route-${adding.slice(6).toUpperCase()} point`}
              <button className="float-right text-neutral-400" title="done (Esc)" onClick={() => setAdding(null)}>✕</button>
            </div>
          )}
          <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
            {paletteCat === "routes" ? (
              <p className="text-xs text-neutral-500">
                Route points aren't palette objects — pick a group letter in the Routes/Waypoints tab and use
                “+ point on map”, or drag the orange diamonds.
              </p>
            ) : (
              paletteGroups.map(([category, categoryUnits]) => (
                <div key={category} className="mb-2">
                  <div className="sticky top-0 z-10 -mx-2 border-b border-neutral-800 bg-neutral-900 px-2 py-1 text-[10px] font-semibold uppercase tracking-wide text-neutral-500">
                    {category}
                  </div>
                  {categoryUnits.slice(0, 300).map((catalogUnit) => (
                    <button
                      key={catalogUnit.stem}
                      disabled={!doc}
                      onClick={() => {
                        setPlacing(catalogUnit.stem);
                        setSelectedIds(new Set());
                        setTab("Selection");
                      }}
                      className={`mb-1 mt-1 block w-full rounded border px-2 py-1 text-left text-xs disabled:opacity-40 ${
                        placing === catalogUnit.stem
                          ? "border-emerald-500 bg-emerald-950/60"
                          : "border-neutral-800 bg-neutral-900 hover:border-emerald-600"
                      }`}
                      title={`${catalogUnit.display_name}\nclick, then click the map to place`}
                    >
                      <span
                        className="mr-1 inline-block h-2 w-2 rounded-full align-middle"
                        style={{ background: catalogUnit.bad_team ? "#ff5a5a" : catalogUnit.good_team ? "#5aa0ff" : "#ffd75a" }}
                        title={catalogUnit.bad_team ? "hostile (.AI bad_team → Enemy/Red)" : catalogUnit.good_team ? "friendly (.AI good_team → Friendly/Blue)" : "neutral"}
                      />
                      <span className="font-semibold">{catalogUnit.stem}</span>
                      <span className="float-right text-neutral-500">{catalogUnit.move_verb}</span>
                      <div className="truncate text-neutral-400">{catalogUnit.display_name || catalogUnit.category}</div>
                    </button>
                  ))}
                </div>
              ))
            )}
            {paletteCat !== "routes" && filteredUnits.length === 0 && (
              <p className="text-xs text-neutral-600">no units (assets missing?)</p>
            )}
          </div>
        </div>
        <div
          className="w-1 shrink-0 cursor-col-resize bg-neutral-900 hover:bg-emerald-800"
          title="drag to resize"
          onMouseDown={(event) => startDrag(event, "palette")}
        />

        {/* center: map */}
        <div className="relative min-w-0 flex-1">
          {doc ? (
            <>
              <TacticalMapCanvas
                terrainUrl={terrainStem ? api.terrainMapUrl(terrainStem, depthMap ? "depth" : "hillshade") : null}
                units={mapUnits}
                polylines={polylines}
                markers={markers}
                mode="edit"
                placing={!!placing || !!adding}
                selectedIds={selectedIds}
                onSelect={(selectedUnitIds) => setSelectedIds(selectedUnitIds ? new Set(selectedUnitIds) : new Set())}
                onToggleSelect={(unitId) =>
                  setSelectedIds((currentIds) => {
                    const nextIds = new Set(currentIds);
                    if (nextIds.has(unitId)) nextIds.delete(unitId);
                    else nextIds.add(unitId);
                    return nextIds;
                  })
                }
                onMoveUnit={onMoveUnit}
                onCommitMove={commitMove}
                onMoveMarker={onMoveMarker}
                onCommitMarker={commitMarker}
                onMapClick={onMapClick}
                focus={focus}
                focusKey={missionId ?? undefined}
                className="h-full"
              />
              {/* layer filters + view toggle */}
              <div className="absolute left-3 top-3 w-28 space-y-0.5 rounded border border-neutral-700 bg-neutral-900/90 p-2 text-xs">
                <div className="mb-1 font-semibold text-neutral-300">layers</div>
                {CATEGORIES.map((category) => (
                  <label key={category} className="flex cursor-pointer items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={!hiddenCats.has(category)}
                      onChange={(event) =>
                        setHiddenCats((currentHidden) => {
                          const nextHidden = new Set(currentHidden);
                          if (event.target.checked) nextHidden.delete(category);
                          else nextHidden.add(category);
                          return nextHidden;
                        })
                      }
                    />
                    <span style={{ color: UNIT_COLORS[category]?.[0] }}>{category}</span>
                  </label>
                ))}
                <label className="flex cursor-pointer items-center gap-1.5">
                  <input type="checkbox" checked={!hideRoutes} onChange={(event) => setHideRoutes(!event.target.checked)} />
                  <span className="text-sky-300">routes</span>
                </label>
                <label className="mt-1 flex cursor-pointer items-center gap-1.5 border-t border-neutral-800 pt-1">
                  <input type="checkbox" checked={depthMap} onChange={(event) => setDepthMap(event.target.checked)} />
                  <span title="Retail F3 depth map — white is high ground">depth map</span>
                </label>
              </div>
            </>
          ) : (
            <div className="flex h-full items-center justify-center text-sm text-neutral-600">
              Open or create a mission to begin editing.
            </div>
          )}
          {/* MCP activity toasts */}
          <div className="pointer-events-none absolute right-3 top-3 space-y-1">
            {toasts.map((toastEntry) => (
              <div key={toastEntry.id} className="rounded bg-neutral-800/90 px-2 py-1 text-xs text-neutral-200 shadow">
                {toastEntry.text}
              </div>
            ))}
          </div>
          {report && (
            <div className="absolute bottom-3 right-3 max-h-48 w-96 overflow-y-auto rounded border border-neutral-700 bg-neutral-900/95 p-2 text-xs">
              <div className="mb-1 flex items-center justify-between">
                <span className="font-semibold">
                  validate: {report.errors} errors, {report.warnings} warnings
                  {report.sim_smoke && ` · sim ${report.sim_smoke.ticks_run}t digest ${report.sim_smoke.digest.toString(16)}`}
                </span>
                <button onClick={() => setReport(null)} className="text-neutral-500">✕</button>
              </div>
              {report.issues.length === 0 && <div className="text-emerald-400">no issues</div>}
              {report.issues.slice(0, 20).map((validationIssue, issueIndex) => (
                <div key={issueIndex} className={validationIssue.severity === "error" ? "text-red-400" : "text-amber-400"}>
                  [{validationIssue.code}] {validationIssue.message}
                </div>
              ))}
            </div>
          )}
        </div>

        {/* right: inspector */}
        <div
          className="w-1 shrink-0 cursor-col-resize bg-neutral-900 hover:bg-emerald-800"
          title="drag to resize"
          onMouseDown={(event) => startDrag(event, "inspector")}
        />
        <div className="flex shrink-0 flex-col border-l border-neutral-800" style={{ width: inspW }}>
          <div className="flex flex-wrap border-b border-neutral-800 text-xs">
            {TABS.map((tabId) => (
              <button
                key={tabId}
                onClick={() => setTab(tabId)}
                className={`px-2 py-2 ${tab === tabId ? "bg-neutral-800 text-emerald-300" : "text-neutral-400"}`}
              >
                {tabId}
              </button>
            ))}
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto p-2 text-xs">
            {!doc ? (
              <p className="text-neutral-600">nothing open</p>
            ) : tab === "Selection" ? (
              selectedPlacement ? (
                <SelectionPanel
                  doc={doc}
                  p={selectedPlacement}
                  units={units}
                  terrainStem={terrainStem}
                  sendOp={sendOp}
                  onDeleted={() => setSelectedIds(new Set())}
                />
              ) : selectedIds.size > 1 ? (
                /* Mixed-type selection — move/delete only, no shared
                 * property editor. */
                <div className="space-y-2">
                  <div className="font-semibold">{selectedIds.size} units selected</div>
                  <p className="text-neutral-500">
                    Drag any selected unit to move the whole group, or press Delete to remove them. Mixed-type
                    selections don't share an inspector.
                  </p>
                  <button
                    className="rounded bg-red-800 px-2 py-1"
                    onClick={deleteSelected}
                  >
                    Delete {selectedIds.size} units
                  </button>
                </div>
              ) : placing ? (
                /* Palette selection — preview before placing. */
                <div className="space-y-1.5">
                  <div className="font-semibold">{placing}</div>
                  <PreviewImg
                    key={placing}
                    stem={placing}
                    terrain={terrainStem ?? undefined}
                    camo={doc.header.terrain_camo}
                  />
                  {(() => {
                    const placingUnit = units.find((candidateUnit) => candidateUnit.stem === placing);
                    return placingUnit ? <UnitDescription u={placingUnit} /> : null;
                  })()}
                  <p className="text-neutral-500">Click the map to place (Esc cancels).</p>
                </div>
              ) : (
                <p className="text-neutral-500">
                  Click a unit on the map or pick one from the palette on the left. Drag on empty map to box-select
                  several units; shift/ctrl-click toggles one. Overlapping units cycle with repeated clicks.
                </p>
              )
            ) : tab === "Atmosphere" ? (
              <div className="space-y-2">
                <label className="block">
                  camo
                  <select
                    className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                    value={doc.header.terrain_camo}
                    onChange={(event) => void sendOp({ op: "set_atmosphere", terrain_camo: event.target.value })}
                  >
                    <option value="green">green</option>
                    <option value="desert">desert</option>
                    <option value="snow">snow</option>
                  </select>
                </label>
                <label className="block">
                  weather
                  <select
                    className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                    value={doc.header.snowfall}
                    onChange={(event) => void sendOp({ op: "set_atmosphere", snowfall: Number(event.target.value) })}
                  >
                    <option value={0}>clear</option>
                    <option value={1}>snow</option>
                    <option value={2}>rain</option>
                  </select>
                </label>
                <label className="block" title="Mission music playlist: the header letter selects <LETTER>.MPL — each ships pad/flight/combat/dire/loss/win adaptive layers">
                  music
                  <select
                    className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                    value={doc.header.music}
                    onChange={(event) => void sendOp({ op: "set_atmosphere", music: event.target.value })}
                  >
                    {[
                      "A", "B", "C", "D", "E", "N", "S", "R", "Y", "W", "X", "Q", "U", "T", "V",
                    ].map((musicLetter) => {
                      const letterMissions = musicByLetter.get(musicLetter) ?? [];
                      const hint = letterMissions.length
                        ? ` — ${letterMissions.slice(0, 3).map((letterMission) => letterMission.stem).join(", ")}${letterMissions.length > 3 ? ` +${letterMissions.length - 3}` : ""}`
                        : "";
                      return <option key={musicLetter} value={musicLetter}>{musicLetter}.MPL{hint}</option>;
                    })}
                  </select>
                </label>
                <label className="block" title="Master palette carrier: the client derives <MISSION>_PAL.PCX from the mission stem. 'auto' picks a retail mission sharing this terrain; override to inherit a specific mission's palette — the server injects it into the served bundle.">
                  palette
                  <select
                    className="mt-1 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                    value={doc.palette_stem ?? ""}
                    onChange={(event) => void sendOp({ op: "set_atmosphere", palette_stem: event.target.value })}
                  >
                    <option value="">(auto — palette matched by terrain)</option>
                    {paletteOptions.map((paletteStem) => (
                      <option key={paletteStem} value={paletteStem}>{paletteStem}_PAL.PCX</option>
                    ))}
                  </select>
                </label>
                <label className="flex items-center justify-between" title="Line-of-sight radar: blips occlude behind terrain (off = JSTAR-style omniscient radar)">
                  line-of-sight radar
                  <input
                    type="checkbox"
                    checked={doc.header.line_of_sight !== 0}
                    onChange={(event) => void sendOp({ op: "set_atmosphere", line_of_sight: event.target.checked ? 1 : 0 })}
                  />
                </label>
                <div className="pt-1 font-semibold text-neutral-400">
                  wind gusts ({doc.wind_segments.length}/24) — start/stop in seconds
                </div>
                {doc.wind_segments.map((windSegment, segmentIndex) => (
                  <div key={segmentIndex} className="flex items-center gap-1 rounded border border-neutral-800 p-1">
                    <input type="number" className="w-12 rounded border border-neutral-700 bg-neutral-800 px-1" title="start (s)" value={windSegment.start}
                      onChange={(event) => setWind(doc.wind_segments.map((currentSegment, currentIndex) => (currentIndex === segmentIndex ? { ...currentSegment, start: Number(event.target.value) } : currentSegment)))} />
                    <input type="number" className="w-12 rounded border border-neutral-700 bg-neutral-800 px-1" title="stop (s)" value={windSegment.stop}
                      onChange={(event) => setWind(doc.wind_segments.map((currentSegment, currentIndex) => (currentIndex === segmentIndex ? { ...currentSegment, stop: Number(event.target.value) } : currentSegment)))} />
                    <input type="number" className="w-14 rounded border border-neutral-700 bg-neutral-800 px-1" title="heading °" value={windSegment.heading}
                      onChange={(event) => setWind(doc.wind_segments.map((currentSegment, currentIndex) => (currentIndex === segmentIndex ? { ...currentSegment, heading: Number(event.target.value) } : currentSegment)))} />
                    <input type="number" className="w-14 rounded border border-neutral-700 bg-neutral-800 px-1" title="speed" value={windSegment.speed}
                      onChange={(event) => setWind(doc.wind_segments.map((currentSegment, currentIndex) => (currentIndex === segmentIndex ? { ...currentSegment, speed: Number(event.target.value) } : currentSegment)))} />
                    <button className="text-red-400" title="remove gust" onClick={() => setWind(doc.wind_segments.filter((unusedSegment, otherIndex) => otherIndex !== segmentIndex))}>✕</button>
                  </div>
                ))}
                <button
                  className="rounded bg-sky-800 px-2 py-1"
                  title="Retail Wind Manager allows at most 24 gust rows"
                  disabled={doc.wind_segments.length >= 24}
                  onClick={() =>
                    setWind([...doc.wind_segments, { start: 0, stop: 30, heading: 0, speed: 10 }])
                  }
                >
                  + gust
                </button>
              </div>
            ) : tab === "Loadout" ? (
              <LoadoutTab doc={doc} sendOp={sendOp} onSave={doSave} busy={busy} dirty={dirty} />
            ) : tab === "Routes/Waypoints" ? (
              <div className="space-y-2">
                <div className="font-semibold">player waypoints ({doc.player_waypoints.length})</div>
                {doc.player_waypoints.map((waypoint, waypointIndex) => (
                  <div key={waypointIndex} className="flex items-center gap-1 rounded border border-neutral-800 p-1" title="Position is edited by dragging the waypoint diamond on the map">
                    <input
                      className="w-16 rounded border border-neutral-700 bg-neutral-800 px-1"
                      value={waypoint.name}
                      onChange={(event) =>
                        setPlayerWaypoints(doc.player_waypoints.map((currentWaypoint, currentIndex) => (currentIndex === waypointIndex ? { ...currentWaypoint, name: event.target.value } : currentWaypoint)))
                      }
                    />
                    <span className="text-neutral-600">({waypoint.x}, {waypoint.y})</span>
                    <button
                      className="text-sky-400"
                      title="Insert a waypoint halfway to the next one"
                      onClick={() => {
                        const nextWaypoint = doc.player_waypoints[waypointIndex + 1] ?? { x: waypoint.x + 200, y: waypoint.y + 200 };
                        const midpoint = { name: `${waypoint.name}b`, x: (waypoint.x + nextWaypoint.x) >> 1, y: (waypoint.y + nextWaypoint.y) >> 1 };
                        setPlayerWaypoints([...doc.player_waypoints.slice(0, waypointIndex + 1), midpoint, ...doc.player_waypoints.slice(waypointIndex + 1)]);
                      }}
                    >
                      ⊕
                    </button>
                    <button
                      className="text-red-400"
                      onClick={() => setPlayerWaypoints(doc.player_waypoints.filter((unusedWaypoint, otherIndex) => otherIndex !== waypointIndex))}
                    >
                      ✕
                    </button>
                  </div>
                ))}
                <div className="flex gap-2">
                  <button
                    className="rounded bg-sky-800 px-2 py-1"
                    title="Enter add-mode: each map click appends a waypoint (Esc to stop)"
                    onClick={() => setAdding("wp")}
                  >
                    + waypoint on map
                  </button>
                  <button
                    className="rounded border border-neutral-700 px-2 py-1"
                    title="Waypoints can also be dragged on the map directly"
                    onClick={() => toast("drag waypoint diamonds on the map to move them")}
                  >
                    drag on map
                  </button>
                </div>

                <div className="pt-2 font-semibold">
                  NPC routes — units whose route byte is <code>letter*10+ordinal</code> patrol these points
                </div>
                <div className="flex items-center gap-2">
                  <label>group</label>
                  <select
                    className="rounded border border-neutral-700 bg-neutral-800 px-2 py-1"
                    value={routeLetter}
                    onChange={(event) => setRouteLetter(event.target.value)}
                  >
                    {ROUTE_LETTERS.map((routeLetterOption) => (
                      <option key={routeLetterOption} value={routeLetterOption}>
                        {routeLetterOption.toUpperCase()} {doc.npc_routes.some((routeDoc) => routeDoc.letter === routeLetterOption) ? `(${doc.npc_routes.find((routeDoc) => routeDoc.letter === routeLetterOption)!.points.length} pts)` : ""}
                      </option>
                    ))}
                  </select>
                </div>
                {(route?.points ?? []).map(([pointX, pointY], pointIndex) => (
                  <div key={pointIndex} className="flex items-center gap-1 rounded border border-neutral-800 p-1" title="Position is edited by dragging the route diamond on the map">
                    <span className="w-8 text-neutral-500">{pointIndex + 1}</span>
                    <span className="flex-1 text-neutral-600">({pointX}, {pointY})</span>
                    <button className="text-red-400" onClick={() => setNpcRoute(routeLetter, route!.points.filter((unusedPoint, otherIndex) => otherIndex !== pointIndex))}>
                      ✕
                    </button>
                  </div>
                ))}
                <div className="flex gap-2">
                  <button
                    className="rounded bg-sky-800 px-2 py-1"
                    title="Enter add-mode: each map click appends a route point (Esc to stop)"
                    onClick={() => setAdding(`route:${routeLetter}`)}
                  >
                    + point on map
                  </button>
                  {route && (
                    <button className="rounded bg-red-800 px-2 py-1" onClick={() => setNpcRoute(routeLetter, [])}>
                      clear route
                    </button>
                  )}
                </div>
                <p className="text-neutral-600">Route diamonds are draggable on the map.</p>
              </div>
            ) : tab === "Groups" ? (
              <div className="space-y-2">
                <p className="text-neutral-500">
                  Units sharing a <b>unit group</b> byte act as one faction in the script: conditions like{" "}
                  <code>destroyed</code>/<code>intact</code>/<code>encounter</code> and actions like{" "}
                  <code>elim</code>/<code>rout</code>/<code>seta</code> address whole groups by letter. Groups
                  B–P can also own an NPC waypoint route (Routes/Waypoints tab). Assign a unit's group in the
                  Selection tab.
                </p>
                {groupRows.length === 0 && <p className="text-neutral-600">no groups in this mission</p>}
                {groupRows.map((groupRow) => (
                  <div key={groupRow.groupIndex} className="rounded border border-neutral-800 p-1.5">
                    <button
                      className="flex w-full items-center justify-between text-left"
                      onClick={() => setOpenGroup(openGroup === groupRow.groupIndex ? null : groupRow.groupIndex)}
                    >
                      <span className="font-semibold text-sky-300">
                        {openGroup === groupRow.groupIndex ? "▾" : "▸"} group {groupRow.name ?? `?${groupRow.groupIndex}`}
                      </span>
                      <span className="text-neutral-500">
                        {groupRow.members.length} unit{groupRow.members.length === 1 ? "" : "s"}
                        {groupRow.route ? ` · route ${groupRow.route.points.length} pts` : ""}
                        {groupRow.refCount ? ` · ${groupRow.refCount} script ref${groupRow.refCount === 1 ? "" : "s"}` : ""}
                      </span>
                    </button>
                    {groupRow.types && <p className="text-neutral-600">{groupRow.types}</p>}
                    {openGroup === groupRow.groupIndex && (
                      <div className="mt-1 space-y-0.5 border-t border-neutral-800 pt-1">
                        {groupRow.members.map((memberPlacement) => (
                          <button
                            key={memberPlacement.id}
                            className={`block w-full rounded px-1 text-left ${
                              selectedIds.has(memberPlacement.id) ? "bg-neutral-800 text-sky-300" : "text-neutral-400"
                            }`}
                            title={`Select unit #${memberPlacement.id}`}
                            onClick={(event) => {
                              if (event.shiftKey) {
                                setSelectedIds((currentIds) => {
                                  const nextIds = new Set(currentIds);
                                  if (nextIds.has(memberPlacement.id)) nextIds.delete(memberPlacement.id);
                                  else nextIds.add(memberPlacement.id);
                                  return nextIds;
                                });
                              } else {
                                setSelectedIds(new Set([memberPlacement.id]));
                              }
                            }}
                          >
                            #{memberPlacement.id} {doc.ai_types[memberPlacement.type_index] ?? "?"}
                          </button>
                        ))}
                        {groupRow.members.length === 0 && (
                          <p className="text-neutral-600">no placements — script/route only</p>
                        )}
                        {groupRow.name && (
                          <div className="flex gap-1 pt-1">
                            <button
                              className="rounded bg-emerald-800 px-2 py-0.5"
                              title={`Append trigger: if destroyed, ${groupRow.name} then win — required kill`}
                              onClick={() =>
                                void sendOp({ op: "add_trigger", lines: ["if", `destroyed, ${groupRow.name}`, "then", "win"] })
                              }
                            >
                              + required kill
                            </button>
                            <button
                              className="rounded bg-amber-800 px-2 py-0.5"
                              title={`Append trigger: if destroyed, ${groupRow.name} then lose — mission fails if killed`}
                              onClick={() =>
                                void sendOp({ op: "add_trigger", lines: ["if", `destroyed, ${groupRow.name}`, "then", "lose"] })
                              }
                            >
                              + lose if killed
                            </button>
                            {groupRow.groupIndex >= 1 && groupRow.groupIndex <= 15 && (
                              <button
                                className="rounded border border-neutral-700 px-2 py-0.5"
                                title={`Open route ${groupRow.name?.toLowerCase()} in the Routes/Waypoints tab`}
                                onClick={() => {
                                  setRouteLetter(groupRow.name?.toLowerCase() ?? "");
                                  setTab("Routes/Waypoints");
                                }}
                              >
                                route →
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                ))}
              </div>
            ) : tab === "Triggers" ? (
              <div className="space-y-2">
                <p className="text-neutral-500">
                  The mission script is a list of <b>if … then</b> rules. Each rule starts at an{" "}
                  <code>if</code> line and runs until the next <code>if</code>; conditions list what must be
                  true (time, unit destroyed, area entered…), <code>then</code> starts the action lines
                  (win, lose, spawn, message…). Edit a rule's lines and Save to apply; the server
                  compile-checks each rule before accepting it.
                </p>
                <p className="text-neutral-500">
                  <b>Objectives live here</b>, not on the unit: <code>destroyed, K</code> →{" "}
                  <code>win</code> makes group K a required kill ("player goal");{" "}
                  <code>destroyed, K</code> → <code>lose</code> fails the mission when those units die
                  (protect-friendly). <code>intact, K</code> tests survival,{" "}
                  <code>kill, K, n</code> needs n kills.
                </p>
                {(() => {
                  const name = selectedPlacement ? unitGroupName(selectedPlacement.unit_group) : null;
                  return selectedPlacement && name ? (
                    <div className="flex items-center gap-2 rounded border border-neutral-800 p-1.5">
                      <span className="text-neutral-400">
                        selected: group <b className="text-sky-300">{name}</b>
                      </span>
                      <button
                        className="rounded bg-emerald-800 px-2 py-0.5"
                        title={`Append: if destroyed, ${name} then win — group ${name} must die to complete the mission`}
                        onClick={() =>
                          void sendOp({ op: "add_trigger", lines: ["if", `destroyed, ${name}`, "then", "win"] })
                        }
                      >
                        + required kill
                      </button>
                      <button
                        className="rounded bg-amber-800 px-2 py-0.5"
                        title={`Append: if destroyed, ${name} then lose — mission fails if group ${name} is destroyed`}
                        onClick={() =>
                          void sendOp({ op: "add_trigger", lines: ["if", `destroyed, ${name}`, "then", "lose"] })
                        }
                      >
                        + lose if killed
                      </button>
                    </div>
                  ) : null;
                })()}
                {splitTriggerRules(doc.trigger_sections[0] ?? []).map((triggerRule, ruleIndex) => {
                  const ruleDraftText = ruleDrafts[ruleIndex] ?? triggerRule.join("\n");
                  const isRuleDirty = ruleDraftText !== triggerRule.join("\n");
                  return (
                    <div key={ruleIndex} className="rounded border border-neutral-800 p-1.5">
                      <div className="mb-1 flex items-center justify-between">
                        <span className="font-semibold text-neutral-300">rule {ruleIndex + 1}</span>
                        <span className="flex gap-1">
                          <button
                            className="rounded bg-sky-800 px-2 py-0.5 disabled:opacity-40"
                            disabled={!isRuleDirty}
                            title="Compile-check and replace this rule"
                            onClick={() =>
                              void sendOp({ op: "update_trigger", rule_index: ruleIndex, lines: ruleDraftText.split("\n") })
                            }
                          >
                            save
                          </button>
                          <button
                            className="rounded bg-red-800 px-2 py-0.5"
                            title="Delete this rule"
                            onClick={() => void sendOp({ op: "delete_trigger", rule_index: ruleIndex })}
                          >
                            ✕
                          </button>
                        </span>
                      </div>
                      <textarea
                        className="h-20 w-full rounded border border-neutral-700 bg-neutral-900 p-1 font-mono text-[11px]"
                        value={ruleDraftText}
                        onChange={(event) => setRuleDrafts((currentDrafts) => ({ ...currentDrafts, [ruleIndex]: event.target.value }))}
                        spellCheck={false}
                      />
                    </div>
                  );
                })}
                {splitTriggerRules(doc.trigger_sections[0] ?? []).length === 0 && (
                  <p className="text-neutral-600">no trigger rules in this mission</p>
                )}
                <div className="flex gap-2">
                  <button
                    className="rounded bg-sky-800 px-2 py-1"
                    title="Append a rule: at 60s declare victory"
                    onClick={() => void sendOp({ op: "add_trigger", lines: ["if", "time, 60", "then", "win"] })}
                  >
                    + time/win rule
                  </button>
                  <button
                    className="rounded border border-neutral-700 px-2 py-1"
                    title="Append an empty rule skeleton to edit"
                    onClick={() => void sendOp({ op: "add_trigger", lines: ["if", "time, 30", "then", "win"] })}
                  >
                    + skeleton
                  </button>
                </div>
                {doc.trigger_sections.length > 1 && (
                  <p className="text-neutral-600">
                    + {doc.trigger_sections.length - 1} more section(s) not shown
                  </p>
                )}
              </div>
            ) : tab === "Log" ? (
              <div className="space-y-2">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-neutral-400">server log — this mission</span>
                  <button
                    className="rounded border border-neutral-700 px-2 py-0.5"
                    onClick={() => void refreshLog()}
                  >
                    refresh
                  </button>
                </div>
                <div className="space-y-1 font-mono text-[11px]">
                  {[...audit].reverse().map((auditEntry, auditIndex) => (
                    <div key={auditIndex} className="rounded border border-neutral-800 px-1.5 py-1">
                      <span className="text-neutral-500">
                        {new Date(auditEntry.unix * 1000).toLocaleTimeString()} · {auditEntry.actor}
                      </span>{" "}
                      <span className="text-sky-300">{auditEntry.action}</span>{" "}
                      <span className="text-neutral-400">{auditEntry.detail}</span>
                    </div>
                  ))}
                  {audit.length === 0 && (
                    <p className="text-neutral-600">no logged operations for this mission yet</p>
                  )}
                </div>
                <p className="text-neutral-600">
                  Ctrl+Z undoes the most recent edit — the server keeps a snapshot per op (64 deep).
                </p>
              </div>
            ) : (
              <div className="space-y-2">
                <div className="font-semibold">briefing &amp; loading text</div>
                <p className="text-neutral-500">
                  The loading text renders on the "Downloading Mission Parameters" screen — its first
                  non-empty line doubles as the mission's menu title. The game draws it through
                  FONTMGR, so <code>|</code>-escapes are markup, stored verbatim here:
                </p>
                <div className="space-y-0.5 rounded border border-neutral-800 p-1.5 font-mono text-[10px] leading-relaxed">
                  <div><span className="text-sky-300">|w |r |g |b |y |o |l |x |d</span> <span className="text-neutral-500">— text color (white/red/green/blue/yellow/orange/light/grey/dark)</span></div>
                  <div><span className="text-sky-300">|0..|9</span> <span className="text-neutral-500">— font slot select</span></div>
                  <div><span className="text-sky-300">|-</span> <span className="text-neutral-500">— line break · </span><span className="text-sky-300">|&amp;</span> <span className="text-neutral-500">— center · </span><span className="text-sky-300">|&lt; |&gt;</span> <span className="text-neutral-500">— left/right justify</span></div>
                  <div><span className="text-sky-300">|;N</span> <span className="text-neutral-500">— tab to column N/16 · </span><span className="text-sky-300">|,</span> <span className="text-neutral-500">— next tab stop</span></div>
                  <div><span className="text-sky-300">|{`{name.pcx}`}</span> <span className="text-neutral-500">— inline image · </span><span className="text-sky-300">|$@</span> <span className="text-neutral-500">— pilot name · </span><span className="text-sky-300">||</span> <span className="text-neutral-500">— literal pipe</span></div>
                </div>
                <p className="text-neutral-600">
                  Retail example: <code>|.|1|wFort Rucker</code> renders as "Fort Rucker" in white.
                  The <code>.ORD</code> preflight briefing uses the same escapes.
                </p>
                <label className="block pt-1">
                  loading text (one per line)
                  <textarea
                    className="mt-1 h-24 w-full rounded border border-neutral-700 bg-neutral-800 p-1"
                    value={doc.briefing.loading_text.join("\n")}
                    onChange={(event) =>
                      void sendOp({ op: "set_briefing_text", loading_text: event.target.value.split("\n") })
                    }
                  />
                </label>
                <p className="text-neutral-500" title="Radio-message records in the .INF — read-only for now">
                  {Object.keys(doc.briefing.rm_text).length} RM records
                </p>
              </div>
            )}
          </div>
        </div>
      </div>

      {forkOps && missionId?.startsWith("retail:") && doc && (
        <SaveAsModal
          sourceStem={missionId.slice(7)}
          sourceTitle={doc.title}
          onCancel={() => {
            const targetMissionId = missionId;
            setForkOps(null);
            if (targetMissionId) void loadDoc(targetMissionId, { keepSelection: true });
          }}
          onError={onError}
          onSaved={async (stem, title) => {
            try {
              const createResponse = await api.createMission({ stem, title, clone: missionId.slice(7) });
              setMissionId(createResponse.id);
              onLibraryChanged();
              const pendingOps = forkOps;
              setForkOps(null);
              await loadDoc(createResponse.id);
              for (const pendingOp of pendingOps) await sendOp(pendingOp, createResponse.id);
              onLibraryChanged();
            } catch (error) {
              onError(error instanceof Error ? error.message : "save-as failed");
            }
          }}
        />
      )}
      {confirmDelete && missionId && doc && !missionId.startsWith("retail:") && (
        <div
          className="fixed inset-0 z-20 flex items-center justify-center bg-black/60"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) setConfirmDelete(false);
          }}
        >
          <div className="w-80 space-y-3 rounded border border-neutral-700 bg-neutral-900 p-4">
            <h3 className="font-semibold text-red-300">Delete mission</h3>
            <p className="text-xs text-neutral-400">
              Permanently delete custom mission <b className="text-neutral-200">{doc.stem}</b>? This removes the
              stored document and its undo history — it cannot be undone.
            </p>
            <div className="flex justify-end gap-2">
              <button onClick={() => setConfirmDelete(false)} className="rounded border border-neutral-700 px-3 py-1 text-xs">
                Cancel
              </button>
              <button
                onClick={() => void doDeleteMission()}
                className="rounded bg-red-700 px-3 py-1 text-xs font-semibold"
              >
                Delete
              </button>
            </div>
          </div>
        </div>
      )}
      {showRename && missionId && doc && !missionId.startsWith("retail:") && (
        <SaveAsModal
          sourceStem={doc.stem}
          sourceTitle={doc.title}
          rename
          onCancel={() => setShowRename(false)}
          onError={onError}
          onSaved={async (stem, title) => {
            await sendOp({ op: "set_mission_meta", stem, title });
            onLibraryChanged();
            setShowRename(false);
          }}
        />
      )}
      {showNew && (
        <NewMissionModal
          terrains={terrains}
          retail={retail}
          onClose={() => setShowNew(false)}
          onCreated={(newMissionId) => {
            setShowNew(false);
            onLibraryChanged();
            void loadDoc(newMissionId);
          }}
          onError={onError}
        />
      )}
    </div>
  );
}

/** Hardpoint-cycle ordnance families in oracle order with their retail
 *  +/- quantum — Hellfires move by 1, Stingers by 2, rockets by 4, and
 *  each activation consumes one hardpoint slot (preflight spec). */
const LOADOUT_FAMILIES = [
  { key: "hellfire", label: "hellfires", step: 1 },
  { key: "stingers", label: "stingers", step: 2 },
  { key: "rockets", label: "rockets", step: 4 },
] as const;

/** Hardpoints one family count occupies — one slot per cycle step. */
const familySlots = (count: number, step: number) => Math.ceil(count / step);

/** Player loadout editor — mirrors the oracle preflight screen: 6
 *  internal hardpoints plus 8 EFAMS external slots, per-family cycle
 *  quanta, and the EFAMS-off deallocation. `fixed_loadout_suppression`
 *  (the retail "realistic loadout" flag) caps counts to what physically
 *  fits the pylons; unchecked, any byte count is allowed. */
function LoadoutTab({
  doc,
  sendOp,
  onSave,
  busy,
  dirty,
}: {
  doc: MissionDocument;
  sendOp: (op: Record<string, unknown>) => Promise<void>;
  onSave: () => Promise<void>;
  busy: boolean;
  dirty: boolean;
}) {
  const headerDoc = doc.header;
  const realistic = headerDoc.fixed_loadout_suppression !== 0;
  const capacity = headerDoc.show_efams ? 14 : 6;
  const capped = realistic;
  const used =
    familySlots(headerDoc.hellfire, 1) + familySlots(headerDoc.stingers, 2) + familySlots(headerDoc.rockets, 4);

  /** Oracle EFAMS-off behavior: external-slot ordnance is deallocated.
   *  Occupants fill slots lowest-first in reset order (Hellfires,
   *  Stingers, rockets), so the external eight hold whatever landed last
   *  — dropping EFAMS trims rockets first, then Stingers, then Hellfires. */
  const setEfams = (efamsEnabled: boolean) => {
    if (!efamsEnabled) {
      let remainingSlots = 6;
      const keepSlots = (ordnanceCount: number, cycleStep: number) => {
        const keptCount = Math.min(ordnanceCount, remainingSlots * cycleStep);
        remainingSlots -= familySlots(keptCount, cycleStep);
        return keptCount;
      };
      const hellfire = keepSlots(headerDoc.hellfire, 1);
      const stingers = keepSlots(headerDoc.stingers, 2);
      const rockets = keepSlots(headerDoc.rockets, 4);
      if (hellfire !== headerDoc.hellfire || stingers !== headerDoc.stingers || rockets !== headerDoc.rockets) {
        void sendOp({ op: "set_loadout_limits", hellfire, stingers, rockets });
      }
    }
    void sendOp({ op: "set_atmosphere", show_efams: efamsEnabled });
  };

  const step = (limitKey: keyof HeaderDoc, cycleStep: number, direction: number) =>
    void sendOp({
      op: "set_loadout_limits",
      [limitKey]: Math.max(0, (doc.header[limitKey] as number) + cycleStep * direction),
    });

  return (
    <div className="space-y-2">
      <p className="text-neutral-500">Player starting stores — the retail New/Edit Mission loadout group.</p>
      <label
        className="flex items-center justify-between"
        title="Realistic loadout — ordnance counts are capped to what physically fits the hardpoints (6 internal, +8 with EFAMS); unchecked allows any count"
      >
        realistic loadout
        <input
          type="checkbox"
          checked={realistic}
          onChange={(event) =>
            void sendOp({ op: "set_atmosphere", fixed_loadout_suppression: event.target.checked ? 1 : 0 })
          }
        />
      </label>
      <label
        className="flex items-center justify-between"
        title="EFAMS pylons — enables the 8 external hardpoints; unchecking deallocates their ordnance"
      >
        EFAMS pylons
        <input type="checkbox" checked={headerDoc.show_efams} onChange={(event) => setEfams(event.target.checked)} />
      </label>
      <div className="flex items-center justify-between pt-1">
        <span className="font-semibold text-neutral-400">ordnance</span>
        <span className={`text-xs ${capped && used > capacity ? "text-red-400" : "text-neutral-500"}`}>
          {capped ? `hardpoints ${used}/${capacity}` : `hardpoints ${used} (uncapped)`}
        </span>
      </div>
      {LOADOUT_FAMILIES.map(({ key: limitKey, label, step: cycleStep }) => {
        const ordnanceCount = headerDoc[limitKey as keyof HeaderDoc] as number;
        const canAdd = (!capped || used < capacity) && ordnanceCount < 255;
        return (
          <div key={limitKey} className="flex items-center justify-between">
            <span>{label}</span>
            <span className="flex items-center gap-1">
              <button
                className="w-6 rounded bg-neutral-800 disabled:text-neutral-600"
                disabled={ordnanceCount <= 0}
                onClick={() => step(limitKey, cycleStep, -1)}
                title={`−${cycleStep}`}
              >
                −
              </button>
              <input
                type="number"
                className="w-16 rounded border border-neutral-700 bg-neutral-800 px-2 py-0.5"
                value={ordnanceCount}
                onChange={(event) =>
                  void sendOp({ op: "set_loadout_limits", [limitKey]: Math.max(0, Number(event.target.value)) })
                }
              />
              <button
                className="w-6 rounded bg-neutral-800 disabled:text-neutral-600"
                disabled={!canAdd}
                onClick={() => step(limitKey, cycleStep, 1)}
                title={`+${cycleStep}`}
              >
                +
              </button>
            </span>
          </div>
        );
      })}
      <div className="pt-1 font-semibold text-neutral-400">other stores</div>
      {(
        [
          ["cannon_rounds", "cannon rounds", "cannon ammunition — no hardpoint cost"],
          ["artillery", "artillery strikes", "off-map artillery barrages the player can call"],
          ["wingmen", "wingman aircraft", "AI Comanche companions that fly alongside and take orders"],
        ] as const
      ).map(([limitKey, label, tip]) => (
        <label key={limitKey} className="flex items-center justify-between" title={tip}>
          <span>{label}</span>
          <input
            type="number"
            className="w-16 rounded border border-neutral-700 bg-neutral-800 px-2 py-0.5"
            value={headerDoc[limitKey as keyof HeaderDoc] as number}
            onChange={(event) =>
              void sendOp({ op: "set_loadout_limits", [limitKey]: Math.max(0, Number(event.target.value)) })
            }
          />
        </label>
      ))}
      <button
        className={`mt-1 w-full rounded px-2 py-1 text-sm ${dirty ? "bg-emerald-600 hover:bg-emerald-500" : "bg-neutral-800 text-neutral-500"}`}
        disabled={busy || !dirty}
        onClick={() => void onSave()}
      >
        {dirty ? "Save loadout to server" : "Saved"}
      </button>
      {capped && used > capacity && (
        <p className="text-red-400/80">
          over capacity — trim ordnance or enable EFAMS pylons
        </p>
      )}
    </div>
  );
}


