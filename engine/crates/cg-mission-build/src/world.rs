//! Mission/terrain loading and deterministic construction helpers shared by
//! every host that builds a mission world (interactive client, replay
//! runner, dedicated server).

use cg_asset::vfs::AssetSource;
use cg_render::{load_terrain, load_terrain_request, Terrain, TerrainAssetRequest};

/// World units per elevation byte — `1 << (scale_bits - 3)` clamped,
/// identical to the oracle's terrain-loader expansion step.
pub fn elev_scale(scale_bits: i32) -> i64 {
    1i64 << (scale_bits - 3).clamp(0, 24)
}

/// Load the preflight data path for one mission token. `.ORD` and `.JIM`
/// are optional presentation resources in the host data layer; the mission
/// header is required because it supplies the default stores, EFAMS flag,
/// and training-mission initialization gate.
pub fn load_mission(assets: &mut dyn AssetSource, stem: &str) -> Option<cg_mission::Mission> {
    let mis_bytes = assets.extract(&format!("{stem}.MIS")).ok()??;
    let text = cg_mission::decode_oracle_text_bytes(&mis_bytes);
    cg_mission::parse(&text).ok()
}

/// Load the mission first, then use its header to load the exact terrain
/// trio at construction-time scale. The stem path is only a no-mission
/// fallback for renderer experiments.
pub fn load_mission_and_terrain(
    assets: &mut dyn AssetSource,
    stem: &str,
) -> Option<(Terrain, Box<[[u8; 3]; 256]>, Option<cg_mission::Mission>)> {
    let mission = load_mission(assets, stem);
    if let Some(mission) = mission.as_ref() {
        println!(
            "mission loaded: {} AI type(s), {} waypoint(s), {} trigger section(s)",
            mission.ai_files.len(),
            mission.waypoints.len(),
            mission.trigger_sections.len()
        );
    } else {
        println!("mission not loaded; using stem terrain fallback");
    }
    let loaded = if let Some(mission) = mission.as_ref() {
        load_terrain_request(
            assets,
            TerrainAssetRequest {
                color_map: mission.header.color_map.trim(),
                elevation_map: mission.header.elevation_map.trim(),
                character_map: mission.header.character_map.trim(),
                char_displacement: mission.header.char_displacement.trim(),
                char_shader: mission.header.char_shader.trim(),
                char_color: mission.header.char_color.trim(),
                sky_gradient: mission.header.sky_gradient.trim(),
                palette_map: &format!("{stem}_PAL.PCX"),
                scale_bits: mission.header.terrain_scale_bits as u8,
                sun_slope: mission.header.sun_slope,
                palette_adaptation: (
                    mission.header.gamma as u8,
                    mission.header.saturation as u8,
                    [
                        mission.header.rgb[0] as u8,
                        mission.header.rgb[1] as u8,
                        mission.header.rgb[2] as u8,
                    ],
                ),
            },
        )
    } else {
        load_terrain(assets, stem)
    };
    loaded.map(|(terrain, palette)| (terrain, palette, mission))
}

/// Resolve mission-header stores against the optional preflight override.
/// The oracle overwrite is zero-extended byte state: adjusted counts replace
/// both the selection/FARP capacity lanes and the byte-truncated runtime
/// expendable pools.
pub fn effective_mission_stores(
    header: &cg_mission::MissionHeader,
    preflight_stores: Option<cg_mission::LoadoutStores>,
) -> (i32, i32, i32, bool) {
    match preflight_stores {
        Some(stores) => (
            stores.rockets as i32,
            stores.stingers as i32,
            stores.hellfires as i32,
            stores.show_efams,
        ),
        None => (
            header.rockets,
            header.stingers,
            header.hellfire,
            header.show_efams,
        ),
    }
}

/// Convert one script waypoint coordinate pair into object-position
/// units. Script coordinates are whole-cell values on the 8192-cell torus:
/// the oracle waypoint parser shifts each coordinate left by 0x13
/// (byte decode at 0x004609aa/0x004609c0), and one terrain cell is exactly
/// 2^19 object-position units - there is no compressed/uncompressed split
/// anywhere in the oracle (position-units-spec). POS placement dwords are
/// those same units - the oracle loader copies their bit patterns verbatim
/// into the object-position arrays, and the trigger position tables mix
/// unit-byte-keyed object positions with the scaled waypoints in one
/// domain. The host keeps POS dwords verbatim as well, so waypoints must
/// use the identical <<0x13 scaling or every waypoint/object torus delta
/// is corrupted. Byte-level corroboration: C1M1's NPC hover waypoint J1
/// script (5824,3490)<<19 = (0xb6000000,0x6d100000) matches the POS
/// STARTPOS placement dword (0xb600fffb,0x6d15fffd) to within a fraction
/// of a cell - the hover training point is the pad the player spawns on.
pub fn mission_waypoint_host_position(x: i32, z: i32) -> (i64, i64) {
    (
        cg_render::object_position32((x as i64) << 19),
        cg_render::object_position32((z as i64) << 19),
    )
}

fn oracle_hi32_mul(lhs: i32, rhs: i32) -> i32 {
    ((lhs as i64 * rhs as i64) >> 32) as i32
}

fn oracle_slope_component(delta: i32) -> i32 {
    let slope_limit = (cg_mission::position_units_for_feet(40) + 13) as i32;
    delta.clamp(-slope_limit, slope_limit).wrapping_shl(8)
}

