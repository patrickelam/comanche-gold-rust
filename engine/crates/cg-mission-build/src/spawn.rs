//! Mission `.POS` object construction: the deterministic half of mission
//! object spawn shared by every host. Every mutation that can influence
//! `Sim::digest()` happens here — POS parsing with the oracle separator
//! gate, `.AI` type parsing, enemy-density scaling, per-placement object
//! construction with the oracle master-RNG draws, dead-type registration,
//! move-behavior configuration, cadence-lane seeding, and WING suppression.
//!
//! The function also returns the spawn metadata presentation hosts need —
//! per-object type/model facts computed during construction — so render
//! binding assembly never recomputes sim inputs in a second pass.

use cg_asset::vfs::AssetSource;
use cg_core::object::Behavior;
use cg_core::sim::{CollisionProfile, DeadTypeRegistration, ObjectTypeRegistration};
use cg_core::{Object, ObjectId, Sim};
use cg_render::Terrain;
use std::collections::HashMap;
use std::rc::Rc;

/// One registered EDIT/STARTPOS construction slot. The oracle table stores
/// object slots; retaining the post-hook transform here preserves the data
/// the player-placement iterator copies into its spawn scratch without
/// exposing cg-core internals to render/session code.
#[derive(Debug, Clone, Copy)]
pub struct MissionStartSlot {
    #[allow(dead_code)]
    pub object: ObjectId,
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub yaw: u32,
    #[allow(dead_code)]
    pub pitch: u32,
    #[allow(dead_code)]
    pub roll: u32,
}

/// Oracle-shaped ten-entry STARTPOS registration table (`DAT_00438374`).
/// The EDIT secondary returns before common object construction once that
/// table is full, so additional EDIT placements occupy no object slot.
#[derive(Debug, Default, Clone)]
pub struct MissionStartSlots {
    pub slots: Vec<MissionStartSlot>,
}

impl MissionStartSlots {
    pub const CAPACITY: usize = 10;

    pub fn register(&mut self, slot: MissionStartSlot) {
        if self.slots.len() < Self::CAPACITY {
            self.slots.push(slot);
        }
    }

