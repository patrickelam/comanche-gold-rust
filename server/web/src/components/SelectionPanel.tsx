// Selection inspector for the Mission Editor: rendered 3DO preview +
// the retail editor's Edit Object property set (heading/pitch/bank,
// waygroup + waypoint ordinal, player/enemy goal flags, group,
// control/state, tier gate).

import { useState } from "react";
import { TEAM_META, effectiveTeam, startPositionSlots, type TeamSide } from "../mapModel";
import {
  TEAM_OVERRIDE_BOTH,
  TEAM_OVERRIDE_ENEMY,
  TEAM_OVERRIDE_FRIENDLY,
  decodeRouteByte,
  degToFullCircle,
  fullCircleToDeg,
  posToCell,
  routeByte,
  routeGroupLetter,
  teamOverrideBits,
} from "../missionFormat";
import type { CatalogUnit, MissionDocument, Placement } from "../types";
import { PreviewImg, UnitDescription } from "./UnitPreview";

const teamBadge = (team: TeamSide) => (
  <span
    className="ml-1 rounded px-1 text-[10px] font-semibold"
    style={{ background: `${TEAM_META[team].color}26`, color: TEAM_META[team].color }}
  >
    {TEAM_META[team].short}
  </span>
);

/** Numeric input that edits locally and commits on Enter or blur — no
 *  per-keystroke ops (typing "90" mustn't send "9" then "90"). Esc
 *  restores the doc value. */
function CommitNumber({
  value,
  onCommit,
  className,
  min,
  max,
  step,
  title,
}: {
  value: number;
  onCommit: (newValue: number) => void;
  className?: string;
  min?: number;
  max?: number;
  step?: number;
  title?: string;
}) {
  const [text, setText] = useState<string | null>(null);
  const commit = () => {
    if (text != null) {
      const numericValue = Number(text);
      if (Number.isFinite(numericValue) && numericValue !== value) onCommit(numericValue);
    }
    setText(null);
  };
  return (
    <input
      type="number"
      className={className}
      title={title}
      min={min}
      max={max}
      step={step}
      value={text ?? String(value)}
      onChange={(event) => setText(event.target.value)}
      onBlur={commit}
      onKeyDown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          (event.target as HTMLInputElement).blur();
        } else if (event.key === "Escape") {
          setText(null);
          (event.target as HTMLInputElement).blur();
          event.stopPropagation();
        }
      }}
    />
  );
}

