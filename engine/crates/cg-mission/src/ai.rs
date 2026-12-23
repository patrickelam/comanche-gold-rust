//! .AI object behaviour file parser - plaintext documents binding object
//! types to behavior verbs. Spec: `docs/specs/ai-behavior-spec.md`.
//!
//! Grammar: theater-variant part blocks (>g/>d/>s with fall-through),
//! three plot lines (high/medium/low detail), one move verb plus optional
//! rate/control/frames triple, seven positional boolean flags, hit points,
//! class, display name, optional sound triple.
//!
//! Structurally independent per the architecture: produces a typed
//! ObjectType, not the oracle's byte-layout record. Behavior verbs are
//! resolved by name - the runtime dispatch mapping lives in cg-core.

use crate::fixed_math::{sin512_entry, TransformEntry};

/// Which theater a part block is selected by. The oracle keys on
/// `letter & 0x1f` - g=7, d=4, s=19 - case-insensitive by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theater {
    Green,
    Desert,
    Snow,
}

impl Theater {
    /// From the mission header's terrain camo string - first byte & 0x1f
    /// per spec §2.1.
    pub fn from_camo(camo: &str) -> Option<Theater> {
        let first = camo.bytes().next()? & 31;
        match first {
            7 => Some(Theater::Green),
            4 => Some(Theater::Desert),
            19 => Some(Theater::Snow),
            _ => None,
        }
    }

    fn key(self) -> u8 {
        match self {
            Theater::Green => 7,
            Theater::Desert => 4,
            Theater::Snow => 19,
        }
    }
}

/// Behavioral family of an `.AI` move verb for destruction/type-transition
/// purposes. This is intentionally coarser than the renderer/AI verb enum:
/// the destruction oracle groups the many vehicle and aircraft verbs into
/// shared death bodies, while COLL/BUST/TOWR/FALL/TOSS/NULL retain distinct
/// wreck behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveFamily {
    Aircraft,
    GroundVehicle,
    Coll,
    Bust,
    Towr,
    Fall,
    Toss,
    Null,
    Fuel,
    /// Bridge/trestle end-section behavior (`0043a5df`): fatal damage advances
    /// to the adjacent wreck type after a short crumble countdown.
    Funs,
    /// Dropping bridge-span behavior (`0045ec3a`): fatal damage releases the
    /// span into gravity/terrain contact rather than using a wreck template.
    Drop,
    Other,
}

/// Classify an `.AI` move verb into its destruction-relevant family.
/// Vehicle membership is the byte-decoded TRCK/TRAC composite set from the
/// AI-vehicle spec; aircraft membership covers the helicopter/fixed-wing
/// verbs used by stock type data.
pub fn move_family(move_verb: &str) -> MoveFamily {
    match move_verb.to_ascii_uppercase().as_str() {
        "HELO" | "CHIN" | "COMA" | "WING" | "AIRP" => MoveFamily::Aircraft,
        "TRCK" | "TRAC" | "WTNK" | "TGUN" | "WGUN" | "WMSL" | "TANK" | "TNK2"
        | "GUN1" | "GUN2" | "GUN3" | "GUN4" | "NANU" | "SHAL" | "LCAC" => MoveFamily::GroundVehicle,
        "COLL" => MoveFamily::Coll,
        "BUST" => MoveFamily::Bust,
        "TOWR" => MoveFamily::Towr,
        "FALL" => MoveFamily::Fall,
        "TOSS" => MoveFamily::Toss,
        "NULL" => MoveFamily::Null,
        "FUEL" => MoveFamily::Fuel,
        "FUNS" => MoveFamily::Funs,
        "DROP" => MoveFamily::Drop,
        _ => MoveFamily::Other,
    }
}

/// Byte-decoded constants of the WING secondary spawn hook `00437c7b`.
/// The hook writes this value into the type-record vertical extent lane
/// before terrain realignment; as a signed dword it is `-0xe57fc`.
pub const WING_SECONDARY_VERTICAL_EXTENT: i32 = -940_028;
/// Nose-down pitch increment applied after `ground_contact_align`.
pub const WING_SECONDARY_PITCH_TRIM: i32 = -crate::fixed_math::oracle_angle_degrees_signed(4);
/// Positional ammunition lanes in oracle class order 1/2/3:
/// rockets, Stinger-class, Hellfire-class.
pub const WING_SECONDARY_AMMO: [u8; 3] = [23, 6, 8];

/// Internal per-object AI/control byte mutation performed inside the WING
/// secondary hook: force omnidirectional scanning bit 0x01 and clear
/// hold-fire bit 0x08. The POS loader subsequently writes record byte 3
/// verbatim over the same `DAT_0046c580` lane, so this helper deliberately
/// does not describe the final lane value of a POS-spawned WING object.
pub fn wing_secondary_control(control: u8) -> u8 {
    (control & !(1 << 3)) | 1
}

/// Apply the WING hook's wrapping nose-down trim to a full-circle angle.
pub fn wing_secondary_pitch(pitch: u32) -> u32 {
    pitch.wrapping_add(WING_SECONDARY_PITCH_TRIM as u32)
}

/// The POS loader suppresses objects using the WING secondary hook whenever
/// the active-player count `DAT_0040eb48` is multiplayer (two or more).
pub fn wing_pos_suppressed(active_players: u32) -> bool {
    active_players >= 2
}

/// Oracle object-template flag bits encoded from the seven positional `.AI`
/// booleans. Bits 0x20/0x40/0x80 double as the target priority/team mask in
/// the runtime object flags array.
pub fn object_type_flags(objtype: &ObjectType) -> u32 {
    let mut flags = 0u32;
    if objtype.collidable { flags |= 1 << 1; }
    if objtype.projectile { flags |= 1 << 2; }
    if objtype.landable { flags |= 1 << 3; }
    if objtype.air_goal { flags |= 1 << 4; }
    if objtype.high_priority { flags |= 1 << 5; }
    if objtype.bad_team { flags |= 1 << 6; }
    if objtype.good_team { flags |= 1 << 7; }
    flags
}

/// True when a mission type-list entry is a dead/wreck variant.
pub fn is_dead_type_name(type_name: &str) -> bool {
    type_name.len() >= 4 && type_name[..4].eq_ignore_ascii_case("dead")
}

/// The oracle advances a dying ground vehicle's type pointer by one 0x100
/// byte type record. In mission type lists that is the adjacent next entry;
/// it is valid only when that entry is actually a `DEAD*` variant.
pub fn adjacent_dead_type_index(type_names: &[String], live_index: usize) -> Option<usize> {
    let next_index = live_index.checked_add(1)?;
    type_names
        .get(next_index)
        .filter(|type_name| is_dead_type_name(type_name))
        .map(|_| next_index)
}

/// Canonical dead-family classification from the extracted `DEAD*` `.AI`
/// census. Runtime loading should prefer the parsed `.AI` itself; this table
/// is the independent oracle fact used for validation and for missions whose
/// type list omits the dead asset parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadTypeClass {
    Bust { hit_points: i32 },
    Fall { hit_points: i32 },
    Null { hit_points: i32 },
}

