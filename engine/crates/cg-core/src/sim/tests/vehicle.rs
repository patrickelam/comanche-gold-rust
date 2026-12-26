use super::*;

/// Vehicle-profile equipment enforcement. Every test pairs a deviated
/// profile against the stock behavior pinned elsewhere in this suite:
/// the stock Comanche values must leave the oracle paths bit-identical,
/// while a deviation must produce the documented behavioral difference.

#[test]
fn bayless_aircraft_fires_ordnance_without_rail_open_delay() {
    // Stock behavior control: `rockets_queue_until_internal_bay_open`
    // pins the closed-rail queue. A bayless airframe carries stores
    // externally, so the first quantum dispatches immediately with the
    // rail permanently closed and no pending-hardpoint latch.
    let mut sim = Sim::new();
    sim.player_vehicle.internal_bay = false;
    spawn_player(&mut sim);
    assert_eq!(sim.stores_rail, 0);
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Projectile),
        "bayless ordnance dispatches on the first quantum"
    );
    assert_eq!(sim.weapons.rockets, 37);
    assert_eq!(sim.stores_rail, 0, "no bay exists to animate");
    assert_eq!(sim.pending_hardpoint, None, "the open-wait latch is never needed");
}

#[test]
fn bayless_aircraft_stores_toggle_is_inert() {
    let mut sim = Sim::new();
    sim.player_vehicle.internal_bay = false;
    spawn_player(&mut sim);
    sim.step(&SimInputs { stores_toggle: true, ..SimInputs::default() });
    for _ in 0..80 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.stores_rail, 0, "no bay doors exist to actuate");
    assert!(!sim.rail_animating);
}

#[test]
fn bayless_aircraft_detection_counts_stores_exposed() {
    // The detection rewrite needs a registered player type. Compare the
    // same airframe geometry with open/closed rail semantics: a bayless
    // aircraft with the rail lane closed must produce the SAME radius a
    // stock aircraft produces with the rail fully open - permanent
    // external exposure.
    let mut stock = Sim::new();
    spawn_player(&mut stock);
    let stock_player = stock.player.unwrap();
    register_target_visibility(&mut stock, stock_player, 100 * 87_381);
    stock.stores_rail = 0x4000_0000;
    stock.update_player_case_d_detection_radius();
    let exposed = stock
        .destruction
        .get(&object_key(stock_player.index, stock_player.generation))
        .map(|state| state.detection_radius)
        .expect("registered detection lane");

    let mut bayless = Sim::new();
    bayless.player_vehicle.internal_bay = false;
    spawn_player(&mut bayless);
    let bayless_player = bayless.player.unwrap();
    register_target_visibility(&mut bayless, bayless_player, 100 * 87_381);
    assert_eq!(bayless.stores_rail, 0);
    bayless.update_player_case_d_detection_radius();
    let radius = bayless
        .destruction
        .get(&object_key(bayless_player.index, bayless_player.generation))
        .map(|state| state.detection_radius)
        .expect("registered detection lane");
    assert_eq!(
        radius, exposed,
        "external carriage is permanently exposed in the signature formula"
    );
}

#[test]
fn efams_incapable_aircraft_never_bypasses_rail_gate() {
    // Positive control is `efams_hellfire_bypasses_closed_rail_at_external_attachment`.
    // The same loadout on an incapable airframe falls back to the internal
    // queue behavior.
    let mut sim = Sim::new();
    sim.player_vehicle.efams_capable = false;
    spawn_player(&mut sim);
    sim.efams = true;
    sim.weapons.hellfires = 8;
    assert_eq!(sim.stores_rail, 0);
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });
    assert!(
        !sim.objects.iter().any(|object| object.behavior == Behavior::Hellfire),
        "incapable airframes queue behind the rail gate like internal stores"
    );
    assert_eq!(sim.pending_hardpoint, Some(WeaponSlot::Hellfires));
    assert_eq!(sim.weapons.hellfires, 8, "the queued round is not consumed");
}

