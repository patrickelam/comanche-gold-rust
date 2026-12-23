// Oracle mission wire-format encodings shared by the editor UI and the
// map model: `team_bits` override bits, the route byte, fixed-point
// object positions, full-circle angles, unit-group letters, and trigger
// rule splitting. Every helper preserves the server's byte semantics
// exactly — this module names the encodings, it does not reinterpret
// them.

// ---- team_bits override (POS byte-1 high bits) -------------------------
// The packed `team_bits` high bits override the `.AI` template faction:
// 0x40 Enemy/Red, 0x80 Friendly/Blue, 0xc0 both teams; 0x00 inherits.
export const TEAM_OVERRIDE_MASK = 0xc0;
export const TEAM_OVERRIDE_ENEMY = 0x40;
export const TEAM_OVERRIDE_FRIENDLY = 0x80;
export const TEAM_OVERRIDE_BOTH = 0xc0;
/** The masked override nibble of a placement's `team_bits`
 *  (0x00 = inherit the `.AI` template's good/bad team flags). */
export const teamOverrideBits = (teamBits: number) => teamBits & TEAM_OVERRIDE_MASK;

// ---- route byte --------------------------------------------------------
// Route byte = group*10 + ordinal over the A..P grid; group 0 /
// ordinal 0 is "no route". Group A follows the player waypoint list;
// groups B..P own the NPC route point sets.
export const routeByte = (group: number, ordinal: number) => group * 10 + ordinal;
/** Inverse of `routeByte`: the group index and waypoint ordinal a route
 *  byte encodes. */
export const decodeRouteByte = (route: number): { group: number; ordinal: number } => ({
  group: Math.floor(route / 10),
  ordinal: route % 10,
});
/** Lowercase route-group letter for a group index (0 → "a" … 15 → "p"). */
export const routeGroupLetter = (group: number) => String.fromCharCode(97 + group);
/** NPC route letter owned by a unit group, or null — only groups 1..15
 *  (B..P) carry NPC waypoint routes; group 0/A is the player list. */
export const npcRouteLetter = (group: number) =>
  group >= 1 && group <= 15 ? routeGroupLetter(group) : null;

// ---- object positions --------------------------------------------------
// Object positions are fixed-point: `pos >> 19` yields the world cell
// (position-units spec). One map cell is CELL_TO_OBJ position units.
export const OBJ_POS_SHIFT = 19;
export const CELL_TO_OBJ = 1 << OBJ_POS_SHIFT;
/** Fixed-point object position → world cell (arithmetic shift, matching
 *  the wire decode). */
export const posToCell = (position: number) => position >> OBJ_POS_SHIFT;
/** World cell → fixed-point object position, truncated to int32 like
 *  the wire encoder. */
export const cellToPos = (cell: number) => (cell * CELL_TO_OBJ) | 0;

// ---- full-circle angles ------------------------------------------------
// Oracle yaw/attitude angles are u32 full-circle turns: ANGLE_FULL_CIRCLE
// units = 360°. ANGLE_U32_MAX is the raw-u32 divisor used when
// normalizing a stored angle to radians/degrees.
export const ANGLE_FULL_CIRCLE = 0x100000000;
export const ANGLE_U32_MAX = 0xffffffff;
export const degToFullCircle = (degrees: number) =>
  Math.round((degrees / 360) * ANGLE_FULL_CIRCLE) >>> 0;
export const fullCircleToDeg = (fullCircleAngle: number) => ((fullCircleAngle >>> 0) / ANGLE_FULL_CIRCLE) * 360;
export const radiansToFullCircle = (radians: number) =>
  Math.round((radians / (Math.PI * 2)) * ANGLE_FULL_CIRCLE) >>> 0;
/** Raw u32 full-circle angle → radians (nose-vector math). */
export const yawToRadians = (yaw: number) => (yaw / ANGLE_U32_MAX) * Math.PI * 2;

// ---- unit groups -------------------------------------------------------
/** Oracle group-operand encoder (inverse of the `(byte-1)&0x1f` +pair
 *  decode): group 0-25 → "A".."Z"; group 32-57 → "AA".."ZA". Groups
 *  26-31 have no printable encoding and return null. */
export function unitGroupName(groupIndex: number): string | null {
  if (groupIndex >= 0 && groupIndex < 26) return String.fromCharCode(65 + groupIndex);
  if (groupIndex >= 32 && groupIndex < 58) return String.fromCharCode(65 + (groupIndex - 32)) + "A";
  return null;
}

// ---- trigger rules -----------------------------------------------------
/** Split a trigger section into rules — `if`-delimited groups, matching
 *  `ops::split_trigger_rules` so frontend indices match `rule_index`. */
export const splitTriggerRules = (section: string[]): string[][] => {
  const rules: string[][] = [];
  let currentRule: string[] = [];
  for (const line of section) {
    if (/^\s*if\b/i.test(line) && currentRule.length > 0) {
      rules.push(currentRule);
      currentRule = [];
    }
    currentRule.push(line);
  }
  if (currentRule.length > 0) rules.push(currentRule);
  return rules;
};
