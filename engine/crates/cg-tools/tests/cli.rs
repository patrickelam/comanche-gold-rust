use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_path(label: &str) -> PathBuf {
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "cg-tools-cli-{label}-{}-{sequence}",
        std::process::id()
    ))
}

fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut data = vec![0u8; 20];
    let mut entries = Vec::new();
    let mut offset = 20u32;
    for (name, bytes) in files {
        entries.push((*name, offset, bytes.len() as u32));
        data.extend_from_slice(bytes);
        offset += bytes.len() as u32;
    }
    let table_offset = data.len() as u32;
    for (name, entry_offset, size) in entries {
        let mut raw = [0u8; 32];
        raw[4..8].copy_from_slice(&entry_offset.to_le_bytes());
        raw[8..12].copy_from_slice(&size.to_le_bytes());
        raw[16..16 + name.len()].copy_from_slice(name.as_bytes());
        data.extend_from_slice(&raw);
    }
    data[0..4].copy_from_slice(&20u32.to_le_bytes());
    data[4..8].copy_from_slice(b"PFF2");
    data[8..12].copy_from_slice(&(files.len() as u32).to_le_bytes());
    data[12..16].copy_from_slice(&32u32.to_le_bytes());
    data[16..20].copy_from_slice(&table_offset.to_le_bytes());
    data
}

fn cg_tools() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cg-tools"))
}

fn pos_placement(type_index: u8, x: i32, z: i32) -> [u8; 28] {
    let mut out = [0u8; 28];
    out[0] = type_index;
    out[4..8].copy_from_slice(&x.to_le_bytes());
    out[8..12].copy_from_slice(&z.to_le_bytes());
    out
}

fn pos_fixture() -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&pos_placement(7, 100, 200));
    data.extend_from_slice(&[0xff; 4]);
    data.extend_from_slice(&pos_placement(7, 100, 200));
    data.extend_from_slice(&pos_placement(10, -20, 30));
    data
}

fn fnt_fixture() -> Vec<u8> {
    let mut data = vec![0u8; 8 + 256 * 4];
    data[0..4].copy_from_slice(b"FNT1");
    data[4] = 1;
    data[5] = 7;
    data[6] = 1;
    data[7] = 3;
    let entry_at = 8 + b'1' as usize * 4;
    let offset = (8 + 256 * 4) as u32;
    data[entry_at..entry_at + 4].copy_from_slice(&((offset << 8) | 3).to_le_bytes());
    data.extend_from_slice(&[1, 3, 0b1011_1010, 0]);
    data
}

