// Shared mission→map model: world-cell geometry on the 8192-cell torus
// (the 1024-cell terrain tile repeats 8×8), team resolution from packed
// `team_bits` + `.AI` flags, retail `Editor.exe` icon URLs, and the
// placement → MapUnitT / MapPolyT / MapMarkerT builders shared by the
// Mission Editor (edit mode) and the Lobbies live map.

import type { CatalogUnit, MissionDocument, Placement } from "./types";
import type { MapMarkerT, MapPolyT, MapUnitT } from "./components/TacticalMapCanvas";
import {
  ANGLE_U32_MAX,
  decodeRouteByte,
  degToFullCircle,
  posToCell,
  radiansToFullCircle,
  teamOverrideBits,
} from "./missionFormat";

/** World space is the 8192-cell torus — display positions are absolute
 *  cells (each object draws once at its true position). */
export const WORLD_CELLS = 8192;
export const wrapWorld = (value: number) => ((value % WORLD_CELLS) + WORLD_CELLS) % WORLD_CELLS;
/** Shortest signed delta on the world torus — converts a drag distance
 *  (or a path-leg difference) into the shortest-crossing true delta. */
export const wrapDelta = (delta: number) => {
  let wrappedDelta = delta % WORLD_CELLS;
  if (wrappedDelta > WORLD_CELLS / 2) wrappedDelta -= WORLD_CELLS;
  if (wrappedDelta < -WORLD_CELLS / 2) wrappedDelta += WORLD_CELLS;
  return wrappedDelta;
};
/** Path where each leg takes the shortest wrap: a chain crossing the
 *  8192-cell seam draws through the edge instead of jumping back
 *  across the world. */
export const unwrapPath = (points: readonly (readonly [number, number])[]): [number, number][] => {
  const unwrapped: [number, number][] = [];
  for (let pointIndex = 0; pointIndex < points.length; pointIndex++) {
    const [pointX, pointY] = points[pointIndex];
    if (pointIndex === 0) {
      unwrapped.push([wrapWorld(pointX), wrapWorld(pointY)]);
    } else {
      const [previousPointX, previousPointY] = points[pointIndex - 1];
      const [unwrappedX, unwrappedY] = unwrapped[pointIndex - 1];
      unwrapped.push([
        unwrappedX + wrapDelta(pointX - previousPointX),
        unwrappedY + wrapDelta(pointY - previousPointY),
      ]);
    }
  }
  return unwrapped;
};

export const UNIT_COLORS: Record<string, [string, string]> = {
  player: ["#50dc78", "#f0fff0"],
  aircraft: ["#78beff", "#e6f5ff"],
  vehicle: ["#ffbe5a", "#fff0d2"],
  structure: ["#c8c8c8", "#fafafa"],
  ordnance: ["#ff5a5a", "#ffdcd2"],
  other: ["#dcdcdc", "#fafafa"],
};

export const START_POSITION_COLOR = "#16995f";

/** Retail moving-map pen colors, byte-decoded from the oracle's standard
 *  color table (`comanche/src/mission_session/mfd_tads.rs` +
 *  `comanche/src/mfd.rs::draw_map_objects`): hostile objects scan red,
 *  scanned friendlies green, player-team/mission-critical objects cyan
 *  (overriding the scan pens), everything else gray, and velocity-vector
 *  strokes dim gray. */
export const MAP_PEN = {
  hostile: "#ff6767",
  scanValid: "#33ff33",
  friendly: "#33cbff",
  normal: "#c1c1c1",
  velocity: "#a1a1a1",
} as const;

/** Map pen color for a team side — red team hostile, blue-team AI
 *  friendlies scan green, neutral/both unscanned gray. Player-team
 *  aircraft (humans, wingmen) override to the cyan mission/player pen at
 *  the call site, matching the oracle's `mission_or_player` precedence. */
export const teamPenColor = (team: TeamSide): string =>
  team === "red" ? MAP_PEN.hostile : team === "blue" ? MAP_PEN.scanValid : MAP_PEN.normal;

