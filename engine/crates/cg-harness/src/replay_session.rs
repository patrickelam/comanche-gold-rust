//! Deterministic cg-core integration for oracle `.REC` recording playback.
//!
//! The pump owns oracle input-ring cadence; this module is the canonical
//! harness adapter that applies a released packed frame to the simulation
//! control latch before integration and consumes the next generation only
//! after that integration has completed.

use cg_core::{OracleReplayPump, PlaybackConsumption, Sim, SimInputs};

/// Advance one locked simulation tick under oracle playback control.
///
/// Ordering contract:
/// 1. release any input-ring generation due to affect this integration and
///    merge its packed post-assist bytes into the object-control latch;
/// 2. integrate the simulation tick with no additional semantic input;
/// 3. consume the recording generation due at the completed mission tick.
///
/// `live_camera` is consulted only by state-6/REVP playback. State-2 replay
/// uses the recorded camera byte exactly as flown.
pub fn step_oracle_replay_tick(
    sim: &mut Sim,
    pump: &mut OracleReplayPump,
    live_camera: u8,
) -> PlaybackConsumption {
    if let Some(applied) = pump.begin_tick(live_camera) {
        sim.merge_oracle_control_frame(&applied.frame.control);
    }
    sim.step(&SimInputs::default());
    pump.end_tick(live_camera)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_core::object::{Behavior, Object};
    use cg_core::{
        pack_oracle_generation_control, DemoPlaybackMode, OracleDemo, OracleGenerationInput,
        OracleRec, OracleReplayPump,
    };

    fn test_sim() -> Sim {
        let mut sim = Sim::new();
        sim.flight = Some(cg_core::sim::FlightServices {
            tuning: cg_core::FlightTuning::oracle(),
            sin_table: cg_core::SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
        let object = Object {
            generation: 0,
            alive: true,
            behavior: Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt: 0,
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
        sim.player = Some(sim.objects.spawn_player(object));
        sim
    }

    fn packed_generation(index: usize) -> cg_core::OracleControlFrame {
        let input = OracleGenerationInput {
            flight: cg_core::FlightInput {
                pitch: ((index as i32) - 2) * 24,
                roll: (index as i32) * 20,
                yaw: 0,
                collective: 0x200 + (index as i32) * 0x40,
                right_shift: false,
            },
            weapon_class: 1,
            ..OracleGenerationInput::default()
        };
        pack_oracle_generation_control(
            &input,
            cg_core::FlightModel::Advanced,
            &cg_core::PilotAssists::oracle(),
            0,
        )
    }

    fn replay_digests(rec: OracleRec, ticks: usize) -> Vec<u64> {
        let mut sim = test_sim();
        let demo = OracleDemo::start_playback(rec, DemoPlaybackMode::RecordedCamera).unwrap();
        let mut pump = OracleReplayPump::new(demo);
        let mut digests = Vec::new();
        for _ in 0..ticks {
            step_oracle_replay_tick(&mut sim, &mut pump, 0);
            digests.push(sim.digest());
        }
        digests
    }

    #[test]
    fn recorded_then_serialized_then_replayed_stream_is_bit_exact() {
        let mut recording = OracleDemo::new_recording(*b"c1m1");
        for index in 0..5 {
            assert!(matches!(
                recording.record_input_generation(packed_generation(index), (index as u8) & 0x17),
                cg_core::RecordWriteResult::Written { .. }
            ));
        }
        let memory_image = recording.recording();
        let serialized = recording.to_bytes();
        let reparsed = OracleRec::parse(&serialized).unwrap();
        assert_eq!(reparsed.to_bytes(), serialized);

        let direct = replay_digests(memory_image, 72);
        let round_tripped = replay_digests(reparsed, 72);
        assert_eq!(direct, round_tripped, "record/serialize/parse/replay preserves lockstep state bit-exactly");
        assert_ne!(
            direct.first(),
            direct.last(),
            "the packed stream must actually drive simulation state"
        );
    }

    #[test]
    fn harness_adapter_consumes_generation_one_after_tick24_and_applies_it_at_tick36() {
        let mut sim = test_sim();
        let rec = OracleRec::new(
            *b"c1m1",
            (0..4)
                .map(|index| cg_core::RecFrame {
                    control: packed_generation(index),
                    camera: 0,
                })
                .collect(),
        );
        let demo = OracleDemo::start_playback(rec, DemoPlaybackMode::RecordedCamera).unwrap();
        let mut pump = OracleReplayPump::new(demo);
        let mut consumption_at = Vec::new();
        for _ in 0..36 {
            let consumption = step_oracle_replay_tick(&mut sim, &mut pump, 0);
            if let PlaybackConsumption::Consumed { generation, .. } = consumption {
                consumption_at.push((pump.mission_tick(), generation));
            }
        }
        assert_eq!(consumption_at, vec![(24, 1), (36, 2)]);
        let record = sim.oracle_control_record.expect("startup preload installs the initial control latch");
        assert_eq!(
            record.bytes[0], packed_generation(1).bytes[0],
            "generation one is the control record driving integration tick 36"
        );
        assert_eq!(
            record.bytes[6],
            packed_generation(1).bytes[6] | 0x02,
            "the PLYR-hook rotor-enable constructor seed survives generation merges"
        );
    }

    #[test]
    fn lazily_created_control_record_carries_the_plyr_constructor_seed() {
        // The PLYR secondary hook (00437d6a) ORs the rotor-enable bit into
        // the controlled object's control byte 6 at construction; records
        // created by the first merge must show that seed.
        let mut sim = test_sim();
        assert!(sim.oracle_control_record.is_none());
        let frame = packed_generation(0);
        sim.merge_oracle_control_frame(&frame);
        let record = sim.oracle_control_record.expect("first merge installs the control latch");
        assert_eq!(record.bytes[6] & 0x02, 0x02);
        sim.install_oracle_control_latch_seed();
        assert_eq!(
            sim.oracle_control_record.unwrap().bytes[6],
            record.bytes[6],
            "explicit constructor-seed install is idempotent"
        );
    }
}
