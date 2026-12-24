// Shared tactical map (spec §5): hillshaded terrain PNG tiled under an
// absolute world-coordinate model — the 1024-cell terrain tile repeats
// 8×8 across the 8192-cell torus, and each unit/marker draws once at its
// true cell position. Wheel zoom, drag pan, grid + scale bar, category
// glyphs with heading ticks, waypoint/route polylines, hover tooltip.
// `live` mode is read-only; `edit` mode supports click-select +
// drag-move of units, rubber-band multi-select (left-drag on empty
// map), middle-mouse pan, shift/ctrl-click toggle, stacked-unit
// click cycling, draggable markers (waypoints/routes), and a
// `placing` mode where clicks always reach `onMapClick`
// (drop-to-place) instead of picking units.

import { useCallback, useEffect, useRef, useState } from "react";
import { yawToRadians } from "../missionFormat";

export interface MapUnitT {
  id: number;
  /** World-cell coordinates — 1 px per terrain cell on the 8192-cell
   *  torus (may exceed [0,8192) for unwrapped path legs near the seam). */
  x: number;
  y: number;
  /** Oracle full-circle yaw (0 = north, clockwise). */
  yaw: number;
  label: string;
  /** Category: player | aircraft | vehicle | structure | ordnance | other */
  kind: string;
  color: string;
  outline: string;
  /** Retail editor bitmap URL (`/api/icons/{stem}`) or moving-map font
   *  glyph URL (`/api/map-glyphs/{code}`) — drawn in place of the
   *  procedural glyph once loaded. */
  icon?: string;
  /** The icon is a white-on-transparent font-glyph mask — tinted with
   *  the unit's pen color at draw time (retail moving-map rendering). */
  maskIcon?: boolean;
  /** Oracle velocity lanes — live entities draw the retail moving-map
   *  velocity-vector stroke when nonzero. */
  vx?: number;
  vz?: number;
}

export interface MapPolyT {
  points: [number, number][];
  color: string;
}

export interface MapMarkerT {
  /** Stable id — required when `draggable`. */
  id?: string;
  x: number;
  y: number;
  color: string;
  size: number;
  label?: string;
  draggable?: boolean;
}

interface Props {
  /** Terrain PNG url (`/api/terrains/:stem/map.png`), or null for grid-only. */
  terrainUrl: string | null;
  units: MapUnitT[];
  polylines: MapPolyT[];
  markers: MapMarkerT[];
  mode: "live" | "edit";
  /** Click-to-place: every click routes to onMapClick, never unit pick. */
  placing?: boolean;
  /** Edit-mode selection set — every member draws a selection ring. */
  selectedIds?: ReadonlySet<number>;
  /** Selection change: `null` clears, an array replaces the selection. */
  onSelect?: (selectedUnitIds: number[] | null) => void;
  /** Shift/ctrl-click on a unit toggles its membership in the selection. */
  onToggleSelect?: (unitId: number) => void;
  /** Edit-mode drag move (live preview); (px-space x, y). */
  onMoveUnit?: (unitId: number, pointX: number, pointY: number) => void;
  /** Edit-mode drag end — commit point for the final position. */
  onCommitMove?: (unitId: number) => void;
  /** Draggable marker move (live preview); px-space. */
  onMoveMarker?: (markerId: string, pointX: number, pointY: number) => void;
  /** Draggable marker drag end — commit point. */
  onCommitMarker?: (markerId: string) => void;
  /** Edit-mode click on the map (px-space) — used by drop-to-place. */
  onMapClick?: (pointX: number, pointY: number) => void;
  /** Content bounds to fit in view when `focusKey` changes (e.g. a
   *  mission just opened) — ignored afterwards so user panning wins. */
  focus?: { x: number; y: number; w: number; h: number } | null;
  focusKey?: string;
  className?: string;
}

const MAP_SIZE = 1024;
/** World-cell torus size — terrain repeats every MAP_SIZE cells. */
const WORLD = 8192;
/** Terrain tiles shown across the smaller screen dimension on first
 *  render (no `focus` supplied). 4 keeps roughly 3–5 of the 1024-cell
 *  squares in view instead of the whole zoomed-out 8×8 world. */
const DEFAULT_FIT_TILES = 4;

const DIRECTIONAL = new Set(["player", "aircraft", "vehicle"]);

/** Module-level retail-icon cache: URL → image | "loading" | "error".
 *  Entries start loading on first request; the onload callback bumps
 *  `iconVersion` so the canvas repaints when art arrives. */
const iconCache = new Map<string, HTMLImageElement | "loading" | "error">();
/** Tinted variants of white-on-transparent font-glyph masks, keyed
 *  `url|color` — `source-in` repaints the mask in the pen color while
 *  preserving alpha, matching the oracle's one-bit glyph + pen model. */