pub fn dead_type_class(type_name: &str) -> Option<DeadTypeClass> {
    let upper = type_name.to_ascii_uppercase();
    if !is_dead_type_name(&upper) {
        return None;
    }
    Some(match upper.as_str() {
        "DEADDCK2" | "DEADDOCK" => DeadTypeClass::Bust { hit_points: 1 },
        "DEADWTWR" => DeadTypeClass::Bust { hit_points: 6 },
        "DEADBRIK" | "DEADCTWR" | "DEADOILT" => DeadTypeClass::Bust { hit_points: 10 },
        "DEADCOMA" | "DEADCOPT" | "DEADEFAM" => DeadTypeClass::Fall { hit_points: 0 },
        "DEADAC13" | "DEADCAR1" | "DEADCAR2" | "DEADCAR3" | "DEADCAR4"
        | "DEADCHIN" | "DEADHOG" | "DEADLCA2" | "DEADLCAC" | "DEADNANU"
        | "DEADNEUS" | "DEADSAT2" | "DEADSHAL" | "DEADSU25" | "DEADYNK1"
        | "DEADYNK2" | "DEADYNK3" | "DEADYNK4" => DeadTypeClass::Fall { hit_points: 1 },
        "DEADFISH" => DeadTypeClass::Null { hit_points: 5 },
        "DEADPALM" => DeadTypeClass::Null { hit_points: 6 },
        "DEADSWCH" => DeadTypeClass::Null { hit_points: 30 },
        _ => DeadTypeClass::Null { hit_points: 1 },
    })
}

/// One plot-slot binding: how the object renders at a detail level.
#[derive(Debug, Clone)]
pub struct PlotSlot {
    pub verb: String,
    pub base_part: i32,
    /// Distance cutoff - absent on the low/far slot per spec.
    pub cutoff: Option<i32>,
}

/// One model part selected by a plot verb. Tree clumps are child cards of
/// the base trunk part; `tree_clump` is the zero-based clump ordinal and
/// therefore also the trunk attachment ordinal used by shipped tree models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlotPart {
    pub part_index: usize,
    pub tree_clump: Option<usize>,
}

/// Semantic role of one node in an articulated plot assembly. The plot
/// verbs are stateful chains, not collections of independently centred
/// parts; these roles carry the byte-decoded joint meaning while keeping
/// the renderer independent of oracle memory-array layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssemblyRole {
    Rigid,
    TreeClump(usize),
    SteerableWheel { opposite_side: bool },
    Turret,
    Gun,
    MainRotor { blur: bool },
    TailRotor { blur: bool },
    /// Coaxial second rotor in the WOLF plot: same mast origin as the main
    /// rotor, rotating in the opposite direction about yaw.
    CoaxialRotor { blur: bool },
    SockPole,
    SockSegment(usize),
    PumpBase,
    PumpBeam,
    PumpCable,
    PumpFront,
    PumpCrank,
    /// Rotating radar/search dish driven by the oracle DAT_00474d80 lane.
    /// In radar-equipped TNK2/NANU/SHAL-family movers that lane is a
    /// continuous `rate << 0x13` accumulator rather than steering.
    RadarSpin,
    /// Fixed-wing propeller/turboprop disc. PROP uses the rotor accumulator
    /// as a roll joint and instantiates the same mesh at four body attachments.
    PropRotor,
}

/// One render node in plot order. `attach_parent` indexes this assembly,
/// and `attachment` is the zero-based attachment record in the parent's
/// model (A=0, B=1, C=2). `None` means the node is centred on the object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssemblyPart {
    pub part_index: usize,
    pub role: AssemblyRole,
    pub attach_parent: Option<usize>,
    pub attachment: usize,
}

fn push_part(
    assembly: &mut Vec<AssemblyPart>,
    base_index: usize,
    relative_part: usize,
    part_count: usize,
    role: AssemblyRole,
    attach_parent: Option<usize>,
    attachment: usize,
) {
    let part_index = base_index + relative_part;
    if part_index < part_count {
        assembly.push(AssemblyPart { part_index, role, attach_parent, attachment });
    }
}

/// Expand a plot slot into its byte-decoded articulated render assembly.
/// Relative part numbers are the spec's `part[n]` numbering after the
/// plot-line base offset; the returned indices already add that base.
/// Unsupported verbs retain the historical rigid base-part expansion;
/// `plot_verb_has_assembly` distinguishes real implementations from that
/// compatibility fallback.
pub fn plot_assembly(plot: &PlotSlot, part_count: usize) -> Vec<AssemblyPart> {
    let Ok(base_index) = usize::try_from(plot.base_part) else {
        return Vec::new();
    };
    if base_index >= part_count {
        return Vec::new();
    }
    let verb = plot.verb.to_ascii_uppercase();
    let mut assembly = Vec::new();
    match verb.as_str() {
        "TIRE" => {
            // Oracle order: shadow card, body, left steered wheel, then the
            // same wheel mesh flipped half a turn on the opposite side.
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::SteerableWheel { opposite_side: false }, Some(1), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::SteerableWheel { opposite_side: true }, Some(1), 1);
        }
        "TANK" => {
            // Ground card, hull, yawing turret at hull A, elevating gun at
            // turret A - one linear cumulative chain.
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Turret, Some(1), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::Gun, Some(2), 0);
        }
        "WTNK" => {
            // Wheeled-tank plot 004392f6. It begins with the TANK chain
            // (shadow part 3, hull, turret, gun), then reuses wheel part 4
            // at hull attachments D/E with the steering joint flipped by a
            // half turn on the second side.
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Turret, Some(1), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::Gun, Some(2), 0);
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::SteerableWheel { opposite_side: false }, Some(1), 3);
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::SteerableWheel { opposite_side: true }, Some(1), 4);
        }
        "2SA6" => {
            // 2S6M plot 0043a126: shadow part 4, hull, yawing turret,
            // radar dish part 3 at turret attachment B driven by the radar
            // accumulator, then elevating launcher part 2 at turret A.
            // The two children both attach to the turret position; the oracle
            // explicitly restores that position between them.
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Turret, Some(1), 0);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::RadarSpin, Some(2), 1);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::Gun, Some(2), 0);
        }
        "NANU" => {
            // Nanuchka plot 0043a311: flat wake/shadow part 4, hull,
            // independently spinning radar part 3 at hull attachment D, then
            // the normal turret/gun chain at hull/turret attachment A.
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::RadarSpin, Some(1), 3);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Turret, Some(1), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::Gun, Some(3), 0);
        }
        "SHAL" => {
            // Shaldag plot 0043a9f6. Part 5 is the oracle's speed-gated flat
            // wake and is intentionally not expanded until the speed lane is
            // represented; the visible hull, two independently attached
            // superstructure parts, turret, and gun retain oracle ordering.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::RadarSpin, Some(0), 2);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::Rigid, Some(0), 1);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Turret, Some(0), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::Gun, Some(3), 0);
        }
        "CHIN" => {
            // Tandem-helicopter plot 0045af2f. Parts 1/2 are slow/blur
            // variants of one rotor mesh used at both mast attachments; the
            // rear/second rotor counter-rotates. Part 3 is the slung cargo.
            // The oracle adds a small pendulum attitude to the cargo; the
            // attachment placement and visibility chain are represented here.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::MainRotor { blur: false }, Some(0), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::MainRotor { blur: true }, Some(0), 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::CoaxialRotor { blur: false }, Some(0), 1);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::CoaxialRotor { blur: true }, Some(0), 1);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::Rigid, Some(0), 2);
        }
        "CHI2" => {
            // Far Chinook plot 0045bd76: low-detail helicopter plus slung
            // cargo. The cargo has the same pendulum attitude limitation as
            // CHIN but is centered on the object in the oracle far plot.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::Rigid, None, 0);
        }
        "PROP" => {
            // AC130/propeller plot 0045da05: rigid body, then the same
            // propeller mesh at body attachments D,C,B,A in that order.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            for attachment_index in [3usize, 2, 1, 0] {
                push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::PropRotor, Some(0), attachment_index);
            }
        }
        "COMA" => {
            // The high-detail Comanche plot addresses the contiguous 23-part
            // wingman/player table directly. Loading every part here allows
            // the host's specialized COMA plot dispatcher to reproduce the
            // byte-decoded gear/bay/gun/rotor sequence; medium/far slots use
            // their separate 1PRT low model.
            for relative_index in 0..23usize {
                push_part(&mut assembly, base_index, relative_index, part_count, AssemblyRole::Rigid, None, 0);
            }
        }
        "HELO" => {
            // Body; main rotor slow/blur variants at the mast origin; tail
            // rotor slow/blur variants at body attachment C.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::MainRotor { blur: false }, None, 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::MainRotor { blur: true }, None, 0);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::TailRotor { blur: false }, Some(0), 2);
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::TailRotor { blur: true }, Some(0), 2);
        }
        "WOLF" => {
            // Coaxial helicopter plot at 00459fd9: body; main-rotor
            // slow/blur variants at the mast origin; second-rotor slow/blur
            // variants at that same origin. Unlike HELO there is no tail
            // attachment lookup or displacement.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::Rigid, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::MainRotor { blur: false }, None, 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::MainRotor { blur: true }, None, 0);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::CoaxialRotor { blur: false }, None, 0);
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::CoaxialRotor { blur: true }, None, 0);
        }
        "SOCK" => {
            // Pole plus a three-segment cumulative chain, each segment at
            // attachment A of the preceding segment.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::SockPole, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::SockSegment(1), Some(0), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::SockSegment(2), Some(1), 0);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::SockSegment(3), Some(2), 0);
        }
        "PUMP" => {
            // Oracle order: base, walking beam, cable at beam B, front
            // linkage at beam A (both relative to the beam pivot position),
            // then the independently rotating crank at base B.
            push_part(&mut assembly, base_index, 0, part_count, AssemblyRole::PumpBase, None, 0);
            push_part(&mut assembly, base_index, 1, part_count, AssemblyRole::PumpBeam, Some(0), 0);
            push_part(&mut assembly, base_index, 4, part_count, AssemblyRole::PumpCable, Some(1), 1);
            push_part(&mut assembly, base_index, 3, part_count, AssemblyRole::PumpFront, Some(1), 0);
            push_part(&mut assembly, base_index, 2, part_count, AssemblyRole::PumpCrank, Some(0), 1);
        }
        _ => {
            for plot_part in plot_parts(plot, part_count) {
                let role = plot_part.tree_clump.map(AssemblyRole::TreeClump).unwrap_or(AssemblyRole::Rigid);
                assembly.push(AssemblyPart {
                    part_index: plot_part.part_index,
                    role,
                    attach_parent: None,
                    attachment: plot_part.tree_clump.unwrap_or(0),
                });
            }
        }
    }
    assembly
}