/** Retail moving-map object glyph: the oracle draws font character
 *  `object_class + 1` — class 0 generic boxed-X, 1 tracked vehicles,
 *  2 fixed-wing, 3 helicopters, 4 guns, 5 missile launchers, 6 the FARP.
 *  Served white-on-transparent at `/api/map-glyphs/{code}` and tinted
 *  client-side with the team pen color. */
export const mapGlyphUrl = (objectClass: number | undefined | null): string | undefined =>
  objectClass === undefined || objectClass === null || objectClass < 0 || objectClass > 30
    ? undefined
    : `/api/map-glyphs/${Math.round(objectClass) + 1}`;

/** Effective faction of a placement: the packed `team_bits` override
 *  (0x40 Enemy/Red, 0x80 Friendly/Blue, 0xc0 both) wins; `0x00` inherits
 *  the `.AI` template's good/bad team flags, else Neutral. */
export type TeamSide = "red" | "blue" | "neutral" | "both";
export const TEAM_META: Record<TeamSide, { label: string; short: string; color: string }> = {
  red: { label: "Enemy / Red", short: "Enemy", color: "#ff5a5a" },
  blue: { label: "Friendly / Blue", short: "Friendly", color: "#5aa0ff" },
  neutral: { label: "Neutral", short: "Neutral", color: "#ffd75a" },
  both: { label: "Both teams", short: "Both", color: "#c07aff" },
};
export const effectiveTeam = (placement: { team_bits: number }, catalogUnit?: CatalogUnit): TeamSide => {
  const teamOverride = teamOverrideBits(placement.team_bits);
  if (teamOverride === 0x40) return "red";
  if (teamOverride === 0x80) return "blue";
  if (teamOverride === 0xc0) return "both";
  if (catalogUnit?.bad_team) return "red";
  if (catalogUnit?.good_team) return "blue";
  return "neutral";
};

/** Retail `Editor.exe` map bitmaps, composed to RGBA PNGs and served at
 *  `/api/icons/{STEM}`. Family from category + name hints, team color
 *  from `.AI` flags (good=blue, bad=red, neutral=yellow), and cardinal
 *  facing from yaw — the retail art ships N/S/W/E as suffixes 1/2/3/4.
 *  Oracle yaw increases toward world -x (west on the map), so the positive
 *  quadrant selects the west-facing bitmap; treating it as compass-east
 *  mirrored every east/west vehicle icon. */
const ICON_FACING = [1, 3, 2, 4]; // yaw quadrant N,positive,S,negative → retail suffix
const iconFacing = (yaw: number) =>
  ICON_FACING[Math.round((((yaw / ANGLE_U32_MAX) * 360) % 360 + 360) % 360 / 90) % 4];

export const unitIconUrl = (
  catalogUnit: CatalogUnit | undefined,
  category: string,
  yaw: number,
  team: TeamSide = "neutral",
): string | undefined => {
  const facingIndex = iconFacing(yaw);
  const prefix = team === "red" ? "RED" : team === "blue" ? "BLUE" : "YELLOW";
  const iconKey = `${catalogUnit?.stem ?? ""}|${catalogUnit?.display_name ?? ""}`.toUpperCase();
  const stem = (() => {
    switch (category) {
      case "player":
        return `BLUE_COPTER${facingIndex}`;
      case "aircraft":
        return `${prefix}_${catalogUnit?.move_verb === "WING" ? "JET" : "COPTER"}${facingIndex}`;
      case "vehicle":
        if (/MLRS|MRL|ROCKET LAUNCH/.test(iconKey)) return `${prefix}_MLRS${facingIndex}`;
        if (/ART|HOWITZ|MORT/.test(iconKey)) return `${prefix}_ART${facingIndex}`;
        return `${prefix[0]}TANK${facingIndex}`;
      case "structure":
        if (/AIRBASE|AIRFIELD/.test(iconKey)) return `AIRBASE${prefix[0]}`;
        return `${prefix[0]}STRUCTURE`;
      case "ordnance":
        if (/NUKE/.test(iconKey)) return `${prefix}_NUKE`;
        return `${prefix[0]}MINE`;
      default:
        if (/NEST/.test(iconKey)) return `${prefix}_NEST`;
        if (/TREE|OAK|PINE|PALM|BUSH/.test(iconKey)) return "TREE1";
        if (/OIL.*TANK|FUEL/.test(iconKey)) return "OILTANK";
        if (/TOWER|TWR/.test(iconKey)) return "OILTOWER";
        return undefined;
    }
  })();
  return stem ? `/api/icons/${stem}` : undefined;
};

