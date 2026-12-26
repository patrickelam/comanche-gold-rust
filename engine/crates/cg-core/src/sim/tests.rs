use super::*;
use crate::object::{object_flags, Behavior, Object};
use cg_mission::compile_section;

pub(super) fn spawn_player(sim: &mut Sim) {
    let player_object = Object {
        generation: 0,
        alive: true,
        behavior: Behavior::Helicopter,
        // Player group P is oracle group byte 15.
        unit: Some(cg_mission::UnitRef(15)),
        x: 0,
        z: 0,
        alt: 0,
        // PLAYER.AI template instance flags: active, collidable,
        // air/goal, high-priority, good-team (0x01|0x02|0x10|0x20|0x80).
        flags: 0xb3,
        damage: 0,
        hull: 500,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    };
    sim.player = Some(sim.objects.spawn_player(player_object));
}

pub(super) fn rocket(age: i64, vz: i64) -> Object {
    Object {
        generation: 0,
        alive: true,
        behavior: Behavior::Projectile,
        unit: None,
        x: 0,
        z: 0,
        alt: 0,
        flags: 0x10,
        damage: 0,
        hull: 15,
        age,
        vx: 0,
        vz,
        vy: 0,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    }
}

pub(super) fn ground_vehicle(unit: u32, flags: u32) -> Object {
    let mut object = rocket(0, 0);
    object.behavior = Behavior::Vehicle;
    object.unit = Some(cg_mission::UnitRef(unit));
    object.flags = flags;
    object.hull = 20;
    object
}

pub(super) fn npc_helicopter(unit: u32, flags: u32) -> Object {
    let mut object = rocket(0, 0);
    object.behavior = Behavior::Helicopter;
    object.unit = Some(cg_mission::UnitRef(unit));
    object.flags = flags;
    object.hull = 30;
    object
}

fn fixed_wing(unit: u32, flags: u32) -> Object {
    let mut object = rocket(0, 0);
    object.behavior = Behavior::FixedWing;
    object.unit = Some(cg_mission::UnitRef(unit));
    object.flags = flags;
    object.hull = 30;
    object
}

pub(super) fn set_ground_phase(sim: &mut Sim, index: u32, phase: u32) {
    sim.tick = i64::from(phase ^ index) - 1;
}

/// Queue one Enter scan and drain the oracle's one-scan-per-four-ticks
/// consumption cadence.
pub(super) fn cycle_once(sim: &mut Sim) {
    sim.step(&SimInputs { target_cycle: true, ..SimInputs::default() });
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
}

/// Bind a type+0xa8 visibility/collision radius exactly as mission spawn
/// registration does. The other collision fields are irrelevant to the
/// targeting scan but keep the registration structurally complete.
pub(super) fn register_target_visibility(sim: &mut Sim, object_id: ObjectId, type_a8: i64) {
    let collision = CollisionProfile {
        coarse_radius: type_a8,
        horizontal_radius: type_a8,
        lower_extent: 0,
        upper_extent: 0,
    };
    sim.register_object_type(object_id, ObjectTypeRegistration {
        type_index: 0,
        family: MoveFamily::GroundVehicle,
        flags: 0x40,
        hit_points: 15,
        object_class: 0,
        dead: None,
        upper_extent: 0,
        collision,
        body_attachments: Vec::new(),
        turret_attachments: Vec::new(),
    });
}

/// Register a turret-vehicle type carrying the byte-extracted BMP-2 hull
/// (bmp2b_h1) and turret (bmp2b_h2) attachment tables. The GUN3 weapon tail
/// evaluates both through oracle `00425744`: hull attachment 0 rotated by
/// hull attitude, then turret attachment `(parity & 1) + 2` rotated by the
/// actual turret yaw and hull attitude.
pub(super) fn register_turret_vehicle_type(sim: &mut Sim, object_id: ObjectId) {
    let collision = CollisionProfile::fallback(Behavior::Vehicle);
    sim.register_object_type(object_id, ObjectTypeRegistration {
        type_index: 22,
        family: MoveFamily::GroundVehicle,
        flags: 0x42,
        hit_points: 50,
        object_class: 0,
        dead: None,
        upper_extent: collision.upper_extent,
        collision,
        body_attachments: vec![
            [-815, -2378, 406194],
            [-815, -721754, 433021],
            [221, -913, -682],
            [-59214, 5163530, -46322],
        ],
        turret_attachments: vec![
            [0, -143630, 107722],
            [-195496, -143630, 107722],
            [-47627, 137695, 122552],
            [-50259, 137540, 115539],
        ],
    });
}

pub(super) fn test_registration(family: MoveFamily, dead_family: Option<MoveFamily>) -> ObjectTypeRegistration {
    let collision = CollisionProfile::fallback(Behavior::Structure);
    ObjectTypeRegistration {
        type_index: 20,
        family,
        flags: 0x42,
        hit_points: 1,
        object_class: 0,
        dead: dead_family.map(|family| DeadTypeRegistration {
            type_index: 21,
            family,
            flags: 0x02,
            hit_points: if family == MoveFamily::Fall { 0 } else { 1 },
            collision,
        }),
        upper_extent: 10 * 87_381,
        collision,
        body_attachments: Vec::new(),
        turret_attachments: Vec::new(),
    }
}