const tintedIconCache = new Map<string, HTMLCanvasElement>();
const tintedIconFor = (url: string, color: string, base: HTMLImageElement): HTMLCanvasElement => {
  const key = `${url}|${color}`;
  const cached = tintedIconCache.get(key);
  if (cached) return cached;
  const tinted = document.createElement("canvas");
  tinted.width = base.width;
  tinted.height = base.height;
  const tintContext = tinted.getContext("2d");
  if (tintContext) {
    tintContext.drawImage(base, 0, 0);
    tintContext.globalCompositeOperation = "source-in";
    tintContext.fillStyle = color;
    tintContext.fillRect(0, 0, tinted.width, tinted.height);
  }
  tintedIconCache.set(key, tinted);
  return tinted;
};
/** Icon footprint scaling — glyphs are world-anchored so they grow as
 *  you zoom in and shrink as you zoom out, but clamped to a screen-px
 *  band so they never vanish at full-map zoom or swamp the tactical
 *  view when zoomed deep. `ICON_WORLD` is the nominal world-cell
 *  footprint: at zoom 1 (1 px/cell) an icon is that many screen px. */
const ICON_WORLD = 24;
const MIN_ICON_PX = 10;
const MAX_ICON_PX = 24;
/** Clamped icon footprint in world units for the current zoom — the
 *  value all glyph drawing is sized from. */
const iconFootprintWorld = (zoom: number) =>
  Math.min(MAX_ICON_PX, Math.max(MIN_ICON_PX, ICON_WORLD * zoom)) / zoom;