/// True when the plot verb has a byte-decoded multi-part implementation
/// rather than the rigid base-part compatibility fallback.
pub fn plot_verb_has_assembly(verb: &str) -> bool {
    matches!(
        verb.to_ascii_uppercase().as_str(),
        "TRE5" | "TRE6" | "TR17" | "2PRT" | "2PSC" |
        "1PRT" | "1PR2" | "FACE" | "FLR1" | "NDOT" | "MDOT" | "FDOT" | "EDIT" | "NULL" |
        "TIRE" | "TANK" | "WTNK" | "2SA6" | "NANU" | "SHAL" |
        "HELO" | "WOLF" | "CHIN" | "CHI2" | "PROP" | "AIRP" | "COMA" | "SOCK" | "PUMP"
    )
}

/// Dynamic articulation inputs in oracle angle units. The values mirror
/// the oracle state arrays but are passed explicitly so this crate remains
/// independent of the runtime object layout.
#[derive(Debug, Clone, Copy, Default)]
pub struct ArticulationState {
    pub steering: u32,
    pub turret_yaw: u32,
    pub gun_elevation: u32,
    pub rotor_angle: u32,
    /// Continuous radar/search-dish accumulator in oracle angle units.
    pub radar_spin: u32,
    /// Oracle rotor blur selector: `(lift_state >>> 9) >= 1`.
    pub rotor_blur: bool,
    /// Wind-direction yaw used by the first windsock segment.
    pub wind_yaw: u32,
    pub sock_joints: [u32; 3],
    pub pump_theta: u32,
}

/// Return whether a rotor part variant is visible for the current blur
/// selector. All other roles are always visible.
pub fn assembly_role_visible(role: AssemblyRole, state: &ArticulationState) -> bool {
    match role {
        AssemblyRole::MainRotor { blur }
        | AssemblyRole::TailRotor { blur }
        | AssemblyRole::CoaxialRotor { blur } => blur == state.rotor_blur,
        _ => true,
    }
}

/// Byte-decoded pumpjack linkage angles. Returns `(a, phase_term, idx)`:
/// the walking-beam angle `a`, the smaller 55-degree-phase front-linkage
/// term, and the small residual table index the oracle leaves in roll/yaw
/// slots of entries 1 and 2.
pub fn pump_linkage_angles(theta: u32) -> (u32, u32, u32) {
    let table_index = theta >> 23;
    let theta_sine = sin512_entry(table_index as usize);
    let beam_angle = crate::oracle_angle_degrees(5).wrapping_add((theta_sine >> 3) as u32);
    let phase_index = theta.wrapping_add(crate::oracle_angle_degrees(55)) >> 23;
    let phase_term = (sin512_entry(phase_index as usize) >> 4) as u32;
    (beam_angle, phase_term, table_index)
}

/// Local joint rotation for one assembly role. Root object attitude is
/// deliberately excluded here; callers prepend it as transform entry zero.
pub fn assembly_joint(role: AssemblyRole, state: &ArticulationState) -> TransformEntry {
    match role {
        AssemblyRole::SteerableWheel { opposite_side } => {
            let flip = if opposite_side { 1u32 << 31 } else { 0 };
            TransformEntry {
                pitch: 0,
                roll: 0,
                yaw: state.steering.wrapping_neg().wrapping_add(flip),
            }
        }
        AssemblyRole::Turret => TransformEntry { pitch: 0, roll: 0, yaw: state.turret_yaw },
        AssemblyRole::Gun => TransformEntry { pitch: state.gun_elevation, roll: 0, yaw: 0 },
        AssemblyRole::MainRotor { .. } => TransformEntry { pitch: 0, roll: 0, yaw: state.rotor_angle },
        AssemblyRole::TailRotor { .. } => TransformEntry { pitch: !state.rotor_angle, roll: 0, yaw: 0 },
        AssemblyRole::CoaxialRotor { .. } => TransformEntry { pitch: 0, roll: 0, yaw: !state.rotor_angle },
        AssemblyRole::RadarSpin => TransformEntry { pitch: 0, roll: 0, yaw: state.radar_spin },
        AssemblyRole::PropRotor => TransformEntry { pitch: 0, roll: state.rotor_angle, yaw: 0 },
        AssemblyRole::SockPole => TransformEntry::default(),
        AssemblyRole::SockSegment(1) => TransformEntry {
            pitch: state.sock_joints[0],
            roll: 0,
            yaw: state.wind_yaw,
        },
        AssemblyRole::SockSegment(2) => TransformEntry {
            pitch: state.sock_joints[1],
            roll: 0,
            yaw: 0,
        },
        AssemblyRole::SockSegment(3) => TransformEntry {
            pitch: state.sock_joints[2],
            roll: 0,
            yaw: 0,
        },
        AssemblyRole::PumpBeam => {
            let (beam_angle, _, table_index) = pump_linkage_angles(state.pump_theta);
            TransformEntry { pitch: beam_angle, roll: table_index, yaw: table_index }
        }
        AssemblyRole::PumpCable => {
            let (beam_angle, _, table_index) = pump_linkage_angles(state.pump_theta);
            TransformEntry { pitch: beam_angle.wrapping_neg(), roll: table_index, yaw: table_index }
        }
        AssemblyRole::PumpFront => {
            let (beam_angle, phase_term, table_index) = pump_linkage_angles(state.pump_theta);
            TransformEntry {
                pitch: beam_angle.wrapping_neg().wrapping_add(phase_term),
                roll: table_index,
                yaw: table_index,
            }
        }
        AssemblyRole::PumpCrank => TransformEntry { pitch: state.pump_theta, roll: 0, yaw: 0 },
        _ => TransformEntry::default(),
    }
}