export function SelectionPanel({
  doc,
  p: placement,
  units,
  terrainStem,
  sendOp,
  onDeleted,
}: {
  doc: MissionDocument;
  p: Placement;
  units: CatalogUnit[];
  terrainStem: string | null;
  sendOp: (missionOp: Record<string, unknown>) => Promise<void>;
  onDeleted: () => void;
}) {
  const typeStem = doc.ai_types[placement.type_index] ?? "?";
  const catalogUnit = units.find((unit) => unit.stem.toUpperCase() === typeStem.toUpperCase());
  const team = effectiveTeam(placement, catalogUnit);
  // What "inherit .AI" resolves to for this unit type.
  const inherited = catalogUnit ? effectiveTeam({ team_bits: 0 }, catalogUnit) : "neutral";
  const startSlot = startPositionSlots(doc, units).get(placement.id);
  const { group, ordinal } = decodeRouteByte(placement.route);
  const parseNumber = (text: string) => (Number.isFinite(Number(text)) ? Number(text) : 0);
  const rowClass = "flex items-center justify-between gap-2";
  const inputClass = "w-20 rounded border border-neutral-700 bg-neutral-800 px-1";

  return (
    <div className="space-y-1.5">
      <div className="font-semibold">
        {startSlot != null ? `Start Position ${startSlot} · ` : ""}#{placement.id} {typeStem}
        {teamBadge(team)}
      </div>
      {startSlot != null && (
        <div className="rounded border border-emerald-900 bg-emerald-950/40 px-1.5 py-1 text-[11px] text-emerald-300">
          spawn order {startSlot} — solo and roster slot 1 use Start Position 1
        </div>
      )}
      {/* Live 3DO render — the "which gas tank is it" thumbnail. */}
      <PreviewImg
        key={typeStem}
        stem={typeStem}
        terrain={terrainStem ?? undefined}
        camo={doc.header.terrain_camo}
      />
      {catalogUnit && <UnitDescription u={catalogUnit} />}
      <div className="text-neutral-500">
        cell ({posToCell(placement.x)}, {posToCell(placement.z)}) · alt {placement.alt} · tier {placement.tier}
      </div>
      <label className={rowClass} title="Heading in degrees (retail Edit Object dialog)">
        heading°
        <CommitNumber
          className={inputClass}
          value={Math.round(fullCircleToDeg(placement.yaw))}
          onCommit={(newValue) =>
            void sendOp({ op: "move_unit", id: placement.id, x: placement.x, z: placement.z, yaw: degToFullCircle(newValue) })
          }
        />
      </label>
      <label className={rowClass}>
        pitch°
        <CommitNumber
          className={inputClass}
          value={Math.round(fullCircleToDeg(placement.pitch))}
          onCommit={(newValue) => void sendOp({ op: "update_unit", id: placement.id, pitch: degToFullCircle(newValue) })}
        />
      </label>
      <label className={rowClass}>
        bank°
        <CommitNumber
          className={inputClass}
          value={Math.round(fullCircleToDeg(placement.roll))}
          onCommit={(newValue) => void sendOp({ op: "update_unit", id: placement.id, roll: degToFullCircle(newValue) })}
        />
      </label>
      <label className={rowClass} title="Mission-unit group (POS byte-1 low 6 bits)">
        unit group
        <CommitNumber
          className={inputClass}
          value={placement.unit_group}
          onCommit={(newValue) => void sendOp({ op: "update_unit", id: placement.id, unit_group: newValue })}
        />
      </label>
      <div className={rowClass} title="Waygroup letter + waypoint ordinal — the route byte (group*10+ordinal); A follows the player waypoint list, B..P the NPC route groups">
        <span>waygroup · ordinal</span>
        <span className="flex items-center gap-1">
          <select
            className="rounded border border-neutral-700 bg-neutral-800 px-1"
            value={group}
            onChange={(event) =>
              void sendOp({ op: "update_unit", id: placement.id, route: routeByte(parseNumber(event.target.value), ordinal) })
            }
          >
            {Array.from({ length: 16 }, (_, routeGroupIndex) => (
              <option key={routeGroupIndex} value={routeGroupIndex}>
                {routeGroupLetter(routeGroupIndex).toUpperCase()}
              </option>
            ))}
          </select>
          <CommitNumber
            min={0}
            max={9}
            className="w-12 rounded border border-neutral-700 bg-neutral-800 px-1"
            value={ordinal}
            onCommit={(newValue) =>
              void sendOp({ op: "update_unit", id: placement.id, route: routeByte(group, Math.max(0, Math.min(9, Math.round(newValue)))) })
            }
          />
        </span>
      </div>
      <label
        className={rowClass}
        title="Per-placement team override (POS byte-1 high bits): Enemy/Red 0x40, Friendly/Blue 0x80. 'Inherit .AI' keeps the faction declared in the unit's .AI record — affects targeting, faction color, and who attacks whom"
      >
        team
        <select
          className="rounded border border-neutral-700 bg-neutral-800 px-1"
          value={teamOverrideBits(placement.team_bits)}
          onChange={(event) =>
            void sendOp({ op: "update_unit", id: placement.id, team_bits: parseNumber(event.target.value) })
          }
        >
          <option value={0}>inherit .AI — {TEAM_META[inherited].label}</option>
          <option value={TEAM_OVERRIDE_ENEMY}>Enemy / Red</option>
          <option value={TEAM_OVERRIDE_FRIENDLY}>Friendly / Blue</option>
          {teamOverrideBits(placement.team_bits) === TEAM_OVERRIDE_BOTH && <option value={TEAM_OVERRIDE_BOTH}>Both teams (0xc0)</option>}
        </select>
      </label>
      <label className={rowClass} title="Mutable control/state byte (DAT_0046c580)">
        control
        <input
          type="number"
          className={inputClass}
          value={placement.control}
          onChange={(event) => void sendOp({ op: "update_unit", id: placement.id, control: parseNumber(event.target.value) })}
        />
      </label>
      <label className={rowClass} title="Player-count gate: 0 loads for every player count, 1 needs ≥2 players, …">
        tier
        <input
          type="number"
          className={inputClass}
          value={placement.tier}
          onChange={(event) => void sendOp({ op: "update_unit", id: placement.id, tier: parseNumber(event.target.value) })}
        />
      </label>
      <div className="flex gap-2 pt-2">
        <button
          className="rounded bg-emerald-800 px-2 py-1"
          title="Place an exact copy — same type, group, team, route, attitude, altitude, and tier"
          onClick={() => void sendOp({ op: "clone_unit", id: placement.id })}
        >
          Duplicate
        </button>
        <button
          className="rounded bg-sky-800 px-2 py-1"
          title="Drop the unit's altitude onto the terrain surface"
          onClick={() => void sendOp({ op: "snap_placement_to_terrain", id: placement.id })}
        >
          Snap to Terrain
        </button>
        <button
          className="rounded bg-red-800 px-2 py-1"
          onClick={() => {
            void sendOp({ op: "delete_unit", id: placement.id });
            onDeleted();
          }}
        >
          Delete
        </button>
      </div>
    </div>
  );
}
