use crate::json::{hex_bytes, push_string, string};
use cg_core::OracleRec;
use cg_harness::rec_artifact::RecArtifact;

pub fn rec_info_json(data: &[u8]) -> Result<String, String> {
    let rec = OracleRec::parse(data).map_err(|e| e.to_string())?;
    let command_frames = rec
        .frames
        .iter()
        .filter(|frame| frame.control.is_command())
        .count();
    let camera_transitions = rec
        .frames
        .windows(2)
        .filter(|pair| pair[0].camera != pair[1].camera)
        .count();

    Ok(format!(
        "{{\"mission_token\":\"{}\",\"mission_stem\":{},\"frame_count\":{},\"valid_capacity\":{},\"duration_ticks\":{},\"command_frame_count\":{},\"camera_transition_count\":{}}}",
        hex_bytes(&rec.mission_token),
        string(&rec.mission_stem()),
        rec.frames.len(),
        OracleRec::MAX_FRAMES,
        rec.frames.len() as u64 * 12,
        command_frames,
        camera_transitions
    ))
}

pub fn rec_artifact_info_json(artifact: &RecArtifact, container: &str) -> Result<String, String> {
    let rec = OracleRec::parse(&artifact.data).map_err(|e| e.to_string())?;
    let mut out = format!(
        "{{\"container\":{},\"mission_token\":\"{}\",\"mission_stem\":{},\"frame_count\":{},\"decoded_len\":{},\"final_state\":",
        string(container),
        hex_bytes(&rec.mission_token),
        string(&rec.mission_stem()),
        rec.frames.len(),
        artifact.data.len()
    );
    if let Some(state) = artifact.final_state {
        out.push_str(&format!(
            "{{\"x\":{},\"z\":{},\"altitude\":{},\"vx\":{},\"vz\":{},\"vy\":{},\"yaw\":{},\"pitch\":{},\"roll\":{},\"rotor\":{},\"collective_accum\":{},\"gear_channel\":{},\"stores_channel\":{}}}",
            state.x,
            state.z,
            state.altitude,
            state.vx,
            state.vz,
            state.vy,
            state.yaw,
            state.pitch,
            state.roll,
            state.rotor,
            state.collective_accum,
            state.gear_channel,
            state.stores_channel
        ));
    } else {
        out.push_str("null");
    }
    out.push('}');
    Ok(out)
}

pub fn rec_write_result_json(
    input: &str,
    output: &str,
    container: &str,
    frame_count: usize,
    bytes_written: usize,
) -> String {
    let mut out = String::from("{\"input\":");
    push_string(&mut out, input);
    out.push_str(",\"output\":");
    push_string(&mut out, output);
    out.push_str(",\"container\":");
    push_string(&mut out, container);
    out.push_str(",\"frame_count\":");
    out.push_str(&frame_count.to_string());
    out.push_str(",\"bytes_written\":");
    out.push_str(&bytes_written.to_string());
    out.push('}');
    out
}

pub fn rec_slice_prefix(data: &[u8], frame_count: usize) -> Result<Vec<u8>, String> {
    let rec = OracleRec::parse(data).map_err(|e| e.to_string())?;
    if frame_count > rec.frames.len() {
        return Err(format!(
            "requested {frame_count} frames but recording contains {}",
            rec.frames.len()
        ));
    }
    let end = OracleRec::HEADER_LEN + frame_count * OracleRec::FRAME_LEN;
    Ok(data[..end].to_vec())
}

pub struct ManeuverSynthesis {
    pub data: Vec<u8>,
    pub frame_count: usize,
    pub synthesized_json: String,
}

fn maneuver_frame(roll: i32, pitch: i32, pedal: i32, collective: i32) -> [u8; 9] {
    [
        roll as u8,
        pitch as u8,
        pedal as u8,
        collective as u8,
        0,
        0,
        96,
        136,
        0,
    ]
}

