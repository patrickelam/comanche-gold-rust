use super::*;

/// Two-player multiplayer session: both roster slots spawn live Comanche
/// objects in the oracle's reserved lane, the local slot selects the
/// ownship, and the remote pilot carries an articulated COMA render
/// binding so its helicopter is visible in-world.
#[test]
fn multiplayer_session_spawns_every_player_slot() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
        &mut vfs,
        "C1M1",
        32,
        20,
        None,
        2,
        1,
        &crate::net_client::LobbyModifiers::default(),
    );
    assert_eq!(session.sim.active_player_count, 2);
    assert_eq!(session.sim.player_slots.len(), 2);
    assert_eq!(session.sim.local_player_slot, 1);
    assert_eq!(session.sim.player, session.sim.player_slot_object(1));
    let mut positions = std::collections::HashSet::new();
    for (slot, lane) in session.sim.player_slots.iter().enumerate() {
        let id = lane.object.unwrap_or_else(|| panic!("slot {slot} unbound"));
        let object = session.sim.objects.get(id).expect("player object live");
        assert_eq!(object.behavior, cg_core::object::Behavior::Helicopter);
        assert!(
            object.flags & cg_core::object_flags::GOOD_TEAM_BAD_TARGET != 0,
            "slot {slot} keeps the good-team scan bit"
        );
        assert!(object.hull > 0);
        positions.insert((object.x, object.z));
    }
    assert_eq!(
        positions.len(),
        2,
        "the two helicopters share one spawn point"
    );
    // The remote pilot's articulated COMA assembly is bound for
    // in-world rendering.
    let remote = session.sim.player_slot_object(0).unwrap();
    assert!(
        session
            .object_models
            .iter()
            .any(|binding| binding.id == remote),
        "remote player has no render binding"
    );
}

#[test]
fn rotor_loop_volume_uses_presentation_player_position() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
        &mut vfs,
        "C1M1",
        32,
        20,
        None,
        2,
        0,
        &crate::net_client::LobbyModifiers::default(),
    );
    let player_id = session.sim.player.expect("local player object");
    let startup_player = session
        .sim
        .objects
        .get(player_id)
        .expect("startup player object")
        .clone();
    let mut mission_view = MissionView::from_sim(&session.sim);
    let entry = mission_view
        .objects
        .iter_mut()
        .find(|entry| entry.index == player_id.index)
        .expect("mission view contains the local player");
    entry.object.x += 2000 * 87_381;
    let presented_player = entry.object.clone();
    session.mp_mission_view = Some(std::rc::Rc::new(mission_view));
    session.cam.x = presented_player.x;
    session.cam.z = presented_player.z;
    session.cam.alt = presented_player.alt;

    let expected = crate::audio::positional_volume_byte(
        0,
        0,
        0,
        crate::audio::ROTOR_LOOP_RANGE_CLASS as u32,
    );
    assert!(expected.is_some());
    assert_eq!(session.ownship_loop_positional_volume_byte(), expected);
    assert_eq!(
        crate::audio::positional_volume_byte(
            startup_player.x - session.cam.x,
            startup_player.z - session.cam.z,
            startup_player.alt - session.cam.alt,
            crate::audio::ROTOR_LOOP_RANGE_CLASS as u32,
        ),
        None,
        "the fixture must separate the startup and presented positions beyond rotor range"
    );
}
