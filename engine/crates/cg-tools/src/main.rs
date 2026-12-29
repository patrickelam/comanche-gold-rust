mod aircraft_dashboard;
mod capture_compress;
mod fb;
mod fnt;
mod image;
mod input;
mod json;
mod pff;
mod pos;
mod rec;
mod replay;
mod save;
mod scenario;
mod three_do;

use cg_core::OracleRec;
use cg_harness::aircraft_report::{aircraft_summary_jsonl, compare_aircraft_jsonl};
use cg_harness::oracle_bridge::compare_oracle_capture_to_rust;
use cg_harness::rec_artifact::{
    encode_recording_artifact, read_recording_artifact, RecArtifact, RecordingArtifactOptions,
};
use cg_harness::replay_compare::compare_replay_checkpoints_jsonl;
use cg_harness::rng::derive_replay_rng_from_jsonl;
use cg_harness::rng_ledger_compare::compare_rng_ledgers_jsonl;
use cg_harness::rng_stream::compare_rng_streams_jsonl;
use input::{read_source, BytesSource};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage:
  cg-tools aircraft dashboard <output.svg>
  cg-tools pff info <archive>
  cg-tools pff check <archive>
  cg-tools pff list <archive> [filter]
  cg-tools pff cat <archive> <entry>
  cg-tools pff extract <archive> <entry> <output>
  cg-tools pcx info <file>
  cg-tools pcx info --pff <archive> <entry>
  cg-tools pcx histogram <file>
  cg-tools pcx histogram --pff <archive> <entry>
  cg-tools pcx export-png <file> <output>
  cg-tools fnt info <file>
  cg-tools fnt info --pff <archive> <entry>
  cg-tools fnt glyph <file> <code>
  cg-tools fnt glyph --pff <archive> <entry> <code>
  cg-tools fnt export <file>
  cg-tools fnt export --pff <archive> <entry>
  cg-tools pos inspect <file>
  cg-tools pos inspect --pff <archive> <entry>
  cg-tools pos export <file>
  cg-tools pos export --pff <archive> <entry>
  cg-tools pos census <file>
  cg-tools pos census --pff <archive> <entry>
  cg-tools pos segments <file>
  cg-tools pos segments --pff <archive> <entry>
  cg-tools save inspect <C3.NAM>
  cg-tools save mark-mission <C3.NAM> <cXmY> <backup> [pilot]
  cg-tools save mark-operation <C3.NAM> <row> <backup> [pilot]
  cg-tools 3do inspect <file>
  cg-tools 3do inspect --pff <archive> <entry>
  cg-tools 3do export <file>
  cg-tools 3do export --pff <archive> <entry>
  cg-tools 3do pilot-view <file> <output.png> [--eye x,y,z] [--faces a,b,c] [--all-edges] [--textured] [--width N] [--height N] [--fov-deg N]
  cg-tools 3do pilot-view --pff <archive> <entry> <output.png> [--eye x,y,z] [--faces a,b,c] [--all-edges] [--textured] [--width N] [--height N] [--fov-deg N]
  cg-tools rec info <file>
  cg-tools rec events <file>
  cg-tools rec artifact-info <file>
  cg-tools rec cat <file> [frames]
  cg-tools rec normalize <input> <output>
  cg-tools rec slice <input> <frames> <output>
  cg-tools rec pack <input> <output> [--sha256 <hex>] [--final-state-json <json>] [--synthesized-json <json>]
  cg-tools rec synthesize-maneuver <input> <output>
  cg-tools replay derive-rng <oracle-trace.jsonl>
  cg-tools replay compare-checkpoints <oracle.jsonl> <rust.jsonl> [--limit N] [--frames A,B] [--rust-tick-offset N]
  cg-tools replay aircraft-report <trace.jsonl> [--oracle oracle.jsonl] [--start N] [--stop N] [--stride N]
  cg-tools replay rng-report <oracle.jsonl> <rust.jsonl> --seed N [--rust-seed-back N] [--limit N] [--rows N]
  cg-tools replay compare-rng-ledger <oracle-draws.jsonl> <rust-events.jsonl> [--max-tick N] [--min-tick N]
  cg-tools fb compare <left-capture> <right-capture> [--frame N] [--json OUT]
  cg-tools fb capture-to-png <capture.json> <out.png>
  cg-tools fb palette-probe <capture.json> <r,g,b>... [--count N]
  cg-tools fb palette-histogram <capture.json> --region x0,x1,y0,y1 [--count N]
  cg-tools fb contact-measure <capture.json> --region x0,x1,y0,y1 [--json OUT]
  cg-tools image ppm-to-png <in.ppm> <out.png>
  cg-tools image crop-png <in> <out> <x> <y> <w> <h> [scale]
  cg-tools image composite-green-cutout <base> <overlay> <out> [--hole x,y,w,h]...
  cg-tools image hstack <out> <input>...
  cg-tools scenario compare --profile <state|audio|objects|render> <left> <right>
  cg-tools capture compress <capture-dir> <output-dir>
  cg-tools capture compare-rust <capture-dir> <rust-semantic.jsonl> <crosswalk.json> [--json OUT] [--max-ticks N]";