export default function TacticalMapCanvas(props: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [terrainImage, setTerrainImage] = useState<HTMLImageElement | null>(null);
  const [viewport, setViewport] = useState({ offsetX: 0, offsetY: 0, zoom: 1 });
  const [hoverTooltip, setHoverTooltip] = useState<{ screenX: number; screenY: number; label: string } | null>(null);
  const dragRef = useRef<
    | { kind: "pan"; startScreenX: number; startScreenY: number; startOffsetX: number; startOffsetY: number; button: number }
    | { kind: "unit"; id: number; grabOffsetX: number; grabOffsetY: number; moved: boolean }
    | { kind: "marker"; id: string; grabOffsetX: number; grabOffsetY: number; moved: boolean }
    | { kind: "marquee"; startScreenX: number; startScreenY: number }
    | null
  >(null);
  /** Rubber-band rect in screen px while a marquee drag is active. */
  const [marquee, setMarquee] = useState<{ startX: number; startY: number; endX: number; endY: number } | null>(null);
  const cycleRef = useRef<{ clickX: number; clickY: number; unitIds: number[]; cycleIndex: number } | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const [canvasSize, setCanvasSize] = useState({ width: 0, height: 0 });
  const [iconVersion, setIconVersion] = useState(0);

  /** Retail icon bitmap for a unit, or null while loading / on 404. */
  const iconFor = useCallback((url: string): HTMLImageElement | null => {
    const cachedIcon = iconCache.get(url);
    if (!cachedIcon || cachedIcon === "error") return null;
    if (cachedIcon === "loading") return null;
    return cachedIcon;
  }, []);

  /** Start an icon fetch if not already cached; repaints on arrival. */
  const ensureIcon = useCallback((url: string) => {
    if (iconCache.has(url)) return;
    iconCache.set(url, "loading");
    const iconImage = new Image();
    iconImage.src = url;
    iconImage.onload = () => {
      iconCache.set(url, iconImage);
      setIconVersion((iconCount) => iconCount + 1);
    };
    iconImage.onerror = () => iconCache.set(url, "error");
  }, []);

  useEffect(() => {
    if (!props.terrainUrl) {
      setTerrainImage(null);
      return;
    }
    const terrainBitmap = new Image();
    terrainBitmap.src = props.terrainUrl;
    terrainBitmap.onload = () => setTerrainImage(terrainBitmap);
    terrainBitmap.onerror = () => setTerrainImage(null);
  }, [props.terrainUrl]);

  useEffect(() => {
    const containerElement = containerRef.current;
    if (!containerElement) return;
    const resizeObserver = new ResizeObserver(() => {
      setCanvasSize({ width: containerElement.clientWidth, height: containerElement.clientHeight });
    });
    resizeObserver.observe(containerElement);
    setCanvasSize({ width: containerElement.clientWidth, height: containerElement.clientHeight });
    return () => resizeObserver.disconnect();
  }, []);

  // Default view on first real measurement: ~DEFAULT_FIT_TILES terrain
  // squares across the smaller dimension, centered on the world. Later
  // resizes — the kill feed or roster panels changing the container —
  // preserve the map point at screen center instead of resetting zoom;
  // only the first measure and explicit `focus` changes re-fit.
  const prevCanvasSize = useRef<{ width: number; height: number } | null>(null);
  useEffect(() => {
    if (canvasSize.width === 0 || canvasSize.height === 0) return;
    const previous = prevCanvasSize.current;
    prevCanvasSize.current = { width: canvasSize.width, height: canvasSize.height };
    if (previous === null) {
      const span = DEFAULT_FIT_TILES * MAP_SIZE;
      const zoom = Math.min(canvasSize.width, canvasSize.height) / span;
      setViewport({
        offsetX: canvasSize.width / 2 - (WORLD / 2) * zoom,
        offsetY: canvasSize.height / 2 - (WORLD / 2) * zoom,
        zoom,
      });
      return;
    }
    setViewport((current) => {
      const mapX = (previous.width / 2 - current.offsetX) / current.zoom;
      const mapY = (previous.height / 2 - current.offsetY) / current.zoom;
      return {
        offsetX: canvasSize.width / 2 - mapX * current.zoom,
        offsetY: canvasSize.height / 2 - mapY * current.zoom,
        zoom: current.zoom,
      };
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canvasSize.width, canvasSize.height]);

  // Fit the mission content when it changes (new mission opened).
  useEffect(() => {
    const focusBounds = props.focus;
    if (!focusBounds || !props.focusKey) return;
    const padding = Math.max(focusBounds.w, focusBounds.h) * 0.15 + 64;
    const zoom = Math.min(
      1,
      Math.min(
        canvasSize.width / (focusBounds.w + 2 * padding),
        canvasSize.height / (focusBounds.h + 2 * padding),
      ),
    );
    setViewport({
      offsetX: canvasSize.width / 2 - (focusBounds.x + focusBounds.w / 2) * zoom,
      offsetY: canvasSize.height / 2 - (focusBounds.y + focusBounds.h / 2) * zoom,
      zoom,
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.focusKey]);

  const toMap = useCallback(
    (screenX: number, screenY: number) => ({
      x: (screenX - viewport.offsetX) / viewport.zoom,
      y: (screenY - viewport.offsetY) / viewport.zoom,
    }),
    [viewport],
  );

  /** Shortest signed distance between two world coords on the torus. */
  const wrapDist = (firstCoord: number, secondCoord: number) => {
    let distance = firstCoord - secondCoord;
    distance %= WORLD;
    if (distance > WORLD / 2) distance -= WORLD;
    if (distance < -WORLD / 2) distance += WORLD;
    return distance;
  };
  /** Screen-space pick radius translated to map px — constant feel at any zoom. */
  const pickRadius = () => Math.max(6, 10 / viewport.zoom);

  const drawGlyph = useCallback(
    (context: CanvasRenderingContext2D, unit: MapUnitT, selected: boolean) => {
      drawGlyphAt(context, unit, selected, unit.x, unit.y, selected ? 7 : 5);
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [viewport.zoom, iconFor, ensureIcon],
  );

  const drawGlyphAt = (
    context: CanvasRenderingContext2D,
    unit: MapUnitT,
    selected: boolean,
    unitX: number,
    unitY: number,
    glyphRadius: number,
  ) => {
      // Moving-map velocity-vector stroke. The oracle projects velocity
      // through the world position scale, but that proportion is invisible
      // at the strategic zooms this map serves — so the stroke is
      // screen-fixed instead: direction from the velocity lanes (the map
      // is north-up, no heading rotation), length proportional to speed
      // and clamped to a readable band. Pen is the oracle's dim gray.
      const velocityX = unit.vx ?? 0;
      const velocityZ = unit.vz ?? 0;
      const speed = Math.hypot(velocityX, velocityZ);
      if (speed > 0) {
        const lengthWorld = Math.min(32, Math.max(4, speed / 256)) / viewport.zoom;
        const velocityScale = lengthWorld / speed;
        context.beginPath();
        context.moveTo(unitX, unitY);
        context.lineTo(unitX + velocityX * velocityScale, unitY + velocityZ * velocityScale);
        context.strokeStyle = "#a1a1a1";
        context.lineWidth = 1.5 / viewport.zoom;
        context.stroke();
      }
      // Bitmap icon when one is mapped and loaded — world-anchored
      // footprint clamped to the screen-px band, aspect preserved.
      // Font-glyph masks (`maskIcon`) are white-on-transparent and tinted
      // with the unit's team pen color — the oracle's one-bit glyph +
      // pen model.
      const loadedIcon = unit.icon ? iconFor(unit.icon) : null;
      if (unit.icon) ensureIcon(unit.icon);
      const footprintWorld = iconFootprintWorld(viewport.zoom);
      if (loadedIcon) {
        const iconImage = unit.maskIcon ? tintedIconFor(unit.icon!, unit.color, loadedIcon) : loadedIcon;
        // Fit the footprint by the larger dimension — font glyphs are
        // tight-cropped and mostly taller than wide, so a pure width fit
        // would blow them up far past the bitmap resolution.
        const fit = footprintWorld / Math.max(iconImage.width, iconImage.height);
        const iconWidth = iconImage.width * fit;
        const iconHeight = iconImage.height * fit;
        // Font glyphs are one-bit pixel art — nearest-neighbor keeps them
        // crisp at the upscaled screen footprint.
        context.imageSmoothingEnabled = !unit.maskIcon;
        context.drawImage(iconImage, unitX - iconWidth / 2, unitY - iconHeight / 2, iconWidth, iconHeight);
        context.imageSmoothingEnabled = true;
        if (selected) {
          context.beginPath();
          context.ellipse(unitX, unitY, iconWidth / 2 + 2 / viewport.zoom, iconHeight / 2 + 2 / viewport.zoom, 0, 0, Math.PI * 2);
          context.strokeStyle = "#ffffff";
          context.lineWidth = 2 / viewport.zoom;
          context.stroke();
        }
        return;
      }
      // Procedural fallback glyphs scale on the same world-anchored
      // clamped curve as the bitmap icons — `glyphRadius` is the radius
      // at the minimum clamp (where footprintWorld·zoom = MIN_ICON_PX),
      // so this reduces to the old screen-fixed size at full-map zoom
      // and grows with zoom exactly like the bitmaps.
      const radius = (glyphRadius * footprintWorld) / MIN_ICON_PX;
      const lineWidth = (selected ? 2 : 1) / viewport.zoom;
      // Directional categories draw rotated to face their heading (the
      // shape itself carries direction — no separate tick). Oracle yaw 0
      // points north and the nose vector is (−sin yaw, −cos yaw) in world
      // (x, z); map space is cx = +x right, cy = +z down (same fix as
      // cg-mission-edit terrain_map.rs). Canvas rotate() is
      // clockwise-positive on a y-down surface, so the angle is negated —
      // rotate(+heading) mirrored every heading left↔right.
      context.save();
      context.translate(unitX, unitY);
      if (DIRECTIONAL.has(unit.kind)) {
        context.rotate(-yawToRadians(unit.yaw));
      }
      context.beginPath();
      switch (unit.kind) {
        case "player":
          // Helicopter: diamond body.
          context.moveTo(0, -radius);
          context.lineTo(radius, 0);
          context.lineTo(0, radius);
          context.lineTo(-radius, 0);
          context.closePath();
          break;
        case "aircraft":
          // Arrowhead pointing north — rotated into the heading above.
          context.moveTo(0, -radius);
          context.lineTo(radius, radius);
          context.lineTo(0, radius * 0.4);
          context.lineTo(-radius, radius);
          context.closePath();
          break;
        case "vehicle":
          context.rect(-radius, -radius * 0.7, radius * 2, radius * 1.4);
          break;
        case "structure":
          context.rect(-radius, -radius * 0.85, radius * 1.7, radius * 1.7);
          break;
        case "ordnance":
          context.arc(0, 0, radius * 0.55, 0, Math.PI * 2);
          break;
        default:
          context.arc(0, 0, radius * 0.75, 0, Math.PI * 2);
      }
      context.fillStyle = unit.color;
      context.fill();
      context.strokeStyle = selected ? "#ffffff" : unit.outline;
      context.lineWidth = lineWidth;
      context.stroke();
      if (unit.kind === "player") {
        // Rotor cross — the longitudinal blade extends further forward
        // so the heading reads on the rotated glyph.
        context.beginPath();
        context.moveTo(-radius * 1.4, 0);
        context.lineTo(radius * 1.4, 0);
        context.moveTo(0, radius * 1.1);
        context.lineTo(0, -radius * 1.7);
        context.strokeStyle = unit.outline;
        context.lineWidth = 1 / viewport.zoom;
        context.stroke();
      }
      if (unit.kind === "vehicle") {
        // Barrel line toward the nose so facing reads on the rectangle.
        context.beginPath();
        context.moveTo(0, -radius * 0.2);
        context.lineTo(0, -radius * 1.3);
        context.strokeStyle = unit.outline;
        context.lineWidth = 1.5 / viewport.zoom;
        context.stroke();
      }
      if (unit.kind === "structure") {
        context.fillStyle = unit.outline;
        context.fillRect(-1 / viewport.zoom, -1 / viewport.zoom, 2 / viewport.zoom, 2 / viewport.zoom);
      }
      context.restore();
  };

  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const context = canvas.getContext("2d");
    if (!context) return;
    const { width: canvasWidth, height: canvasHeight } = canvasSize;
    canvas.width = canvasWidth;
    canvas.height = canvasHeight;
    context.fillStyle = "#0a0a0a";
    context.fillRect(0, 0, canvasWidth, canvasHeight);
    context.save();
    context.translate(viewport.offsetX, viewport.offsetY);
    context.scale(viewport.zoom, viewport.zoom);

    // Terrain base tiled under the world: the 1024-cell color map repeats
    // 8×8 across the torus (one extra tile each side covers seam-crossing
    // path legs and panning past the edge).
    if (terrainImage) {
      context.imageSmoothingEnabled = viewport.zoom < 1;
      for (let tileX = -1; tileX <= WORLD / MAP_SIZE; tileX++) {
        for (let tileY = -1; tileY <= WORLD / MAP_SIZE; tileY++) {
          context.drawImage(terrainImage, tileX * MAP_SIZE, tileY * MAP_SIZE, MAP_SIZE, MAP_SIZE);
        }
      }
    } else {
      context.fillStyle = "#14181f";
      context.fillRect(0, 0, WORLD, WORLD);
    }

    // Grid every 256 cells across the world, tile-boundary ticks bold.
    context.strokeStyle = "rgba(255,255,255,0.09)";
    context.fillStyle = "rgba(255,255,255,0.35)";
    context.lineWidth = 1 / viewport.zoom;
    context.font = `${10 / viewport.zoom}px monospace`;
    for (let gridCoord = 0; gridCoord <= WORLD; gridCoord += 256) {
      context.beginPath();
      context.moveTo(gridCoord, 0);
      context.lineTo(gridCoord, WORLD);
      context.stroke();
      context.beginPath();
      context.moveTo(0, gridCoord);
      context.lineTo(WORLD, gridCoord);
      context.stroke();
      if (gridCoord > 0 && gridCoord < WORLD && gridCoord % 1024 === 0) {
        context.fillText(String(gridCoord), gridCoord + 2 / viewport.zoom, 10 / viewport.zoom);
        context.fillText(String(gridCoord), 2 / viewport.zoom, gridCoord + 10 / viewport.zoom);
      }
    }
    context.strokeStyle = "rgba(255,255,255,0.35)";
    context.lineWidth = 1.5 / viewport.zoom;
    context.strokeRect(0, 0, WORLD, WORLD);

    // Polylines (player waypoints cyan, routes orange by convention).
    for (const line of props.polylines) {
      if (line.points.length < 2) continue;
      context.strokeStyle = line.color;
      context.lineWidth = 2 / viewport.zoom;
      context.beginPath();
      context.moveTo(line.points[0][0], line.points[0][1]);
      for (const [pointX, pointY] of line.points.slice(1)) context.lineTo(pointX, pointY);
      context.stroke();
      // Route direction chevrons at each interior vertex.
      for (let pointIndex = 1; pointIndex < line.points.length; pointIndex++) {
        const [currentX, currentY] = line.points[pointIndex];
        const [previousX, previousY] = line.points[pointIndex - 1];
        const angleRadians = Math.atan2(currentY - previousY, currentX - previousX);
        context.beginPath();
        const chevronSize = 4 / viewport.zoom;
        context.moveTo(currentX, currentY);
        context.lineTo(currentX - chevronSize * Math.cos(angleRadians - 0.5), currentY - chevronSize * Math.sin(angleRadians - 0.5));
        context.moveTo(currentX, currentY);
        context.lineTo(currentX - chevronSize * Math.cos(angleRadians + 0.5), currentY - chevronSize * Math.sin(angleRadians + 0.5));
        context.stroke();
      }
    }
    for (const marker of props.markers) {
      const markerX = marker.x;
      const markerY = marker.y;
      context.fillStyle = marker.color;
      const markerSize = marker.size;
      context.beginPath();
      context.moveTo(markerX, markerY - markerSize);
      context.lineTo(markerX + markerSize, markerY);
      context.lineTo(markerX, markerY + markerSize);
      context.lineTo(markerX - markerSize, markerY);
      context.closePath();
      context.fill();
      if (marker.draggable) {
        context.strokeStyle = "#ffffff";
        context.lineWidth = 1 / viewport.zoom;
        context.stroke();
      }
      if (marker.label) {
        context.fillStyle = marker.color;
        context.font = `${9 / viewport.zoom}px monospace`;
        context.fillText(marker.label, markerX + markerSize + 2 / viewport.zoom, markerY + 3 / viewport.zoom);
      }
    }

    for (const unit of props.units) {
      drawGlyph(context, unit, props.selectedIds?.has(unit.id) ?? false);
    }
    context.restore();

    // Rubber-band selection rect — screen space, above the map.
    if (marquee) {
      const marqueeX = Math.min(marquee.startX, marquee.endX);
      const marqueeY = Math.min(marquee.startY, marquee.endY);
      const marqueeWidth = Math.abs(marquee.endX - marquee.startX);
      const marqueeHeight = Math.abs(marquee.endY - marquee.startY);
      context.fillStyle = "rgba(90,230,255,0.12)";
      context.fillRect(marqueeX, marqueeY, marqueeWidth, marqueeHeight);
      context.strokeStyle = "#5ae6ff";
      context.lineWidth = 1;
      context.strokeRect(marqueeX, marqueeY, marqueeWidth, marqueeHeight);
    }

    // Scale bar (256 px = 256 terrain cells = 1536 ft).
    const scaleBarPixels = 256 * viewport.zoom;
    context.strokeStyle = "rgba(255,255,255,0.6)";
    context.lineWidth = 2;
    context.beginPath();
    context.moveTo(12, canvasHeight - 16);
    context.lineTo(12 + scaleBarPixels, canvasHeight - 16);
    context.stroke();
    context.fillStyle = "rgba(255,255,255,0.7)";
    context.font = "11px monospace";
    context.fillText("256 cells", 12, canvasHeight - 22);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canvasSize, viewport, terrainImage, props, drawGlyph, iconVersion, marquee]);

  useEffect(() => {
    draw();
  }, [draw]);

  /** All units under the cursor, nearest-first (toroidal distance). */
  const pickUnits = (mapX: number, mapY: number): MapUnitT[] => {
    const radius = pickRadius();
    return props.units
      .map((unit) => ({ unit, distance: Math.hypot(wrapDist(unit.x, mapX), wrapDist(unit.y, mapY)) }))
      .filter(({ distance }) => distance < radius)
      .sort((first, second) => first.distance - second.distance || first.unit.id - second.unit.id)
      .map(({ unit }) => unit);
  };

  const pickUnit = (mapX: number, mapY: number): MapUnitT | null => pickUnits(mapX, mapY)[0] ?? null;

  const pickMarker = (mapX: number, mapY: number): MapMarkerT | null => {
    const radius = pickRadius() + 2;
    let bestMarker: MapMarkerT | null = null;
    let bestDistance = radius;
    for (const marker of props.markers) {
      if (!marker.draggable || marker.id == null) continue;
      const distance = Math.hypot(wrapDist(marker.x, mapX), wrapDist(marker.y, mapY));
      if (distance < bestDistance) {
        bestDistance = distance;
        bestMarker = marker;
      }
    }
    return bestMarker;
  };

  /** Unit ids inside a map-space rect. Units sit on the 8192-cell torus,
   *  so each glyph is tested at its position plus every ±WORLD repeat —
   *  a box drawn next to the seam still catches wrapped units. */
  const unitsInRect = (rectStartX: number, rectStartY: number, rectEndX: number, rectEndY: number): number[] => {
    const minX = Math.min(rectStartX, rectEndX);
    const maxX = Math.max(rectStartX, rectEndX);
    const minY = Math.min(rectStartY, rectEndY);
    const maxY = Math.max(rectStartY, rectEndY);
    const unitIds: number[] = [];
    for (const unit of props.units) {
      let insideRect = false;
      for (const repeatOffsetX of [-1, 0, 1]) {
        for (const repeatOffsetY of [-1, 0, 1]) {
          const testX = unit.x + repeatOffsetX * WORLD;
          const testY = unit.y + repeatOffsetY * WORLD;
          if (testX >= minX && testX <= maxX && testY >= minY && testY <= maxY) {
            insideRect = true;
            break;
          }
        }
        if (insideRect) break;
      }
      if (insideRect) unitIds.push(unit.id);
    }
    return unitIds;
  };

  const onWheel = (wheelEvent: React.WheelEvent) => {
    const canvasRect = canvasRef.current!.getBoundingClientRect();
    const screenX = wheelEvent.clientX - canvasRect.left;
    const screenY = wheelEvent.clientY - canvasRect.top;
    const zoomFactor = wheelEvent.deltaY < 0 ? 1.15 : 1 / 1.15;
    setViewport((viewportState) => {
      const nextZoom = Math.min(16, Math.max(0.1, viewportState.zoom * zoomFactor));
      const zoomRatio = nextZoom / viewportState.zoom;
      return {
        zoom: nextZoom,
        offsetX: screenX - (screenX - viewportState.offsetX) * zoomRatio,
        offsetY: screenY - (screenY - viewportState.offsetY) * zoomRatio,
      };
    });
  };

  const onMouseDown = (mouseEvent: React.MouseEvent) => {
    const canvasRect = canvasRef.current!.getBoundingClientRect();
    const screenX = mouseEvent.clientX - canvasRect.left;
    const screenY = mouseEvent.clientY - canvasRect.top;
    const mapPoint = toMap(screenX, screenY);
    // Non-left buttons pan from anywhere (middle also suppresses
    // autoscroll); only the left button picks/drags/selects.
    if (mouseEvent.button !== 0) {
      if (mouseEvent.button === 1) mouseEvent.preventDefault();
      cycleRef.current = null;
      dragRef.current = {
        kind: "pan",
        startScreenX: screenX,
        startScreenY: screenY,
        startOffsetX: viewport.offsetX,
        startOffsetY: viewport.offsetY,
        button: mouseEvent.button,
      };
      return;
    }
    if (props.mode === "edit" && !props.placing) {
      // Draggable markers (waypoints/routes) take priority over units.
      const marker = pickMarker(mapPoint.x, mapPoint.y);
      if (marker?.id != null) {
        dragRef.current = {
          kind: "marker",
          id: marker.id,
          grabOffsetX: wrapDist(mapPoint.x, marker.x),
          grabOffsetY: wrapDist(mapPoint.y, marker.y),
          moved: false,
        };
        return;
      }
      const unitHits = pickUnits(mapPoint.x, mapPoint.y);
      if (unitHits.length > 0) {
        // Stacked units: repeated clicks on the same spot cycle the
        // selection through everything under the cursor.
        let pickedUnit = unitHits[0];
        const previousCycle = cycleRef.current;
        if (
          previousCycle &&
          Math.abs(previousCycle.clickX - mapPoint.x) < 10 / viewport.zoom &&
          Math.abs(previousCycle.clickY - mapPoint.y) < 10 / viewport.zoom
        ) {
          const nextCycleIndex = (previousCycle.cycleIndex + 1) % unitHits.length;
          pickedUnit = unitHits[Math.min(nextCycleIndex, unitHits.length - 1)];
          cycleRef.current = {
            clickX: mapPoint.x,
            clickY: mapPoint.y,
            unitIds: unitHits.map((unit) => unit.id),
            cycleIndex: nextCycleIndex,
          };
        } else {
          cycleRef.current = {
            clickX: mapPoint.x,
            clickY: mapPoint.y,
            unitIds: unitHits.map((unit) => unit.id),
            cycleIndex: 0,
          };
        }
        if (mouseEvent.shiftKey || mouseEvent.ctrlKey || mouseEvent.metaKey) {
          // Modifier-click toggles membership without starting a drag.
          props.onToggleSelect?.(pickedUnit.id);
          dragRef.current = null;
          return;
        }
        // Dragging a unit already in the selection keeps the whole set —
        // the group moves together. Otherwise the click collapses the
        // selection to just this unit.
        if (!props.selectedIds?.has(pickedUnit.id)) {
          props.onSelect?.([pickedUnit.id]);
        }
        dragRef.current = {
          kind: "unit",
          id: pickedUnit.id,
          grabOffsetX: wrapDist(mapPoint.x, pickedUnit.x),
          grabOffsetY: wrapDist(mapPoint.y, pickedUnit.y),
          moved: false,
        };
        return;
      }
      // Empty map: left-drag draws a rubber-band selection box.
      cycleRef.current = null;
      dragRef.current = { kind: "marquee", startScreenX: screenX, startScreenY: screenY };
      setMarquee({ startX: screenX, startY: screenY, endX: screenX, endY: screenY });
      return;
    }
    cycleRef.current = null;
    dragRef.current = {
      kind: "pan",
      startScreenX: screenX,
      startScreenY: screenY,
      startOffsetX: viewport.offsetX,
      startOffsetY: viewport.offsetY,
      button: mouseEvent.button,
    };
  };

  const onMouseMove = (mouseEvent: React.MouseEvent) => {
    const canvasRect = canvasRef.current!.getBoundingClientRect();
    const screenX = mouseEvent.clientX - canvasRect.left;
    const screenY = mouseEvent.clientY - canvasRect.top;
    const mapPoint = toMap(screenX, screenY);
    const activeDrag = dragRef.current;
    if (activeDrag?.kind === "pan") {
      setViewport((viewportState) => ({
        ...viewportState,
        offsetX: activeDrag.startOffsetX + (screenX - activeDrag.startScreenX),
        offsetY: activeDrag.startOffsetY + (screenY - activeDrag.startScreenY),
      }));
    } else if (activeDrag?.kind === "unit") {
      activeDrag.moved = true;
      props.onMoveUnit?.(activeDrag.id, mapPoint.x - activeDrag.grabOffsetX, mapPoint.y - activeDrag.grabOffsetY);
    } else if (activeDrag?.kind === "marker") {
      activeDrag.moved = true;
      props.onMoveMarker?.(activeDrag.id, mapPoint.x - activeDrag.grabOffsetX, mapPoint.y - activeDrag.grabOffsetY);
    } else if (activeDrag?.kind === "marquee") {
      setMarquee({ startX: activeDrag.startScreenX, startY: activeDrag.startScreenY, endX: screenX, endY: screenY });
      setHoverTooltip(null);
      return;
    }
    if (props.placing) {
      setHoverTooltip({ screenX, screenY, label: "click to place" });
      return;
    }
    const unit = pickUnit(mapPoint.x, mapPoint.y);
    const marker = unit ? null : pickMarker(mapPoint.x, mapPoint.y);
    setHoverTooltip(
      unit
        ? { screenX, screenY, label: unit.label }
        : marker
          ? { screenX, screenY, label: marker.label ?? "drag to move" }
          : null,
    );
  };

  const onMouseUp = (mouseEvent: React.MouseEvent) => {
    const activeDrag = dragRef.current;
    dragRef.current = null;
    const canvasRect = canvasRef.current!.getBoundingClientRect();
    const screenX = mouseEvent.clientX - canvasRect.left;
    const screenY = mouseEvent.clientY - canvasRect.top;
    if (activeDrag?.kind === "marquee") {
      setMarquee(null);
      const movedPixels = Math.hypot(screenX - activeDrag.startScreenX, screenY - activeDrag.startScreenY);
      if (movedPixels >= 4) {
        // Rubber-band select: convert the screen rect to map coords and
        // take every unit glyph inside it (torus-aware).
        const rectStart = toMap(Math.min(activeDrag.startScreenX, screenX), Math.min(activeDrag.startScreenY, screenY));
        const rectEnd = toMap(Math.max(activeDrag.startScreenX, screenX), Math.max(activeDrag.startScreenY, screenY));
        props.onSelect?.(unitsInRect(rectStart.x, rectStart.y, rectEnd.x, rectEnd.y));
        return;
      }
      // Too small to be a box — treat as a plain map click.
      if (props.placing || props.onMapClick) {
        const mapPoint = toMap(screenX, screenY);
        props.onMapClick?.(mapPoint.x, mapPoint.y);
      } else {
        props.onSelect?.(null);
      }
      return;
    }
    if (activeDrag?.kind === "unit" && activeDrag.moved) {
      props.onCommitMove?.(activeDrag.id);
      return;
    }
    if (activeDrag?.kind === "marker") {
      if (activeDrag.moved) props.onCommitMarker?.(activeDrag.id);
      return;
    }
    if (activeDrag?.kind === "pan" && props.mode === "edit" && activeDrag.button === 0) {
      const canvasRect = canvasRef.current!.getBoundingClientRect();
      const mapPoint = toMap(mouseEvent.clientX - canvasRect.left, mouseEvent.clientY - canvasRect.top);
      const movedPixels = Math.hypot(
        mouseEvent.clientX - canvasRect.left - activeDrag.startScreenX,
        mouseEvent.clientY - canvasRect.top - activeDrag.startScreenY,
      );
      if (movedPixels < 4) {
        // Click on the map: drop-to-place, or deselect. Raw tile coords are
        // passed — clicking a terrain repeat means that repeat's segment.
        if (props.placing || props.onMapClick) {
          props.onMapClick?.(mapPoint.x, mapPoint.y);
        } else {
          props.onSelect?.(null);
        }
      }
    }
  };

  return (
    <div ref={containerRef} className={`relative overflow-hidden ${props.className ?? ""}`}>
      <canvas
        ref={canvasRef}
        width={canvasSize.width}
        height={canvasSize.height}
        onWheel={onWheel}
        onMouseDown={onMouseDown}
        onMouseMove={onMouseMove}
        onMouseUp={onMouseUp}
        onMouseLeave={onMouseUp}
        onContextMenu={(event) => event.preventDefault()}
        className={`block ${props.placing ? "cursor-copy" : "cursor-crosshair"}`}
      />
      {hoverTooltip && (
        <div
          className="pointer-events-none absolute z-10 rounded bg-neutral-900/90 px-2 py-1 text-xs text-neutral-100"
          style={{ left: hoverTooltip.screenX + 10, top: hoverTooltip.screenY + 10 }}
        >
          {hoverTooltip.label}
        </div>
      )}
    </div>
  );
}