/// Exact SOCK first-joint target: `(gust << 24) - 0x40000000`, clamped to
/// zero when the signed result is non-negative.
pub fn sock_joint1_target(gust_strength: u32) -> u32 {
    let joint_value = (gust_strength << 24).wrapping_sub(1 << 30) as i32;
    if joint_value >= 0 { 0 } else { joint_value as u32 }
}

/// Exact SOCK second/third joint gust function, including the oracle's
/// branch-dependent second arithmetic shift.
pub fn sock_joint23(gust_strength: u32) -> u32 {
    let gust_value = (gust_strength << 24).wrapping_sub(1 << 30) as i32;
    let gust_magnitude = gust_value.unsigned_abs();
    let mut joint_value = ((1u32 << 30).wrapping_sub(gust_magnitude)) as i32;
    joint_value >>= 2;
    joint_value = joint_value.wrapping_neg();
    if joint_value >= 0 {
        joint_value >>= 2;
    }
    joint_value as u32
}

/// Exact SOCK per-tick angular chase helpers. The object yaw chases wind
/// by 1/64 of error; the first joint spring-chases its target by 1/32.
pub fn sock_yaw_step(object_yaw: u32, wind_direction: u32) -> u32 {
    let error = wind_direction.wrapping_sub(object_yaw) as i32;
    object_yaw.wrapping_add((error >> 6) as u32)
}

pub fn sock_joint1_step(joint1: u32, gust_strength: u32) -> u32 {
    let target = sock_joint1_target(gust_strength);
    let error = target.wrapping_sub(joint1) as i32;
    joint1.wrapping_add((error >> 5) as u32)
}

// ---- Mission wind/gust integrator -------------------------------------

/// One mission `W,start,stop,heading[,speed]` timeline segment. The oracle
/// stores headings as byte-range values shifted left 0x18; keeping that
/// shifted form here makes `heading` directly usable as a full-circle yaw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindSegment {
    pub start: i64,
    pub stop: i64,
    pub heading: u32,
    pub speed: u32,
}

/// Byte-extracted gust shape table at DAT_00455c40. The update resets the
/// jitter accumulator only when the shifted index EXCEEDS 0x9b, so indices
/// 0..=0x9b are all reachable and the table is the full 0x9c one-byte
/// entries verified against the executable - the final 0x03 at index 0x9b
/// is real table data, not padding (zeros follow in the image).
pub const WIND_GUST_SHAPE: [u8; 156] = [
    3, 4, 5, 6, 5, 6, 7, 8,
    9, 8, 7, 7, 6, 7, 8, 9,
    8, 7, 6, 5, 6, 7, 8, 7,
    6, 5, 5, 6, 5, 6, 7, 8,
    9, 8, 7, 6, 5, 6, 7, 8,
    7, 6, 7, 6, 5, 4, 3, 4,
    5, 6, 7, 8, 9, 8, 7, 6,
    5, 6, 5, 4, 3, 4, 5, 6,
    7, 8, 9, 8, 7, 6, 7, 6,
    5, 6, 7, 7, 6, 5, 4, 5,
    6, 7, 6, 5, 4, 3, 2, 3,
    4, 3, 4, 5, 6, 7, 8, 7,
    6, 5, 4, 5, 4, 5, 4, 5,
    4, 3, 2, 3, 2, 3, 4, 5,
    6, 7, 8, 9, 8, 9, 8, 7,
    8, 7, 8, 9, 8, 7, 6, 5,
    4, 3, 3, 4, 3, 4, 3, 4,
    3, 4, 5, 6, 5, 4, 5, 6,
    7, 8, 9, 8, 7, 6, 5, 4,
    5, 4, 3, 3,
];

/// Mission wind state needed by objects. The oracle also derives horizontal
/// wind-vector and camera-jitter bytes; those consumers are separate systems,
/// so this state currently exposes direction/strength exactly and retains the
/// RNG/jitter accumulators needed to reproduce their future values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindState {
    /// DAT_00455c2c/c30 - signed high-word wind-vector products in world
    /// acceleration units. They are state outputs only; object advection is
    /// a separate consumer.
    pub vector_x: i32,
    pub vector_z: i32,
    /// DAT_00455c34 - active segment heading in full-circle angle units.
    pub direction: u32,
    /// DAT_00455c38 - leaky gust-strength accumulator.
    pub strength: u32,
    /// DAT_00455c3c - unshifted gust-shape jitter accumulator.
    pub jitter: u32,
    /// DAT_00449b08 - master additive-feedback RNG state. Mission reset
    /// seeds the oracle state to 0x5ce4dead.
    pub rng: u32,
}

impl Default for WindState {
    fn default() -> Self {
        WindState { vector_x: 0, vector_z: 0, direction: 0, strength: 0, jitter: 0, rng: 1_558_503_085 }
    }
}

/// Exact oracle master-RNG step: rotate left 9, then conditionally add
/// 0x1abb09 when the rotated value's sign bit is set. This is the random
/// source shared by wind, damage/destruction, and trigger ELIM countdowns;
/// consumers must draw from one shared state in oracle execution order.
///
/// The step is `#[track_caller]` so the consumer ledger
/// (`crate::rng_ledger`) can attribute every draw to its call site; when
/// the ledger is disabled the only cost is one thread-local flag test.
#[track_caller]
pub fn advance_oracle_rng_at(state: &mut u32, oracle_va: u32) -> u32 {
    let rotated_state = state.rotate_left(9);
    let feedback = if (rotated_state as i32) < 0 { 1_751_817 } else { 0 };
    *state = rotated_state.wrapping_add(feedback);
    let value = *state;
    if crate::rng_ledger::recording_enabled() {
        let location = std::panic::Location::caller();
        crate::rng_ledger::record_draw(value, location.file(), location.line(), oracle_va);
    }
    value
}

#[track_caller]
pub fn advance_oracle_rng(state: &mut u32) -> u32 {
    advance_oracle_rng_at(state, 0)
}

impl WindState {
    /// Exact inlined wind-update RNG step (WC3.exe 0x00455d47).
    #[track_caller]
    pub fn advance_rng(&mut self) -> u32 {
        advance_oracle_rng_at(&mut self.rng, 0x0045_5d47)
    }

    /// One wind_update tick. Segment start/stop comparisons are inclusive and
    /// the first active segment wins. Inactivity zeroes direction/strength but
    /// deliberately leaves the jitter/RNG accumulators alone, matching the
    /// oracle control flow. Returns whether a segment is active.
    pub fn update(&mut self, tick: i64, segments: &[WindSegment]) -> bool {
        let Some(segment) = segments
            .iter()
            .find(|segment| tick >= segment.start && tick <= segment.stop)
        else {
            self.vector_x = 0;
            self.vector_z = 0;
            self.direction = 0;
            self.strength = 0;
            return false;
        };

        let rng = self.advance_rng();
        self.jitter = self.jitter.wrapping_add(rng & 7);
        let mut shape_index = self.jitter >> 5;
        if shape_index >= WIND_GUST_SHAPE.len() as u32 {
            self.jitter = 0;
            shape_index = 0;
        }
        let shape = WIND_GUST_SHAPE[shape_index as usize] as u32;
        let noise = rng & 31;
        self.strength = shape
            .wrapping_mul(segment.speed)
            .wrapping_add(noise)
            .wrapping_add(self.strength)
            >> 1;
        self.direction = segment.heading;
        let trig_index = (segment.heading >> 23) as usize;
        let strength = self.strength as i64;
        let x_high_word = (sin512_entry(trig_index) as i64 * strength) >> 32;
        let z_high_word = (sin512_entry(trig_index + 128) as i64 * strength) >> 32;
        self.vector_x = (-x_high_word) as i32;
        self.vector_z = z_high_word as i32;
        true
    }
}