/** Catalog lookup for a placement's `.AI` type stem (case-insensitive,
 *  matching the editor palette). */
export const catalogUnitFor = (
  missionDoc: MissionDocument | null | undefined,
  units: CatalogUnit[],
  typeIndex: number,
): CatalogUnit | undefined => {
  const typeStem = missionDoc?.ai_types[typeIndex];
  return units.find((catalogUnit) => catalogUnit.stem.toUpperCase() === typeStem?.toUpperCase());
};

export const placementCategory = (
  missionDoc: MissionDocument | null | undefined,
  units: CatalogUnit[],
  placement: Placement,
): string => catalogUnitFor(missionDoc, units, placement.type_index)?.category ?? "other";

export const startPositionSlots = (
  missionDoc: MissionDocument | null | undefined,
  units: CatalogUnit[],
): Map<number, number> => {
  const slots = new Map<number, number>();
  let count = 0;
  for (const placement of missionDoc?.placements ?? []) {
    const catalogUnit = catalogUnitFor(missionDoc, units, placement.type_index);
    const typeStem = missionDoc?.ai_types[placement.type_index] ?? "";
    if (catalogUnit?.move_verb.toUpperCase() === "EDIT" || typeStem.toUpperCase() === "STARTPOS") {
      count += 1;
      slots.set(placement.id, count);
    }
  }
  return slots;
};

/** Oracle `.POS` player-count gate: tier 0 is the always-loaded segment,
 *  tier 1 is added for two players, tier 2 for three, and so on through
 *  the ten-player table. Counts outside the supported table clamp to its
 *  ends; `null`/`undefined` in callers means the editor's ungated view. */
export const placementLoadsForPlayerCount = (placement: Placement, playerCount: number): boolean => {
  const clampedCount = Math.max(1, Math.min(10, Math.trunc(playerCount)));
  return placement.tier < clampedCount;
};

/** Mission placements → map glyphs. Object positions are fixed-point:
 *  `posToCell` (`pos >> 19`) yields the world cell (position-units spec). `onPlaced`
 *  reports each placement's wrapped cell so callers can keep a
 *  placement-id → cell lookup for drag handling. */
export function buildMissionUnits(
  missionDoc: MissionDocument | null | undefined,
  units: CatalogUnit[],
  opts?: {
    includeCategory?: (category: string) => boolean;
    /** Active player-count preview; omit or pass null for all tiers. */
    playerCount?: number | null;
    onPlaced?: (placementId: number, worldX: number, worldY: number) => void;
  },
): MapUnitT[] {
  const startSlots = startPositionSlots(missionDoc, units);
  return (missionDoc?.placements ?? [])
    .filter((placement) => opts?.playerCount == null || placementLoadsForPlayerCount(placement, opts.playerCount))
    .filter((placement) => !opts?.includeCategory || opts.includeCategory(placementCategory(missionDoc, units, placement)))
    .map((placement) => {
      const catalogUnit = catalogUnitFor(missionDoc, units, placement.type_index);
      const category = catalogUnit?.category ?? "other";
      const [, outline] = UNIT_COLORS[category] ?? UNIT_COLORS.other;
      const team = effectiveTeam(placement, catalogUnit);
      const { group, ordinal } = decodeRouteByte(placement.route);
      const groupLabel = placement.route
        ? ` ${String.fromCharCode(97 + group).toUpperCase()}${ordinal}`
        : "";
      const cellX = wrapWorld(posToCell(placement.x));
      const cellY = wrapWorld(posToCell(placement.z));
      opts?.onPlaced?.(placement.id, cellX, cellY);
      // Retail moving-map rendering: the type's object-class font glyph
      // tinted with the team pen color. Units without a class keep the
      // procedural category glyph fallback in the canvas.
      const glyph = mapGlyphUrl(catalogUnit?.object_class);
      // Oracle pen precedence, applied statically: player spawn slots
      // (mission type-table index 0 — the player type record — plus the
      // PLAYER.AI stem for custom docs) and blue-team WING wingmen draw
      // the cyan mission/player pen even before the epoch starts,
      // matching how the live telemetry layer colors the same objects
      // once running.
      const isPlayerAsset =
        placement.type_index === 0 || catalogUnit?.stem.toUpperCase() === "PLAYER";
      const isWingmanAsset = team === "blue" && catalogUnit?.move_verb.toUpperCase() === "WING";
      const startSlot = startSlots.get(placement.id);
      return {
        id: placement.id,
        x: cellX,
        y: cellY,
        yaw: placement.yaw,
        label: startSlot != null
          ? `Start Position ${startSlot} · ${missionDoc?.ai_types[placement.type_index] ?? "?"} #${placement.id}${groupLabel}`
          : `${missionDoc?.ai_types[placement.type_index] ?? "?"} #${placement.id}${groupLabel}`,
        kind: category,
        color: startSlot != null ? START_POSITION_COLOR : isPlayerAsset || isWingmanAsset ? MAP_PEN.friendly : teamPenColor(team),
        outline,
        icon: glyph,
        maskIcon: glyph !== undefined,
      };
    });
}