/// Build the maneuver-coverage recording used for oracle playback validation.
/// The source recording supplies the ground-spool/liftoff prefix verbatim.
pub fn synthesize_maneuver_recording(data: &[u8]) -> Result<ManeuverSynthesis, String> {
    const SPOOL_FRAMES: usize = 670;
    const NEUTRAL_COLLECTIVE: i32 = 127;
    let rec = OracleRec::parse(data).map_err(|e| e.to_string())?;
    if rec.frames.len() < SPOOL_FRAMES {
        return Err(format!(
            "maneuver source contains {} frames; need at least {SPOOL_FRAMES}",
            rec.frames.len()
        ));
    }

    let phases: &[(&str, usize, i32, i32, i32, i32)] = &[
        ("settle", 30, 0, 0, 0, NEUTRAL_COLLECTIVE),
        ("pitch-forward", 50, 0, 32, 0, NEUTRAL_COLLECTIVE),
        ("pitch-aft", 50, 0, -32, 0, NEUTRAL_COLLECTIVE),
        ("pitch-neutral", 20, 0, 0, 0, NEUTRAL_COLLECTIVE),
        ("pedal-right", 50, 0, 0, 48, NEUTRAL_COLLECTIVE),
        ("pedal-left", 50, 0, 0, -48, NEUTRAL_COLLECTIVE),
        ("pedal-neutral", 20, 0, 0, 0, NEUTRAL_COLLECTIVE),
        ("roll-right", 50, 32, 0, 0, NEUTRAL_COLLECTIVE),
        ("roll-left", 50, -32, 0, 0, NEUTRAL_COLLECTIVE),
        ("roll-neutral", 20, 0, 0, 0, NEUTRAL_COLLECTIVE),
        ("combined-climb", 50, 0, 24, 0, 159),
        ("combined-descend", 50, 0, 24, 0, 95),
        ("recover", 40, 0, 0, 0, NEUTRAL_COLLECTIVE),
    ];

    let mut payload = data[..OracleRec::HEADER_LEN + SPOOL_FRAMES * OracleRec::FRAME_LEN].to_vec();
    let mut phase_entries = String::new();
    let mut phase_frame_count = 0usize;
    for (index, &(name, count, roll, pitch, pedal, collective)) in phases.iter().enumerate() {
        if index != 0 {
            phase_entries.push(',');
        }
        phase_entries.push('"');
        phase_entries.push_str(name);
        phase_entries.push_str("\":");
        phase_entries.push_str(&count.to_string());
        for _ in 0..count {
            payload.extend_from_slice(&maneuver_frame(roll, pitch, pedal, collective));
        }
        phase_frame_count += count;
    }

    let frame_count = SPOOL_FRAMES + phase_frame_count;
    let synthesized_json = format!(
        "{{\"source\":\"hover recording frames 1-{SPOOL_FRAMES} verbatim\",\"phases\":{{{phase_entries}}}}}"
    );
    Ok(ManeuverSynthesis {
        data: payload,
        frame_count,
        synthesized_json,
    })
}

