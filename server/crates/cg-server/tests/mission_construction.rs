//! Server mission-construction and simulation-driver tests. The construction
//! parity test is the server half of the client/server equivalence contract;
//! the remaining driver coverage exercises the sequence-based input
//! journal. Retail-dependent cases skip cleanly when archives are not mounted.

#[cfg(feature = "asset-tests")]
use cg_mission_build::{build_mission, MissionBuild, MissionBuildOptions};
use cg_server::assets::AssetVault;
#[cfg(feature = "asset-tests")]
use cg_server::simulation_driver::SimulationDriver;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(feature = "asset-tests")]
fn assets_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/assets");
    if dir.join("Cgold.pff").exists() && dir.join("Resource.pff").exists() {
        Some(dir)
    } else {
        eprintln!("skipping: {} not present", dir.display());
        None
    }
}

#[cfg(feature = "asset-tests")]
fn build_sim(player_count: usize) -> Option<MissionBuild> {
    let dir = assets_dir()?;
    let mut vault = AssetVault::open_dir(&dir).expect("asset vault opens");
    let mut source = vault.as_source();
    let options = MissionBuildOptions {
        player_count,
        local_slot: 0,
        install_player_lanes: true,
        ..MissionBuildOptions::default()
    };
    Some(build_mission(&mut source, "C1M1", &options).expect("server simulation builds for C1M1"))
}

#[cfg(feature = "asset-tests")]
fn build_simulation_driver(player_count: usize) -> Option<SimulationDriver> {
    Some(SimulationDriver::new(build_sim(player_count)?, 1, "manual_respawn"))
}

/// Parity schedule shared with the client-side twin in
/// `comanche/src/session_tests/construction_parity.rs`: 120 centered ticks,
/// then 120 ticks of a live flight record on lane 0 (cyclic axes + trigger +
/// rockets) while lane 1 stays centered.
#[cfg(feature = "asset-tests")]
const PARITY_TICKS: u64 = 240;
#[cfg(feature = "asset-tests")]
const PARITY_FLIGHT_TICK: u64 = 120;
#[cfg(feature = "asset-tests")]
const PARITY_LANE0_RECORD: [u8; 8] = [0x10, 0xf0, 0x00, 0x08, 0x00, 0x00, 0x80, 0x01];

#[cfg(feature = "asset-tests")]
#[test]
fn construction_parity_digest_c1m1() {
    let Some(build) = build_sim(2) else {
        return;
    };
    let mut sim = build.sim;
    let digest_at_build = sim.digest();
    for tick in 0..PARITY_TICKS {
        let record0 = if tick >= PARITY_FLIGHT_TICK { PARITY_LANE0_RECORD } else { [0u8; 8] };
        sim.step_multiplayer(&[record0, [0u8; 8]]);
    }
    // Pinned against the client-side twin
    // (`comanche/src/session_tests/construction_parity.rs`): identical
    // mission, player count, modifiers, and control schedule must produce
    // identical digests — this is the construction equivalence contract.
    assert_eq!(digest_at_build, 0x2eac_c418_2eb4_5a23);
    assert_eq!(sim.digest(), 0x945d_2f6c_dc8d_c585);
}

/// The wire-arrival order is not the determinism contract. The server's
/// exact applied-input journal is: replaying every retained row into a fresh
/// identically built driver must reproduce the live server digest at every
/// tick, including reordered continuous input, duplicated edge copies, and
/// edge records merged onto newer continuous axes.
#[cfg(feature = "asset-tests")]
#[test]
fn journal_replay_reproduces_server_digest_c1m1() {
    let Some(mut live) = build_simulation_driver(2) else {
        return;
    };
    let continuous = |axis: u8| [axis, 2, 3, 0x80, 0, 0, 0x80, 0xc1];
    let edge = |fire: u8| [0x7f, 2, 3, 0xff, fire, 0x20, 0x85, 0xf1];
    let mut lane0_continuous_seq = 0u32;
    let mut lane1_continuous_seq = 0u32;
    let mut live_digests = Vec::new();
    for tick in 0..240u64 {
        if tick % 5 == 0 {
            lane0_continuous_seq += 1;
            live.submit_input(
                0,
                lane0_continuous_seq,
                continuous((tick as u8).wrapping_mul(3)),
            );
        }
        if tick % 7 == 0 {
            lane1_continuous_seq += 1;
            live.submit_input(
                1,
                lane1_continuous_seq,
                continuous(0x40u8.wrapping_sub(tick as u8)),
            );
        }
        match tick {
            // A later edge arriving first must wait for its dense predecessor.
            8 => {
                assert_eq!(
                    live.submit_input(0, 2, edge(2)),
                    cg_server::simulation_driver::InputVerdict::Accepted
                );
            }
            // The retransmitted predecessor then unlocks it; duplicate copies
            // are benign exactly-once transport evidence.
            11 | 12 => {
                live.submit_input(0, 1, edge(1));
            }
            // Obsolete continuous input may arrive late but cannot regress
            // the newer axes already accepted by the lane.
            20 => {
                live.submit_input(0, 1, continuous(0xff));
            }
            _ => {}
        }
        live.step();
        live_digests.push(live.sim.digest());
    }
    let journal = live
        .journal_rows()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(journal.len(), 240);

    let Some(mut replay) = build_simulation_driver(2) else {
        return;
    };
    for (row, expected_digest) in journal.iter().zip(live_digests.iter().copied()) {
        replay.replay_applied_records(&row.records);
        assert_eq!(
            replay.sim.digest(),
            expected_digest,
            "journal replay diverged at tick {}",
            row.tick
        );
    }
    assert_eq!(replay.tick, live.tick);
    assert_eq!(replay.sim.digest(), live.sim.digest());
}