#[derive(Debug)]
enum CliError {
    Usage,
    Runtime(String),
}

impl CliError {
    fn runtime(message: String) -> Self {
        Self::Runtime(message)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage) => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(CliError::Runtime(message)) => {
            eprintln!("cg-tools: {message}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &[String]) -> Result<(), CliError> {
    if args.is_empty() {
        return Err(CliError::Usage);
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    if argv.len() >= 2 && argv[0] == "aircraft" && argv[1] == "dashboard" {
        return emit(aircraft_dashboard::aircraft_dashboard_command(&argv[2..]));
    }
    if argv.len() >= 3 && argv[0] == "replay" && argv[1] == "compare-checkpoints" {
        return emit_cli(compare_replay_checkpoints(&argv[2..]));
    }
    if argv.len() >= 3 && argv[0] == "replay" && argv[1] == "aircraft-report" {
        return emit_cli(aircraft_report(&argv[2..]));
    }
    if argv.len() >= 3 && argv[0] == "replay" && argv[1] == "rng-report" {
        return emit_cli(rng_report(&argv[2..]));
    }
    if argv.len() >= 3 && argv[0] == "replay" && argv[1] == "compare-rng-ledger" {
        return emit_cli(compare_rng_ledger(&argv[2..]));
    }
    if argv.len() >= 3 && argv[0] == "fb" && argv[1] == "compare" {
        return emit(fb::compare_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "fb" && argv[1] == "contact-measure" {
        return emit(fb::contact_measure_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "fb" && argv[1] == "palette-probe" {
        return emit(fb::palette_probe_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "fb" && argv[1] == "palette-histogram" {
        return emit(fb::palette_histogram_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "image" && argv[1] == "crop-png" {
        return emit(fb::crop_png_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "image" && argv[1] == "composite-green-cutout" {
        return emit(fb::composite_green_cutout_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "image" && argv[1] == "hstack" {
        return emit(fb::hstack_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "scenario" && argv[1] == "compare" {
        return emit(scenario::scenario_compare_command(&argv[2..]));
    }
    if argv.len() >= 2 && argv[0] == "capture" && argv[1] == "compress" {
        return emit(capture_compress::compress_capture_command(&argv[2..]));
    }
    if argv.len() >= 4 && argv[0] == "capture" && argv[1] == "compare-rust" {
        return capture_compare_rust_command(&argv[2..]);
    }
    if argv.len() >= 3 && argv[0] == "3do" && argv[1] == "pilot-view" {
        return emit_cli(three_do_pilot_view_command(&argv[2..]));
    }
    match argv.as_slice() {
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["pff", "info", archive] => emit(pff::pff_info_json(archive)),
        ["mission", "info", archive, stem] => emit(pff::mission_info_json(archive, stem)),
        ["pff", "check", archive] => emit(pff::pff_check_json(archive)),
        ["pff", "list", archive] => emit(pff::pff_list_json(archive, None)),
        ["pff", "list", archive, filter] => emit(pff::pff_list_json(archive, Some(filter))),
        ["pff", "cat", archive, entry] => pff::write_entry_bytes(archive, entry),
        ["pff", "extract", archive, entry, output] => {
            emit(pff::extract_entry_json(archive, entry, output))
        }
        ["pcx", "info", file] => emit(image::pcx_info_json(&read_source(BytesSource::File(file))?)),
        ["pcx", "info", "--pff", archive, entry] => {
            emit(image::pcx_info_json(&read_source(BytesSource::PffEntry {
                archive,
                entry,
            })?))
        }
        ["pcx", "histogram", file] => emit(image::pcx_histogram_json(&read_source(
            BytesSource::File(file),
        )?)),
        ["pcx", "histogram", "--pff", archive, entry] => emit(image::pcx_histogram_json(
            &read_source(BytesSource::PffEntry { archive, entry })?,
        )),
        ["pcx", "export-png", input, output] => {
            let data = read_source(BytesSource::File(input))?;
            let (container, width, height, png) =
                image::pcx_png_bytes(&data).map_err(CliError::runtime)?;
            fs::write(output, &png).map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
            emit_line(
                serde_json::json!({
                    "input": input,
                    "output": output,
                    "container": container,
                    "width": width,
                    "height": height,
                    "png_len": png.len(),
                })
                .to_string(),
            )
        }
        ["fnt", "info", file] => emit(fnt::fnt_info_json(&read_source(BytesSource::File(file))?)),
        ["fnt", "info", "--pff", archive, entry] => {
            emit(fnt::fnt_info_json(&read_source(BytesSource::PffEntry {
                archive,
                entry,
            })?))
        }
        ["fnt", "glyph", file, code] => emit(fnt::fnt_glyph_json(
            &read_source(BytesSource::File(file))?,
            code,
        )),
        ["fnt", "glyph", "--pff", archive, entry, code] => emit(fnt::fnt_glyph_json(
            &read_source(BytesSource::PffEntry { archive, entry })?,
            code,
        )),
        ["fnt", "export", file] => {
            emit(fnt::fnt_export_json(&read_source(BytesSource::File(file))?))
        }
        ["fnt", "export", "--pff", archive, entry] => {
            emit(fnt::fnt_export_json(&read_source(BytesSource::PffEntry {
                archive,
                entry,
            })?))
        }
        ["pos", "inspect", file] => emit(pos::pos_inspect_json(&read_source(BytesSource::File(
            file,
        ))?)),
        ["pos", "inspect", "--pff", archive, entry] => emit(pos::pos_inspect_json(&read_source(
            BytesSource::PffEntry { archive, entry },
        )?)),
        ["pos", "export", file] => {
            emit(pos::pos_export_json(&read_source(BytesSource::File(file))?))
        }
        ["pos", "export", "--pff", archive, entry] => {
            emit(pos::pos_export_json(&read_source(BytesSource::PffEntry {
                archive,
                entry,
            })?))
        }
        ["pos", "census", file] => emit(pos::pos_census_json(
            &read_source(BytesSource::File(file))?,
            None,
            None,
        )),
        ["pos", "census", "--pff", archive, entry] => {
            emit(pos::pos_census_pff_json(archive, entry))
        }
        ["pos", "segments", file] => emit(pos::pos_segments_json(&read_source(
            BytesSource::File(file),
        )?)),
        ["pos", "segments", "--pff", archive, entry] => emit(pos::pos_segments_json(&read_source(
            BytesSource::PffEntry { archive, entry },
        )?)),
        ["save", "inspect", file] => emit(save::save_inspect_json(file)),
        ["save", "mark-mission", file, mission, backup] => {
            emit(save::save_mark_mission_json(file, mission, backup, None))
        }
        ["save", "mark-mission", file, mission, backup, pilot] => emit(
            save::save_mark_mission_json(file, mission, backup, Some(pilot)),
        ),
        ["save", "mark-operation", file, row, backup] => {
            emit(save::save_mark_operation_json(file, row, backup, None))
        }
        ["save", "mark-operation", file, row, backup, pilot] => emit(
            save::save_mark_operation_json(file, row, backup, Some(pilot)),
        ),
        ["3do", "inspect", file] => emit(three_do::three_do_inspect_json(&read_source(
            BytesSource::File(file),
        )?)),
        ["3do", "inspect", "--pff", archive, entry] => emit(three_do::three_do_inspect_json(
            &read_source(BytesSource::PffEntry { archive, entry })?,
        )),
        ["3do", "export", file] => emit(three_do::three_do_export_json(&read_source(
            BytesSource::File(file),
        )?)),
        ["3do", "export", "--pff", archive, entry] => emit(three_do::three_do_export_json(
            &read_source(BytesSource::PffEntry { archive, entry })?,
        )),
        ["rec", "info", file] => {
            let (artifact, _container) = read_rec_artifact(file)?;
            emit(rec::rec_info_json(&artifact.data))
        }
        ["rec", "events", file] => {
            let (artifact, _container) = read_rec_artifact(file)?;
            emit(rec::rec_events_json(&artifact.data))
        }
        ["rec", "artifact-info", file] => {
            let (artifact, container) = read_rec_artifact(file)?;
            emit(rec::rec_artifact_info_json(&artifact, container))
        }
        ["rec", "cat", file] => write_rec_bytes(file, None),
        ["rec", "cat", file, frames] => write_rec_bytes(file, Some(frames)),
        ["rec", "normalize", input, output] => emit_cli(normalize_recording(input, output)),
        ["rec", "slice", input, frames, output] => emit_cli(slice_recording(input, frames, output)),
        ["rec", "pack", input, output, rest @ ..] => emit_cli(pack_recording(input, output, rest)),
        ["rec", "synthesize-maneuver", input, output] => {
            emit_cli(synthesize_maneuver(input, output))
        }
        ["replay", "derive-rng", oracle_trace] => emit_cli(derive_replay_rng(oracle_trace)),
        ["fb", "capture-to-png", input, output] => emit(fb::capture_to_png_command(input, output)),
        ["image", "ppm-to-png", input, output] => emit(fb::ppm_to_png_command(input, output)),
        _ => Err(CliError::Usage),
    }
}

fn parse_pilot_eye(value: &str) -> Result<[f32; 3], CliError> {
    let parts: Vec<&str> = value.split(',').collect();
    if parts.len() != 3 {
        return Err(CliError::runtime(format!(
            "--eye must be x,y,z in model-space feet: {value}"
        )));
    }
    let mut eye = [0.0f32; 3];
    for (slot, part) in eye.iter_mut().zip(parts) {
        *slot = part
            .parse::<f32>()
            .map_err(|_| CliError::runtime(format!("invalid --eye coordinate: {part}")))?;
    }
    Ok(eye)
}

fn parse_face_filter(value: &str) -> Result<BTreeSet<usize>, CliError> {
    let mut faces = BTreeSet::new();
    for part in value.split(',') {
        faces.insert(
            part.parse::<usize>()
                .map_err(|_| CliError::runtime(format!("invalid --faces index: {part}")))?,
        );
    }
    Ok(faces)
}

fn three_do_pilot_view_command(args: &[&str]) -> Result<String, CliError> {
    let (data, output, option_start, pff_archive) = if args.first() == Some(&"--pff") {
        if args.len() < 4 {
            return Err(CliError::runtime(
                "usage: cg-tools 3do pilot-view --pff <archive> <entry> <output.png> [--eye x,y,z] [--faces a,b,c] [--width N] [--height N] [--fov-deg N]".to_string(),
            ));
        }
        (
            read_source(BytesSource::PffEntry {
                archive: args[1],
                entry: args[2],
            })?,
            args[3],
            4,
            Some(args[1]),
        )
    } else {
        if args.len() < 2 {
            return Err(CliError::runtime(
                "usage: cg-tools 3do pilot-view <file> <output.png> [--eye x,y,z] [--faces a,b,c] [--width N] [--height N] [--fov-deg N]".to_string(),
            ));
        }
        (
            read_source(BytesSource::File(args[0]))?,
            args[1],
            2,
            None,
        )
    };
    let mut options = three_do::PilotViewOptions::default();
    let mut textured = false;
    let mut index = option_start;
    while index < args.len() {
        if args[index] == "--all-edges" {
            options.all_edges = true;
            index += 1;
            continue;
        }
        if args[index] == "--textured" {
            textured = true;
            index += 1;
            continue;
        }
        let value = args.get(index + 1).ok_or_else(|| {
            CliError::runtime(format!("missing value for {}", args[index]))
        })?;
        match args[index] {
            "--eye" => options.eye = parse_pilot_eye(value)?,
            "--faces" => options.faces = Some(parse_face_filter(value)?),
            "--width" => {
                options.width = value
                    .parse::<usize>()
                    .map_err(|_| CliError::runtime(format!("invalid --width: {value}")))?
            }
            "--height" => {
                options.height = value
                    .parse::<usize>()
                    .map_err(|_| CliError::runtime(format!("invalid --height: {value}")))?
            }
            "--fov-deg" => {
                options.horizontal_fov_degrees = value
                    .parse::<f32>()
                    .map_err(|_| CliError::runtime(format!("invalid --fov-deg: {value}")))?
            }
            unknown => return Err(CliError::runtime(format!("unknown pilot-view option: {unknown}"))),
        }
        index += 2;
    }
    if textured {
        let archive_path = pff_archive.ok_or_else(|| {
            CliError::runtime("--textured currently requires the --pff input form".to_string())
        })?;
        let mut archive = pff::open_pff(archive_path).map_err(CliError::runtime)?;
        let rendered = three_do::render_pilot_textured_view(&data, &options, |texture| {
            archive.extract(texture).ok().flatten()
        })
        .map_err(CliError::runtime)?;
        fs::write(output, &rendered.png)
            .map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
        return Ok(serde_json::json!({
            "output": output,
            "width": rendered.width,
            "height": rendered.height,
            "eye": options.eye,
            "horizontal_fov_degrees": options.horizontal_fov_degrees,
            "textured": true,
            "triangles_included": rendered.triangles_included,
            "textures_resolved": rendered.textures_resolved,
            "textures_missing": rendered.textures_missing,
        })
        .to_string());
    }
    let rendered = three_do::pilot_view_png(&data, &options).map_err(CliError::runtime)?;
    fs::write(output, &rendered.png)
        .map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
    Ok(serde_json::json!({
        "output": output,
        "width": rendered.width,
        "height": rendered.height,
        "eye": options.eye,
        "horizontal_fov_degrees": options.horizontal_fov_degrees,
        "all_edges": options.all_edges,
        "triangles_included": rendered.triangles_included,
        "edges_drawn": rendered.edges_drawn,
    })
    .to_string())
}

fn read_rec_artifact(path: &str) -> Result<(RecArtifact, &'static str), CliError> {
    let input_bytes = fs::read(path).map_err(|e| CliError::runtime(format!("{path}: {e}")))?;
    let container = if input_bytes.starts_with(b"C3rm") {
        "raw-c3rm"
    } else {
        "json-zlib-base64"
    };
    let artifact = read_recording_artifact(Path::new(path)).map_err(CliError::runtime)?;
    Ok((artifact, container))
}

fn write_rec_bytes(path: &str, frames: Option<&str>) -> Result<(), CliError> {
    let (artifact, _container) = read_rec_artifact(path)?;
    let bytes = if let Some(frames) = frames {
        let frame_count = frames
            .parse::<usize>()
            .map_err(|_| CliError::runtime(format!("invalid frame count: {frames}")))?;
        rec::rec_slice_prefix(&artifact.data, frame_count).map_err(CliError::runtime)?
    } else {
        OracleRec::parse(&artifact.data).map_err(|e| CliError::runtime(format!("{path}: {e}")))?;
        artifact.data
    };
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(&bytes)
        .and_then(|()| stdout.flush())
        .map_err(|e| CliError::runtime(format!("stdout: {e}")))
}

fn normalize_recording(input: &str, output: &str) -> Result<String, CliError> {
    let (artifact, container) = read_rec_artifact(input)?;
    let parsed =
        OracleRec::parse(&artifact.data).map_err(|e| CliError::runtime(format!("{input}: {e}")))?;
    fs::write(output, &artifact.data).map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
    Ok(rec::rec_write_result_json(
        input,
        output,
        container,
        parsed.frames.len(),
        artifact.data.len(),
    ))
}

fn slice_recording(input: &str, frames: &str, output: &str) -> Result<String, CliError> {
    let frame_count = frames
        .parse::<usize>()
        .map_err(|_| CliError::runtime(format!("invalid frame count: {frames}")))?;
    let (artifact, container) = read_rec_artifact(input)?;
    let sliced = rec::rec_slice_prefix(&artifact.data, frame_count).map_err(CliError::runtime)?;
    fs::write(output, &sliced).map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
    Ok(rec::rec_write_result_json(
        input,
        output,
        container,
        frame_count,
        sliced.len(),
    ))
}

fn pack_recording(input: &str, output: &str, args: &[&str]) -> Result<String, CliError> {
    let mut sha256 = None;
    let mut final_state_json = None;
    let mut synthesized_json = None;
    let mut index = 0usize;
    while index < args.len() {
        if index + 1 >= args.len() {
            return Err(CliError::Usage);
        }
        let value = args[index + 1];
        match args[index] {
            "--sha256" => sha256 = Some(value),
            "--final-state-json" => final_state_json = Some(value),
            "--synthesized-json" => synthesized_json = Some(value),
            _ => return Err(CliError::Usage),
        }
        index += 2;
    }

    let (artifact, container) = read_rec_artifact(input)?;
    let parsed =
        OracleRec::parse(&artifact.data).map_err(|e| CliError::runtime(format!("{input}: {e}")))?;
    let artifact_json = encode_recording_artifact(
        &artifact.data,
        RecordingArtifactOptions {
            sha256,
            final_state_json,
            synthesized_json,
        },
    )
    .map_err(CliError::runtime)?;
    fs::write(output, &artifact_json).map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
    Ok(rec::rec_write_result_json(
        input,
        output,
        container,
        parsed.frames.len(),
        artifact_json.len(),
    ))
}

fn synthesize_maneuver(input: &str, output: &str) -> Result<String, CliError> {
    let (artifact, container) = read_rec_artifact(input)?;
    let synthesis =
        rec::synthesize_maneuver_recording(&artifact.data).map_err(CliError::runtime)?;
    let sha256 = json::hex_bytes(&Sha256::digest(&synthesis.data));
    let artifact_json = encode_recording_artifact(
        &synthesis.data,
        RecordingArtifactOptions {
            sha256: Some(&sha256),
            final_state_json: None,
            synthesized_json: Some(&synthesis.synthesized_json),
        },
    )
    .map_err(CliError::runtime)?;
    fs::write(output, &artifact_json).map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
    Ok(rec::rec_write_result_json(
        input,
        output,
        container,
        synthesis.frame_count,
        artifact_json.len(),
    ))
}

fn parse_u32_auto(value: &str) -> Result<u32, CliError> {
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16)
            .map_err(|_| CliError::runtime(format!("invalid hexadecimal integer: {value}")))
    } else {
        value
            .parse()
            .map_err(|_| CliError::runtime(format!("invalid integer: {value}")))
    }
}

fn rng_report(args: &[&str]) -> Result<String, CliError> {
    if args.len() < 2 {
        return Err(CliError::Usage);
    }
    let oracle_path = args[0];
    let rust_path = args[1];
    let mut seed = None;
    let mut rust_seed_back = 0usize;
    let mut limit = 100_000usize;
    let mut rows = 40usize;
    let mut index = 2usize;
    while index < args.len() {
        let value = args.get(index + 1).ok_or(CliError::Usage)?;
        match args[index] {
            "--seed" => seed = Some(parse_u32_auto(value)?),
            "--rust-seed-back" => {
                rust_seed_back = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --rust-seed-back: {value}")))?;
            }
            "--limit" => {
                limit = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --limit: {value}")))?;
            }
            "--rows" => {
                rows = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --rows: {value}")))?;
            }
            unknown => {
                return Err(CliError::runtime(format!(
                    "unknown rng-report argument: {unknown}"
                )))
            }
        }
        index += 2;
    }
    let seed = seed.ok_or_else(|| CliError::runtime("missing required --seed".to_string()))?;
    let oracle_text = fs::read_to_string(oracle_path)
        .map_err(|err| CliError::runtime(format!("{oracle_path}: {err}")))?;
    let rust_text = fs::read_to_string(rust_path)
        .map_err(|err| CliError::runtime(format!("{rust_path}: {err}")))?;
    compare_rng_streams_jsonl(&oracle_text, &rust_text, seed, rust_seed_back, limit, rows)
        .map_err(CliError::runtime)
}

fn compare_rng_ledger(args: &[&str]) -> Result<String, CliError> {
    if args.len() < 2 {
        return Err(CliError::Usage);
    }
    let oracle_path = args[0];
    let rust_path = args[1];
    let mut max_tick = None;
    let mut min_tick = None;
    let mut index = 2usize;
    while index < args.len() {
        let value = args.get(index + 1).ok_or(CliError::Usage)?;
        match args[index] {
            "--max-tick" => {
                max_tick = Some(
                    value
                        .parse()
                        .map_err(|_| CliError::runtime(format!("invalid --max-tick: {value}")))?,
                );
            }
            "--min-tick" => {
                min_tick = Some(
                    value
                        .parse()
                        .map_err(|_| CliError::runtime(format!("invalid --min-tick: {value}")))?,
                );
            }
            unknown => {
                return Err(CliError::runtime(format!(
                    "unknown compare-rng-ledger argument: {unknown}"
                )))
            }
        }
        index += 2;
    }
    let oracle_text = fs::read_to_string(oracle_path)
        .map_err(|err| CliError::runtime(format!("{oracle_path}: {err}")))?;
    let rust_text = fs::read_to_string(rust_path)
        .map_err(|err| CliError::runtime(format!("{rust_path}: {err}")))?;
    compare_rng_ledgers_jsonl(&oracle_text, &rust_text, max_tick, min_tick)
        .map_err(CliError::runtime)
}

fn aircraft_report(args: &[&str]) -> Result<String, CliError> {
    if args.is_empty() {
        return Err(CliError::Usage);
    }
    let trace_path = args[0];
    let mut oracle_path = None;
    let mut start = 0i64;
    let mut stop = 360i64;
    let mut stride = 12i64;
    let mut index = 1usize;
    while index < args.len() {
        let value = args.get(index + 1).ok_or(CliError::Usage)?;
        match args[index] {
            "--oracle" => oracle_path = Some((*value).to_string()),
            "--start" => {
                start = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --start: {value}")))?;
            }
            "--stop" => {
                stop = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --stop: {value}")))?;
            }
            "--stride" => {
                stride = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --stride: {value}")))?;
            }
            unknown => {
                return Err(CliError::runtime(format!(
                    "unknown aircraft-report argument: {unknown}"
                )))
            }
        }
        index += 2;
    }
    let trace_text = fs::read_to_string(trace_path)
        .map_err(|err| CliError::runtime(format!("{trace_path}: {err}")))?;
    if let Some(oracle_path) = oracle_path {
        let oracle_text = fs::read_to_string(&oracle_path)
            .map_err(|err| CliError::runtime(format!("{oracle_path}: {err}")))?;
        compare_aircraft_jsonl(&trace_text, &oracle_text, start, stop, stride)
            .map_err(CliError::runtime)
    } else {
        aircraft_summary_jsonl(&trace_text, start, stop, stride).map_err(CliError::runtime)
    }
}

fn compare_replay_checkpoints(args: &[&str]) -> Result<String, CliError> {
    if args.len() < 2 {
        return Err(CliError::Usage);
    }
    let oracle_path = args[0];
    let rust_path = args[1];
    let mut sample_limit = 8usize;
    let mut detail_ticks = Vec::new();
    let mut rust_tick_offset = 0i64;
    let mut index = 2usize;
    while index < args.len() {
        let value = args.get(index + 1).ok_or(CliError::Usage)?;
        match args[index] {
            "--limit" => {
                sample_limit = value
                    .parse()
                    .map_err(|_| CliError::runtime(format!("invalid --limit: {value}")))?;
            }
            "--rust-tick-offset" => {
                rust_tick_offset = value.parse().map_err(|_| {
                    CliError::runtime(format!("invalid --rust-tick-offset: {value}"))
                })?;
            }
            "--frames" => {
                for part in value.split(',') {
                    if part.trim().is_empty() {
                        continue;
                    }
                    detail_ticks.push(
                        part.trim().parse().map_err(|_| {
                            CliError::runtime(format!("invalid detail tick: {part}"))
                        })?,
                    );
                }
            }
            unknown => {
                return Err(CliError::runtime(format!(
                    "unknown compare-checkpoints argument: {unknown}"
                )))
            }
        }
        index += 2;
    }
    let oracle_text = fs::read_to_string(oracle_path)
        .map_err(|e| CliError::runtime(format!("{oracle_path}: {e}")))?;
    let rust_text = fs::read_to_string(rust_path)
        .map_err(|e| CliError::runtime(format!("{rust_path}: {e}")))?;
    let report = compare_replay_checkpoints_jsonl(
        &oracle_text,
        &rust_text,
        sample_limit,
        &detail_ticks,
        rust_tick_offset,
    )
    .map_err(CliError::runtime)?;
    Ok(replay::checkpoint_comparison_json(&report))
}

fn capture_compare_rust_command(args: &[&str]) -> Result<(), CliError> {
    if args.len() != 3 && args.len() != 5 && args.len() != 7 {
        return Err(CliError::Usage);
    }
    let mut output = None;
    let mut max_ticks = None;
    let mut cursor = 3;
    while cursor < args.len() {
        match args[cursor] {
            "--json" => {
                output = Some(*args.get(cursor + 1).ok_or(CliError::Usage)?);
                cursor += 2;
            }
            "--max-ticks" => {
                let value = args.get(cursor + 1).ok_or(CliError::Usage)?;
                max_ticks = Some(
                    value
                        .parse::<usize>()
                        .map_err(|e| CliError::runtime(format!("--max-ticks: {e}")))?,
                );
                cursor += 2;
            }
            _ => return Err(CliError::Usage),
        }
    }
    let report = compare_oracle_capture_to_rust(
        Path::new(args[0]),
        Path::new(args[1]),
        Path::new(args[2]),
        max_ticks,
    )
    .map_err(CliError::runtime)?;
    let line = report.to_json();
    if let Some(output) = output {
        fs::write(output, format!("{line}\n"))
            .map_err(|e| CliError::runtime(format!("{output}: {e}")))?;
    }
    emit_line(line)
}

fn derive_replay_rng(oracle_trace: &str) -> Result<String, CliError> {
    let text = fs::read_to_string(oracle_trace)
        .map_err(|e| CliError::runtime(format!("{oracle_trace}: {e}")))?;
    let derivation = derive_replay_rng_from_jsonl(&text).map_err(CliError::runtime)?;
    Ok(replay::rng_derivation_json(&derivation))
}

fn emit(result: Result<String, String>) -> Result<(), CliError> {
    emit_line(result.map_err(CliError::runtime)?)
}

fn emit_cli(result: Result<String, CliError>) -> Result<(), CliError> {
    emit_line(result?)
}

fn emit_line(line: String) -> Result<(), CliError> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .map_err(|e| CliError::runtime(format!("stdout: {e}")))
}