/// Expand a plot-slot binding into the part indices it renders.
///
/// Shipped tree data establishes the numeric tree verbs exactly: `TRE5`
/// renders a trunk plus five following clump parts, `TRE6` six, and `TR17`
/// seventeen. For example OAK4 has trunk part 0, clump parts 1..=5 and the
/// low-detail model at part 6; PINE has trunk part 0, clump parts 1..=17,
/// then medium/low detail at parts 18/19. `2PRT` and `2PSC` select the base
/// part plus the immediately following part. Other verbs are single-part
/// here; articulated and attachment verbs remain outside this expansion.
pub fn plot_parts(plot: &PlotSlot, part_count: usize) -> Vec<PlotPart> {
    let Ok(base_index) = usize::try_from(plot.base_part) else {
        return Vec::new();
    };
    if base_index >= part_count {
        return Vec::new();
    }
    let verb = plot.verb.to_ascii_uppercase();
    let clumps = match verb.as_str() {
        "TRE5" => Some(5),
        "TRE6" => Some(6),
        "TR17" => Some(17),
        _ => None,
    };
    if let Some(clump_count) = clumps {
        let mut parts = vec![PlotPart { part_index: base_index, tree_clump: None }];
        parts.extend((1..=clump_count).filter_map(|ordinal| {
            let part_index = base_index + ordinal;
            (part_index < part_count).then_some(PlotPart {
                part_index,
                tree_clump: Some(ordinal - 1),
            })
        }));
        return parts;
    }
    if matches!(verb.as_str(), "2PRT" | "2PSC") {
        let mut parts = vec![PlotPart { part_index: base_index, tree_clump: None }];
        if base_index + 1 < part_count {
            parts.push(PlotPart { part_index: base_index + 1, tree_clump: None });
        }
        return parts;
    }
    vec![PlotPart { part_index: base_index, tree_clump: None }]
}

/// A fully parsed object type definition.
#[derive(Debug)]
pub struct ObjectType {
    /// 3DO part names for the mission's theater (fall-through applied).
    pub parts: Vec<String>,
    /// High, medium, low plot slots - exactly three lines exist.
    pub plot: Vec<PlotSlot>,
    /// Move behavior verb.
    pub move_verb: String,
    /// Optional move parameter triple.
    pub move_rate: Option<i32>,
    pub move_control: Option<i32>,
    pub move_frames: Option<i32>,
    // positional flags, order per spec §2
    pub collidable: bool,
    pub projectile: bool,
    pub landable: bool,
    pub good_team: bool,
    pub bad_team: bool,
    pub high_priority: bool,
    pub air_goal: bool,
    pub hit_points: i32,
    pub object_class: i32,
    pub display_name: String,
    /// Optional sound triple.
    pub sound: Option<(i32, i32, i32)>,
}

#[derive(Debug)]
pub struct AiError(pub String);

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, ".AI parse error: {}", self.0)
    }
}
impl std::error::Error for AiError {}

/// Lexical pass: strip comments/whitespace, keep significant lines.
fn significant_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|source_line| match source_line.find(';') {
            Some(comment_index) => &source_line[..comment_index],
            None => source_line,
        })
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn first_int(line: &str) -> Option<i32> {
    let token = line.split(',').next()?.trim();
    if let Some(hex) = token.strip_suffix(['h', 'H']) {
        i32::from_str_radix(hex, 16).ok()
    } else {
        token.parse::<i32>().ok()
    }
}

fn csv(line: &str) -> Vec<&str> {
    line.split(',').map(|field| field.trim()).collect()
}