/// Five-probe placement attitude shared by every player-slot spawn and the
/// STARTPOS respawn table: pitch from the fore/aft height delta, roll from
/// the port/starboard delta, both through the oracle slope-component clamp.
pub fn player_placement_attitude(x: i64, z: i64, yaw: u32, terrain: &Terrain) -> (u32, u32) {
    let probe_x = x as i32;
    let probe_z = z as i32;
    let index = (yaw >> 23) as usize;
    let sin_value = cg_mission::sin512_entry(index);
    let cos_value = cg_mission::sin512_entry(index + 128);

    let forward_x = oracle_hi32_mul(38 << 16, sin_value);
    let forward_z = oracle_hi32_mul(38 << 16, cos_value);
    let back_height = terrain.height_world(probe_x.wrapping_sub(forward_x), probe_z.wrapping_sub(forward_z));
    let front_height = terrain.height_world(probe_x.wrapping_add(forward_x), probe_z.wrapping_add(forward_z));
    let slope_pitch = oracle_slope_component(back_height.wrapping_sub(front_height));

    let side_x = oracle_hi32_mul(38 << 16, cos_value);
    let side_z = oracle_hi32_mul(38 << 16, sin_value);
    let right_height = terrain.height_world(probe_x.wrapping_add(side_x), probe_z.wrapping_sub(side_z));
    let left_height = terrain.height_world(probe_x.wrapping_sub(side_x), probe_z.wrapping_add(side_z));
    let roll = oracle_slope_component(right_height.wrapping_sub(left_height));

    (
        slope_pitch.wrapping_sub(cg_mission::oracle_angle_degrees_signed(4)) as u32,
        roll as u32,
    )
}

/// Reconstruct the oracle compile-time tracked/objective table used by radar.
///
/// Before the first WIN action, the threaded compiler clears DAT_00460b34 for
/// every non-WIN action token. DEST/KILL condition compilation writes lanes
/// without clearing the table, and unrelated condition tokens do not clear it
/// either. Consequently the surviving seed set is every pre-WIN DEST/KILL
/// condition since the last pre-WIN non-WIN action. After object load,
/// negative entries are replaced by the initial per-unit census; positive
/// KILL operands are not clamped to the census.
pub fn compile_radar_objective_seeds(
    rules: &[cg_mission::Rule],
    sim: &cg_core::Sim,
) -> [i32; 64] {
    let mut seeds = [0i32; 64];
    let mut win_seen = false;
    for rule in rules {
        if win_seen {
            break;
        }
        for (_, verb) in &rule.conditions {
            match verb {
                cg_mission::Verb::Destroyed { unit } if unit.0 < 64 => {
                    seeds[unit.0 as usize] = -1;
                }
                cg_mission::Verb::Kill { unit, count } if unit.0 < 64 => {
                    seeds[unit.0 as usize] = *count as i32;
                }
                _ => {}
            }
        }
        for verb in &rule.actions {
            if matches!(verb, cg_mission::Verb::Win) {
                win_seen = true;
                break;
            }
            seeds = [0; 64];
        }
    }

    let mut census = [0i32; 64];
    for object in sim.objects.iter() {
        if let Some(unit) = object.unit {
            if unit.0 < 64 {
                census[unit.0 as usize] += 1;
            }
        }
    }
    for unit in 0..64 {
        if seeds[unit] < 0 {
            seeds[unit] = census[unit];
        }
    }
    seeds
}

/// Compile the mission trigger stream exactly as the oracle's
/// `trigger_compile_all` two-pass sequence: the mission's first trigger
/// section, then the executable's built-in wingman/alert stream at
/// 00462c1d. Returns the compiled rules plus the count belonging to the
/// mission section alone (embedded rules must not seed the pre-WIN
/// objective lanes). Later IF-led mission sections are unreachable oracle
/// data, not additional trigger passes.
pub fn compile_mission_trigger_rules(
    mission: &cg_mission::Mission,
) -> (Vec<cg_mission::Rule>, usize) {
    let mut rules = match mission.trigger_sections.first() {
        Some(section) => match cg_mission::compile_section(section) {
            Ok(compiled) => compiled,
            Err(e) => {
                eprintln!("mission trigger stream failed to compile: {e}");
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    let mission_rule_count = rules.len();
    match cg_mission::compile_embedded_wingman_alert_script() {
        Ok(compiled) => rules.extend(compiled),
        Err(e) => eprintln!("embedded trigger stream failed to compile: {e}"),
    }
    (rules, mission_rule_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_header() -> cg_mission::MissionHeader {
        let mut lines = vec!["1"; 34];
        lines[18] = "56";
        lines[19] = "4";
        lines[20] = "8";
        lines[25] = "1";
        lines[33] = "0";
        let text = format!("{}\n<\n", lines.join("\n"));
        cg_mission::parse(&text)
            .expect("synthetic mission header parses")
            .header
    }

    #[test]
    fn mission_header_stores_are_default_without_preflight() {
        let header = synthetic_header();
        assert_eq!(effective_mission_stores(&header, None), (56, 4, 8, true));
    }

    #[test]
    fn preflight_stores_replace_header_values_before_object_init() {
        let header = synthetic_header();
        let stores = cg_mission::LoadoutStores {
            rockets: 12,
            stingers: 0,
            hellfires: 2,
            show_efams: false,
        };
        assert_eq!(
            effective_mission_stores(&header, Some(stores)),
            (12, 0, 2, false),
            "the override feeds the same store-copy site consumed before POS/object construction"
        );
    }
}