    pub fn first(&self) -> Option<(i64, i64, i64, u32)> {
        self.slots
            .first()
            .map(|slot| (slot.x, slot.z, slot.alt, slot.yaw))
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

/// Construction-time record for one spawned mission object: everything the
/// presentation binding pass needs that was already computed for the sim
/// registration, so hosts never re-derive type/model facts.
#[derive(Clone)]
pub struct MissionObjectSpawn {
    /// Constructed object handle in the sim arena.
    pub id: ObjectId,
    /// Mission type-list index from the POS placement record.
    pub type_index: u32,
    /// Parsed `.AI` object type for this placement.
    pub objtype: Rc<cg_mission::ObjectType>,
    /// Resolved adjacent/fallback dead type-list index, when one exists.
    pub dead_type_index: Option<usize>,
    /// First-part collision profile of the resolved dead type before any
    /// fallback shaping (`None` when the dead type or its model is absent).
    pub dead_collision: Option<CollisionProfile>,
    /// First-part collision profile of this object's own type before the
    /// behavior fallback — the value render cull metrics consume. `None`
    /// when the first `.AI` part model did not load.
    pub first_part_profile: Option<CollisionProfile>,
}

/// Output of [`spawn_mission_objects`]: the constructed-object records in
/// POS order, the parsed mission type table they index into, and the
/// STARTPOS registration table.
#[derive(Default)]
pub struct SpawnedMissionObjects {
    pub objects: Vec<MissionObjectSpawn>,
    pub types: Vec<Option<Rc<cg_mission::ObjectType>>>,
    pub startpos: MissionStartSlots,
}

/// Raw (untextured) 3DO model cache entry. Texture resolution mutates only
/// face records; `header_dwords` and `attachments` — the only fields the
/// sim consumes — are identical either way, so headless hosts skip the
/// palette/texture pass entirely.
pub(crate) fn load_raw_model(
    assets: &mut dyn AssetSource,
    model_cache: &mut HashMap<String, Rc<cg_asset::three_do::Model>>,
    part_name: &str,
) -> Option<Rc<cg_asset::three_do::Model>> {
    if let Some(model) = model_cache.get(part_name) {
        return Some(model.clone());
    }
    let part_bytes = assets.extract(part_name).ok()??;
    let parsed = cg_asset::three_do::parse(&part_bytes).ok()?;
    let model = Rc::new(parsed);
    model_cache.insert(part_name.to_string(), model.clone());
    Some(model)
}

/// Byte-exact type-record extent scaling (`ai_objects_load_bind`):
/// low32((value × 0x15555) >> 16).
fn scale_extent(value: i32) -> i32 {
    ((value as i64 * cg_mission::POSITION_UNITS_PER_FOOT) >> 16) as i32
}

/// Collision slice of the oracle type record from the first 3DO part's
/// header bounds — identical to the derivation the render path applies to
/// textured models because only face records differ between the two parses.
pub fn type_collision_profile(model: &cg_asset::three_do::Model) -> CollisionProfile {
    let header_dwords = model.header_dwords;
    let unscaled_horizontal_radius =
        (-header_dwords[5].min(header_dwords[3])).max(header_dwords[4]).max(header_dwords[6]);
    let horizontal_radius = scale_extent(unscaled_horizontal_radius) as i64;
    let forward_extent = scale_extent(header_dwords[0]);
    let coarse = ((forward_extent as u32).wrapping_add(horizontal_radius as u32) >> 1) as i32 as i64;
    // Oriented-box facts for the player ground collision resolver. The
    // header cache separates longitudinal (+0x1c/+0x20 y min/max) from
    // lateral (+0x24/+0x28 x min/max) extents; the scalar radius above
    // mashes them together, but a long hull's flanks are nowhere near its
    // half-length out, and vehicle-vs-vehicle contact needs the rectangle.
    // +0x10 is not a longitudinal extent at all: it is the model's 3D
    // bounding-sphere radius (BLDNG_H 4244997 == the diagonal of its
    // horizontal/vertical extents), so deriving length from it padded
    // every collision box out to the corner diagonal.
    let half_length =
        scale_extent((-header_dwords[3]).max(header_dwords[4])) as i64;
    let half_width =
        scale_extent((-header_dwords[5]).max(header_dwords[6])) as i64;
    CollisionProfile {
        coarse_radius: coarse,
        horizontal_radius,
        lower_extent: scale_extent(header_dwords[1]) as i64,
        upper_extent: scale_extent(header_dwords[2]) as i64,
        half_length,
        half_width,
    }
}

/// First-part 3DO header vertical extent → signed type-record `+0x98`.
pub fn type_model_vertical_extent(model: &cg_asset::three_do::Model) -> i32 {
    ((model.header_dwords[1] as i64 * cg_mission::POSITION_UNITS_PER_FOOT) >> 16) as i32
}

/// `ground_contact_align` spawn probe — identical to the client's
/// `ground_contact_spawn_state` (bilinear `height_world` sampler).
fn ground_contact_spawn_state(
    terrain: &Terrain,
    x: i32,
    z: i32,
    yaw: u32,
) -> (i32, u32, u32) {
    cg_core::flight::ground_contact_probe_state(x, z, yaw, |probe_x, probe_z| {
        terrain.height_world(probe_x, probe_z)
    })
}

/// Bresenham-style even selection — identical to the client's
/// `evenly_selected`.
fn evenly_selected(index: usize, total: usize, count: usize) -> bool {
    count != 0 && (index * count) % total + count >= total
}

/// Expand or suppress hostile POS placements per the locked
/// `enemy_count_percent` — identical to the client's
/// `scale_enemy_pos_items`.
fn scale_enemy_pos_items(
    items: &[cg_mission::PosItem],
    types: &[Option<Rc<cg_mission::ObjectType>>],
    percent: u16,
) -> Vec<cg_mission::PosItem> {
    if percent == 100 {
        return items.to_vec();
    }
    let is_enemy = |placement: &cg_mission::PosPlacement| {
        types
            .get(placement.type_index as usize)
            .and_then(|entry| entry.as_ref())
            .map(|objtype| {
                objtype.bad_team
                    || (objtype.collidable && placement.team_bits() & 64 != 0)
            })
            .unwrap_or(false)
    };
    let enemy_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match item {
            cg_mission::PosItem::Placement(placement) if is_enemy(placement) => Some(index),
            _ => None,
        })
        .collect();
    let enemy_total = enemy_indices.len();
    if enemy_total == 0 {
        return items.to_vec();
    }
    let desired = ((enemy_total as u64 * u64::from(percent) + 50) / 100)
        .max(1)
        .min(usize::MAX as u64) as usize;
    let enemy_ordinal = |item_index: usize| {
        enemy_indices
            .iter()
            .position(|&index| index == item_index)
            .unwrap_or(usize::MAX)
    };
    let mut result_items = Vec::new();
    if desired < enemy_total {
        for (index, item) in items.iter().copied().enumerate() {
            let keep = match item {
                cg_mission::PosItem::Placement(placement) if is_enemy(&placement) => {
                    evenly_selected(enemy_ordinal(index), enemy_total, desired)
                }
                _ => true,
            };
            if keep {
                result_items.push(item);
            }
        }
        return result_items;
    }

    const DIRECTIONS: [(i32, i32); 8] = [
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
        (-1, -1),
        (0, -1),
        (1, -1),
    ];
    const FOOT: i32 = cg_mission::POSITION_UNITS_PER_FOOT as i32;
    let extra_total = desired - enemy_total;
    let base_copies = extra_total / enemy_total;
    let distributed = extra_total % enemy_total;
    for (index, item) in items.iter().copied().enumerate() {
        result_items.push(item);
        let cg_mission::PosItem::Placement(mut placement) = item else {
            continue;
        };
        if !is_enemy(&placement) {
            continue;
        }
        let ordinal = enemy_ordinal(index);
        let copies = base_copies
            + usize::from(evenly_selected(ordinal, enemy_total, distributed));
        for copy in 1..=copies {
            let direction = DIRECTIONS[(ordinal + copy) % DIRECTIONS.len()];
            let ring = 1 + (copy - 1) / DIRECTIONS.len();
            let radius = 18 * FOOT * ring as i32;
            placement.x = placement.x.wrapping_add(direction.0 * radius);
            placement.z = placement.z.wrapping_add(direction.1 * radius);
            result_items.push(cg_mission::PosItem::Placement(placement));
        }
    }
    result_items
}

/// Spawn the mission `.POS` object set into `sim`. Returns the per-object
/// spawn records (in construction order), the parsed type table, and the
/// STARTPOS table. On a missing mission, missing `.POS`, or parse failure
/// the sim is untouched and the result is empty — exactly the early-return
/// contract the client spawn path always had.
pub fn spawn_mission_objects(
    assets: &mut dyn AssetSource,
    stem: &str,
    mission: Option<&cg_mission::Mission>,
    sim: &mut Sim,
    terrain: &Terrain,
) -> SpawnedMissionObjects {
    let mut spawned = SpawnedMissionObjects::default();
    let Some(mission) = mission else {
        return spawned;
    };
    let Ok(Some(pos_raw)) = assets.extract(&format!("{stem}.POS")) else {
        return spawned;
    };
    // Oracle loader 00437b19 separator gating — identical threshold call.
    // Oracle tick-0 evidence (C2M1 Silver Ops) shows a single-player
    // mission load instantiates only the first POS segment - the nine later
    // segments' 43 placements never reach the object table - so this load
    // path takes the active-player-count threshold, not the ten-slot
    // mission-file default. Parse with the gate in the byte stream itself:
    // the oracle never inspects bytes after the terminating separator, so a
    // malformed suffix cannot fail the load.
    let threshold = cg_mission::separator_threshold(sim.active_player_count, false);
    let Ok(items) = cg_mission::parse_gated(&pos_raw, threshold) else {
        return spawned;
    };
    let items = items.as_slice();

    let theater = cg_mission::Theater::from_camo(&mission.header.terrain_camo)
        .unwrap_or(cg_mission::Theater::Green);
    let mut types: Vec<Option<Rc<cg_mission::ObjectType>>> = Vec::new();
    for name in &mission.ai_files {
        let parsed = assets
            .extract(&format!("{name}.AI"))
            .ok()
            .flatten()
            .and_then(|ai_bytes| {
                cg_mission::parse_ai(&String::from_utf8_lossy(&ai_bytes), theater).ok()
            })
            .map(Rc::new);
        types.push(parsed);
    }
    let scaled_items = scale_enemy_pos_items(items, &types, sim.tuning.enemy_count_percent);
    let items = scaled_items.as_slice();

    let mut model_cache: HashMap<String, Rc<cg_asset::three_do::Model>> = HashMap::new();
    for item in items.iter().copied() {
        let cg_mission::PosItem::Placement(placement) = item else {
            continue;
        };
        let Some(Some(objtype)) = types.get(placement.type_index as usize) else {
            continue;
        };
        let objtype = objtype.clone();
        let upper_move = objtype.move_verb.to_uppercase();
        let edit_spawn = upper_move == "EDIT";
        let wing_spawn = upper_move == "WING";
        // AIRP secondary hook 0045d9a2 (byte-decoded): common init, then the
        // same ground-contact alignment front end as EDIT/WING, then it
        // deploys the gear rail (DAT_00492d80 = 0x50000000) and rewrites
        // altitude from the packed level-0 centre cell minus type+0x98.
        let airp_spawn = upper_move == "AIRP";

        // First/second .AI part models feed the type-record mount tables,
        // vertical extent, and collision profile — raw parse is sufficient.
        if let Some(first_part) = objtype.parts.first() {
            load_raw_model(assets, &mut model_cache, first_part);
        }
        // The type binder also loads the second .AI part slot (type record
        // +0x34): the ground-turret weapon tails consume that model's
        // attachment table for the barrel mount displacement.
        if let Some(turret_part) = objtype.parts.get(1) {
            load_raw_model(assets, &mut model_cache, turret_part);
        }
        // Type-record +0x98 is always derived from the first listed part,
        // whether or not the high-detail plot expansion references that part.
        let first_part_model = objtype
            .parts
            .first()
            .and_then(|part_name| model_cache.get(part_name));
        let type_vertical_extent = first_part_model
            .map(|model| type_model_vertical_extent(model))
            .unwrap_or(0);
        // Type-record +0x30 mount table: the part-0 model's raw attachment
        // records consumed by oracle 00428b71 in the NPC weapon-fire paths
        // (HELO gun mount 7, ordnance mounts 5/6). Cloned eagerly so the
        // model-cache borrow ends before later mutable loads.
        let type_body_attachments = first_part_model
            .map(|model| model.attachments.clone())
            .unwrap_or_default();
        // Type-record +0x34 mount table: the second .AI part's attachment
        // records consumed by oracle 00425744 in the ground-turret weapon
        // tails (bullet verbs: index 0; GUN3 discharge: parity + 2).
        let type_turret_attachments = objtype
            .parts
            .get(1)
            .and_then(|part_name| model_cache.get(part_name))
            .map(|model| model.attachments.clone())
            .unwrap_or_default();
        // Part 2 in the TANK-family layout is the high-detail gun/barrel
        // model (the .AI descriptors annotate it directly: "2 gun/missile
        // launcher"). Its attachment 0 is the authored barrel tip the
        // player muzzle chain consumes.
        let type_gun_attachments = objtype
            .parts
            .get(2)
            .and_then(|part_name| model_cache.get(part_name))
            .map(|model| model.attachments.clone())
            .unwrap_or_default();

        // POS positions are object-position units stored as signed dwords.
        // Loader 00437b19 copies their bit patterns verbatim into the
        // object-position arrays; only the terrain reader masks them into
        // the 1024-cell visual repeat. Collapsing them here would move
        // placements by whole repeat segments.
        let x = cg_render::object_position32(placement.x as i64);
        let z = cg_render::object_position32(placement.z as i64);
        let altitude = if placement.alt == 0 {
            terrain.height_world(x as i32, z as i32) as i64
        } else {
            placement.alt as i64
        };
        // Loader 00437b19 suppresses WING-secondary objects in multiplayer
        // before construction — before any per-object lane writes.
        if wing_spawn && cg_mission::wing_pos_suppressed(sim.active_player_count) {
            continue;
        }
        let family = cg_mission::move_family(&upper_move);
        // Oracle vehicle death advances exactly one 0x100-byte type record -
        // one adjacent mission type-list entry. Aircraft crash wrecks are a
        // fixed FALL family rather than ordinary adjacent pairs in some
        // missions, so fall back to the extracted fixed crash slots (0xe
        // DEADCOPT, then 0x10 DEADEFAM/DEADCOMA) when no adjacent DEAD* type
        // exists. Hangars deliberately find no replacement: no DEADHANG*
        // type exists, and their COLL behavior is the real destruction path.
        let mut dead_type_index =
            cg_mission::adjacent_dead_type_index(&mission.ai_files, placement.type_index as usize);
        // The oracle's COLL/TIPS collapse verbs advance the type pointer by
        // one 0x100-byte record unconditionally; the mission type list pairs
        // the wreck adjacently even when its name lacks the DEAD* prefix
        // (C7M7 pairs HANGAR2/BLDG* with DEBRIS4). Binding only DEAD* names
        // leaves these registrations without a replacement template, and the
        // runtime then clones the live type as its own wreck forever.
        if dead_type_index.is_none() && matches!(upper_move.as_str(), "COLL" | "TIPS") {
            dead_type_index = (placement.type_index as usize)
                .checked_add(1)
                .filter(|index| types.get(*index).is_some_and(|entry| entry.is_some()));
        }
        if dead_type_index.is_none() && family == cg_mission::MoveFamily::Aircraft {
            for fixed in [14usize, 16usize] {
                if types
                    .get(fixed)
                    .and_then(|type_entry| type_entry.as_ref())
                    .is_some_and(|dead| {
                        cg_mission::move_family(&dead.move_verb) == cg_mission::MoveFamily::Fall
                    })
                {
                    dead_type_index = Some(fixed);
                    break;
                }
            }
            if dead_type_index.is_none() {
                dead_type_index = types.iter().position(|type_entry| {
                    type_entry.as_ref().is_some_and(|dead| {
                        cg_mission::move_family(&dead.move_verb) == cg_mission::MoveFamily::Fall
                    })
                });
            }
        }
        let dead_collision = dead_type_index
            .and_then(|index| types.get(index).and_then(|dead| dead.as_ref()))
            .and_then(|dead| dead.parts.first())
            .and_then(|part_name| load_raw_model(assets, &mut model_cache, part_name))
            .map(|model| type_collision_profile(&model));
        let dead_registration = dead_type_index
            .and_then(|index| {
                types
                    .get(index)
                    .and_then(|dead| dead.as_ref())
                    .map(|dead| (index, dead))
            })
            .map(|(index, dead)| {
                let family = cg_mission::move_family(&dead.move_verb);
                let fallback_behavior = match family {
                    cg_mission::MoveFamily::Fall => Behavior::FixedWing,
                    cg_mission::MoveFamily::Toss => Behavior::Debris,
                    _ => Behavior::Structure,
                };
                DeadTypeRegistration {
                    type_index: index as u32,
                    family,
                    flags: cg_mission::object_type_flags(dead),
                    hit_points: dead.hit_points as i64,
                    collision: dead_collision.unwrap_or_else(|| {
                        CollisionProfile::fallback(fallback_behavior)
                    }),
                }
            });
        let behavior = if objtype.projectile {
            Behavior::Projectile
        } else if matches!(upper_move.as_str(), "HELO" | "CHIN" | "COMA") {
            Behavior::Helicopter
        } else if upper_move == "WING" || airp_spawn {
            // WING (0045c197) and AIRP (0x45cedf) are the fixed-wing verbs.
            Behavior::FixedWing
        } else if family == cg_mission::MoveFamily::GroundVehicle {
            Behavior::Vehicle
        } else if upper_move == "SOCK" {
            Behavior::Windsock
        } else {
            Behavior::Structure
        };
        // Type-record +0xa8 coarse radius and extents derive from the first
        // listed .AI part's header bounds, independent of plot expansion.
        // The un-fallbacked profile is also what render cull metrics read.
        let first_part_profile = objtype
            .parts
            .first()
            .and_then(|part_name| model_cache.get(part_name))
            .map(|model| type_collision_profile(model));
        let collision = first_part_profile
            .unwrap_or_else(|| CollisionProfile::fallback(behavior));
        let template_flags = cg_mission::object_type_flags(&objtype);
        let mut flags = cg_core::object_flags::VALID | template_flags;
        // POS byte-1 high bits are flag overrides only when the constructed
        // object/template already has the collidable flag 0x02. Noncollidable
        // types retain their template team/priority lanes unchanged.
        if flags & cg_core::object_flags::COLLIDABLE != 0 {
            flags |= (placement.team_bits() as u32) & cg_core::object_flags::TEAM_TAGS;
        }
        let windsock = behavior == Behavior::Windsock;

        // Ground-unit secondary hook 0045e419 and the HELO/CHIN hook
        // 00459262 both discard the common initial altitude and attitude in
        // favor of the five-probe terrain contact alignment. Helicopters
        // then subtract the signed type-record vertical extent converted
        // from the first model header (+0x14 → type+0x98); because that
        // extent is normally negative for a hull-centred model, this raises
        // the object origin so the skids/belly rest on the ground instead
        // of the centre intersecting the terrain. EDIT, WING, and AIRP use
        // the same contact alignment front end, then rewrite altitude from
        // the centre terrain sample minus their hook-specific type+0x98
        // value (0045d9eb: `xor al,al; shr eax,3` is exactly the packed-cell
        // `direct_height` reader; 0045d9f7 subtracts type record +0x98).
        let helicopter_contact = matches!(upper_move.as_str(), "HELO" | "CHIN");
        let contact_align = helicopter_contact
            || family == cg_mission::MoveFamily::GroundVehicle
            || edit_spawn
            || wing_spawn
            || airp_spawn;
        let (spawn_altitude, spawn_pitch, spawn_roll) = if contact_align {
            let (ground_alt, ground_pitch, ground_roll) =
                ground_contact_spawn_state(terrain, x as i32, z as i32, placement.yaw);
            // The constructor hooks resample the packed level-0 terrain cell
            // directly, rounding x/z by half a cell before addressing the
            // mip. This is deliberately not the bilinear visual terrain
            // interpolation used by rendering probes.
            let centre_alt = terrain.direct_height_world(x as i32, z as i32) as i64;
            if wing_spawn {
                (
                    centre_alt - cg_mission::WING_SECONDARY_VERTICAL_EXTENT as i64,
                    cg_mission::wing_secondary_pitch(ground_pitch),
                    ground_roll,
                )
            } else if edit_spawn || airp_spawn {
                (
                    centre_alt - type_vertical_extent as i64,
                    ground_pitch,
                    ground_roll,
                )
            } else if helicopter_contact {
                (
                    ground_alt as i64 - type_vertical_extent as i64,
                    ground_pitch,
                    ground_roll,
                )
            } else {
                (ground_alt as i64, ground_pitch, ground_roll)
            }
        } else {
            (altitude, placement.pitch, placement.roll)
        };
        let mut dynamics = cg_core::helicopter_dynamics::HelicopterDynamics::default();
        // Common NPC object construction zero-initializes the gear actuator
        // lane. Oracle aircraft traces at the post-update breakpoint show
        // aa348 = 0 for the C1M4 NPC helicopters; the player cockpit path is
        // the one that enters with the deployed negative underside offset.
        // The WING and AIRP secondary hooks are the exceptions: each
        // explicitly deploys the rail below (00437c7b / 0045d9ac).
        dynamics.gear_channel = 0;
        dynamics.gear_offset = 0;
        if wing_spawn {
            // WING secondary 00437c7b explicitly deploys the gear rail and
            // uses the corresponding underside extent.
            dynamics.gear_channel = 5 << 28;
            dynamics.gear_offset = cg_mission::WING_SECONDARY_VERTICAL_EXTENT;
        } else if airp_spawn {
            // AIRP secondary 0045d9a2 deploys the gear rail too, but leaves
            // the underside offset at the common-init zero.
            dynamics.gear_channel = 5 << 28;
        }
        if windsock {
            // SOCK spawn hook 00437345 also assigns the fabric joint-two and
            // joint-three channels - articulation lanes that alias the
            // otherwise-unused dynamics descent and yaw_rate slots in this
            // representation (attach-verbs spec §9).
            let joint23 = cg_mission::sock_joint23(sim.wind.strength) as i32;
            dynamics.descent = joint23;
            dynamics.yaw_rate = joint23;
        }
        // Oracle common init (00437122) zeroes the per-object contact byte
        // DAT_004a2d80 for every constructed object; the HELO/CHIN per-tick
        // tail is the only writer that re-arms it, at the end of a contact
        // evaluation. Spawn must therefore leave it clear: with the byte
        // preset, the first-tick attitude/yaw block - including the
        // master-RNG draw at 0045990e - is wrongly suppressed.
        if behavior == Behavior::Helicopter && placement.field2 == 0 {
            // Common NPC construction zeroes the packed control record. A
            // zero initial route therefore leaves the rotor actuator stopped
            // until the HELO target scan acquires something; a nonzero route
            // also only arms the actuator inside the HELO decision tick.
            dynamics.rotor_moving = false;
        }

        // Oracle mission constructors claim upward from dynamic slot 10.
        // Retail POS streams are far below the 2038-object dynamic capacity;
        // if a synthetic stream saturates it, constructor failure unwinds to
        // the placement loop with no object or type registration.
        if edit_spawn && spawned.startpos.slots.len() >= MissionStartSlots::CAPACITY {
            // The EDIT secondary tests DAT_00438370 before calling common
            // object construction. Once the ten-entry start table is full it
            // returns immediately: no slot allocation, no object occupancy,
            // and none of the constructor's master-RNG draws.
            continue;
        }
        let Some(id) = sim.objects.try_spawn(Object {
            generation: 0,
            alive: true,
            behavior,
            unit: Some(cg_mission::UnitRef(placement.unit() as u32)),
            x,
            z,
            alt: spawn_altitude,
            flags,
            damage: 0,
            hull: objtype.hit_points as i64,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: spawn_pitch,
            // SOCK spawn initialization copies wind direction and computes
            // the first fabric joint from current gust strength (spec §9).
            yaw: if windsock { sim.wind.direction } else { placement.yaw },
            roll: spawn_roll,
            rotor: if windsock {
                cg_mission::sock_joint1_target(sim.wind.strength) as i64
            } else {
                0
            },
            blast_radius: 0,
            dynamics,
        }) else {
            continue;
        };
        // Common object initialization consumes exactly two draws from the
        // oracle master stream for every successfully constructed mission
        // object. Construction failure above unwinds before those draws;
        // suppressed multiplayer WING placements never reach them either.
        let _common_init_rng0 = cg_mission::advance_oracle_rng_at(&mut sim.wind.rng, 0x0043_71b6);
        let common_init_rng1 = cg_mission::advance_oracle_rng_at(&mut sim.wind.rng, 0x0043_7247);
        // Loader 00437b19 writes POS bytes 2/3 into the universal
        // DAT_0046bd80/DAT_0046c580 parallel lanes after the constructor
        // hook returns. These writes are not limited to vehicle/aircraft
        // types; those families additionally consume the same values through
        // their behavior-state registrations below.
        sim.objects.write_route_control(id, placement.field2, placement.field3);
        if edit_spawn {
            spawned.startpos.register(MissionStartSlot {
                object: id,
                x,
                z,
                alt: spawn_altitude,
                yaw: placement.yaw,
                pitch: spawn_pitch,
                roll: spawn_roll,
            });
        }
        if wing_spawn {
            // Only WING-verb instances scan the packed wingman-order
            // mailbox in object-table order on their index-modulo-16
            // decision ticks; AIRP fixed-wing aircraft are ordinary enemy
            // AI and never consume it (the mailbox consumer is gated on
            // the verb, not the FixedWing behavior).
            sim.register_wingman_object(id);
        }
        sim.register_object_type(
            id,
            ObjectTypeRegistration {
                type_index: placement.type_index as u32,
                family,
                flags: template_flags,
                hit_points: objtype.hit_points as i64,
                object_class: objtype.object_class,
                dead: dead_registration,
                upper_extent: collision.upper_extent,
                collision,
                body_attachments: type_body_attachments.clone(),
                turret_attachments: type_turret_attachments.clone(),
                gun_attachments: type_gun_attachments.clone(),
            },
        );
        // The coarse family selects the destruction body; the raw verb and
        // move triple preserve byte facts needed inside that body (notably
        // TIPS and the structure crumble frame/count lanes).
        sim.configure_object_move_behavior(
            id,
            &objtype.move_verb,
            objtype.move_rate,
            objtype.move_control,
            objtype.move_frames,
        );
        // The second common-init draw seeds the per-object counter lanes
        // (oracle 00437247 → DAT_00486d80/DAT_00484d80). The PUFF/CPUF
        // scatter emitters phase their emission cadence off that seeded
        // value, so the draw cannot stay discarded.
        sim.seed_object_cadence_lanes(id, common_init_rng1);
        if family == cg_mission::MoveFamily::GroundVehicle {
            // POS bytes 2/3 are the oracle's initial DAT_0046bd80 route
            // state and DAT_0046c580 control byte (ai-vehicles-spec §2).
            sim.configure_ground_vehicle(id, &objtype.move_verb, placement.field2, placement.field3);
        }
        if matches!(upper_move.as_str(), "HELO" | "WING" | "CHIN" | "AIRP") {
            // Aircraft consume the same two POS byte lanes as route and AI
            // capability state; the NPC control record itself starts zeroed.
            // Although the WING secondary internally ORs/ANDs DAT_0046c580,
            // loader 00437b19 writes POS byte 3 verbatim after the hook
            // returns. That post-hook overwrite is therefore the persistent
            // control state visible to the WING tick.
            sim.configure_aircraft(id, &objtype.move_verb, placement.field2, placement.field3);
        }

        spawned.objects.push(MissionObjectSpawn {
            id,
            type_index: placement.type_index as u32,
            objtype,
            dead_type_index,
            dead_collision,
            first_part_profile,
        });
    }
    if sim.active_player_count < 2 {
        // Single-player POS load replaces the mission-header team-handoff
        // availability count with the number of WING spawn objects actually
        // initialized. It is an availability count, not a stock of uses.
        let wingmen = sim.registered_wingman_count();
        sim.weapon_capacity.wingmen = wingmen;
        sim.weapons.wingmen = wingmen;
    }
    spawned.types = types;
    spawned
}

/// The single-player airborne-death morph binds a fixed FALL wreck record
/// (`mov ebx,0x1000; add ebx,0x42e204` at 004aad73 binds 0x10) - the
/// mission type list's crash slots: 0x10 is the Comanche hull wreck
/// (`deadcoma`/`deadefam`), 0x0e the generic helicopter wreck (`deadcopt`)
/// every NPC helicopter morphs onto. Comanche-family airframes keep the
/// oracle's 0x10; any other flown hull morphs onto the generic record
/// exactly like the NPCs of its type do. The player's simulated
/// registration carries no adjacent DEAD* pair; this binds the record's
/// parsed facts so `retemplate_dead_visual` seeds the wreck's collision
/// extents from the same source the oracle uses. Only the header dwords
/// matter, so the part model is parsed without texture loading.
pub(crate) fn fixed_fall_dead_registration(
    assets: &mut dyn AssetSource,
    mission: &cg_mission::Mission,
    type_index: usize,
) -> Option<DeadTypeRegistration> {
    let name = mission.ai_files.get(type_index)?;
    let ai_bytes = assets.extract(&format!("{name}.AI")).ok()??;
    let theater = cg_mission::Theater::from_camo(&mission.header.terrain_camo)
        .unwrap_or(cg_mission::Theater::Green);
    let objtype = cg_mission::parse_ai(&String::from_utf8_lossy(&ai_bytes), theater).ok()?;
    let family = cg_mission::move_family(&objtype.move_verb);
    let collision = objtype
        .parts
        .first()
        .and_then(|part| assets.extract(part).ok().flatten())
        .and_then(|part_bytes| cg_asset::three_do::parse(&part_bytes).ok())
        .map(|model| type_collision_profile(&model))
        .unwrap_or_else(|| {
            CollisionProfile::fallback(match family {
                cg_mission::MoveFamily::Fall => Behavior::FixedWing,
                cg_mission::MoveFamily::Toss => Behavior::Debris,
                _ => Behavior::Structure,
            })
        });
    Some(DeadTypeRegistration {
        type_index: type_index as u32,
        family,
        flags: cg_mission::object_type_flags(&objtype),
        hit_points: i64::from(objtype.hit_points),
        collision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scaling_type(bad_team: bool, collidable: bool) -> cg_mission::ObjectType {
        cg_mission::ObjectType {
            parts: Vec::new(),
            plot: Vec::new(),
            move_verb: String::new(),
            move_rate: None,
            move_control: None,
            move_frames: None,
            collidable,
            projectile: false,
            landable: false,
            good_team: false,
            bad_team,
            high_priority: false,
            air_goal: false,
            hit_points: 1,
            object_class: 0,
            display_name: String::new(),
            sound: None,
        }
    }

    fn scaling_placement(type_index: u8, team_bits: u8, x: i32) -> cg_mission::PosPlacement {
        cg_mission::PosPlacement {
            type_index,
            raw_byte1: team_bits,
            field2: 0,
            field3: 0,
            x,
            z: 0,
            alt: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
        }
    }

    fn scaling_fixture() -> (Vec<cg_mission::PosItem>, Vec<Option<Rc<cg_mission::ObjectType>>>) {
        let items = (0..4)
            .map(|index| {
                cg_mission::PosItem::Placement(scaling_placement(0, 0, index * 0x1000))
            })
            .chain(std::iter::once(cg_mission::PosItem::Placement(
                scaling_placement(1, 0, 0x8000),
            )))
            .collect();
        let types = vec![
            Some(Rc::new(scaling_type(true, true))),
            Some(Rc::new(scaling_type(false, true))),
        ];
        (items, types)
    }

    #[test]
    fn enemy_scaling_suppresses_an_even_spread_and_keeps_neutral_placements() {
        let (items, types) = scaling_fixture();
        let scaled = scale_enemy_pos_items(&items, &types, 50);
        assert_eq!(scaled.len(), 3, "two of four enemies plus the neutral placement");
        assert_eq!(
            scaled
                .iter()
                .filter(|item| matches!(item, cg_mission::PosItem::Placement(placement) if placement.type_index == 0))
                .count(),
            2
        );
        assert!(scaled.iter().any(
            |item| matches!(item, cg_mission::PosItem::Placement(placement) if placement.type_index == 1)
        ));
    }

    #[test]
    fn enemy_scaling_replicates_above_stock_near_deterministic_offsets() {
        let (items, types) = scaling_fixture();
        let scaled = scale_enemy_pos_items(&items, &types, 200);
        assert_eq!(scaled.len(), 9, "eight enemy placements plus the neutral placement");
        let enemy_positions: Vec<(i32, i32)> = scaled
            .iter()
            .filter_map(|item| match item {
                cg_mission::PosItem::Placement(placement) if placement.type_index == 0 => Some((placement.x, placement.z)),
                _ => None,
            })
            .collect();
        assert_eq!(enemy_positions.len(), 8);
        for base in [0, 0x1000, 0x2000, 0x3000] {
            assert!(enemy_positions.contains(&(base, 0)), "original placement {base:#x} retained");
        }
        assert!(
            enemy_positions.iter().any(|&(x, z)| (x, z) != (0, 0) && x % 0x1000 != 0 || z != 0),
            "copies receive nonzero deterministic offsets"
        );
    }
}