/** Player waypoints (cyan) + NPC patrol routes (orange) as unwrapped
 *  polylines — a leg crossing a segment boundary ends on the marker's
 *  tile copy instead of jumping back across the world. */
export function buildMissionPolylines(
  missionDoc: MissionDocument | null | undefined,
  opts?: { hide?: boolean },
): MapPolyT[] {
  if (opts?.hide || !missionDoc) return [];
  const lines: MapPolyT[] = [];
  const playerWaypoints = missionDoc.player_waypoints ?? [];
  if (playerWaypoints.length > 1) {
    lines.push({ points: unwrapPath(playerWaypoints.map((waypoint) => [waypoint.x, waypoint.y] as const)), color: "#5ae6ff" });
  }
  for (const route of missionDoc.npc_routes ?? []) {
    if (route.points.length > 1) {
      lines.push({ points: unwrapPath(route.points), color: "#ffa03c" });
    }
  }
  return lines;
}

/** Waypoint/route diamonds. `draggable` is an edit-mode concern — live
 *  viewers always get static markers. */
export function buildMissionMarkers(
  missionDoc: MissionDocument | null | undefined,
  opts?: { hide?: boolean; draggable?: boolean },
): MapMarkerT[] {
  if (opts?.hide || !missionDoc) return [];
  const draggable = opts?.draggable ?? false;
  const markers: MapMarkerT[] = [];
  const playerWaypoints = unwrapPath((missionDoc.player_waypoints ?? []).map((waypoint) => [waypoint.x, waypoint.y] as const));
  playerWaypoints.forEach(([markerX, markerY], pointIndex) => {
    markers.push({
      id: `wp:${pointIndex}`,
      x: markerX,
      y: markerY,
      color: "#5ae6ff",
      size: 4,
      label: missionDoc.player_waypoints[pointIndex]?.name ?? "",
      draggable,
    });
  });
  for (const route of missionDoc.npc_routes ?? []) {
    unwrapPath(route.points).forEach(([markerX, markerY], pointIndex) => {
      markers.push({
        id: `rt:${route.letter}:${pointIndex}`,
        x: markerX,
        y: markerY,
        color: "#ffa03c",
        size: 3,
        label: `${route.letter.toUpperCase()}${pointIndex + 1}`,
        draggable,
      });
    });
  }
  return markers;
}

