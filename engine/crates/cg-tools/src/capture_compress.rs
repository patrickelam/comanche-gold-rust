use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))
}

fn compress_one(input: &Path, output: &Path) -> Result<Value, String> {
    let uncompressed = fs::read(input).map_err(|err| format!("{}: {err}", input.display()))?;
    let uncompressed_sha256 = sha256_hex(&uncompressed);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&uncompressed)
        .map_err(|err| format!("{}: gzip encode: {err}", input.display()))?;
    let compressed = encoder
        .finish()
        .map_err(|err| format!("{}: gzip finish: {err}", input.display()))?;

    let mut decoder = GzDecoder::new(compressed.as_slice());
    let mut decoded = Vec::with_capacity(uncompressed.len());
    decoder
        .read_to_end(&mut decoded)
        .map_err(|err| format!("{}: gzip verification decode: {err}", input.display()))?;
    if decoded != uncompressed {
        return Err(format!(
            "{}: gzip verification bytes differ from the source chunk",
            input.display()
        ));
    }
    if sha256_hex(&decoded) != uncompressed_sha256 {
        return Err(format!(
            "{}: gzip verification sha256 differs from the source chunk",
            input.display()
        ));
    }

    fs::write(output, &compressed).map_err(|err| format!("{}: {err}", output.display()))?;
    Ok(json!({
        "bytes": compressed.len(),
        "sha256": sha256_hex(&compressed),
        "uncompressed_bytes": uncompressed.len(),
        "uncompressed_sha256": uncompressed_sha256,
    }))
}

fn chunk_file_names(manifest: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for section in ["simulation_chunks", "video_chunks"] {
        if let Some(entries) = manifest
            .get("artifacts")
            .and_then(|artifacts| artifacts.get(section))
            .and_then(Value::as_array)
        {
            for entry in entries {
                if let Some(file) = entry.get("file").and_then(Value::as_str) {
                    names.insert(file.to_string());
                }
            }
        }
    }
    names
}

pub fn compress_capture_command(args: &[&str]) -> Result<String, String> {
    if args.len() != 2 {
        return Err("usage: cg-tools capture compress <capture-dir> <output-dir>".to_string());
    }
    compress_capture(Path::new(args[0]), Path::new(args[1]))
}

fn compress_capture(input_dir: &Path, output_dir: &Path) -> Result<String, String> {
    if !input_dir.is_dir() {
        return Err(format!(
            "{} is not a capture directory",
            input_dir.display()
        ));
    }
    fs::create_dir_all(output_dir).map_err(|err| format!("{}: {err}", output_dir.display()))?;
    let input_canonical =
        fs::canonicalize(input_dir).map_err(|err| format!("{}: {err}", input_dir.display()))?;
    let output_canonical =
        fs::canonicalize(output_dir).map_err(|err| format!("{}: {err}", output_dir.display()))?;
    if input_canonical == output_canonical {
        return Err(
            "output directory must be distinct from the input capture directory".to_string(),
        );
    }

    let manifest_path = input_dir.join("manifest.json");
    let mut manifest = read_json(&manifest_path)?;
    let chunk_names = chunk_file_names(&manifest);
    if chunk_names.is_empty() {
        return Err("capture manifest has no simulation or video chunks to compress".to_string());
    }

    for entry in fs::read_dir(input_dir).map_err(|err| format!("{}: {err}", input_dir.display()))? {
        let entry = entry.map_err(|err| format!("{}: {err}", input_dir.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|err| format!("{}: {err}", entry.path().display()))?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if chunk_names.contains(&name) {
            continue;
        }
        fs::copy(entry.path(), output_dir.join(&name))
            .map_err(|err| format!("{}: {err}", entry.path().display()))?;
    }

    let mut totals = json!({});
    for section in ["simulation_chunks", "video_chunks"] {
        let original_entries = manifest
            .get("artifacts")
            .and_then(|artifacts| artifacts.get(section))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut compressed_entries = Vec::new();
        let mut uncompressed_total = 0u64;
        let mut compressed_total = 0u64;
        for original in original_entries {
            let file = original
                .get("file")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("artifact {section} entry lacks a file name"))?;
            let input_path: PathBuf = input_dir.join(file);
            let output_name = format!("{file}.gz");
            let output_path = output_dir.join(&output_name);
            let compressed = compress_one(&input_path, &output_path)?;
            uncompressed_total += compressed
                .get("uncompressed_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            compressed_total += compressed.get("bytes").and_then(Value::as_u64).unwrap_or(0);
            let mut item = original.clone();
            item["file"] = Value::String(output_name);
            item["source_file"] = Value::String(file.to_string());
            item["compression"] = Value::String("gzip".to_string());
            item["bytes"] = compressed["bytes"].clone();
            item["sha256"] = compressed["sha256"].clone();
            item["uncompressed_bytes"] = compressed["uncompressed_bytes"].clone();
            item["uncompressed_sha256"] = compressed["uncompressed_sha256"].clone();
            compressed_entries.push(item);
        }
        manifest["artifacts"][section] = Value::Array(compressed_entries);
        totals[section] = json!({
            "uncompressed_bytes": uncompressed_total,
            "compressed_bytes": compressed_total,
            "ratio": if uncompressed_total == 0 { 1.0 } else { compressed_total as f64 / uncompressed_total as f64 },
        });
    }

    manifest["artifact_layout"]["compression"] = json!({
        "codec": "gzip",
        "level": "flate2-default",
        "lossless": true,
        "coverage_change": "none",
        "verification": "every compressed chunk was decoded and compared byte-for-byte and by sha256 before emission",
    });

    let report = json!({
        "schema": "comanche-gold-oracle-capture-compression-report-v1",
        "input_dir": input_dir.to_string_lossy(),
        "output_dir": output_dir.to_string_lossy(),
        "codec": "gzip",
        "lossless": true,
        "coverage_change": "none",
        "lanes": totals,
    });
    fs::write(
        output_dir.join("compression-report.json"),
        serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?,
    )
    .map_err(|err| {
        format!(
            "{}: {err}",
            output_dir.join("compression-report.json").display()
        )
    })?;
    fs::write(
        output_dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).map_err(|err| err.to_string())?,
    )
    .map_err(|err| format!("{}: {err}", output_dir.join("manifest.json").display()))?;
    serde_json::to_string_pretty(&report).map_err(|err| err.to_string())
}