pub(super) fn spawn_typed(
    sim: &mut Sim,
    behavior: Behavior,
    family: MoveFamily,
    dead_family: Option<MoveFamily>,
) -> ObjectId {
    let mut object = rocket(0, 0);
    object.behavior = behavior;
    object.unit = Some(cg_mission::UnitRef(99));
    object.hull = 1;
    let object_id = sim.objects.spawn(object);
    sim.register_object_type(object_id, test_registration(family, dead_family));
    object_id
}

/// Shared setup for the enhanced-rocket aim tests: player, open rail,
/// and a lockable lateral target offset to one side of the nose.
pub(super) fn enhanced_rocket_fixture(side: i64) -> (Sim, ObjectId, ObjectId) {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    sim.stores_rail = 0x4000_0000;
    sim.enhanced_rockets = true;
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x40;
    target_object.hull = 10;
    // Ahead of the nose (player yaw 0 faces -z) and abeam to `side`.
    target_object.x = side * 400 * 87_381;
    target_object.z = -800 * 87_381;
    target_object.alt = 0;
    let target_id = sim.objects.spawn(target_object);
    sim.current_target = Some(target_id);
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    for _ in 0..64 {
        sim.step(&SimInputs::default());
    }
    (sim, player_id, target_id)
}

/// Enhanced-rocket guidance fixture: player, open rail, enhanced mode,
/// stocked tubes, and a selectable weapon. Returns the player id.
pub(super) fn enhanced_guidance_sim() -> (Sim, ObjectId) {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    sim.stores_rail = 0x4000_0000;
    sim.enhanced_rockets = true;
    sim.weapons.rockets = 16;
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    (sim, player_id)
}

/// Spawn a lockable ground target well off the nose so the launch
/// offsets saturate and in-flight guidance has real work to do.
pub(super) fn guidance_target(sim: &mut Sim, x: i64, z: i64, alt: i64) -> ObjectId {
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x40;
    target_object.hull = 10;
    target_object.x = x;
    target_object.z = z;
    target_object.alt = alt;
    sim.objects.spawn(target_object)
}

/// Fire one rocket with `lock` as the lane's current target and return
/// the rocket's arena index.
pub(super) fn fire_guided_rocket(sim: &mut Sim, lock_target: Option<ObjectId>) -> u32 {
    sim.current_target = lock_target;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        ..SimInputs::default()
    });
    sim.objects
        .iter_indexed()
        .filter(|(_, projectile)| projectile.behavior == Behavior::Projectile)
        .map(|(index, _)| index)
        .max()
        .expect("rocket spawn")
}

pub(super) fn rocket_attitude(sim: &Sim, index: u32) -> (u32, u32) {
    let projectile = sim.objects.get_index(index).expect("rocket alive");
    (projectile.yaw, projectile.pitch)
}

pub(super) fn flat_flight_services() -> FlightServices {
    FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: Some(Box::new(|_, _| 0)),
    }
}

pub(super) fn building(x: i64, z: i64) -> Object {
    Object {
        generation: 0,
        alive: true,
        behavior: Behavior::Structure,
        unit: None,
        x,
        z,
        alt: 0,
        flags: 0x23,
        damage: 0,
        hull: 100,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    }
}

pub(super) fn debris_count(sim: &Sim) -> usize {
    // Constructor-count helper: oracle kill-self leaves the retired object
    // residue in its fixed slot, so immediate ground impacts still count
    // as constructed debris even though their low flags byte is already zero.
    sim.objects
        .iter()
        .filter(|debris| debris.behavior == Behavior::Debris)
        .count()
}

/// Shared harness: flat-terrain sim with a hovering player and one
/// victim vehicle parked downrange at ground level.
pub(super) fn fire_harness(dist_ft: i64, target_alt: i64) -> (Sim, u32) {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // These impact harnesses exercise post-launch ordnance behavior, not
    // the bay-opening queue; pre-present the internal stores rail.
    sim.stores_rail = 0x4000_0000;
    let player_id = sim.player.unwrap();
    sim.objects.get_mut(player_id).unwrap().alt = 100 * 87_381;
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.z = -dist_ft * 87_381;
    target_object.alt = target_alt;
    target_object.hull = 10000;
    target_object.flags = 0x42;
    let target_index = sim.objects.spawn(target_object).index;
    (sim, target_index)
}

#[test]
fn enhanced_hellfire_replacement_moves_loadout_count_to_gps_pool() {
    let mut capacity = crate::WeaponStores {
        cannon: 500,
        rockets: 38,
        stingers: 4,
        hellfires: 7,
        artillery: 0,
        wingmen: 0,
        sidewinders: 3,
    };
    let mut stores = capacity;
    crate::weapons::move_hellfires_to_gps_hellfires(&mut capacity, &mut stores);

    assert_eq!(stores.sidewinders, 7, "the player's actual Hellfire count becomes GPS Hellfires");
    assert_eq!(capacity.sidewinders, 7, "the GPS rearm capacity follows the Hellfire capacity");
    assert_eq!(stores.hellfires, 0, "normal Hellfires are replaced");
    assert_eq!(capacity.hellfires, 0);

    crate::weapons::move_gps_hellfires_to_hellfires(&mut capacity, &mut stores);
    assert_eq!(stores.hellfires, 7);
    assert_eq!(capacity.hellfires, 7);
    assert_eq!(stores.sidewinders, 0);
    assert_eq!(capacity.sidewinders, 0);
}

mod aircraft;
mod collisions;
mod destruction;
mod ground;
mod misc;
mod multiplayer;
mod ordnance;
mod replay;
mod targeting;
mod triggers;
mod tuning;
mod vehicle;
