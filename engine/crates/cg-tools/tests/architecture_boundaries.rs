use std::fs;
use std::path::{Path, PathBuf};

fn engine_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("cg-tools manifest has an engine workspace ancestor")
        .to_path_buf()
}

fn rust_files(root: &Path, out: &mut Vec<PathBuf>) {
    if !root.exists() {
        return;
    }
    for entry in fs::read_dir(root).expect("read Rust source directory") {
        let path = entry.expect("read directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
    out.sort();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn manifest_dep(text: &str, crate_name: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start();
        line.strip_prefix(crate_name)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    })
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}

fn declares_module(text: &str, module: &str) -> bool {
    text.lines().any(|line| {
        let Some(declaration) = line.trim().strip_suffix(';') else {
            return false;
        };
        let parts: Vec<&str> = declaration.split_whitespace().collect();
        parts.len() >= 2
            && parts[parts.len() - 2] == "mod"
            && parts[parts.len() - 1] == module
            && (parts.len() == 2 || parts[0].starts_with("pub"))
    })
}

/// True when the source references the crate as Rust code — a qualified
/// path (`name::`) or a use/extern-crate declaration — rather than merely
/// mentioning the bare word in a string literal or comment. The oracle
/// airframe's lowercase roster id, for example, is a data string and not
/// a crate reference.
fn references_crate(text: &str, crate_name: &str) -> bool {
    let bytes = text.as_bytes();
    let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    for (pos, _) in text.match_indices(crate_name) {
        let end = pos + crate_name.len();
        if pos > 0 && is_ident(bytes[pos - 1]) {
            continue;
        }
        if end < bytes.len() && is_ident(bytes[end]) {
            continue;
        }
        if text[end..].starts_with("::") {
            return true;
        }
        let before = &text[..pos];
        if before.ends_with("use ") || before.ends_with("extern crate ") {
            return true;
        }
    }
    false
}

#[test]
fn architecture_boundaries_hold() {
    let engine = engine_root();
    let root = engine.parent().expect("engine workspace has a repository parent");
    let crates = engine.join("crates");
    let core = crates.join("cg-core/src");
    let mission = crates.join("cg-mission/src");
    let render = crates.join("cg-render/src");
    let mission_build = crates.join("cg-mission-build/src");
    let shell = crates.join("cg-shell/src");
    let comanche_main = crates.join("comanche/src/main.rs");
    let comanche_lib = crates.join("comanche/src/lib.rs");
    let replay_runner = crates.join("comanche/src/replay_runner.rs");
    let rec_artifact = crates.join("cg-harness/src/rec_artifact.rs");
    let cg_tools_manifest = crates.join("cg-tools/Cargo.toml");
    let cg_tools_main = crates.join("cg-tools/src/main.rs");
    let workspace_manifest = engine.join("Cargo.toml");
    let mut failures = Vec::new();

    let core_manifest = crates.join("cg-core/Cargo.toml");
    let core_manifest_text = read(&core_manifest);
    for crate_name in ["cg-render", "cg-shell", "comanche"] {
        if manifest_dep(&core_manifest_text, crate_name) {
            failures.push(format!(
                "{}: cg-core must not depend on `{crate_name}`",
                display_path(root, &core_manifest)
            ));
        }
    }

    let mut core_files = Vec::new();
    rust_files(&core, &mut core_files);
    for path in core_files {
        let text = read(&path);
        let rel = display_path(root, &path);
        for crate_name in ["cg_render", "cg_shell", "comanche"] {
            if references_crate(&text, crate_name) {
                failures.push(format!("{rel}: cg-core references presentation/host crate `{crate_name}`"));
            }
        }
        if text.contains("std::thread") || text.contains("rayon") || text.contains("crossbeam") {
            failures.push(format!("{rel}: possible threaded simulation in cg-core"));
        }
        if text.contains("std::time::SystemTime") || text.contains("std::time::Instant") {
            failures.push(format!("{rel}: possible wall-clock simulation in cg-core"));
        }
        if text.contains("rand::") || text.contains("thread_rng") || text.contains("random(") {
            failures.push(format!("{rel}: possible unseeded randomness in cg-core"));
        }
    }

    let manifest_rules = [
        (crates.join("cg-mission/Cargo.toml"), vec!["cg-core", "cg-render", "cg-shell", "comanche"]),
        (crates.join("cg-render/Cargo.toml"), vec!["cg-shell", "comanche"]),
        (crates.join("cg-mission-build/Cargo.toml"), vec!["cg-shell", "comanche", "cg-tools"]),
        (crates.join("cg-shell/Cargo.toml"), vec!["comanche"]),
    ];
    for (manifest, forbidden) in manifest_rules {
        if !manifest.exists() {
            continue;
        }
        let text = read(&manifest);
        for crate_name in forbidden {
            if manifest_dep(&text, crate_name) {
                failures.push(format!(
                    "{}: reverse dependency on `{crate_name}`",
                    display_path(root, &manifest)
                ));
            }
        }
    }

    let source_rules = [
        (&mission, vec!["cg_core", "cg_render", "cg_shell", "comanche"], "cg-mission"),
        (&render, vec!["cg_shell", "comanche"], "cg-render"),
        (&mission_build, vec!["cg_shell", "comanche", "cg_tools"], "cg-mission-build"),
        (&shell, vec!["comanche"], "cg-shell"),
    ];
    for (source_root, forbidden, crate_label) in source_rules {
        let mut files = Vec::new();
        rust_files(source_root, &mut files);
        for path in files {
            let text = read(&path);
            let rel = display_path(root, &path);
            for crate_name in &forbidden {
                if references_crate(&text, crate_name) {
                    failures.push(format!("{rel}: {crate_label} references upstream crate `{crate_name}`"));
                }
            }
            if matches!(crate_label, "cg-mission" | "cg-core" | "cg-mission-build") {
                let production_text = text.split("#[cfg(test)]").next().unwrap_or("");
                if production_text.contains("std::fs") {
                    failures.push(format!("{rel}: possible filesystem dependence in deterministic lower crate"));
                }
                if production_text.contains("std::env") {
                    failures.push(format!("{rel}: possible process-environment dependence in deterministic lower crate"));
                }
            }
        }
    }

    let sim = core.join("sim.rs");
    if !sim.exists() {
        failures.push("engine/crates/cg-core/src/sim.rs is missing".to_string());
    } else {
        let text = read(&sim);
        for module in [
            "aircraft",
            "collisions",
            "destruction",
            "ground",
            "ordnance",
            "replay_control",
            "spawning",
            "targeting",
            "triggers",
        ] {
            if !text.contains(&format!("mod {module};")) {
                failures.push(format!("sim.rs does not declare required subsystem module `{module}`"));
            }
        }
        if !text.contains("mod aircraft;") && text.lines().count() > 6000 {
            failures.push("sim.rs remains a monolithic implementation; extract contiguous subsystems into sim/ child modules".to_string());
        }
        for required_phase in [
            "decode_tick_control_input",
            "advance_environment_and_signature_state",
            "integrate_object_phase",
            "run_end_of_tick_periodic_consumers",
        ] {
            if !text.contains(required_phase) {
                failures.push(format!("sim.rs missing named Sim::step phase `{required_phase}`"));
            }
        }
        if text.contains("#[cfg(any())]") {
            failures.push("sim.rs contains a cfg-disabled dead block; remove transitional duplicate code".to_string());
        }
        if text.contains("tests_remaining") {
            failures.push("sim.rs still contains transitional tests_remaining; keep sim unit tests in sim/tests.rs".to_string());
        }
        let test_pos = text.find("#[cfg(test)]\nmod tests");
        let impl_pos = text.find("impl Sim");
        if let (Some(test_pos), Some(impl_pos)) = (test_pos, impl_pos) {
            if test_pos < impl_pos {
                failures.push("sim.rs test module appears before the implementation; keep tests isolated at the end".to_string());
            }
        }
    }

    if !comanche_main.exists() {
        failures.push("engine/crates/comanche/src/main.rs is missing".to_string());
    } else {
        let text = read(&comanche_main);
        let module_declarations = if comanche_lib.exists() {
            format!("{text}\n{}", read(&comanche_lib))
        } else {
            text.clone()
        };
        let declaration_owner = if comanche_lib.exists() {
            "main.rs or lib.rs"
        } else {
            "main.rs"
        };
        for module in [
            "asset_stack",
            "cli_config",
            "debug_tools",
            "menu_app",
            "mission_audio",
            "mission_end",
            "mission_objects",
            "mission_session",
            "mission_setup",
            "mission_visuals",
            "replay_options",
            "replay_runner",
            "session_tests",
        ] {
            if !declares_module(&module_declarations, module) {
                failures.push(format!("comanche {declaration_owner} does not declare extracted host module `{module}`"));
            }
        }
        if text.contains("impl FrameSource for MissionSession") {
            failures.push("comanche main.rs contains the MissionSession FrameSource implementation; keep it in mission_session.rs".to_string());
        }
        if text.lines().count() > 400 {
            failures.push("comanche main.rs exceeds the thin CLI-wiring size budget; extract host runtime glue".to_string());
        }
    }

    if !rec_artifact.exists() {
        failures.push("engine/crates/cg-harness/src/rec_artifact.rs is missing".to_string());
    } else {
        let text = read(&rec_artifact);
        if !text.contains("pub fn read_recording_artifact") {
            failures.push("cg-harness rec_artifact.rs does not expose read_recording_artifact".to_string());
        }
        if !text.contains("pub fn encode_recording_artifact") {
            failures.push("cg-harness rec_artifact.rs does not expose encode_recording_artifact".to_string());
        }
    }
    if comanche_main.exists() && read(&comanche_main).contains("mod rec_artifact;") {
        failures.push("comanche main.rs still declares a local rec_artifact module".to_string());
    }
    if replay_runner.exists() && !read(&replay_runner).contains("cg_harness::rec_artifact") {
        failures.push("comanche replay_runner.rs does not use cg_harness::rec_artifact".to_string());
    }

    if !cg_tools_manifest.exists() {
        failures.push("engine/crates/cg-tools/Cargo.toml is missing".to_string());
    } else {
        if !read(&workspace_manifest).contains("crates/cg-tools") {
            failures.push("engine/Cargo.toml does not include crates/cg-tools as a workspace member".to_string());
        }
        let manifest_text = read(&cg_tools_manifest);
        for forbidden in ["comanche", "cg-shell"] {
            if manifest_dep(&manifest_text, forbidden) {
                failures.push(format!(
                    "{}: cg-tools must not depend on host/presentation crate `{forbidden}`",
                    display_path(root, &cg_tools_manifest)
                ));
            }
        }
        for required in ["cg-asset", "cg-core", "cg-harness"] {
            if !manifest_dep(&manifest_text, required) {
                failures.push(format!(
                    "{}: cg-tools missing canonical decoding dependency `{required}`",
                    display_path(root, &cg_tools_manifest)
                ));
            }
        }
    }

    if !cg_tools_main.exists() {
        failures.push("engine/crates/cg-tools/src/main.rs is missing".to_string());
    } else {
        let text = read(&cg_tools_main);
        for module in ["fb", "fnt", "image", "pos", "rec", "replay", "scenario", "three_do"] {
            if !text.contains(&format!("mod {module};")) {
                failures.push(format!("cg-tools main.rs does not declare canonical format module `{module}`"));
            }
        }
    }

    let crates_dir = crates.clone();
    for entry in fs::read_dir(&crates_dir).expect("read engine crates directory") {
        let manifest = entry.expect("read crate entry").path().join("Cargo.toml");
        if manifest == cg_tools_manifest || !manifest.exists() {
            continue;
        }
        if manifest_dep(&read(&manifest), "cg-tools") {
            failures.push(format!(
                "{}: engine crates must not depend on leaf utility cg-tools",
                display_path(root, &manifest)
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "architecture boundary check failed:\n{}",
        failures.join("\n")
    );
}