#[test]
fn disabled_weapon_class_cannot_be_fired_or_selected() {
    use crate::sim::weapon_toggle;
    let mut sim = Sim::new();
    sim.player_vehicle.disabled_weapons = weapon_toggle::ROCKETS;
    spawn_player(&mut sim);
    sim.stores_rail = 0x4000_0000;
    // Direct selection of the disabled class is rejected.
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    assert_ne!(sim.selected_weapon, WeaponSlot::Rockets);
    // Even with the class forced into the lane the fire path mutes it:
    // no quantum is consumed and nothing spawns.
    sim.selected_weapon = WeaponSlot::Rockets;
    sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
    assert!(!sim.objects.iter().any(|object| object.behavior == Behavior::Projectile));
    assert_eq!(sim.weapons.rockets, 38);
    assert_eq!(sim.fire_quanta, 1, "the muted class never consumes its quantum");
}

#[test]
fn weapon_cycle_skips_disabled_classes() {
    use crate::sim::weapon_toggle;
    let mut sim = Sim::new();
    sim.player_vehicle.disabled_weapons = weapon_toggle::ROCKETS;
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.step(&SimInputs { weapon_cycle: 1, ..SimInputs::default() });
    assert_eq!(
        sim.selected_weapon,
        WeaponSlot::Stingers,
        "the cycle steps past rockets within the same input quantum"
    );
    // Backward cycling skips in the reverse direction.
    sim.step(&SimInputs { weapon_cycle: -1, ..SimInputs::default() });
    assert_eq!(sim.selected_weapon, WeaponSlot::Cannon);
}

#[test]
fn fixed_gun_aircraft_holds_cannon_servos_at_boresight() {
    // Positive control is `cannon_fire_control_tracks_azimuth_and_moves_spawn_attitude`:
    // a lateral target slews the trainable gun. The fixed-gun airframe
    // zeroes both fire-control commands, so the servos never leave zero.
    let mut sim = Sim::new();
    sim.player_vehicle.trainable_cannon = false;
    spawn_player(&mut sim);
    let target_id = guidance_target(&mut sim, 400 * 87_381, -800 * 87_381, 0);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;
    for _ in 0..64 {
        sim.step(&SimInputs::default());
    }
    let player = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player.dynamics.desired_gun_azimuth, 0);
    assert_eq!(player.dynamics.desired_gun_elevation, 0);
    assert_eq!(player.dynamics.gun_azimuth, 0);
    assert_eq!(player.dynamics.gun_elevation, 0);
}

#[test]
fn trainable_control_gun_tracks_off_nose_target() {
    // Companion control for the fixed-gun pin: the stock profile must
    // still command nonzero azimuth for an abeam target.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let target_id = guidance_target(&mut sim, 400 * 87_381, -800 * 87_381, 0);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;
    for _ in 0..64 {
        sim.step(&SimInputs::default());
    }
    let player = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_ne!(
        player.dynamics.desired_gun_azimuth, 0,
        "stock trainable cannon keeps the oracle fire-control solution"
    );
}

#[test]
fn cannon_rof_scale_fires_inside_stock_cadence_gaps() {
    // Stock cadence control: `cannon_fire_consumes_two_rounds_and_spawns_bullet`
    // pins one shot per 8 object-phase ticks. At twice the rate the window
    // spacing halves, so object-phase tick 4 - a stock non-window - accepts.
    let mut sim = Sim::new();
    sim.player_vehicle.cannon_rof_scale = 2 * crate::vehicle::FIXED_ONE;
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.tick = 3; // object-phase tick 4: closed window for the stock cadence
    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
        "2x rate of fire opens a cadence window at object-phase tick 4"
    );
    assert_eq!(sim.weapons.cannon, 498);
}