/** Content bounds in world cells — the canvas fits this on open. */
export function missionContentFocus(
  missionDoc: MissionDocument | null | undefined,
  opts?: { playerCount?: number | null },
): { x: number; y: number; w: number; h: number } | null {
  if (!missionDoc) return null;
  const worldXCells: number[] = [];
  const worldYCells: number[] = [];
  for (const placement of missionDoc.placements ?? []) {
    if (opts?.playerCount != null && !placementLoadsForPlayerCount(placement, opts.playerCount)) continue;
    worldXCells.push(wrapWorld(posToCell(placement.x)));
    worldYCells.push(wrapWorld(posToCell(placement.z)));
  }
  for (const waypoint of missionDoc.player_waypoints ?? []) {
    worldXCells.push(waypoint.x);
    worldYCells.push(waypoint.y);
  }
  for (const route of missionDoc.npc_routes ?? []) {
    for (const [pointX, pointY] of route.points) {
      worldXCells.push(pointX);
      worldYCells.push(pointY);
    }
  }
  if (worldXCells.length === 0) return null;
  const minX = Math.min(...worldXCells);
  const minY = Math.min(...worldYCells);
  return {
    x: minX,
    y: minY,
    w: Math.max(64, Math.max(...worldXCells) - minX),
    h: Math.max(64, Math.max(...worldYCells) - minY),
  };
}

// ---- live telemetry (lobby snapshot) ------------------------------------
// `positions` is the server's live player-position contract: fixed-point
// object-position lanes on x/z and u32 full-circle yaw. A few legacy/generic
// entity array names are still tolerated so diagnostic feeds can overlay on
// the same canvas; anything unrecognized is ignored and the map degrades to
// static mission placements.

const finiteNumber = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) ? value : null;

/** Fixed-point object position → wrapped world cell (position-units spec). */
const liveCell = (value: number): number => wrapWorld(posToCell(value));

/** Normalize a yaw that may be a u32 full-circle angle, degrees, or
 *  radians into the u32 full-circle form `MapUnitT.yaw` expects.
 *  Heuristic: >360 is already a u32 angle, (2π, 360] is degrees, and
 *  ≤2π is radians — a small u32 angle would be misread, but real
 *  headings are essentially never that small. */
const liveYaw = (value: number): number => {
  if (value > 360) return Math.round(value) >>> 0;
  if (value > Math.PI * 2) return degToFullCircle(value);
  return radiansToFullCircle(value);
};

const LIVE_KINDS = new Set(["player", "aircraft", "vehicle", "structure", "ordnance", "other"]);

const pickString = (record: Record<string, unknown>, candidateKeys: string[]): string | undefined => {
  for (const fieldKey of candidateKeys) {
    const candidate = record[fieldKey];
    if (typeof candidate === "string" && candidate) return candidate;
  }
  return undefined;
};

/** Resolve a live entry's map position. The server contract uses fixed-point
 *  x/z object-position lanes; explicit cell fields remain cell units for the
 *  tolerated generic feeds. */
const liveCoordinates = (entryRecord: Record<string, unknown>): { x: number; y: number } | null => {
  const fixedX = finiteNumber(entryRecord.x ?? entryRecord.wx);
  const fixedZ = finiteNumber(entryRecord.z ?? entryRecord.wz);
  if (fixedX !== null && fixedZ !== null) return { x: liveCell(fixedX), y: liveCell(fixedZ) };
  const cellX = finiteNumber(entryRecord.cx ?? entryRecord.cell_x);
  const cellZ = finiteNumber(entryRecord.cy ?? entryRecord.cell_z ?? entryRecord.y);
  if (cellX !== null && cellZ !== null) return { x: wrapWorld(Math.floor(cellX)), y: wrapWorld(Math.floor(cellZ)) };
  return null;
};

/** Extract live entity blips from a lobby snapshot. `positions` is the
 *  server's player contract; the other tolerated arrays use the same entry
 *  shape and are useful for diagnostic overlays. */
