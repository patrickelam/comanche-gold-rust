//! Full-cyclic dive stability for the baked roster. The oracle's stock
//! nose-down flapback bias is positive feedback for any airframe powerful
//! enough to push through its onset: the nose-down forcing steepens the
//! dive, speed grows, and the aircraft tumbles forward (measured before
//! the fix: Apache -133deg, Mi-8 -103deg pitch excursion in thirty
//! seconds). Every high-lift airframe in the roster therefore carries the
//! negative mirror, making the onset a stable soft wall. This test flies
//! the worst-case scenario - full forward cyclic held for thirty seconds
//! from altitude - and asserts no roster airframe departs.
//!
//! This test lives in cg-aircraft rather than cg-core because it iterates
//! the roster: the dependency direction is content-on-sim, never the
//! reverse.

use cg_aircraft::ROSTER;
use cg_core::flight::SinTable;
use cg_core::object::{Behavior, Object};
use cg_core::sim::FlightServices;
use cg_core::{Sim, SimInputs, VehicleProfile};

fn spawn_player(sim: &mut Sim) {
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
        dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
    };
    sim.player = Some(sim.objects.spawn_player(player_object));
}

#[test]
fn roster_aircraft_do_not_tumble_in_full_cyclic_dive() {
    for spec in ROSTER {
        let id = spec.id;
        let profile = (spec.profile)();
        // The stock Comanche family keeps the oracle's positive nose-down
        // bias (its thrust envelope never sustains onset speed, so the
        // divergence is unreachable); every other airframe must carry the
        // negative-feedback mirror.
        if profile.lift_scale == VehicleProfile::COMANCHE.lift_scale {
            assert!(
                profile.flapback_bias > 0,
                "{id}: Comanche-family airframe keeps the oracle's positive bias"
            );
        } else {
            assert!(
                profile.flapback_bias < 0 && profile.flapback_bias_strong < 0,
                "{id}: high-lift airframe must carry negative-feedback flapback"
            );
        }
        let mut sim = Sim::new();
        sim.player_vehicle = profile;
        sim.flight = Some(FlightServices {
            tuning: cg_core::config::FlightTuning::oracle(),
            sin_table: SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: None,
        });
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.alt = 2000 * 87_381;
            player_object.dynamics.rotor_rail = 0x4000_0000;
            player_object.dynamics.rotor_out = 0x4000_0000;
            player_object.dynamics.target = player_object.alt as i32;
            player_object.dynamics.agl = player_object.alt as i32;
            player_object.dynamics.agl_prev = player_object.alt as i32;
            player_object.dynamics.agl_prev2 = player_object.alt as i32;
        }
        let input = SimInputs {
            flight: cg_core::flight::FlightInput {
                pitch: 1020,
                collective: 0x200,
                ..cg_core::flight::FlightInput::default()
            },
            ..SimInputs::default()
        };
        // Attitude angles wrap at the full circle; a tumble shows up as
        // pitch passing vertical. Track the continuous excursion by
        // unwrapping tick-to-tick deltas.
        let mut unwrapped_pitch = 0i64;
        let mut prev_pitch = 0i64;
        let mut max_nose_down = 0i64;
        let mut max_airspeed = 0i32;
        for _ in 0..1800 {
            sim.step(&input);
            let object = sim.objects.get(player).unwrap();
            let pitch = object.pitch as i32 as i64;
            let mut delta = pitch - prev_pitch;
            if delta > 0x8000_0000 {
                delta -= 0x1_0000_0000;
            } else if delta < -0x8000_0000 {
                delta += 0x1_0000_0000;
            }
            unwrapped_pitch += delta;
            prev_pitch = pitch;
            max_nose_down = max_nose_down.min(unwrapped_pitch);
            max_airspeed = max_airspeed.max(object.dynamics.airspeed);
        }
        let nose_down_deg = max_nose_down as f64 * 360.0 / 4294967296.0;
        assert!(
            nose_down_deg > -90.0,
            "{id}: full-cyclic dive tumbles through vertical: {nose_down_deg:.1}deg nose-down excursion"
        );
        // Divergence runs away to twice the strong onset and beyond
        // (measured 310k units on the stock-bias Mi-8); a stable wall
        // holds speed in the onset band.
        assert!(
            max_airspeed < profile.flapback_strong_onset * 3 / 2,
            "{id}: airspeed ran away past the strong-onset band: {max_airspeed:#x} vs strong {:#x}",
            profile.flapback_strong_onset
        );
    }
}