fn mission_fixture() -> Vec<u8> {
    let lines = vec![
        "green",
        "test_c.pcx",
        "test_d.pcx",
        "test_m.pcx",
        "teramapd.pcx",
        "teramaps.pcx",
        "teramapc.pcx",
        "clouds01.pcx",
        "skygrad1.pcx",
        "SUN.3DO",
        "-",
        "25",
        "600",
        "1250",
        "20",
        "128,105",
        "128,115,110",
        "500",
        "56",
        "0",
        "0",
        "0",
        "0",
        "0",
        "1",
        "1",
        "A",
        "1",
        "0",
        "40",
        "425",
        "19",
        "0",
        "1",
        "<",
        "zero.ai",
        "one.ai",
        "two.ai",
        "three.ai",
        "four.ai",
        "five.ai",
        "six.ai",
        "seven.ai",
    ];
    lines.join("\n").into_bytes()
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let acc = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((acc >> 18) & 63) as usize] as char);
        out.push(TABLE[((acc >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((acc >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(acc & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn compressed_rec_fixture(raw: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(raw).unwrap();
    let compressed = encoder.finish().unwrap();
    format!(
        "{{\"format\":\"comanche-gold-rec-zlib-base64\",\"raw_len\":{},\"zlib_base64\":\"{}\"}}",
        raw.len(),
        base64_encode(&compressed)
    )
    .into_bytes()
}

#[test]
fn malformed_command_prints_usage_and_exits_2() {
    let output = cg_tools().output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage:"));
}

#[test]
fn pff_info_list_and_cat_use_expected_output_channels() {
    let archive = temp_path("archive.pff");
    fs::write(
        &archive,
        build_archive(&[("A.BIN", b"abc"), ("B.PCX", b"xy")]),
    )
    .unwrap();

    let info = cg_tools()
        .args(["pff", "info"])
        .arg(&archive)
        .output()
        .unwrap();
    assert_eq!(info.status.code(), Some(0));
    let info_stdout = String::from_utf8(info.stdout).unwrap();
    assert!(info_stdout.contains("\"entry_count\":2"));
    assert!(info_stdout.contains("\"valid\":true"));
    assert!(info.stderr.is_empty());

    let check = cg_tools()
        .args(["pff", "check"])
        .arg(&archive)
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(0));
    let check_stdout = String::from_utf8(check.stdout).unwrap();
    assert!(check_stdout.contains("\"valid\":true"));
    assert!(check_stdout.contains("\"overlapping_entry_range_count\":0"));
    assert!(check.stderr.is_empty());

    let list = cg_tools()
        .args(["pff", "list"])
        .arg(&archive)
        .arg("pcx")
        .output()
        .unwrap();
    assert_eq!(list.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(list.stdout).unwrap().trim(),
        "[{\"name\":\"B.PCX\",\"data_offset\":23,\"size\":2}]"
    );

    let cat = cg_tools()
        .args(["pff", "cat"])
        .arg(&archive)
        .arg("a.bin")
        .output()
        .unwrap();
    assert_eq!(cat.status.code(), Some(0));
    assert_eq!(cat.stdout, b"abc");
    assert!(cat.stderr.is_empty());

    fs::remove_file(&archive).unwrap();
}

#[test]
fn fnt_info_glyph_and_export_read_pff_entries() {
    let archive = temp_path("fonts.pff");
    fs::write(&archive, build_archive(&[("HUD8.FNT", &fnt_fixture())])).unwrap();

    let info = cg_tools()
        .args(["fnt", "info", "--pff"])
        .arg(&archive)
        .arg("HUD8.FNT")
        .output()
        .unwrap();
    assert_eq!(info.status.code(), Some(0));
    let info_stdout = String::from_utf8(info.stdout).unwrap();
    assert!(info_stdout.contains("\"font_type\":1"));
    assert!(info_stdout.contains("\"defined_glyph_count\":1"));

    let glyph = cg_tools()
        .args(["fnt", "glyph", "--pff"])
        .arg(&archive)
        .arg("HUD8.FNT")
        .arg("0x31")
        .output()
        .unwrap();
    assert_eq!(glyph.status.code(), Some(0));
    assert!(String::from_utf8(glyph.stdout)
        .unwrap()
        .contains("\"pixels\":[[0,1,0],[1,1,1],[0,1,0]]"));

    let export = cg_tools()
        .args(["fnt", "export", "--pff"])
        .arg(&archive)
        .arg("HUD8.FNT")
        .output()
        .unwrap();
    assert_eq!(export.status.code(), Some(0));
    let export_stdout = String::from_utf8(export.stdout).unwrap();
    assert!(export_stdout.contains("\"data_offset\":1032"));
    assert!(export_stdout.contains("\"bitmap_len\":2"));

    fs::remove_file(&archive).unwrap();
}

#[test]
fn rec_synthesize_maneuver_writes_compressed_artifact() {
    let input = temp_path("hover.rec");
    let output_path = temp_path("maneuver.rec.json");
    let mut raw = b"C3rmc1m1".to_vec();
    for _ in 0..670 {
        raw.extend_from_slice(&[0, 0, 0, 0xff, 0, 0, 0x60, 0x88, 0]);
    }
    fs::write(&input, raw).unwrap();

    let output = cg_tools()
        .args(["rec", "synthesize-maneuver"])
        .arg(&input)
        .arg(&output_path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("\"frame_count\":1200"));

    let info = cg_tools()
        .args(["rec", "artifact-info"])
        .arg(&output_path)
        .output()
        .unwrap();
    assert_eq!(info.status.code(), Some(0));
    let info_stdout = String::from_utf8(info.stdout).unwrap();
    assert!(info_stdout.contains("\"container\":\"json-zlib-base64\""));
    assert!(info_stdout.contains("\"frame_count\":1200"));

    fs::remove_file(&input).unwrap();
    fs::remove_file(&output_path).unwrap();
}

#[test]
fn rec_events_command_outputs_event_array() {
    let input = temp_path("input.rec");
    let mut data = b"C3rmc1m1".to_vec();
    data.extend_from_slice(&[0, 0, 0, 0x80, 0x10, 0, 0, 0, 0]);
    fs::write(&input, data).unwrap();

    let output = cg_tools()
        .args(["rec", "events"])
        .arg(&input)
        .output()
        .unwrap();
    fs::remove_file(&input).unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "[{\"frame_index\":0,\"recording_frame\":1,\"kind\":\"target-scan-quanta\",\"value\":1,\"previous\":0}]"
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn rec_artifact_commands_decode_normalize_and_slice_compressed_input() {
    let input = temp_path("input.rec.json");
    let normalized = temp_path("normalized.rec");
    let sliced = temp_path("sliced.rec");
    let mut raw = b"C3rmc1m1".to_vec();
    raw.extend_from_slice(&[1; 9]);
    raw.extend_from_slice(&[2; 9]);
    fs::write(&input, compressed_rec_fixture(&raw)).unwrap();

    let info = cg_tools()
        .args(["rec", "artifact-info"])
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(info.status.code(), Some(0));
    let info_stdout = String::from_utf8(info.stdout).unwrap();
    assert!(info_stdout.contains("\"container\":\"json-zlib-base64\""));
    assert!(info_stdout.contains("\"frame_count\":2"));
    assert!(info_stdout.contains("\"final_state\":null"));

    let cat = cg_tools()
        .args(["rec", "cat"])
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(cat.status.code(), Some(0));
    assert_eq!(cat.stdout, raw);

    let normalize = cg_tools()
        .args(["rec", "normalize"])
        .arg(&input)
        .arg(&normalized)
        .output()
        .unwrap();
    assert_eq!(normalize.status.code(), Some(0));
    assert_eq!(fs::read(&normalized).unwrap(), raw);

    let slice = cg_tools()
        .args(["rec", "slice"])
        .arg(&input)
        .arg("1")
        .arg(&sliced)
        .output()
        .unwrap();
    assert_eq!(slice.status.code(), Some(0));
    assert_eq!(fs::read(&sliced).unwrap(), raw[..17].to_vec());
    let slice_stdout = String::from_utf8(slice.stdout).unwrap();
    assert!(slice_stdout.contains("\"frame_count\":1"));
    assert!(slice_stdout.contains("\"bytes_written\":17"));

    fs::remove_file(&input).unwrap();
    fs::remove_file(&normalized).unwrap();
    fs::remove_file(&sliced).unwrap();
}

#[test]
fn rec_pack_writes_compressed_artifact_that_rec_cat_reads_back() {
    let input = temp_path("pack-input.rec");
    let packed = temp_path("packed.rec.json");
    let mut raw = b"C3rmc1m1".to_vec();
    raw.extend_from_slice(&[1; 9]);
    raw.extend_from_slice(&[2; 9]);
    fs::write(&input, &raw).unwrap();
    let final_state = r#"{"x":1,"z":2,"altitude":3,"vx":4,"vz":5,"vy":6,"yaw":7,"pitch":8,"roll":9,"rotor":10,"collective_accum":11,"gear_channel":12,"stores_channel":13}"#;
    let synthesized = r#"{"source":"test"}"#;

    let pack = cg_tools()
        .args(["rec", "pack"])
        .arg(&input)
        .arg(&packed)
        .args(["--sha256", &"a".repeat(64)])
        .args(["--final-state-json", final_state])
        .args(["--synthesized-json", synthesized])
        .output()
        .unwrap();
    assert_eq!(pack.status.code(), Some(0));
    let artifact_text = fs::read_to_string(&packed).unwrap();
    assert!(artifact_text.contains("\"format\":\"comanche-gold-rec-zlib-base64\""));
    assert!(artifact_text.contains("\"mission\":\"c1m1\""));
    assert!(artifact_text.contains("\"frames\":2"));
    assert!(artifact_text.contains("\"final_state\":{\"x\":1"));
    assert!(artifact_text.contains("\"synthesized\":{\"source\":\"test\"}"));

    let cat = cg_tools()
        .args(["rec", "cat"])
        .arg(&packed)
        .output()
        .unwrap();
    assert_eq!(cat.status.code(), Some(0));
    assert_eq!(cat.stdout, raw);

    fs::remove_file(&input).unwrap();
    fs::remove_file(&packed).unwrap();
}

#[test]
fn pos_export_census_and_segments_file_commands_dispatch() {
    let input = temp_path("input.pos");
    fs::write(&input, pos_fixture()).unwrap();

    let export = cg_tools()
        .args(["pos", "export"])
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(export.status.code(), Some(0));
    let export_stdout = String::from_utf8(export.stdout).unwrap();
    assert!(export_stdout.contains("\"byte_size\":88"));
    assert!(export_stdout.contains("\"kind\":\"separator\",\"item_index\":1,\"offset\":28"));
    assert!(export_stdout.contains("\"type_index\":10"));
    assert!(export.stderr.is_empty());

    let census = cg_tools()
        .args(["pos", "census"])
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(census.status.code(), Some(0));
    let census_stdout = String::from_utf8(census.stdout).unwrap();
    assert!(census_stdout.contains("\"placements\":3"));
    assert!(census_stdout.contains("\"separator_offsets\":[28]"));
    assert!(census_stdout.contains("\"type_names\":[]"));
    assert!(census.stderr.is_empty());

    let segments = cg_tools()
        .args(["pos", "segments"])
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(segments.status.code(), Some(0));
    let segments_stdout = String::from_utf8(segments.stdout).unwrap();
    assert!(segments_stdout.contains("\"total_placement_records\":3"));
    assert!(segments_stdout.contains("\"segment_count\":2"));
    assert!(segments_stdout.contains("\"segments\":[0,1]"));
    assert!(segments.stderr.is_empty());

    fs::remove_file(&input).unwrap();
}

#[test]
fn pos_pff_commands_dispatch_and_census_uses_mission_type_names() {
    let archive = temp_path("pos-archive.pff");
    let pos = pos_fixture();
    let mission = mission_fixture();
    fs::write(
        &archive,
        build_archive(&[("TEST.POS", &pos), ("TEST.MIS", &mission)]),
    )
    .unwrap();

    let export = cg_tools()
        .args(["pos", "export", "--pff"])
        .arg(&archive)
        .arg("TEST.POS")
        .output()
        .unwrap();
    assert_eq!(export.status.code(), Some(0));
    assert!(String::from_utf8(export.stdout)
        .unwrap()
        .contains("\"items\":["));

    let census = cg_tools()
        .args(["pos", "census", "--pff"])
        .arg(&archive)
        .arg("TEST.POS")
        .output()
        .unwrap();
    assert_eq!(census.status.code(), Some(0));
    let census_stdout = String::from_utf8(census.stdout).unwrap();
    assert!(census_stdout.contains("\"name\":\"seven.ai\""));
    assert!(census_stdout.contains("\"name\":\"<out of range>\""));
    assert!(census_stdout.contains("\"type_name_error\":null"));
    assert!(census.stderr.is_empty());

    let segments = cg_tools()
        .args(["pos", "segments", "--pff"])
        .arg(&archive)
        .arg("TEST.POS")
        .output()
        .unwrap();
    assert_eq!(segments.status.code(), Some(0));
    assert!(String::from_utf8(segments.stdout)
        .unwrap()
        .contains("\"cross_segment_duplicate_count\":1"));
    assert!(segments.stderr.is_empty());

    fs::remove_file(&archive).unwrap();
}

#[test]
fn pos_census_pff_missing_mission_is_nonfatal() {
    let archive = temp_path("pos-no-mission-archive.pff");
    let pos = pos_fixture();
    fs::write(&archive, build_archive(&[("TEST.POS", &pos)])).unwrap();

    let census = cg_tools()
        .args(["pos", "census", "--pff"])
        .arg(&archive)
        .arg("TEST.POS")
        .output()
        .unwrap();
    fs::remove_file(&archive).unwrap();
    assert_eq!(census.status.code(), Some(0));
    let census_stdout = String::from_utf8(census.stdout).unwrap();
    assert!(census_stdout.contains("\"type_names\":[]"));
    assert!(census_stdout.contains("\"type_name_error\":"));
    assert!(census_stdout.contains("entry not found: TEST.MIS"));
    assert!(census.stderr.is_empty());
}

#[test]
fn missing_input_is_runtime_error_exit_1() {
    let missing = temp_path("missing-input");
    let output = cg_tools()
        .args(["rec", "info"])
        .arg(&missing)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("cg-tools: "));
}

#[test]
fn aircraft_dashboard_matches_committed_svg() {
    let output_path = temp_path("helicopter-stats.svg");
    let output = cg_tools()
        .args(["aircraft", "dashboard"])
        .arg(&output_path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());

    let generated = fs::read(&output_path).unwrap();
    let committed_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("cg-tools manifest has a repository ancestor")
        .join("docs/screenshots/helicopter-stats.svg");
    let committed = fs::read(&committed_path).unwrap_or_else(|error| {
        panic!("read {}: {error}", committed_path.display())
    });
    fs::remove_file(&output_path).unwrap();
    assert_eq!(
        generated, committed,
        "docs/screenshots/helicopter-stats.svg is stale; regenerate it from engine/ with `cargo run -p cg-tools --release --locked -- aircraft dashboard ../docs/screenshots/helicopter-stats.svg`"
    );
}
