use super::*;

/// Digest-parity probe for the shared mission-construction implementation:
/// the `cg-mission-build` builder behind `build_mission_session_multiplayer`
/// must produce the same `Sim::digest()` sequence as the dedicated server's
/// `build_mission` call under identical controls — both hosts now run one
/// implementation, so this test pins that contract end to end. The
/// server-side twin of this test lives in
/// `server/crates/cg-server/tests/mission_construction.rs`; both print the
/// digest so a divergence names the first mismatched tick.
#[test]
fn construction_parity_digest_c1m1_two_players() {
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
    let digest_at_build = session.sim.digest();
    // Identical schedule to the server-side parity test: 120 centered
    // ticks, then 120 ticks of live flight input on lane 0.
    let flight_record = [0x10u8, 0xf0, 0x00, 0x08, 0x00, 0x00, 0x80, 0x01];
    for tick in 0..240u64 {
        let record0 = if tick >= 120 { flight_record } else { [0u8; 8] };
        session.sim.step_multiplayer(&[record0, [0u8; 8]]);
    }
    // Pinned against the server-side twin
    // (`cg-server/tests/mission_construction.rs::construction_parity_digest_c1m1`).
    assert_eq!(digest_at_build, 0x2eac_c418_2eb4_5a23);
    // The digest schema includes each lane's oracle-evidenced per-player
    // waypoint cursor, so both pins advanced when that deterministic state
    // became visible. The server twin must produce these same values.
    assert_eq!(session.sim.digest(), 0x945d_2f6c_dc8d_c585);
}