#[test]
fn cannon_rof_stock_scale_holds_exact_cadence() {
    // At the stock 1.0 scale object-phase tick 4 is NOT a window: the
    // accumulator reproduces the oracle `(tick & 7) == 0` gate exactly.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.tick = 3;
    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    assert!(
        !sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
        "stock scale must not fire outside the oracle windows"
    );
    // The sticky trigger-held input still fires at the next oracle window.
    for _ in 0..4 {
        sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    }
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
        "the oracle 8-tick window still accepts at tick 8"
    );
}

#[test]
fn hardpoint_counter_cycles_mod_aircraft_count() {
    // Stock parity control: the internal-ordnance attachment tests pin
    // the alternating 1,0 rail sequence. A single-hardpoint airframe
    // holds the counter at zero; every shot still alternates nothing.
    let mut sim = Sim::new();
    sim.player_vehicle.hardpoint_count = 1;
    spawn_player(&mut sim);
    sim.stores_rail = 0x4000_0000;
    sim.weapons.rockets = 8;
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    for _ in 0..3 {
        sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
    }
    assert_eq!(
        sim.hardpoint_counter, 0,
        "a one-hardpoint airframe never leaves the first rail"
    );
}

#[test]
fn hardpoint_stock_count_reproduces_oracle_parity() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.stores_rail = 0x4000_0000;
    sim.weapons.rockets = 8;
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
    assert_eq!(sim.hardpoint_counter, 1, "first shot toggles to rail 1 exactly like the oracle parity bit");
    sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
    assert_eq!(sim.hardpoint_counter, 0, "second shot returns to rail 0");
}

#[test]
fn store_caps_clamp_runtime_and_capacity() {
    let mut stores = WeaponStores {
        cannon: 500,
        rockets: 38,
        stingers: 4,
        hellfires: 8,
        artillery: 2,
        wingmen: 3,
        sidewinders: 6,
    };
    let caps = WeaponStores {
        cannon: 200,
        rockets: 38,
        stingers: 0,
        hellfires: 4,
        artillery: 99,
        wingmen: 0,
        sidewinders: 6,
    };
    stores.apply_store_caps(&caps);
    assert_eq!(stores.cannon, 200, "cannon clamps down to the airframe cap");
    assert_eq!(stores.rockets, 38, "counts below the cap pass through");
    assert_eq!(stores.stingers, 0, "a zero cap removes the class");
    assert_eq!(stores.hellfires, 4);
    assert_eq!(stores.artillery, 2, "caps above the count never raise it");
    assert_eq!(stores.wingmen, 3, "wingmen are not ammunition and stay uncapped");
}

/// Full-cyclic dive stability for the shipped roster. The oracle's stock
/// nose-down flapback bias is positive feedback for any airframe powerful
/// enough to push through its onset: the nose-down forcing steepens the
/// dive, speed grows, and the aircraft tumbles forward (measured before
/// the fix: Apache -133deg, Mi-8 -103deg pitch excursion in thirty
/// seconds). The shipped cfg therefore carries the negative mirror for
/// every high-lift airframe, making the onset a stable soft wall. This
/// test flies the worst-case scenario - full forward cyclic held for
/// thirty seconds from altitude - and asserts no roster airframe departs.
#[test]
fn roster_aircraft_do_not_tumble_in_full_cyclic_dive() {
    for id in crate::helicopter_roster::multiplayer_roster_ids() {
        let profile = crate::helicopter_roster::resolve_multiplayer_profile(&id).unwrap();
        // The stock Comanche family keeps the oracle's positive nose-down
        // bias (its thrust envelope never sustains onset speed, so the
        // divergence is unreachable); every other airframe must carry the
        // negative-feedback mirror.
        if profile.lift_scale == crate::VehicleProfile::COMANCHE.lift_scale {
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
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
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
            flight: crate::flight::FlightInput {
                pitch: 1020,
                collective: 0x200,
                ..crate::flight::FlightInput::default()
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