export function liveMapUnits(lobby: unknown): MapUnitT[] {
  if (!lobby || typeof lobby !== "object") return [];
  const lobbyRecord = lobby as Record<string, unknown>;
  const mapUnits: MapUnitT[] = [];
  let contactIndex = 0;

  const roster = lobbyRecord.roster ?? lobbyRecord.players;
  const rosterNames = new Map<number, string>();
  if (Array.isArray(roster)) {
    for (const rosterEntry of roster) {
      if (!rosterEntry || typeof rosterEntry !== "object") continue;
      const entryRecord = rosterEntry as Record<string, unknown>;
      const slot = finiteNumber(entryRecord.slot);
      const name = pickString(entryRecord, ["name", "label"]);
      if (slot !== null && name) rosterNames.set(slot, name);
    }
  }

  const pushEntry = (entry: unknown, fallbackKind = "other", fullCircleYaw = false) => {
    if (!entry || typeof entry !== "object") return;
    const entryRecord = entry as Record<string, unknown>;
    if (entryRecord.alive === false) return;
    const coordinates = liveCoordinates(entryRecord);
    if (!coordinates) return;
    const slot = finiteNumber(entryRecord.slot);
    const rawKind = (pickString(entryRecord, ["kind", "category", "class", "type"]) ?? fallbackKind).toLowerCase();
    const kind = LIVE_KINDS.has(rawKind) ? rawKind : "other";
    const [, defaultOutline] = UNIT_COLORS[kind] ?? UNIT_COLORS.other;
    const rawYaw = finiteNumber(entryRecord.yaw ?? entryRecord.heading);
    const yaw = rawYaw === null ? 0 : fullCircleYaw ? Math.round(rawYaw) >>> 0 : liveYaw(rawYaw);
    // Server entity entries carry an explicit team; players are always
    // friendly, and generic diagnostic entries fall back to neutral.
    const teamField = pickString(entryRecord, ["team"]);
    const teamSide: TeamSide =
      teamField === "red" || teamField === "blue" || teamField === "both"
        ? teamField
        : kind === "player" ? "blue" : "neutral";
    // Entity entries are keyed by object-table slot rather than player slot;
    // both stay negative and the ranges cannot collide with placement ids.
    const objectId = finiteNumber(entryRecord.id);
    contactIndex += 1;
    // Retail moving-map rendering: object-class font glyph tinted with the
    // team pen color. Ordnance is the exception — missiles are transient
    // and unregistered (class 0), so they keep the small procedural dot
    // rather than a field of identical boxed-X markers.
    const objectClass = finiteNumber(entryRecord.class);
    const glyph = kind === "ordnance" ? undefined : mapGlyphUrl(objectClass);
    mapUnits.push({
      id: slot !== null ? -10_000 - slot : objectId !== null ? -20_000 - objectId : -contactIndex,
      x: coordinates.x,
      y: coordinates.y,
      yaw,
      label:
        pickString(entryRecord, ["label", "name", "stem", "unit", "unit_name", "display_name"]) ??
        (slot !== null
          ? rosterNames.get(slot) ?? `player ${slot}`
          : objectId !== null
            ? `${kind} ${objectId}`
            : `contact ${contactIndex}`),
      kind,
      // Oracle pen precedence: player-team aircraft (human players,
      // registered wingmen) draw cyan regardless of scan state; other
      // blue-team friendlies stay scan green.
      color:
        kind === "player" || entryRecord.wingman === true
          ? MAP_PEN.friendly
          : teamPenColor(teamSide),
      outline: pickString(entryRecord, ["outline"]) ?? defaultOutline,
      icon: pickString(entryRecord, ["icon"]) ?? glyph,
      maskIcon: glyph !== undefined,
      vx: finiteNumber(entryRecord.vx) ?? undefined,
      vz: finiteNumber(entryRecord.vz) ?? undefined,
    });
  };

  for (const payloadKey of ["telemetry", "units", "entities", "positions", "live_units", "blips"]) {
    const entries = lobbyRecord[payloadKey];
    if (Array.isArray(entries)) entries.forEach((entry) => pushEntry(
      entry,
      payloadKey === "positions" ? "player" : "other",
      payloadKey === "positions" || payloadKey === "entities",
    ));
  }
  // Roster-style feed: players carrying their own position fields.
  if (Array.isArray(roster)) {
    for (const rosterEntry of roster) {
      if (rosterEntry && typeof rosterEntry === "object") {
        const entryRecord = rosterEntry as Record<string, unknown>;
        if (liveCoordinates(entryRecord)) pushEntry(entryRecord, "player");
      }
    }
  }
  return mapUnits;
}
