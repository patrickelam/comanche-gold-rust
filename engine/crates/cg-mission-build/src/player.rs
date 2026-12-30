//! Player-helicopter spawn fleet: the local ownship plus the reserved-slot
//! remote players, their common-init master-RNG draws, type registration,
//! STARTPOS respawn table, and lane installation. This is the second half
//! of mission construction; it runs after [`crate::spawn::spawn_mission_objects`]
//! and before the flight/trigger services are installed.

use cg_asset::vfs::AssetSource;
use cg_core::object::Behavior;
use cg_core::sim::{CollisionProfile, DeadTypeRegistration, ObjectTypeRegistration};
use cg_core::{Object, ObjectId, Sim};
use cg_render::Terrain;
use std::collections::HashMap;
use std::rc::Rc;

use crate::spawn::{fixed_fall_dead_registration, load_raw_model, type_collision_profile, MissionStartSlot, MissionStartSlots};
use crate::world::player_placement_attitude;

const PLAYER_FALLBACK_FLAGS: u32 = 1 | 2 | 16 | 32 | 128;
const PLAYER_GEAR_CONTACT_OFFSET: i64 = 940_028;

/// Everything the host needs back from player-fleet construction beyond the
/// mutated `Sim`: lane order, the resolved player collision/type facts the
/// presentation layer reuses for remote-player render bindings.
pub struct PlayerSpawnOutput {
    /// Player object handles in roster/lane order (slot 0 first).
    pub object_ids: Vec<ObjectId>,
    /// First-part collision profile of the PLAYER.AI model — `None` when the
    /// model contract (parse + >= 24 loadable parts) failed, which also
    /// forced the 0xb3 flag mask and skipped type registration.
    pub collision: Option<CollisionProfile>,
    /// Parsed PLAYER.AI object type, retained so presentation hosts do not
    /// re-parse the file for remote-player plot bindings.
    pub objtype: Option<Rc<cg_mission::ObjectType>>,
    /// Per-slot airframe type records in roster order - multiplayer pilots
    /// may fly different helicopters, so presentation binds each remote
    /// player's render model from its own slot's type record.
    pub slot_objtypes: Vec<Option<Rc<cg_mission::ObjectType>>>,
    /// Per-slot collision profiles in roster order - parallel to
    /// `slot_objtypes`; presentation derives each remote binding's cull
    /// radius and vertical extents from its own airframe.
    pub slot_collisions: Vec<Option<CollisionProfile>>,
}

/// Spawn-time facts derived from one airframe profile: hull, object flags,
/// collision profile, parsed type record, and the deployed-gear contact
/// offset. Every multiplayer slot computes its own because pilots may fly
/// different helicopters.
struct SpawnFacts {
    hit_points: i32,
    flags: u32,
    collision: Option<CollisionProfile>,
    objtype: Option<Rc<cg_mission::ObjectType>>,
    gear_contact_offset: i64,
    behavior: Behavior,
    family: cg_mission::MoveFamily,
    object_class: i32,
    body_attachments: Vec<[i32; 3]>,
    turret_attachments: Vec<[i32; 3]>,
    gun_attachments: Vec<[i32; 3]>,
    move_verb: Option<&'static str>,
    dead: Option<DeadTypeRegistration>,
}

/// Parse a player ground vehicle's explicit dead template. Unlike the
/// helicopter fleet, player ground vehicles use the authentic vehicle
/// retemplate path, so the dead `.AI` is part of the roster contract rather
/// than an adjacent mission type-list lookup.
fn explicit_dead_registration(
    assets: &mut dyn AssetSource,
    dead_asset: &str,
    theater: cg_mission::Theater,
) -> Option<DeadTypeRegistration> {
    let ai_bytes = assets.extract(dead_asset).ok()??;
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
        type_index: u32::MAX,
        family,
        flags: cg_mission::object_type_flags(&objtype),
        hit_points: i64::from(objtype.hit_points),
        collision,
    })
}

