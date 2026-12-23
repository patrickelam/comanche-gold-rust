// Shared editor widgets: the server-rendered unit preview with
// click-drag orbit, and the catalog unit info card. Used by the Mission
// Editor's palette preview and the selection inspector.

import { useRef, useState } from "react";
import { api } from "../api";
import type { CatalogUnit } from "../types";

/** Server-rendered unit preview with click-drag orbit: horizontal drag
 *  yaws, vertical drag pitches (clamped to ±90°). Angle deltas flush to
 *  the img URL at ~12 Hz while dragging so each frame is a server PNG —
 *  no client-side renderer needed. `key` should be the stem so a unit
 *  switch resets the view. */
export function PreviewImg({ stem, terrain, camo }: { stem: string; terrain?: string; camo?: string }) {
  const [view, setView] = useState({ yaw: 135, pitch: -22.5 });
  const [failed, setFailed] = useState(false);
  const dragAccum = useRef({ dx: 0, dy: 0 });
  const timer = useRef<number | null>(null);

  const flush = () => {
    timer.current = null;
    const { dx: deltaX, dy: deltaY } = dragAccum.current;
    dragAccum.current = { dx: 0, dy: 0 };
    if (deltaX !== 0 || deltaY !== 0) {
      setView((viewState) => ({
        yaw: (viewState.yaw + deltaX * 0.75 + 720) % 360,
        pitch: Math.max(-90, Math.min(90, viewState.pitch - deltaY * 0.5)),
      }));
    }
  };

  const onDown = (mouseEvent: React.MouseEvent) => {
    mouseEvent.preventDefault();
    let lastPosition = { x: mouseEvent.clientX, y: mouseEvent.clientY };
    const onMove = (moveEvent: MouseEvent) => {
      dragAccum.current.dx += moveEvent.clientX - lastPosition.x;
      dragAccum.current.dy += moveEvent.clientY - lastPosition.y;
      lastPosition = { x: moveEvent.clientX, y: moveEvent.clientY };
      if (timer.current === null) timer.current = window.setTimeout(flush, 80);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      if (timer.current !== null) {
        clearTimeout(timer.current);
        timer.current = null;
      }
      flush();
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return (
    <div className="relative cursor-grab select-none active:cursor-grabbing" title="drag to rotate the preview">
      {failed ? (
        <div className="flex h-16 w-full items-center justify-center rounded border border-neutral-800 bg-neutral-950 text-neutral-600">
          no preview for {stem}
        </div>
      ) : (
        <img
          src={api.unitPreviewUrl(stem, { terrain, camo, yaw: view.yaw, pitch: view.pitch })}
          alt={`${stem} preview`}
          draggable={false}
          className="w-full rounded border border-neutral-800 bg-neutral-950"
          onMouseDown={onDown}
          onError={() => setFailed(true)}
        />
      )}
      <span className="absolute bottom-1 right-1 text-[10px] text-neutral-500">
        y{Math.round(view.yaw)}° p{Math.round(view.pitch)}°
      </span>
    </div>
  );
}

/** Unit info card — everything the catalog knows about a template.
 *  `armed` is data-derived in the catalog: a Turret/Gun node in the
 *  high-detail plot assembly, or a fire-capable move routine. */
export function UnitDescription({ u: catalogUnit }: { u: CatalogUnit }) {
  const flags = [
    catalogUnit.armed ? "armed" : "unarmed",
    catalogUnit.collidable && "collidable",
    catalogUnit.projectile && "projectile",
    catalogUnit.good_team && "friendly",
    catalogUnit.bad_team && "hostile",
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <div className="rounded border border-neutral-800 bg-neutral-900/60 p-1.5 text-neutral-400">
      {catalogUnit.display_name && <div className="font-semibold text-neutral-300">{catalogUnit.display_name}</div>}
      <div>
        {catalogUnit.category} · {catalogUnit.move_verb}/{catalogUnit.move_family} · {catalogUnit.hit_points} hp
        {flags && ` · ${flags}`}
      </div>
    </div>
  );
}