pub fn rec_events_json(data: &[u8]) -> Result<String, String> {
    let rec = OracleRec::parse(data).map_err(|e| e.to_string())?;
    let mut out = String::from("[");
    let mut first = true;

    let mut previous_camera = None;
    let mut trigger_active = false;
    let mut trigger_start = 0usize;
    let mut previous_fire_quanta = 0u32;
    let mut previous_scan_quanta = 0u32;

    for (index, frame) in rec.frames.iter().enumerate() {
        let control = frame.control;
        if let Some(previous) = previous_camera {
            if frame.camera != previous {
                push_event(
                    &mut out,
                    &mut first,
                    index,
                    "camera-change",
                    &[
                        ("from_mode", u32::from(previous)),
                        ("to_mode", u32::from(frame.camera)),
                    ],
                );
            }
        }
        previous_camera = Some(frame.camera);

        let trigger = control.trigger_held();
        if trigger && !trigger_active {
            trigger_active = true;
            trigger_start = index;
        } else if trigger_active && !trigger {
            push_event(
                &mut out,
                &mut first,
                index - 1,
                "trigger-release",
                &[
                    ("start_frame_index", trigger_start as u32),
                    ("duration_frames", (index - trigger_start) as u32),
                    ("weapon_class", control.weapon_class() as u32),
                ],
            );
            trigger_active = false;
        }

        let fire_quanta = control.fire_quanta();
        if fire_quanta != previous_fire_quanta {
            push_event(
                &mut out,
                &mut first,
                index,
                "fire-quanta",
                &[("value", fire_quanta), ("previous", previous_fire_quanta)],
            );
            previous_fire_quanta = fire_quanta;
        }

        let scan_quanta = control.target_scan_quanta();
        if scan_quanta != previous_scan_quanta {
            push_event(
                &mut out,
                &mut first,
                index,
                "target-scan-quanta",
                &[("value", scan_quanta), ("previous", previous_scan_quanta)],
            );
            previous_scan_quanta = scan_quanta;
        }

        if control.gear_pulse() {
            push_event(&mut out, &mut first, index, "gear-pulse", &[]);
        }
        if control.rotor_pulse() {
            push_event(&mut out, &mut first, index, "rotor-pulse", &[]);
        }
        if control.stores_pulse() {
            push_event(&mut out, &mut first, index, "stores-pulse", &[]);
        }

        if let Some(command) = control.special_command() {
            push_event(
                &mut out,
                &mut first,
                index,
                "special-command",
                &[
                    ("tag", u32::from(command.tag)),
                    ("parameter", command.parameter),
                ],
            );
        }
    }

    if trigger_active {
        let frame_count = rec.frames.len();
        push_event(
            &mut out,
            &mut first,
            frame_count - 1,
            "trigger-held-at-end",
            &[
                ("start_frame_index", trigger_start as u32),
                ("duration_frames", (frame_count - trigger_start) as u32),
            ],
        );
    }

    out.push(']');
    Ok(out)
}