/// Resolve one platform's spawn facts.
fn profile_spawn_facts(
    assets: &mut dyn AssetSource,
    mission: Option<&cg_mission::Mission>,
    theater: cg_mission::Theater,
    platform: cg_core::PlayerPlatform,
) -> SpawnFacts {
    // Mission type-list slot 0 is the player type record (`playxtrm`,
    // `playbuff`, `player`, ...): its .AI hit-points line is the oracle
    // player object's hull. PLAYER.AI supplies only the render/collision
    // model, not the simulated type stats. A non-Comanche vehicle profile
    // overrides the hull with its own airframe value; the Comanche profile
    // carries `None` because the oracle varies hull by mission.
    let hit_points = platform.hull_override().unwrap_or_else(|| {
        mission
            .and_then(|mission| mission.ai_files.first())
            .and_then(|name| assets.extract(&format!("{name}.AI")).ok().flatten())
            .and_then(|ai_bytes| {
                cg_mission::parse_ai(&String::from_utf8_lossy(&ai_bytes), theater).ok()
            })
            .map(|object_type| object_type.hit_points)
            .unwrap_or(500)
    });
    // `load_player_model`'s sim-relevant contract: the player airframe .AI
    // must parse, expose the parts its plot verb requires, and every part's
    // 3DO model must load — otherwise the client gets `player_model ==
    // None`, which forces the 0xb3 flag mask and skips the player type
    // registration entirely. Texture resolution cannot fail the load, so
    // the raw-parse check is exact. `PlayerModel.object_flags` is
    // `1 | object_type_flags`. The oracle airframe is PLAYER.AI with the
    // 24-part COMA layout; other profiles load their own model - the COMA
    // part-count gate applies only to the COMA verb, generic assemblies
    // need their parts present for collision (part 0 drives the profile).
    let objtype = assets
        .extract(platform.model_asset())
        .ok()
        .flatten()
        .and_then(|ai_bytes| {
            cg_mission::parse_ai(&String::from_utf8_lossy(&ai_bytes), theater).ok()
        })
        .map(Rc::new);
    let is_coma_layout = objtype
        .as_ref()
        .and_then(|object_type| object_type.plot.first())
        .map(|plot| plot.verb.eq_ignore_ascii_case("COMA"))
        .unwrap_or(false);
    let required_parts = if is_coma_layout { 24 } else { 1 };
    let mut model_cache = HashMap::new();
    let model_parts: Vec<Rc<cg_asset::three_do::Model>> = match objtype.as_ref() {
        Some(object_type) if object_type.parts.len() >= required_parts => object_type
            .parts
            .iter()
            .map(|part_name| load_raw_model(assets, &mut model_cache, part_name))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let model_ok = objtype.is_some() && model_parts.len() >= required_parts;
    let flags = if model_ok {
        // The oracle derives player flags straight from PLAYER.AI, which is
        // authored good-team. Airframes borrowed from the enemy roster
        // (APACHE.AI and friends) carry bad-team authorship instead - the
        // team bits are a roster assignment, not airframe geometry, so the
        // player object always forces good-team/clear bad-team regardless
        // of the source type record. Without this a bad-team player is
        // invisible to every enemy scanner. For the Comanche-authored
        // PLAYER.AI the force is a no-op.
        (1 | cg_mission::object_type_flags(objtype.as_ref().unwrap()) | 0x80) & !0x40
    } else {
        PLAYER_FALLBACK_FLAGS
    };
    let collision = model_parts
        .first()
        .map(|model| type_collision_profile(model));
    // Deployed-gear contact offset: full-rail strut term plus the
    // airframe's fuselage underside constant - identical to the oracle
    // 0xe57fc for the Comanche's stock geometry, deeper for tall-gear
    // airframes so their wheels touch the pad instead of the belly. Ground
    // vehicles have no gear rail: their object origin seats directly on the
    // terrain-contact plane like mission-placed vehicles.
    let gear_contact_offset = match platform {
        cg_core::PlayerPlatform::Aircraft(aircraft) => {
            let full_strut = cg_mission::unsigned_high_product(5 << 28, 491_517);
            i64::from(full_strut) + i64::from(aircraft.gear_underside)
        }
        cg_core::PlayerPlatform::Ground(_) => 0,
    };
    let dead = match platform {
        cg_core::PlayerPlatform::Aircraft(aircraft) => mission.and_then(|mission| {
            let dead_index = if aircraft.model_asset.to_ascii_uppercase().starts_with("PLAY") {
                16
            } else {
                14
            };
            fixed_fall_dead_registration(assets, mission, dead_index)
        }),
        cg_core::PlayerPlatform::Ground(ground) => {
            explicit_dead_registration(assets, ground.dead_model_asset, theater)
        }
    };
    let ground = platform.is_ground();
    SpawnFacts {
        hit_points,
        flags,
        collision,
        objtype: objtype.clone(),
        gear_contact_offset,
        behavior: platform.behavior(),
        family: if ground {
            cg_mission::MoveFamily::GroundVehicle
        } else {
            cg_mission::MoveFamily::Aircraft
        },
        object_class: if ground {
            objtype.as_ref().map(|object_type| object_type.object_class).unwrap_or(0)
        } else {
            3
        },
        body_attachments: model_parts
            .first()
            .map(|model| model.attachments.clone())
            .unwrap_or_default(),
        turret_attachments: model_parts
            .get(1)
            .map(|model| model.attachments.clone())
            .unwrap_or_default(),
        // Part 2 in the TANK-family layout is the high-detail gun/barrel
        // model; its attachment 0 is the authored barrel tip the player
        // muzzle chain consumes.
        gun_attachments: model_parts
            .get(2)
            .map(|model| model.attachments.clone())
            .unwrap_or_default(),
        move_verb: platform.ground().map(|ground| ground.move_verb),
        dead,
    }
}

/// Construct the player helicopter fleet. `player_count` is the resolved
/// active-player count (already clamped by the caller where the oracle
/// requires it); `local_slot` selects this host's ownship inside
/// `init_player_slots`; `install_lanes` controls whether the lockstep lanes
/// are installed here — interactive single-player sessions defer that to
/// the caller exactly like the legacy builder did, while dedicated servers
/// always install because every lobby steps through `step_multiplayer`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_player_objects(
    assets: &mut dyn AssetSource,
    mission: Option<&cg_mission::Mission>,
    sim: &mut Sim,
    terrain: &Terrain,
    startpos: &MissionStartSlots,
    player_count: usize,
    local_slot: usize,
    install_lanes: bool,
    scale: i64,
    slot_platforms: &[cg_core::PlayerPlatform],
) -> PlayerSpawnOutput {
    // Per-slot platform resolution: `slot_platforms` carries each roster
    // slot's selection in order; short or empty slices fall back to the
    // workspace platform, reproducing the uniform-platform construction.
    let fallback_platform = sim.player_platform;
    let slot_profile = |index: usize| -> cg_core::PlayerPlatform {
        slot_platforms
            .get(index)
            .copied()
            .unwrap_or(fallback_platform)
    };
    let theater = mission
        .and_then(|mission| cg_mission::Theater::from_camo(&mission.header.terrain_camo))
        .unwrap_or(cg_mission::Theater::Green);
    let facts0 = profile_spawn_facts(assets, mission, theater, slot_profile(0));
    let player_hit_points = facts0.hit_points;
    let player_flags = facts0.flags;
    let player_collision = facts0.collision;
    let player_ai = facts0.objtype.clone();

    let (player_x, player_z, _startpos_alt, player_yaw) =
        if let Some((x, z, altitude, yaw)) = startpos.first() {
            (x, z, altitude, yaw)
        } else {
            let (start_x, start_z) = mission
                .and_then(|mission| mission.waypoints.first())
                .map(|waypoint| ((waypoint.x / 8) as i64, (waypoint.y / 8) as i64))
                .filter(|&(x, z)| x > 0 && z > 0)
                .unwrap_or((512, 900));
            let start_alt = terrain.height_at(start_x as i32, start_z as i32) as i64 + 8;
            (start_x << 19, start_z << 19, start_alt * scale, 0)
        };
    let (player_altitude, player_pitch, player_roll) = if facts0.behavior == Behavior::Vehicle {
        let (altitude, pitch, roll) = cg_core::flight::ground_contact_probe_state(
            player_x as i32,
            player_z as i32,
            player_yaw,
            |probe_x, probe_z| terrain.height_world(probe_x, probe_z),
        );
        (i64::from(altitude), pitch, roll)
    } else {
        (
            terrain.direct_height_world(player_x as i32, player_z as i32) as i64,
            player_placement_attitude(player_x, player_z, player_yaw, terrain).0,
            player_placement_attitude(player_x, player_z, player_yaw, terrain).1,
        )
    };

    // PLAYER.AI decodes to active|collidable|air|high-priority|good-team
    // (0x01|0x02|0x10|0x20|0x80 = 0xb3). The good-team bit is not cosmetic:
    // bad-team vehicle threat scans construct the opposite mask from their own
    // team bit, so a player missing 0x80 is invisible to every enemy scanner.
    let player = Object {
        generation: 0,
        alive: true,
        behavior: facts0.behavior,
        // Oracle group P is zero-based 15; assigning it to the player makes
        // ALIV/P group predicates and the unified position table agree with
        // the POS STARTPOS/player designator namespace.
        unit: Some(cg_mission::UnitRef(15)),
        x: player_x,
        z: player_z,
        // Oracle player placement uses the deployed-gear contact plane:
        // y = terrain - aa348, and initial aa348 is -0xe57fc for the
        // Comanche's stock gear - per-airframe undersides shift the plane.
        alt: player_altitude + facts0.gear_contact_offset,
        flags: player_flags,
        damage: 0,
        // Mission slot-0 .AI hit points - the oracle player type record's
        // hull (PLAYXTRM=40, PLAYBUFF=30), not the PLAYER.AI model template.
        hull: player_hit_points as i64,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: player_pitch,
        yaw: player_yaw,
        roll: player_roll,
        rotor: 0,
        blast_radius: 0,
        // PLYR secondary hook 00437d6a:33-37 seeds both fire-control
        // desired lanes with +0x2d82d80 (the +4° trim magnitude) before the
        // servo ever runs - the chase leaves the fixed-point residue the
        // oracle's +1 gun-elevation lane keeps for the whole sortie.
        dynamics: if facts0.behavior == Behavior::Vehicle {
            cg_core::helicopter_dynamics::HelicopterDynamics::default()
        } else {
            cg_core::helicopter_dynamics::HelicopterDynamics {
                desired_gun_elevation: -cg_mission::WING_SECONDARY_PITCH_TRIM,
                desired_rocket_pitch_offset: -cg_mission::WING_SECONDARY_PITCH_TRIM,
                ..Default::default()
            }
        },
    };
    // The player constructor uses the oracle's separate low-slot allocator:
    // slots 0..=9 upward, normally slot zero in single player. Dynamic mission
    // and ordnance construction never claims those reserved slots.
    let player_id = sim.objects.spawn_player(player);
    // The player constructor runs the same common object-initialization body
    // (oracle 00437122) as mission placements, consuming the same two
    // master-RNG draws at 004371b6/00437247 before the post-constructor
    // loader writes.
    let _player_init_rng0 = cg_mission::advance_oracle_rng_at(&mut sim.wind.rng, 0x0043_71b6);
    let _player_init_rng1 = cg_mission::advance_oracle_rng_at(&mut sim.wind.rng, 0x0043_7247);
    // The PLYR secondary hook (00437d6a) ORs bit 0x01 into the player's
    // DAT_0046c580 capability byte after common object init - the
    // omnidirectional threat-scan flag (visibility-targeting-spec §3).
    let (route, control) = sim.objects.route_control(player_id).unwrap_or((0, 0));
    sim.objects
        .write_route_control(player_id, route, control | 1);
    if let Some(collision) = player_collision {
        // Player objects register under the player tuning side explicitly:
        // `init_player_slots` has not run yet, so flag-based classification
        // cannot see the slot assignment. Aircraft keep their fixed wreck
        // registration; ground vehicles carry the explicit dead template
        // parsed from the roster profile and the mount tables their shared
        // discharge constructors consume.
        sim.register_object_type_for_side(
            player_id,
            ObjectTypeRegistration {
                type_index: u32::MAX,
                family: facts0.family,
                flags: player_flags,
                hit_points: i64::from(player_hit_points),
                object_class: facts0.object_class,
                dead: facts0.dead.clone(),
                upper_extent: collision.upper_extent,
                collision,
                body_attachments: facts0.body_attachments.clone(),
                turret_attachments: facts0.turret_attachments.clone(),
                gun_attachments: facts0.gun_attachments.clone(),
            },
            Some(cg_core::sim::TuningSide::Player),
        );
    }
    if let Some(move_verb) = facts0.move_verb {
        // Route byte zero is deliberate: player vehicles are manually driven.
        // This registration creates the ground control/turret lanes without
        // activating the NPC route follower.
        sim.configure_ground_vehicle(player_id, move_verb, 0, 0);
    }
    sim.player = Some(player_id);

    // Multiplayer player spawns: the oracle reserves object slots 0..=9 for
    // player aircraft. Every additional active slot takes the next STARTPOS
    // slot (reusing the first when the mission supplies fewer, offset so the
    // airframes never overlap) and receives the same object shape, common-init
    // RNG consumption, and type registration.
    let mut player_objects = vec![player_id];
    let mut slot_objtypes = vec![facts0.objtype.clone()];
    let mut slot_collisions = vec![facts0.collision];
    let extra_players = (player_count - 1).min(9);
    for slot_index in 1..=extra_players {
        // Every slot resolves its own airframe facts: hull, flags,
        // collision profile, and gear contact depth follow the slot's
        // vehicle profile, not a fleet-wide uniform.
        let slot_facts = profile_spawn_facts(assets, mission, theater, slot_profile(slot_index));
        let slot = startpos.slots.get(slot_index).copied().or_else(|| {
            startpos
                .slots
                .first()
                .copied()
                .map(|base| MissionStartSlot {
                    // Fallback spacing when the mission authors fewer STARTPOS
                    // slots than the lobby needs: 2^23 world units clears the
                    // two Comanches' summed collision coarse-radii so spawned
                    // airframes never collide each other on the pad.
                    x: base.x + ((slot_index as i64) << 23),
                    ..base
                })
        });
        let (mut slot_x, mut slot_z, slot_yaw) = slot
            .map(|slot| (slot.x, slot.z, slot.yaw))
            .unwrap_or((
                player_x + ((slot_index as i64) << 23),
                player_z,
                player_yaw,
            ));
        let (mut slot_altitude, mut slot_pitch, mut slot_roll) = if slot_facts.behavior == Behavior::Vehicle {
            let (altitude, pitch, roll) = cg_core::flight::ground_contact_probe_state(
                slot_x as i32,
                slot_z as i32,
                slot_yaw,
                |probe_x, probe_z| terrain.height_world(probe_x, probe_z),
            );
            (i64::from(altitude), pitch, roll)
        } else {
            let (pitch, roll) = player_placement_attitude(slot_x, slot_z, slot_yaw, terrain);
            (
                terrain.direct_height_world(slot_x as i32, slot_z as i32) as i64,
                pitch,
                roll,
            )
        };
        // Spawn deconfliction: a STARTPOS marker that already overlaps a
        // collidable object (mission placement or an earlier player slot)
        // is nudged to the nearest clear pose on the deterministic ring
        // search - the same primitive `mp_respawn_player` applies - so
        // late joiners never materialize inside another airframe. The
        // flight terrain probe is not installed yet, so candidate
        // altitudes keep the marker height and the contact altitude is
        // re-derived from the terrain sampler below.
        if let Some(collision) = slot_facts.collision {
            let pose = sim.mp_spawn_pose(
                collision,
                u32::MAX,
                cg_core::sim::MpRespawnPoint {
                    x: slot_x,
                    z: slot_z,
                    alt: slot_altitude + slot_facts.gear_contact_offset,
                    yaw: slot_yaw,
                    pitch: slot_pitch,
                    roll: slot_roll,
                },
                slot_index,
            );
            if pose.x != slot_x || pose.z != slot_z {
                slot_x = pose.x;
                slot_z = pose.z;
                if slot_facts.behavior == Behavior::Vehicle {
                    let (altitude, pitch, roll) = cg_core::flight::ground_contact_probe_state(
                        slot_x as i32,
                        slot_z as i32,
                        slot_yaw,
                        |probe_x, probe_z| terrain.height_world(probe_x, probe_z),
                    );
                    slot_altitude = i64::from(altitude);
                    slot_pitch = pitch;
                    slot_roll = roll;
                } else {
                    slot_altitude =
                        terrain.direct_height_world(slot_x as i32, slot_z as i32) as i64;
                    let attitude = player_placement_attitude(slot_x, slot_z, slot_yaw, terrain);
                    slot_pitch = attitude.0;
                    slot_roll = attitude.1;
                }
            }
        }
        let remote = Object {
            generation: 0,
            alive: true,
            behavior: slot_facts.behavior,
            unit: Some(cg_mission::UnitRef(15)),
            x: slot_x,
            z: slot_z,
            alt: slot_altitude + slot_facts.gear_contact_offset,
            flags: slot_facts.flags,
            damage: 0,
            hull: slot_facts.hit_points as i64,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: slot_pitch,
            yaw: slot_yaw,
            roll: slot_roll,
            rotor: 0,
            blast_radius: 0,
            dynamics: if slot_facts.behavior == Behavior::Vehicle {
                cg_core::helicopter_dynamics::HelicopterDynamics::default()
            } else {
                cg_core::helicopter_dynamics::HelicopterDynamics {
                    desired_gun_elevation: -cg_mission::WING_SECONDARY_PITCH_TRIM,
                    desired_rocket_pitch_offset: -cg_mission::WING_SECONDARY_PITCH_TRIM,
                    ..Default::default()
                }
            },
        };
        let remote_id = sim.objects.spawn_player(remote);
        // Every player constructor runs the oracle common object-init
        // body's two master-RNG draws, in slot order.
        let _remote_init_rng0 = cg_mission::advance_oracle_rng_at(&mut sim.wind.rng, 0x0043_71b6);
        let _remote_init_rng1 = cg_mission::advance_oracle_rng_at(&mut sim.wind.rng, 0x0043_7247);
        // Every player constructor runs the same PLYR-hook capability write.
        let (route, control) = sim.objects.route_control(remote_id).unwrap_or((0, 0));
        sim.objects
            .write_route_control(remote_id, route, control | 1);
        if let Some(collision) = slot_facts.collision {
            sim.register_object_type_for_side(
                remote_id,
                ObjectTypeRegistration {
                    type_index: u32::MAX,
                    family: slot_facts.family,
                    flags: slot_facts.flags,
                    hit_points: i64::from(slot_facts.hit_points),
                    object_class: slot_facts.object_class,
                    dead: slot_facts.dead.clone(),
                    upper_extent: collision.upper_extent,
                    collision,
                    body_attachments: slot_facts.body_attachments.clone(),
                    turret_attachments: slot_facts.turret_attachments.clone(),
                    gun_attachments: slot_facts.gun_attachments.clone(),
                },
                Some(cg_core::sim::TuningSide::Player),
            );
        }
        if let Some(move_verb) = slot_facts.move_verb {
            sim.configure_ground_vehicle(remote_id, move_verb, 0, 0);
        }
        player_objects.push(remote_id);
        slot_objtypes.push(slot_facts.objtype.clone());
        slot_collisions.push(slot_facts.collision);
    }
    // Oracle STARTPOS table → multiplayer respawn candidates. Each entry
    // resolves the same deployed-gear contact pose a player spawned on
    // that marker would receive (terrain direct-height plus the 0xe57fc
    // underside offset, placement attitude from the five-probe align), so
    // `Sim::mp_respawn_player` re-seats a dead slot exactly like a fresh
    // construction. The oracle's `00437eac` distance scan reads only the
    // marker x/z, which these points preserve verbatim.
    sim.mp_respawn_points = startpos
        .slots
        .iter()
        .map(|slot| {
            let altitude =
                terrain.direct_height_world(slot.x as i32, slot.z as i32) as i64 + PLAYER_GEAR_CONTACT_OFFSET;
            let (pitch, roll) = player_placement_attitude(slot.x, slot.z, slot.yaw, terrain);
            cg_core::sim::MpRespawnPoint {
                x: slot.x,
                z: slot.z,
                alt: altitude,
                yaw: slot.yaw,
                pitch,
                roll,
            }
        })
        .collect();
    // `init_player_slots` installs the lockstep lanes and selects the local
    // ownship - `sim.player` may differ from the first spawned slot when a
    // network host joins a later roster slot. Interactive single-player
    // sessions skip this here and install lanes only for multiplayer (or
    // not at all), matching the legacy builder's conditional install.
    if install_lanes {
        sim.init_player_slots(&player_objects, local_slot.min(player_objects.len() - 1));
        // Lane platforms follow the roster: each slot's turn swaps its own
        // platform into the workspace so drive/flight integration, detection
        // signatures, fire control, and stores handling are per-platform.
        for index in 0..player_objects.len() {
            sim.set_player_slot_platform(index, slot_profile(index));
        }
    }

    PlayerSpawnOutput {
        object_ids: player_objects,
        collision: player_collision,
        objtype: player_ai,
        slot_objtypes,
        slot_collisions,
    }
}