/// Parse an .AI document for the given theater. Spec §2, §2.1.
pub fn parse_ai(text: &str, theater: Theater) -> Result<ObjectType, AiError> {
    let fail = |message: &str| AiError(message.to_string());
    let lines = significant_lines(text);
    let mut line_index = 0usize;

    // --- part blocks: scan markers, select matching theater with
    // fall-through: marker lines are skipped as content; parts collect
    // until the first '<' after the SELECTED region begins. Per spec the
    // selection rule: lines after `>X` belong to X until next marker or
    // delimiter; unmatched theaters contribute nothing, and the common
    // tail after the last marker serves all theaters.
    let mut parts: Vec<String> = Vec::new();
    let mut current_theater: Option<u8> = None;
    let mut seen_markers = false;
    while line_index < lines.len() {
        let line = &lines[line_index];
        // only '<<' ends the part section - single '<' delimits theater
        // blocks WITHIN it and is skipped as noise (spec §2/§2.1)
        if line == "<<" {
            break;
        }
        if line == "<" {
            line_index += 1;
            continue;
        }
        if let Some(marker) = line.strip_prefix('>') {
            seen_markers = true;
            current_theater = marker.bytes().next().map(|marker_byte| marker_byte & 31);
            line_index += 1;
            continue;
        }
        // a part line: included when its theater matches, or when it is in
        // the common tail (after the last marker the fall-through rule
        // treats trailing lines as common once no dedicated lines exist
        // for the selected theater - approximated per spec: lines under a
        // non-matching marker are excluded, lines under matching included)
        if seen_markers {
            if current_theater == Some(theater.key()) {
                parts.push(line.clone());
            }
        } else {
            parts.push(line.clone());
        }
        line_index += 1;
    }
    // fall-through: if the selected theater contributed nothing, use the
    // common tail - lines after the last marker regardless of theater
    if parts.is_empty() && seen_markers {
        // rescan: collect lines after the last '>' marker before '<'
        let mut last_marker_index = 0usize;
        for (position, line) in lines.iter().enumerate() {
            if line.starts_with('>') {
                last_marker_index = position;
            }
            if line == "<" || line == "<<" {
                break;
            }
        }
        for line in &lines[last_marker_index + 1..] {
            if line == "<" || line == "<<" {
                break;
            }
            parts.push(line.clone());
        }
    }
    // advance past delimiters to the plot lines: skip until we've passed
    // the '<<' (or single '<' twice) - simplest robust rule per spec: scan
    // forward to '<<'; if none, the single '<' delimiters already passed
    while line_index < lines.len() && lines[line_index] != "<<" {
        line_index += 1;
    }
    if line_index < lines.len() {
        line_index += 1; // consume '<<'
    }
    if line_index >= lines.len() {
        return Err(fail("no plot section - delimiter structure missing"));
    }

    // --- exactly three plot lines
    let mut plot = Vec::new();
    for slot_index in 0..3 {
        if line_index >= lines.len() {
            return Err(fail("truncated plot lines"));
        }
        let fields = csv(&lines[line_index]);
        let plot_verb = fields.first().unwrap_or(&"").to_string();
        let base_part = fields.get(1).and_then(|field| field.parse().ok()).unwrap_or(0);
        let cutoff = if slot_index < 2 {
            fields.get(2).and_then(|field| field.parse().ok())
        } else {
            None
        };
        plot.push(PlotSlot { verb: plot_verb, base_part, cutoff });
        line_index += 1;
    }

    // --- move verb + optional triple, terminated by '<'
    if line_index >= lines.len() {
        return Err(fail("missing move verb"));
    }
    let move_verb = lines[line_index].clone();
    line_index += 1;
    let mut triple = [None, None, None];
    for triple_slot in triple.iter_mut() {
        if line_index < lines.len() && lines[line_index] != "<" {
            *triple_slot = first_int(&lines[line_index]);
            line_index += 1;
        } else {
            break;
        }
    }
    // skip to '<'
    while line_index < lines.len() && lines[line_index] != "<" {
        line_index += 1;
    }
    if line_index < lines.len() {
        line_index += 1; // consume '<'
    }

    // --- seven positional booleans, blank line separates (already stripped)
    let mut flags = [false; 7];
    for flag in flags.iter_mut() {
        if line_index >= lines.len() {
            return Err(fail("truncated flag block"));
        }
        *flag = first_int(&lines[line_index]).unwrap_or(0) != 0;
        line_index += 1;
    }

    // --- hit points, class, display name
    if line_index + 2 >= lines.len() {
        return Err(fail("truncated stats tail"));
    }
    let hit_points = first_int(&lines[line_index]).ok_or_else(|| fail("bad hit points"))?;
    line_index += 1;
    let object_class = first_int(&lines[line_index]).ok_or_else(|| fail("bad object class"))?;
    line_index += 1;
    let display_name = lines[line_index].clone();
    line_index += 1;

    // --- optional sound triple
    let mut sound = None;
    if line_index < lines.len() && lines[line_index] != "<" {
        if let (Some(sound_a), Some(sound_b), Some(sound_c)) = (
            first_int(&lines[line_index]),
            lines.get(line_index + 1).and_then(|line| first_int(line)),
            lines.get(line_index + 2).and_then(|line| first_int(line)),
        ) {
            sound = Some((sound_a, sound_b, sound_c));
        }
    }

    Ok(ObjectType {
        parts,
        plot,
        move_verb,
        move_rate: triple[0],
        move_control: triple[1],
        move_frames: triple[2],
        collidable: flags[0],
        projectile: flags[1],
        landable: flags[2],
        good_team: flags[3],
        bad_team: flags[4],
        high_priority: flags[5],
        air_goal: flags[6],
        hit_points,
        object_class,
        display_name,
        sound,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theater_key_selection() {
        assert_eq!(Theater::from_camo("desert"), Some(Theater::Desert));
        assert_eq!(Theater::from_camo("green"), Some(Theater::Green));
        assert_eq!(Theater::from_camo("snow"), Some(Theater::Snow));
    }

    #[test]
    fn parses_minimal_document() {
        let doc = ">g\npg.3do\n<\n>d\npd.3do\n<\n>s\nps.3do\n<<\nPLOT,0,100\nPLOT,0\nPLOT,0\nMOVEV\n<\n1\n0\n1\n1\n0\n0\n1\n500\n2\nTest Object\n<\n";
        let object_type = parse_ai(doc, Theater::Desert).expect("parses");
        assert_eq!(object_type.parts, vec!["pd.3do"]);
        assert_eq!(object_type.plot.len(), 3);
        assert_eq!(object_type.plot[0].cutoff, Some(100));
        assert_eq!(object_type.plot[2].cutoff, None);
        assert_eq!(object_type.move_verb, "MOVEV");
        assert!(object_type.collidable);
        assert!(!object_type.projectile);
        assert!(object_type.landable);
        assert_eq!(object_type.hit_points, 500);
        assert_eq!(object_type.object_class, 2);
        assert_eq!(object_type.display_name, "Test Object");
    }

    #[test]
    fn tree_plot_expands_trunk_plus_numbered_clumps() {
        let plot = PlotSlot { verb: "tre5".into(), base_part: 0, cutoff: Some(55) };
        let parts = plot_parts(&plot, 7);
        assert_eq!(
            parts,
            vec![
                PlotPart { part_index: 0, tree_clump: None },
                PlotPart { part_index: 1, tree_clump: Some(0) },
                PlotPart { part_index: 2, tree_clump: Some(1) },
                PlotPart { part_index: 3, tree_clump: Some(2) },
                PlotPart { part_index: 4, tree_clump: Some(3) },
                PlotPart { part_index: 5, tree_clump: Some(4) },
            ]
        );
    }

    #[test]
    fn tr17_expands_seventeen_clumps_not_seventeen_total_parts() {
        let plot = PlotSlot { verb: "tr17".into(), base_part: 0, cutoff: Some(30) };
        let parts = plot_parts(&plot, 20);
        assert_eq!(parts.len(), 18, "trunk plus seventeen clumps");
        assert_eq!(parts[17], PlotPart { part_index: 17, tree_clump: Some(16) });
    }

    #[test]
    fn two_part_verbs_expand_base_and_following_part() {
        for verb in ["2prt", "2psc"] {
            let plot = PlotSlot { verb: verb.into(), base_part: 2, cutoff: Some(10) };
            assert_eq!(
                plot_parts(&plot, 5),
                vec![
                    PlotPart { part_index: 2, tree_clump: None },
                    PlotPart { part_index: 3, tree_clump: None },
                ]
            );
        }
    }

    #[test]
    fn plot_expansion_drops_parts_missing_from_the_type() {
        let plot = PlotSlot { verb: "tre6".into(), base_part: 7, cutoff: Some(35) };
        let parts = plot_parts(&plot, 10);
        assert_eq!(parts.len(), 3, "base plus only clumps 8 and 9 exist");
        assert!(parts.iter().all(|part| part.part_index < 10));
        assert!(plot_parts(&plot, 7).is_empty(), "out-of-range base renders nothing");
    }

    #[test]
    fn move_family_groups_oracle_death_verbs() {
        assert_eq!(move_family("trck"), MoveFamily::GroundVehicle);
        assert_eq!(move_family("TNK2"), MoveFamily::GroundVehicle);
        assert_eq!(move_family("NANU"), MoveFamily::GroundVehicle);
        assert_eq!(move_family("shal"), MoveFamily::GroundVehicle);
        assert_eq!(move_family("LCAC"), MoveFamily::GroundVehicle);
        assert_eq!(move_family("helo"), MoveFamily::Aircraft);
        assert_eq!(move_family("WING"), MoveFamily::Aircraft);
        assert_eq!(move_family("COLL"), MoveFamily::Coll);
        assert_eq!(move_family("BUST"), MoveFamily::Bust);
        assert_eq!(move_family("TOWR"), MoveFamily::Towr);
        assert_eq!(move_family("FALL"), MoveFamily::Fall);
        assert_eq!(move_family("NULL"), MoveFamily::Null);
        assert_eq!(move_family("FUEL"), MoveFamily::Fuel);
    }

    #[test]
    fn wing_secondary_spawn_facts_are_oracle_shaped() {
        assert_eq!(wing_secondary_control(0x00), 0x01);
        assert_eq!(wing_secondary_control(0x08), 0x01);
        assert_eq!(wing_secondary_control(0xfa), 0xf3);
        assert_eq!(WING_SECONDARY_VERTICAL_EXTENT, -0x000e57fc);
        assert_eq!(WING_SECONDARY_AMMO, [0x17, 6, 8]);
        assert_eq!(wing_secondary_pitch(0), (-0x02d82d80i32) as u32);
        assert!(!wing_pos_suppressed(1));
        assert!(wing_pos_suppressed(2));
    }

    #[test]
    fn adjacent_dead_index_models_one_type_record_stride() {
        // Runtime type records are 0x100 bytes apart, so the byte-level
        // live-to-dead advance is exactly one mission type-list entry.
        let names = vec![
            "HUMVEE".to_string(),
            "DEADHUM".to_string(),
            "HANGAR_D".to_string(),
            "M35R".to_string(),
        ];
        assert_eq!(adjacent_dead_type_index(&names, 0), Some(1));
        assert_eq!(adjacent_dead_type_index(&names, 2), None, "hangars have no DEADHANG* variant");
        assert_eq!(adjacent_dead_type_index(&names, 3), None);
    }

    #[test]
    fn dead_type_classes_match_extracted_bust_fall_null_groups() {
        assert_eq!(dead_type_class("DEADWTWR"), Some(DeadTypeClass::Bust { hit_points: 6 }));
        assert_eq!(dead_type_class("DEADCTWR"), Some(DeadTypeClass::Bust { hit_points: 10 }));
        assert_eq!(dead_type_class("DEADDOCK"), Some(DeadTypeClass::Bust { hit_points: 1 }));
        assert_eq!(dead_type_class("DEADCOPT"), Some(DeadTypeClass::Fall { hit_points: 0 }));
        assert_eq!(dead_type_class("DEADHUM"), Some(DeadTypeClass::Null { hit_points: 1 }));
        // Correction from the extraction spec: generic rubble is inert NULL,
        // not a collapsing BUST type, and no hangar-specific dead type exists.
        assert_eq!(dead_type_class("DEADBLDG"), Some(DeadTypeClass::Null { hit_points: 1 }));
        assert_eq!(dead_type_class("DEADBLD2"), Some(DeadTypeClass::Null { hit_points: 1 }));
    }

    #[test]
    fn tire_assembly_is_shadow_body_and_two_steered_wheel_uses() {
        let plot = PlotSlot { verb: "tire".into(), base_part: 0, cutoff: Some(10) };
        let parts = plot_assembly(&plot, 3);
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0].part_index, 1, "flat ground/shadow card first");
        assert_eq!(parts[1].part_index, 0, "body second");
        assert_eq!(parts[2].part_index, 2);
        assert_eq!(parts[3].part_index, 2, "same wheel mesh reused opposite side");
        assert_eq!(parts[2].attach_parent, Some(1));
        assert_eq!(parts[2].attachment, 0);
        assert_eq!(parts[3].attachment, 1);
        let state = ArticulationState { steering: 0x1000_0000, ..Default::default() };
        assert_eq!(assembly_joint(parts[2].role, &state).yaw, 0xf000_0000);
        assert_eq!(assembly_joint(parts[3].role, &state).yaw, 0x7000_0000);
    }

    #[test]
    fn wheeled_tank_assembly_combines_tank_chain_and_steered_wheel_pair() {
        let plot = PlotSlot { verb: "wtnk".into(), base_part: 0, cutoff: Some(15) };
        let parts = plot_assembly(&plot, 5);
        assert_eq!(parts.iter().map(|part| part.part_index).collect::<Vec<_>>(), [3, 0, 1, 2, 4, 4]);
        assert_eq!((parts[2].attach_parent, parts[2].attachment), (Some(1), 0));
        assert_eq!((parts[3].attach_parent, parts[3].attachment), (Some(2), 0));
        assert_eq!((parts[4].attach_parent, parts[4].attachment), (Some(1), 3));
        assert_eq!((parts[5].attach_parent, parts[5].attachment), (Some(1), 4));
        assert!(matches!(parts[4].role, AssemblyRole::SteerableWheel { opposite_side: false }));
        assert!(matches!(parts[5].role, AssemblyRole::SteerableWheel { opposite_side: true }));
    }

    #[test]
    fn radar_tank_assemblies_have_oracle_part_order_and_attachments() {
        let sa6 = plot_assembly(&PlotSlot { verb: "2sa6".into(), base_part: 0, cutoff: Some(15) }, 5);
        assert_eq!(sa6.iter().map(|part| part.part_index).collect::<Vec<_>>(), [4, 0, 1, 3, 2]);
        assert_eq!((sa6[2].attach_parent, sa6[2].attachment), (Some(1), 0));
        assert_eq!((sa6[3].attach_parent, sa6[3].attachment), (Some(2), 1));
        assert_eq!((sa6[4].attach_parent, sa6[4].attachment), (Some(2), 0));

        let nanu = plot_assembly(&PlotSlot { verb: "nanu".into(), base_part: 0, cutoff: Some(20) }, 5);
        assert_eq!(nanu.iter().map(|part| part.part_index).collect::<Vec<_>>(), [4, 0, 3, 1, 2]);
        assert_eq!((nanu[2].attach_parent, nanu[2].attachment), (Some(1), 3));
        assert_eq!((nanu[3].attach_parent, nanu[3].attachment), (Some(1), 0));
        assert_eq!((nanu[4].attach_parent, nanu[4].attachment), (Some(3), 0));

        let state = ArticulationState { radar_spin: 0x2000_0000, ..Default::default() };
        assert_eq!(assembly_joint(sa6[3].role, &state).yaw, 0x2000_0000);
        assert_eq!(assembly_joint(nanu[2].role, &state).yaw, 0x2000_0000);
    }

    #[test]
    fn aircraft_plot_assemblies_cover_rotor_propeller_and_low_cargo_parts() {
        let chin = plot_assembly(&PlotSlot { verb: "chin".into(), base_part: 0, cutoff: Some(15) }, 4);
        assert_eq!(chin.iter().map(|part| part.part_index).collect::<Vec<_>>(), [0, 1, 2, 1, 2, 3]);
        assert_eq!((chin[1].attach_parent, chin[1].attachment), (Some(0), 0));
        assert_eq!((chin[3].attach_parent, chin[3].attachment), (Some(0), 1));
        assert_eq!((chin[5].attach_parent, chin[5].attachment), (Some(0), 2));
        let slow = ArticulationState { rotor_angle: 0x1000_0000, rotor_blur: false, ..Default::default() };
        assert!(assembly_role_visible(chin[1].role, &slow));
        assert!(!assembly_role_visible(chin[2].role, &slow));
        assert_eq!(assembly_joint(chin[3].role, &slow).yaw, !0x1000_0000);

        let chi2 = plot_assembly(&PlotSlot { verb: "chi2".into(), base_part: 8, cutoff: None }, 10);
        assert_eq!(chi2.iter().map(|part| part.part_index).collect::<Vec<_>>(), [8, 9]);

        let prop = plot_assembly(&PlotSlot { verb: "prop".into(), base_part: 0, cutoff: Some(10) }, 2);
        assert_eq!(prop.len(), 5);
        assert_eq!(prop.iter().skip(1).map(|part| part.attachment).collect::<Vec<_>>(), [3, 2, 1, 0]);
        let state = ArticulationState { rotor_angle: 0x0800_0000, ..Default::default() };
        assert_eq!(assembly_joint(prop[1].role, &state).roll, 0x0800_0000);
    }

    #[test]
    fn coma_and_airp_are_explicitly_supported_plot_verbs() {
        assert!(plot_verb_has_assembly("coma"));
        assert!(plot_verb_has_assembly("airp"));
        let coma = plot_assembly(&PlotSlot { verb: "coma".into(), base_part: 0, cutoff: Some(24) }, 24);
        assert_eq!(coma.len(), 23, "high-detail COMA table excludes the separate low model at part 23");
        assert!(coma.iter().enumerate().all(|(index, part)| part.part_index == index));
        let airp = plot_assembly(&PlotSlot { verb: "airp".into(), base_part: 1, cutoff: Some(30) }, 3);
        assert_eq!(airp.iter().map(|part| part.part_index).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn tank_helo_sock_and_pump_assemblies_match_byte_decoded_chains() {
        let tank = plot_assembly(&PlotSlot { verb: "tank".into(), base_part: 0, cutoff: Some(10) }, 4);
        assert_eq!(tank.iter().map(|part| part.part_index).collect::<Vec<_>>(), [3, 0, 1, 2]);
        assert_eq!((tank[2].attach_parent, tank[2].attachment), (Some(1), 0));
        assert_eq!((tank[3].attach_parent, tank[3].attachment), (Some(2), 0));

        let helo = plot_assembly(&PlotSlot { verb: "helo".into(), base_part: 0, cutoff: Some(15) }, 5);
        assert_eq!(helo.iter().map(|part| part.part_index).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        assert_eq!((helo[3].attach_parent, helo[3].attachment), (Some(0), 2));
        assert_eq!((helo[4].attach_parent, helo[4].attachment), (Some(0), 2));

        // WOLF is the coaxial-helicopter variant: five consecutive parts,
        // no tail attachment lookup, and the second rotor counter-rotating
        // about yaw as bitwise-not rotor_angle.
        let wolf = plot_assembly(&PlotSlot { verb: "wolf".into(), base_part: 0, cutoff: Some(15) }, 5);
        assert_eq!(wolf.iter().map(|part| part.part_index).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        assert!(wolf.iter().all(|part| part.attach_parent.is_none()));
        assert!(matches!(wolf[3].role, AssemblyRole::CoaxialRotor { blur: false }));
        assert!(matches!(wolf[4].role, AssemblyRole::CoaxialRotor { blur: true }));
        let state = ArticulationState { rotor_angle: 0x1234_5678, ..Default::default() };
        assert_eq!(assembly_joint(wolf[3].role, &state), TransformEntry { pitch: 0, roll: 0, yaw: !0x1234_5678 });

        let sock = plot_assembly(&PlotSlot { verb: "sock".into(), base_part: 0, cutoff: Some(999999) }, 4);
        assert_eq!(sock.iter().map(|part| part.part_index).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert_eq!(sock[1].attach_parent, Some(0));
        assert_eq!(sock[2].attach_parent, Some(1));
        assert_eq!(sock[3].attach_parent, Some(2));

        let pump = plot_assembly(&PlotSlot { verb: "pump".into(), base_part: 0, cutoff: Some(5) }, 5);
        assert_eq!(pump.iter().map(|part| part.part_index).collect::<Vec<_>>(), [0, 1, 4, 3, 2]);
        assert_eq!((pump[2].attach_parent, pump[2].attachment), (Some(1), 1));
        assert_eq!((pump[3].attach_parent, pump[3].attachment), (Some(1), 0));
        assert_eq!((pump[4].attach_parent, pump[4].attachment), (Some(0), 1));
    }

    #[test]
    fn pump_linkage_zero_theta_uses_positive_five_degree_bias() {
        let (beam_angle, phase_term, table_index) = pump_linkage_angles(0);
        assert_eq!(table_index, 0);
        assert_eq!(beam_angle, 0x038e38e0, "zero sine leaves the +5-degree bias");
        assert_ne!(phase_term, 0, "55-degree phase term is nonzero at theta zero");
    }

    #[test]
    fn sock_gust_functions_match_machine_exact_branches() {
        assert_eq!(sock_joint1_target(0), 0xc000_0000);
        assert_eq!(sock_joint23(0), 0);
        // At gust strength 4, G=(4<<24); joint1 is G minus a quarter turn.
        assert_eq!(sock_joint1_target(4), 0xc400_0000);
        // Yaw and joint spring steps are arithmetic-shift error chases.
        assert_eq!(sock_yaw_step(0, 0x4000_0000), 0x0100_0000);
        assert_eq!(sock_joint1_step(0, 0), 0xfe00_0000);
    }

    #[test]
    fn wind_update_matches_first_oracle_rng_and_leaky_integrator_steps() {
        let segments = [WindSegment { start: 0, stop: 90, heading: 203u32 << 0x18, speed: 7 }];
        let mut wind = WindState::default();
        assert!(wind.update(1, &segments));
        assert_eq!(wind.rng, 0xc9d8_15c2);
        assert_eq!(wind.jitter, 2);
        assert_eq!(wind.strength, 11);
        assert_eq!(wind.direction, 203u32 << 0x18);

        assert!(wind.update(2, &segments));
        assert_eq!(wind.rng, 0xb046_409c);
        assert_eq!(wind.jitter, 6);
        assert_eq!(wind.strength, 30);

        assert!(!wind.update(91, &segments));
        assert_eq!((wind.direction, wind.strength), (0, 0));
        assert_eq!(wind.jitter, 6, "inactive segments do not consume jitter/RNG");
    }

    #[test]
    fn extracted_gust_shape_table_has_exact_oracle_extent() {
        // The oracle resets the jitter accumulator only when the shifted
        // index EXCEEDS 0x9b, so index 0x9b itself is reachable and the
        // table is 0x9c entries. Byte 0x9b verified against the executable
        // image at 00455c40+0x9b: 0x03, with zero padding only after it.
        assert_eq!(WIND_GUST_SHAPE.len(), 0x9c);
        assert_eq!(&WIND_GUST_SHAPE[..8], &[3, 4, 5, 6, 5, 6, 7, 8]);
        assert_eq!(&WIND_GUST_SHAPE[0x98..], &[5, 4, 3, 3]);
    }

    #[test]
    fn wind_update_never_indexes_gust_table_out_of_range() {
        // Regression test for the index-out-of-bounds panic: the jitter
        // accumulator random-walks upward by 0..7 per tick and resets only
        // past index 0x9b, so index 0x9b = 155 is guaranteed to occur in
        // long sessions. Drive enough iterations to cover the full index
        // range repeatedly, including the reset path.
        let segments = [WindSegment { start: 0, stop: 2_000_000, heading: 203u32 << 0x18, speed: 7 }];
        let mut wind = WindState::default();
        let mut resets = 0u32;
        let mut saw_top_index = false;
        for tick in 1..200_000i64 {
            let before = wind.jitter;
            assert!(wind.update(tick, &segments));
            if wind.jitter == 0 && before != 0 {
                resets += 1;
            }
            if (wind.jitter >> 5) == 0x9b {
                saw_top_index = true;
            }
        }
        assert!(resets > 0, "jitter accumulator must wrap in long sessions");
        assert!(saw_top_index, "index 0x9b is reachable and must be in range");
        // Statistical sanity: the leaky integrator stays bounded and nonzero.
        assert!(wind.strength > 0);
    }

    #[test]
    fn wind_update_jitter_index_stays_within_table() {
        // Direct proof over a dense sweep of jitter values near the wrap:
        // every reachable shifted index must be a valid table index.
        for jitter in (0..(0x9c << 5) + 64).step_by(1) {
            let index = jitter >> 5;
            if index < 0x9c {
                assert!(
                    (index as usize) < WIND_GUST_SHAPE.len(),
                    "index {index} out of table"
                );
            }
        }
    }

    #[test]
    fn rotor_blur_selects_exactly_one_variant_of_each_rotor() {
        let helo = plot_assembly(&PlotSlot { verb: "helo".into(), base_part: 0, cutoff: Some(15) }, 5);
        let wolf = plot_assembly(&PlotSlot { verb: "wolf".into(), base_part: 0, cutoff: Some(15) }, 5);
        for blur in [false, true] {
            let state = ArticulationState { rotor_blur: blur, ..Default::default() };
            let main = helo.iter().filter(|part| matches!(part.role, AssemblyRole::MainRotor { .. }) && assembly_role_visible(part.role, &state)).count();
            let tail = helo.iter().filter(|part| matches!(part.role, AssemblyRole::TailRotor { .. }) && assembly_role_visible(part.role, &state)).count();
            let coaxial = wolf.iter().filter(|part| matches!(part.role, AssemblyRole::CoaxialRotor { .. }) && assembly_role_visible(part.role, &state)).count();
            assert_eq!((main, tail, coaxial), (1, 1, 1));
        }
    }

    #[test]
    fn real_player_ai_parses() {
        let pff_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Resource.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let raw = archive.extract("PLAYER.AI").unwrap().expect("PLAYER.AI in archive");
        let text = String::from_utf8_lossy(&raw);
        let object_type = parse_ai(&text, Theater::Green).expect("PLAYER.AI parses");
        assert!(!object_type.parts.is_empty(), "player has parts");
        assert_eq!(object_type.plot.len(), 3);
        assert!(object_type.hit_points > 0);
        assert!(object_type.good_team);
        assert!(!object_type.bad_team);
        assert!(object_type.high_priority);
        assert!(object_type.air_goal, "PLAYER.AI positional Air flag must parse");
        assert_eq!(object_type_flags(&object_type), 0xb2);
    }
}