static MISSION_TEXT_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn mission_text_dir() -> PathBuf {
    let counter = MISSION_TEXT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "cgserver-mission-text-{}-{counter}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn push_mis_line(bytes: &mut Vec<u8>, line: &[u8]) {
    bytes.extend_from_slice(line);
    bytes.push(b'\n');
}

/// Byte-oriented mission text is the client/server equivalence contract:
/// the server archive loader must produce the same parsed scalars as the
/// client's canonical `decode_oracle_text_bytes` path, with no UTF-8
/// replacement characters for direct font glyph bytes.
#[test]
fn mission_family_high_bytes_match_client_canonical_parse() {
    let header_lines: [&[u8]; 34] = [
        b"green",
        b"color.pcx",
        b"elev.pcx",
        b"char.pcx",
        b"disp.pcx",
        b"shader.pcx",
        b"charcolor.pcx",
        b"clouds",
        b"sky",
        b"sun",
        b"stars",
        b"25",
        b"600",
        b"1250",
        b"20",
        b"128,128",
        b"128,128,128",
        b"500",
        b"38",
        b"0",
        b"0",
        b"0",
        b"0",
        b"0",
        b"1",
        b"1",
        b"M\x80",
        b"0",
        b"0",
        b"40",
        b"0",
        b"0",
        b"0",
        b"1",
    ];
    let mut mis_bytes = Vec::new();
    for line in header_lines {
        push_mis_line(&mut mis_bytes, line);
    }
    push_mis_line(&mut mis_bytes, b"<");
    push_mis_line(&mut mis_bytes, b"PLAYER");
    push_mis_line(&mut mis_bytes, b"<");
    push_mis_line(&mut mis_bytes, b"W,0,0,0,10");
    push_mis_line(&mut mis_bytes, b"<");
    push_mis_line(&mut mis_bytes, b"WP\x80,10,20");
    push_mis_line(&mut mis_bytes, b"<");

    let inf_bytes = b">TEXT\nloading mat\x80riel\n<\n".to_vec();
    let ord_bytes = b"their mat\xe9riel\n>>>>\nobjective\n<<<<\nmap.pcx\ncaption\n".to_vec();
    let pos_bytes = Vec::new();
    let cgold = cg_mission_edit::pff_write::build_pff(&[
        ("HI80.MIS", mis_bytes.as_slice()),
        ("HI80.INF", inf_bytes.as_slice()),
        ("HI80.ORD", ord_bytes.as_slice()),
        ("HI80.POS", pos_bytes.as_slice()),
    ])
    .expect("synthetic cgold archive");
    let resource = cg_mission_edit::pff_write::build_pff(&[("RES.TXT", b"R")])
        .expect("synthetic resource archive");
    let dir = mission_text_dir();
    std::fs::write(dir.join("Cgold.pff"), cgold).unwrap();
    std::fs::write(dir.join("Resource.pff"), resource).unwrap();

    let mut vault = AssetVault::open_dir(&dir).expect("synthetic vault opens");
    let server_doc = vault.load_mission_doc("HI80").expect("server mission document loads");

    // Client reference path (`comanche/src/mission_setup.rs`): decode the
    // original bytes through the canonical oracle-text decoder, then parse.
    let client_mission = cg_mission::parse(&cg_mission::decode_oracle_text_bytes(&mis_bytes))
        .expect("client .MIS parse");
    let client_inf = cg_mission::parse_inf(&cg_mission::decode_oracle_text_bytes(&inf_bytes));
    let client_ord = cg_mission::parse_ord_bytes(&ord_bytes).expect("client .ORD parse");

    assert_eq!(server_doc.header.music, client_mission.header.music);
    assert_eq!(server_doc.player_waypoints[0].name, client_mission.waypoints[0].name);
    assert_eq!(server_doc.briefing.loading_text, client_inf.loading_text);
    assert_eq!(server_doc.overview.ord_briefing, client_ord.briefing);

    assert!(server_doc.header.music.contains('\u{80}'));
    assert!(server_doc.player_waypoints[0].name.contains('\u{80}'));
    assert!(server_doc.briefing.loading_text[0].contains('\u{80}'));
    assert!(server_doc.overview.ord_briefing.contains('\u{e9}'));
    for text in [
        &server_doc.header.music,
        &server_doc.player_waypoints[0].name,
        &server_doc.briefing.loading_text[0],
        &server_doc.overview.ord_briefing,
    ] {
        assert!(!text.contains('\u{fffd}'), "lossy UTF-8 replacement in {text:?}");
    }
}