fn push_event(
    out: &mut String,
    first: &mut bool,
    frame_index: usize,
    kind: &str,
    fields: &[(&str, u32)],
) {
    if !*first {
        out.push(',');
    }
    *first = false;
    out.push_str("{\"frame_index\":");
    out.push_str(&frame_index.to_string());
    out.push_str(",\"recording_frame\":");
    out.push_str(&(frame_index + 1).to_string());
    out.push_str(",\"kind\":");
    push_string(out, kind);
    for (name, value) in fields {
        out.push_str(",\"");
        out.push_str(name);
        out.push_str("\":");
        out.push_str(&value.to_string());
    }
    out.push('}');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rec_info_reports_frames_commands_camera_and_duration() {
        let mut data = b"C3rmc1m1".to_vec();
        data.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0, 0]);
        data.extend_from_slice(&[1, 0, 0, 0, 0, 1, 0, 0, 2]);
        data.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0, 2]);
        assert_eq!(
            rec_info_json(&data).unwrap(),
            "{\"mission_token\":\"63316d31\",\"mission_stem\":\"C1M1\",\"frame_count\":3,\"valid_capacity\":8280,\"duration_ticks\":36,\"command_frame_count\":1,\"camera_transition_count\":1}"
        );
    }

    #[test]
    fn rec_events_reports_sparse_control_anchors() {
        let mut data = b"C3rmc1m1".to_vec();
        data.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0, 0]);
        data.extend_from_slice(&[0, 0, 0, 0x80, 0x21, 0, 0x87, 3, 2]);
        data.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 3, 2]);
        data.extend_from_slice(&[0x78, 0x56, 0x34, 0x12, 0, 0x19, 0, 0, 2]);
        assert_eq!(
            rec_events_json(&data).unwrap(),
            "[{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"camera-change\",\"from_mode\":0,\"to_mode\":2},{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"fire-quanta\",\"value\":1,\"previous\":0},{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"target-scan-quanta\",\"value\":2,\"previous\":0},{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"gear-pulse\"},{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"rotor-pulse\"},{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"stores-pulse\"},{\"frame_index\":1,\"recording_frame\":2,\"kind\":\"trigger-release\",\"start_frame_index\":1,\"duration_frames\":1,\"weapon_class\":3},{\"frame_index\":2,\"recording_frame\":3,\"kind\":\"fire-quanta\",\"value\":0,\"previous\":1},{\"frame_index\":2,\"recording_frame\":3,\"kind\":\"target-scan-quanta\",\"value\":0,\"previous\":2},{\"frame_index\":3,\"recording_frame\":4,\"kind\":\"special-command\",\"tag\":12,\"parameter\":305419896}]"
        );
    }

    #[test]
    fn rec_events_reports_trigger_held_at_end() {
        let mut data = b"C3rmc1m1".to_vec();
        data.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0x80, 2, 0]);
        assert_eq!(
            rec_events_json(&data).unwrap(),
            "[{\"frame_index\":0,\"recording_frame\":1,\"kind\":\"trigger-held-at-end\",\"start_frame_index\":0,\"duration_frames\":1}]"
        );
    }

    #[test]
    fn rec_artifact_info_reports_container_frames_and_final_state() {
        let mut data = b"C3rmc1m1".to_vec();
        data.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0, 0]);
        let artifact = RecArtifact {
            data,
            final_state: Some(cg_harness::rec_artifact::FinalOracleState {
                x: -1,
                z: 2,
                altitude: 3,
                vx: 4,
                vz: -5,
                vy: 6,
                yaw: 7,
                pitch: 8,
                roll: 9,
                rotor: 10,
                collective_accum: 11,
                gear_channel: 12,
                stores_channel: 13,
            }),
        };
        let json = rec_artifact_info_json(&artifact, "json-zlib-base64").unwrap();
        assert!(json.contains("\"container\":\"json-zlib-base64\""));
        assert!(json.contains("\"frame_count\":1"));
        assert!(json.contains("\"decoded_len\":17"));
        assert!(json.contains("\"x\":-1"));
        assert!(json.contains("\"stores_channel\":13"));
    }

    #[test]
    fn synthesize_maneuver_recording_preserves_spool_and_appends_scripted_phases() {
        let mut data = b"C3rmc1m1".to_vec();
        for _ in 0..670 {
            data.extend_from_slice(&[0, 0, 0, 0xff, 0, 0, 0x60, 0x88, 0]);
        }
        let synthesis = synthesize_maneuver_recording(&data).unwrap();
        assert_eq!(synthesis.frame_count, 1200);
        assert_eq!(synthesis.data.len(), 8 + 1200 * 9);
        assert_eq!(synthesis.data[..8 + 670 * 9], data[..]);
        let first_scripted = 8 + 670 * 9;
        assert_eq!(
            &synthesis.data[first_scripted..first_scripted + 9],
            &[0, 0, 0, 0x7f, 0, 0, 0x60, 0x88, 0]
        );
        let first_pitch_forward = first_scripted + 30 * 9;
        assert_eq!(synthesis.data[first_pitch_forward + 1], 0x20);
        assert!(synthesis.synthesized_json.contains("\"pitch-forward\":50"));
        assert!(synthesize_maneuver_recording(&data[..data.len() - 9]).is_err());
    }

    #[test]
    fn rec_slice_prefix_uses_canonical_frame_layout() {
        let mut data = b"C3rmc1m1".to_vec();
        data.extend_from_slice(&[1; 9]);
        data.extend_from_slice(&[2; 9]);
        assert_eq!(rec_slice_prefix(&data, 0).unwrap(), b"C3rmc1m1");
        assert_eq!(rec_slice_prefix(&data, 1).unwrap().len(), 17);
        assert!(rec_slice_prefix(&data, 3).is_err());
    }
}
