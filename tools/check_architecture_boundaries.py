#!/usr/bin/env python3
"""Static dependency-boundary checks for the Rust workspace.

This checker is intentionally conservative: it catches layering violations and
obvious nondeterminism in cg-core without trying to parse Rust. It is not a
substitute for `cargo check` or oracle comparison.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ENGINE = ROOT / "engine" / "crates"
CORE = ENGINE / "cg-core" / "src"
CORE_SIM = CORE / "sim.rs"
MISSION = ENGINE / "cg-mission" / "src"
AIRCRAFT = ENGINE / "cg-aircraft" / "src"
RENDER = ENGINE / "cg-render" / "src"
MISSION_BUILD = ENGINE / "cg-mission-build" / "src"
SHELL = ENGINE / "cg-shell" / "src"
COMANCHE_MAIN = ENGINE / "comanche" / "src" / "main.rs"
COMANCHE_LIB = ENGINE / "comanche" / "src" / "lib.rs"
COMANCHE_REPLAY_RUNNER = ENGINE / "comanche" / "src" / "replay_runner.rs"
CG_HARNESS_REC_ARTIFACT = ENGINE / "cg-harness" / "src" / "rec_artifact.rs"
CG_TOOLS_MANIFEST = ENGINE / "cg-tools" / "Cargo.toml"
CG_TOOLS_MAIN = ENGINE / "cg-tools" / "src" / "main.rs"
WORKSPACE_MANIFEST = ROOT / "engine" / "Cargo.toml"

failures: list[str] = []

def rust_files(root: Path):
    yield from sorted(root.rglob("*.rs"))


def references_crate(text: str, crate_name: str) -> bool:
    """True when the source references the crate as Rust code — a qualified
    path (`name::`) or a use/extern-crate declaration — rather than merely
    mentioning the bare word in a string literal or comment. The oracle
    airframe's lowercase roster id, for example, is a data string and not
    a crate reference."""
    for match in re.finditer(re.escape(crate_name), text):
        pos, end = match.start(), match.end()
        if pos > 0 and (text[pos - 1].isalnum() or text[pos - 1] == "_"):
            continue
        if end < len(text) and (text[end].isalnum() or text[end] == "_"):
            continue
        if text[end:].startswith("::"):
            return True
        before = text[:pos]
        if before.endswith("use ") or before.endswith("extern crate "):
            return True
    return False


def check_core_layering() -> None:
    forbidden_crates = ("cg_render", "cg_shell", "comanche")
    core_manifest = CORE.parent / "Cargo.toml"
    manifest_text = core_manifest.read_text(encoding="utf-8")
    for crate_name in ("cg-render", "cg-shell", "comanche"):
        if re.search(rf"^{re.escape(crate_name)}\s*=", manifest_text, re.MULTILINE):
            failures.append(f"{core_manifest.relative_to(ROOT)}: cg-core must not depend on `{crate_name}`")
    forbidden_patterns = {
        "threaded simulation": re.compile(r"\bstd::thread\b|\brayon\b|\bcrossbeam\b"),
        "wall-clock simulation": re.compile(r"\bstd::time::(SystemTime|Instant)\b"),
        "unseeded randomness": re.compile(r"\brand::|\bthread_rng\b|\brandom\s*\("),
    }
    for path in rust_files(CORE):
        text = path.read_text(encoding="utf-8")
        rel = path.relative_to(ROOT)
        for crate_name in forbidden_crates:
            if references_crate(text, crate_name):
                failures.append(f"{rel}: cg-core references presentation/host crate `{crate_name}`")
        for label, pattern in forbidden_patterns.items():
            if pattern.search(text):
                failures.append(f"{rel}: possible {label} in cg-core")


def check_lower_crate_boundaries() -> None:
    """Catch reverse dependencies and host-environment leakage in lower crates."""
    manifest_rules = [
        (ENGINE / "cg-mission" / "Cargo.toml", ("cg-core", "cg-render", "cg-shell", "comanche")),
        (ENGINE / "cg-aircraft" / "Cargo.toml", ("cg-render", "cg-shell", "comanche", "cg-tools")),
        (ENGINE / "cg-render" / "Cargo.toml", ("cg-shell", "comanche")),
        (ENGINE / "cg-mission-build" / "Cargo.toml", ("cg-shell", "comanche", "cg-tools")),
        (ENGINE / "cg-shell" / "Cargo.toml", ("comanche",)),
    ]
    for manifest, forbidden in manifest_rules:
        if not manifest.exists():
            continue
        text = manifest.read_text(encoding="utf-8")
        for crate_name in forbidden:
            if re.search(rf"^{re.escape(crate_name)}\s*=", text, re.MULTILINE):
                failures.append(
                    f"{manifest.relative_to(ROOT)}: reverse dependency on `{crate_name}`"
                )

    source_rules = [
        (MISSION, ("cg_core", "cg_render", "cg_shell", "comanche"), "cg-mission"),
        # `comanche` is absent from cg-aircraft's forbidden source references
        # on purpose: the crate's Comanche-airframe module is named
        # `comanche`, so `comanche::SPEC` is intra-crate module syntax the
        # textual checker cannot distinguish from a crate path. The manifest
        # rule above still forbids a real dependency edge.
        (AIRCRAFT, ("cg_render", "cg_shell", "cg_tools"), "cg-aircraft"),
        (RENDER, ("cg_shell", "comanche"), "cg-render"),
        (MISSION_BUILD, ("cg_shell", "comanche", "cg_tools"), "cg-mission-build"),
        (SHELL, ("comanche",), "cg-shell"),
    ]
    environment_patterns = {
        "filesystem dependence": re.compile(r"\bstd::fs\b|\bstd::fs::File\b"),
        "process-environment dependence": re.compile(r"\bstd::env\b"),
    }
    for root, forbidden, crate_label in source_rules:
        if not root.exists():
            continue
        for path in rust_files(root):
            text = path.read_text(encoding="utf-8")
            rel = path.relative_to(ROOT)
            for crate_name in forbidden:
                if references_crate(text, crate_name):
                    failures.append(f"{rel}: {crate_label} references upstream crate `{crate_name}`")
            if crate_label in {"cg-mission", "cg-core", "cg-mission-build", "cg-aircraft"}:
                production_text = text.split("#[cfg(test)]", 1)[0]
                for label, pattern in environment_patterns.items():
                    if pattern.search(production_text):
                        failures.append(f"{rel}: possible {label} in deterministic lower crate")


def check_sim_root_shape() -> None:
    if not CORE_SIM.exists():
        failures.append("engine/crates/cg-core/src/sim.rs is missing")
        return
    text = CORE_SIM.read_text(encoding="utf-8")
    for module in ("aircraft", "collisions", "destruction", "ground", "ordnance", "replay_control", "spawning", "targeting", "triggers"):
        if f"mod {module};" not in text:
            failures.append(f"sim.rs does not declare required subsystem module `{module}`")
    if "mod aircraft;" not in text and len(text.splitlines()) > 6000:
        failures.append(
            "sim.rs remains a monolithic implementation; extract contiguous subsystems into sim/ child modules"
        )
    for required_phase in (
        "decode_tick_control_input",
        "advance_environment_and_signature_state",
        "integrate_object_phase",
        "run_end_of_tick_periodic_consumers",
    ):
        if required_phase not in text:
            failures.append(f"sim.rs missing named Sim::step phase `{required_phase}`")
    if "#[cfg(any())]" in text:
        failures.append("sim.rs contains a cfg-disabled dead block; remove transitional duplicate code")
    if "tests_remaining" in text:
        failures.append("sim.rs still contains transitional tests_remaining; keep sim unit tests in sim/tests.rs")
    test_pos = text.find("#[cfg(test)]\nmod tests")
    impl_pos = text.find("impl Sim")
    if test_pos != -1 and impl_pos != -1 and test_pos < impl_pos:
        failures.append("sim.rs test module appears before the implementation; keep tests isolated at the end")


def check_comanche_host_shape() -> None:
    if not COMANCHE_MAIN.exists():
        failures.append("engine/crates/comanche/src/main.rs is missing")
        return
    text = COMANCHE_MAIN.read_text(encoding="utf-8")
    module_declarations = text
    declaration_owner = "main.rs"
    if COMANCHE_LIB.exists():
        module_declarations += "\n" + COMANCHE_LIB.read_text(encoding="utf-8")
        declaration_owner = "main.rs or lib.rs"
    for module in (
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
    ):
        if not re.search(rf"(?:pub(?:\([^)]*\))?\s+)?mod\s+{re.escape(module)}\s*;", module_declarations):
            failures.append(f"comanche {declaration_owner} does not declare extracted host module `{module}`")
    if "impl FrameSource for MissionSession" in text:
        failures.append("comanche main.rs contains the MissionSession FrameSource implementation; keep it in mission_session.rs")
    if len(text.splitlines()) > 400:
        failures.append("comanche main.rs exceeds the thin CLI-wiring size budget; extract host runtime glue")


def check_recording_artifact_boundaries() -> None:
    """Keep compressed recording-artifact decoding in the shared harness crate."""
    if not CG_HARNESS_REC_ARTIFACT.exists():
        failures.append("engine/crates/cg-harness/src/rec_artifact.rs is missing")
    else:
        text = CG_HARNESS_REC_ARTIFACT.read_text(encoding="utf-8")
        if "pub fn read_recording_artifact" not in text:
            failures.append("cg-harness rec_artifact.rs does not expose read_recording_artifact")
        if "pub fn encode_recording_artifact" not in text:
            failures.append("cg-harness rec_artifact.rs does not expose encode_recording_artifact")
    if COMANCHE_MAIN.exists():
        main_text = COMANCHE_MAIN.read_text(encoding="utf-8")
        if "mod rec_artifact;" in main_text:
            failures.append("comanche main.rs still declares a local rec_artifact module")
    if COMANCHE_REPLAY_RUNNER.exists():
        runner_text = COMANCHE_REPLAY_RUNNER.read_text(encoding="utf-8")
        if "cg_harness::rec_artifact" not in runner_text:
            failures.append("comanche replay_runner.rs does not use cg_harness::rec_artifact")


def check_cg_tools_boundaries() -> None:
    """Keep cg-tools as a leaf CLI over canonical decoding crates."""
    if not CG_TOOLS_MANIFEST.exists():
        failures.append("engine/crates/cg-tools/Cargo.toml is missing")
        return
    workspace_text = WORKSPACE_MANIFEST.read_text(encoding="utf-8")
    if "crates/cg-tools" not in workspace_text:
        failures.append("engine/Cargo.toml does not include crates/cg-tools as a workspace member")

    manifest_text = CG_TOOLS_MANIFEST.read_text(encoding="utf-8")
    for forbidden in ("comanche", "cg-shell"):
        if re.search(rf"^{re.escape(forbidden)}[ \t]*=", manifest_text, re.MULTILINE):
            failures.append(
                f"{CG_TOOLS_MANIFEST.relative_to(ROOT)}: cg-tools must not depend on host/presentation crate `{forbidden}`"
            )
    for required in ("cg-asset", "cg-core", "cg-harness"):
        if not re.search(rf"^{re.escape(required)}[ \t]*=", manifest_text, re.MULTILINE):
            failures.append(
                f"{CG_TOOLS_MANIFEST.relative_to(ROOT)}: cg-tools missing canonical decoding dependency `{required}`"
            )

    if CG_TOOLS_MAIN.exists():
        main_text = CG_TOOLS_MAIN.read_text(encoding="utf-8")
        for module in ("fb", "fnt", "image", "pos", "rec", "replay", "scenario", "three_do"):
            if f"mod {module};" not in main_text:
                failures.append(f"cg-tools main.rs does not declare canonical format module `{module}`")
    else:
        failures.append("engine/crates/cg-tools/src/main.rs is missing")

    for manifest in sorted(ENGINE.glob("*/Cargo.toml")):
        if manifest == CG_TOOLS_MANIFEST:
            continue
        text = manifest.read_text(encoding="utf-8")
        if re.search(r"^cg-tools[ \t]*=", text, re.MULTILINE):
            failures.append(f"{manifest.relative_to(ROOT)}: engine crates must not depend on leaf utility cg-tools")


def main() -> int:
    check_core_layering()
    check_lower_crate_boundaries()
    check_sim_root_shape()
    check_comanche_host_shape()
    check_recording_artifact_boundaries()
    check_cg_tools_boundaries()
    if failures:
        print("architecture boundary check failed:")
        for failure in failures:
            print(f"  - {failure}")
        return 1
    print("architecture boundary check passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
