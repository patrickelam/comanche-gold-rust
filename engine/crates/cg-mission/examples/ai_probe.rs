//! Diagnostic probe for shipped .AI part assemblies.
//!
//! Prints plot slots, selected theater part lists, per-part model bounds,
//! attachment coordinates, texture transparency keys, and texture index-zero
//! coverage. This is read-only analysis tooling; game data paths are supplied
//! or inferred from the standard local layout.

use cg_asset::pff::Pff;
use cg_asset::{lzp1, pcx};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

type Archive = Pff<std::io::BufReader<std::fs::File>>;

fn archive(dir: &Path, name: &str) -> Option<Archive> {
    let file = std::fs::File::open(dir.join(name)).ok()?;
    Pff::open(std::io::BufReader::new(file)).ok()
}

fn extract(cgold: &mut Option<Archive>, resource: &mut Option<Archive>, name: &str) -> Option<Vec<u8>> {
    for archive in [cgold, resource] {
        if let Some(pff) = archive.as_mut() {
            if let Ok(Some(bytes)) = pff.extract(name) {
                return Some(bytes);
            }
        }
    }
    None
}

fn model_bounds(model: &cg_asset::three_do::Model) -> ([i32; 3], [i32; 3]) {
    let mut min = [i32::MAX; 3];
    let mut max = [i32::MIN; 3];
    for v in &model.vertices {
        for (axis, value) in [v.x, v.y, v.z].iter().enumerate() {
            min[axis] = min[axis].min(*value);
            max[axis] = max[axis].max(*value);
        }
    }
    (min, max)
}

fn interesting(obj: &cg_mission::ObjectType) -> bool {
    obj.plot.iter().any(|slot| {
        matches!(
            slot.verb.to_ascii_uppercase().as_str(),
            "TRE5" | "TRE6" | "TR17" | "2PRT" | "2PSC"
        )
    })
}

fn print_verbose(
    type_name: &str,
    obj: &cg_mission::ObjectType,
    cgold: &mut Option<Archive>,
    resource: &mut Option<Archive>,
) {
    println!("\n{type_name}: parts={} move={}", obj.parts.len(), obj.move_verb);
    for (slot, plot) in obj.plot.iter().enumerate() {
        println!(
            "  plot{slot}: verb={} base={} cutoff={:?}",
            plot.verb, plot.base_part, plot.cutoff
        );
    }
    for (index, part) in obj.parts.iter().enumerate() {
        let Some(raw) = extract(cgold, resource, part) else {
            println!("  part{index}: {part} missing");
            continue;
        };
        let Ok(model) = cg_asset::three_do::parse(&raw) else {
            println!("  part{index}: {part} 3DO parse failed");
            continue;
        };
        let (min, max) = model_bounds(&model);
        println!(
            "  part{index}: {part} model={} verts={} tris={} bounds=({},{},{})..({},{},{}) attachments={:?}",
            model.name,
            model.vertices.len(),
            model.triangles.len(),
            min[0], min[1], min[2], max[0], max[1], max[2],
            model.attachments
        );
        for face in &model.faces {
            if face.texture.is_empty() {
                continue;
            }
            let mut zero_fraction = String::from("texture-missing");
            if let Some(tex_raw) = extract(cgold, resource, &face.texture) {
                let decoded = if tex_raw.starts_with(b"LZP1") {
                    lzp1::decode(&tex_raw).ok().map(|img| (img.pixels, img.width, img.height))
                } else {
                    pcx::decode(&tex_raw).ok().map(|img| (img.pixels, img.width, img.height))
                };
                if let Some((pixels, width, height)) = decoded {
                    let zeroes = pixels.iter().filter(|&&p| p == 0).count();
                    zero_fraction = format!(
                        "{}x{} zero={}/{} ({:.1}%)",
                        width,
                        height,
                        zeroes,
                        pixels.len(),
                        zeroes as f64 * 100.0 / pixels.len().max(1) as f64
                    );
                }
            }
            println!(
                "    face texture={} key={} flags={:#x} {}",
                face.texture, face.transparency_key, face.flags, zero_fraction
            );
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../../game/install"));
    let stem = args.get(2).map(String::as_str).unwrap_or("C1M1");
    let verbose_filter: BTreeSet<String> = args
        .get(3)
        .map(|s| s.split(',').map(|name| name.trim().to_ascii_uppercase()).collect())
        .unwrap_or_default();
    let mut cgold = archive(&dir, "Cgold.pff");
    let mut resource = archive(&dir, "Resource.pff");

    let Some(mis_raw) = extract(&mut cgold, &mut resource, &format!("{stem}.MIS")) else {
        eprintln!("{stem}.MIS not found in {}", dir.display());
        std::process::exit(1);
    };
    let mission = cg_mission::parse(&String::from_utf8_lossy(&mis_raw)).expect("mission parses");
    let theater = cg_mission::Theater::from_camo(&mission.header.terrain_camo)
        .unwrap_or(cg_mission::Theater::Green);
    println!("mission {stem}: theater={theater:?} ai_types={}", mission.ai_files.len());
    println!("ai type list: {}", mission.ai_files.join(" "));

    let mut names = BTreeSet::new();
    for name in &mission.ai_files {
        names.insert(format!("{name}.AI").to_ascii_uppercase());
    }
    for archive in [&cgold, &resource] {
        if let Some(pff) = archive.as_ref() {
            for entry in pff.entries() {
                if entry.name.to_ascii_uppercase().ends_with(".AI") {
                    names.insert(entry.name.to_ascii_uppercase());
                }
            }
        }
    }

    for ai_name in names {
        let type_name = ai_name.trim_end_matches(".AI");
        let Some(ai_raw) = extract(&mut cgold, &mut resource, &ai_name) else {
            continue;
        };
        let Ok(obj) = cg_mission::parse_ai(&String::from_utf8_lossy(&ai_raw), theater) else {
            continue;
        };
        if !interesting(&obj) {
            continue;
        }
        let plots: Vec<String> = obj
            .plot
            .iter()
            .map(|p| format!("{}:{}", p.verb, p.base_part))
            .collect();
        println!(
            "summary {type_name}: parts={} plots={} part_names={}",
            obj.parts.len(),
            plots.join(" "),
            obj.parts.join(" ")
        );
        if verbose_filter.iter().any(|f| f.eq_ignore_ascii_case(type_name)) {
            print_verbose(type_name, &obj, &mut cgold, &mut resource);
        }
    }
}
