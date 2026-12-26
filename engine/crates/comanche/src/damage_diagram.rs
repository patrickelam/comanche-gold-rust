//! Generated damage-page diagrams for host-added player helicopters.
//!
//! The Comanche systems page is oracle vector art and never uses this module.
//! Alternate airframes have no corresponding retail vector scripts, so mission
//! construction renders their ownship assembly in plan and profile, extracts
//! silhouette/depth edges, and classifies those edges into the seven oracle
//! damage subsystems. This is presentation-only derivation from the already
//! loaded visual model; it never enters the deterministic simulation.

use crate::aircraft_preview::{render_player_model_preview, AircraftPreview, PreviewAttitude};
use crate::mfd::AircraftDamageDiagram;
use crate::mission_objects::PlayerModel;

const RENDER_WIDTH: usize = 640;
const RENDER_HEIGHT: usize = 400;
const VIEW_WIDTH: usize = 560;
const VIEW_HEIGHT: usize = 180;
const BACKDROP: u8 = 18;
const DESIGN_WIDTH: i32 = 640;
const DESIGN_HEIGHT: i32 = 480;

fn silhouette_pixels(pixels: &[u8], backdrop: u8) -> Vec<u8> {
    pixels
        .iter()
        .map(|&pixel| u8::from(pixel != backdrop))
        .collect()
}

fn foreground_bounds(
    pixels: &[u8],
    width: usize,
    height: usize,
) -> Option<(usize, usize, usize, usize)> {
    let mut left = width;
    let mut top = height;
    let mut right = 0usize;
    let mut bottom = 0usize;
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            if pixels[y * width + x] == 0 {
                continue;
            }
            found = true;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    found.then_some((left, top, right, bottom))
}

fn crop_pixels(
    pixels: &[u8],
    width: usize,
    bounds: (usize, usize, usize, usize),
) -> (Vec<u8>, usize, usize) {
    let (left, top, right, bottom) = bounds;
    let cropped_width = right - left + 1;
    let cropped_height = bottom - top + 1;
    let mut cropped = vec![0u8; cropped_width * cropped_height];
    for y in 0..cropped_height {
        let src = (top + y) * width + left;
        let dst = y * cropped_width;
        cropped[dst..dst + cropped_width].copy_from_slice(&pixels[src..src + cropped_width]);
    }
    (cropped, cropped_width, cropped_height)
}

fn fit_nearest(
    pixels: &[u8],
    width: usize,
    height: usize,
    cell_width: usize,
    cell_height: usize,
) -> Vec<u8> {
    let mut cell = vec![0u8; cell_width * cell_height];
    let scale = (cell_width as f32 * 0.92 / width as f32)
        .min(cell_height as f32 * 0.82 / height as f32);
    let out_width = ((width as f32 * scale).round() as usize).max(1);
    let out_height = ((height as f32 * scale).round() as usize).max(1);
    let left = (cell_width - out_width.min(cell_width)) / 2;
    let top = (cell_height - out_height.min(cell_height)) / 2;
    for y in 0..out_height.min(cell_height) {
        let source_y = (y as f32 / scale) as usize;
        if source_y >= height {
            continue;
        }
        for x in 0..out_width.min(cell_width) {
            let source_x = (x as f32 / scale) as usize;
            if source_x < width {
                cell[(top + y) * cell_width + left + x] = pixels[source_y * width + source_x];
            }
        }
    }
    cell
}

fn depth_outline_cell(rendered: &AircraftPreview) -> Vec<u8> {
    let silhouette = silhouette_pixels(&rendered.pixels, BACKDROP);
    let Some(bounds) = foreground_bounds(&silhouette, rendered.width, rendered.height) else {
        return vec![0u8; VIEW_WIDTH * VIEW_HEIGHT];
    };
    let (cropped_mask, cropped_width, cropped_height) =
        crop_pixels(&silhouette, rendered.width, bounds);
    let mut min_depth = u32::MAX;
    let mut max_depth = 0u32;
    for (index, &mask) in cropped_mask.iter().enumerate() {
        if mask == 0 {
            continue;
        }
        let x = index % cropped_width;
        let y = index / cropped_width;
        let source = (bounds.1 + y) * rendered.width + bounds.0 + x;
        let depth = rendered.depth[source];
        if depth != u32::MAX {
            min_depth = min_depth.min(depth);
            max_depth = max_depth.max(depth);
        }
    }
    let threshold = ((max_depth.saturating_sub(min_depth)) / 16).max(1);
    let mut outline = vec![0u8; cropped_mask.len()];
    for y in 0..cropped_height {
        for x in 0..cropped_width {
            let index = y * cropped_width + x;
            if cropped_mask[index] == 0 {
                continue;
            }
            let source_index = |x: usize, y: usize| {
                (bounds.1 + y) * rendered.width + bounds.0 + x
            };
            let depth = rendered.depth[source_index(x, y)];
            let mut edge = x == 0
                || y == 0
                || x + 1 == cropped_width
                || y + 1 == cropped_height
                || cropped_mask[y * cropped_width + x - 1] == 0
                || cropped_mask[y * cropped_width + x + 1] == 0
                || cropped_mask[(y - 1) * cropped_width + x] == 0
                || cropped_mask[(y + 1) * cropped_width + x] == 0;
            if !edge {
                for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx >= cropped_width || ny >= cropped_height {
                        continue;
                    }
                    if cropped_mask[ny * cropped_width + nx] != 0
                        && depth.abs_diff(rendered.depth[source_index(nx, ny)]) >= threshold
                    {
                        edge = true;
                    }
                }
            }
            if edge {
                outline[index] = 1;
            }
        }
    }
    fit_nearest(&outline, cropped_width, cropped_height, VIEW_WIDTH, VIEW_HEIGHT)
}

/// First-pass geometric subsystem classifier. Zone numbers here match the
/// oracle `DamageHealth` order minus one: 0 hull, 1 engine/rear, 2 rotor mast,
/// 3 avionics/nose, 4 armament, 5 stability/blades, 6 gear.
fn damage_zone_hit(zone: usize, top_view: bool, nx: f32, ny: f32) -> bool {
    match zone {
        0 => false,
        1 => {
            if top_view {
                nx >= 0.84
            } else {
                nx >= 0.84 && ny >= 0.25
            }
        }
        2 => !top_view && nx >= 0.34 && nx <= 0.58 && ny >= 0.34 && ny <= 0.60,
        3 => {
            if top_view {
                nx <= 0.14
            } else {
                nx <= 0.16 && ny >= 0.25 && ny <= 0.86
            }
        }
        4 => {
            if top_view {
                (nx >= 0.18 && nx <= 0.62 && (ny <= 0.18 || ny >= 0.82))
                    || (nx <= 0.09 && ny >= 0.42 && ny <= 0.58)
            } else {
                (nx <= 0.16 && ny >= 0.52) || (nx >= 0.20 && nx <= 0.62 && ny >= 0.74)
            }
        }
        5 => {
            if top_view {
                let ex = (nx - 0.38) / 0.11;
                let ey = (ny - 0.50) / 0.25;
                ex * ex + ey * ey <= 1.0
            } else {
                nx <= 0.82 && ny <= 0.32
            }
        }
        _ => !top_view && ny >= 0.68 && ((nx >= 0.16 && nx <= 0.38) || (nx >= 0.62 && nx <= 0.88)),
    }
}

fn classify_zones(depth_outline: &[u8], top_view: bool) -> Vec<u8> {
    let mut zones = vec![0u8; depth_outline.len()];
    let Some((left, top, right, bottom)) = foreground_bounds(depth_outline, VIEW_WIDTH, VIEW_HEIGHT)
    else {
        return zones;
    };
    let x_span = (right - left).max(1) as f32;
    let y_span = (bottom - top).max(1) as f32;
    for y in 0..VIEW_HEIGHT {
        for x in 0..VIEW_WIDTH {
            let index = y * VIEW_WIDTH + x;
            if depth_outline[index] == 0 {
                continue;
            }
            let nx = (x - left) as f32 / x_span;
            let ny = (y - top) as f32 / y_span;
            // Specific small systems claim their overlaps before the broader
            // positional regions; every remaining fuselage/panel edge is hull.
            let zone = if damage_zone_hit(6, top_view, nx, ny) {
                6
            } else if damage_zone_hit(4, top_view, nx, ny) {
                4
            } else if damage_zone_hit(5, top_view, nx, ny) {
                5
            } else if damage_zone_hit(2, top_view, nx, ny) {
                2
            } else if damage_zone_hit(3, top_view, nx, ny) {
                3
            } else if damage_zone_hit(1, top_view, nx, ny) {
                1
            } else {
                0
            };
            zones[index] = zone as u8 + 1;
        }
    }
    zones
}

fn embed_view(
    diagram: &mut AircraftDamageDiagram,
    zones: &[u8],
    bounds_x: i32,
    bounds_y: i32,
    bounds_width: i32,
    bounds_height: i32,
) {
    if bounds_width <= 0 || bounds_height <= 0 {
        return;
    }
    let scale = (bounds_width as f32 / VIEW_WIDTH as f32)
        .min(bounds_height as f32 / VIEW_HEIGHT as f32);
    let out_width = ((VIEW_WIDTH as f32 * scale).round() as i32).max(1);
    let out_height = ((VIEW_HEIGHT as f32 * scale).round() as i32).max(1);
    let left = bounds_x + (bounds_width - out_width) / 2;
    let top = bounds_y + (bounds_height - out_height) / 2;
    for y in 0..out_height {
        let source_y = ((y as f32) / scale) as usize;
        if source_y >= VIEW_HEIGHT {
            continue;
        }
        for x in 0..out_width {
            let source_x = ((x as f32) / scale) as usize;
            if source_x >= VIEW_WIDTH {
                continue;
            }
            let zone = zones[source_y * VIEW_WIDTH + source_x];
            if zone != 0 {
                diagram.add_point(zone, left + x, top + y);
            }
        }
    }
}

fn render_view(
    model: &PlayerModel,
    attitude: PreviewAttitude,
    rotor_angle: u32,
) -> Option<AircraftPreview> {
    render_player_model_preview(
        model,
        RENDER_WIDTH,
        RENDER_HEIGHT,
        BACKDROP,
        attitude,
        100,
        0,
        rotor_angle,
        true,
    )
}

/// Build the cached diagram for one non-Comanche ownship model. The two
/// attitudes and rotor-visibility choices are the same presentation inputs
/// used by the analysis preview sheets: plan view without rotor blades in the
/// upper half, profile view with blade geometry in the lower half.
pub(crate) fn build_player_damage_diagram(model: &PlayerModel) -> Option<AircraftDamageDiagram> {
    let top_attitude = PreviewAttitude {
        yaw: 0x4000_0000,
        pitch: 0,
        roll: 0x4000_0000,
        sink_fifths: 0,
        frame_body_only: false,
        draw_rotors: false,
    };
    let side_attitude = PreviewAttitude {
        yaw: 0x4000_0000,
        pitch: 0,
        roll: 0,
        sink_fifths: 0,
        frame_body_only: false,
        draw_rotors: true,
    };
    let mut diagram = AircraftDamageDiagram::new(DESIGN_WIDTH, DESIGN_HEIGHT);
    if let Some(rendered) = render_view(model, top_attitude, 0x0800_0000) {
        let outline = depth_outline_cell(&rendered);
        let zones = classify_zones(&outline, true);
        embed_view(&mut diagram, &zones, 20, 15, 600, 210);
    }
    if let Some(rendered) = render_view(model, side_attitude, 0) {
        let outline = depth_outline_cell(&rendered);
        let zones = classify_zones(&outline, false);
        embed_view(&mut diagram, &zones, 20, 235, 600, 200);
    }
    (!diagram.is_empty()).then_some(diagram)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_classifier_uses_oracle_subsystem_numbering() {
        assert_eq!(damage_zone_hit(1, true, 0.9, 0.5), true);
        assert_eq!(damage_zone_hit(1, true, 0.5, 0.5), false);
        assert_eq!(damage_zone_hit(3, false, 0.1, 0.5), true);
        assert_eq!(damage_zone_hit(5, false, 0.5, 0.2), true);
        assert_eq!(damage_zone_hit(6, false, 0.25, 0.8), true);
        assert_eq!(damage_zone_hit(6, true, 0.25, 0.8), false);
    }

    #[test]
    fn embedded_points_preserve_zone_numbers() {
        let mut zones = vec![0u8; VIEW_WIDTH * VIEW_HEIGHT];
        zones[10 * VIEW_WIDTH + 20] = 3;
        zones[100 * VIEW_WIDTH + 300] = 7;
        let mut diagram = AircraftDamageDiagram::new(DESIGN_WIDTH, DESIGN_HEIGHT);
        embed_view(&mut diagram, &zones, 20, 15, 600, 210);
        assert!(!diagram.zone_points[2].is_empty());
        assert!(!diagram.zone_points[6].is_empty());
        assert!(diagram.zone_points[0].is_empty());
    }

    #[test]
    #[ignore]
    fn apache_session_carries_generated_diagram_and_comanche_does_not() {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return;
        }
        let mut apache_vfs = crate::asset_stack::build_vfs(archive.to_str().unwrap());
        let apache = cg_aircraft::resolve_profile("apache").expect("apache roster profile");
        let (apache_session, _palette) =
            crate::mission_setup::build_mission_session_sized_with_loadout(
                &mut apache_vfs,
                "C1M1",
                320,
                200,
                None,
                apache,
            );
        assert!(apache_session.player_damage_diagram.is_some());

        let mut comanche_vfs = crate::asset_stack::build_vfs(archive.to_str().unwrap());
        let (comanche_session, _palette) =
            crate::mission_setup::build_mission_session_sized_with_loadout(
                &mut comanche_vfs,
                "C1M1",
                320,
                200,
                None,
                cg_core::VehicleProfile::COMANCHE,
            );
        assert!(comanche_session.player_damage_diagram.is_none());
    }

    #[test]
    #[ignore]
    fn runtime_damage_diagram_render_attempts() {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return;
        }
        let out_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../analysis/render-attempts");
        std::fs::create_dir_all(&out_dir).expect("render-attempts directory");
        let mut vfs = crate::asset_stack::build_vfs(archive.to_str().unwrap());
        let palette = crate::preflight_screens::build_menu_palette();
        let models = [
            ("apache", "APACHE.AI"),
            ("havoc", "HAVOC.AI"),
            ("hind", "HIND.AI"),
            ("tiger", "TIGER.AI"),
            ("rooivalk", "ROOIVALK.AI"),
            ("scobra", "SCOBRA.AI"),
            ("werewolf", "WEREWOLF.AI"),
            ("gazelle", "GAZELLE.AI"),
            ("blackhawk", "MH60BLCK.AI"),
            ("mi8", "MI8.AI"),
        ];
        let cell_width = 320usize;
        let cell_height = 240usize;
        for (id, model_asset) in models {
            let Some(model) = crate::mission_setup::load_player_model(
                &mut vfs,
                None,
                &palette,
                model_asset,
            ) else {
                continue;
            };
            let Some(diagram) = build_player_damage_diagram(&model) else {
                continue;
            };
            let mut sheet = vec![0u8; cell_width * 2 * cell_height * 4];
            for zone in 0..7usize {
                let mut health = crate::mfd::DamageHealth {
                    hull: 20,
                    engine: 10,
                    rotor: 10,
                    avionics: 10,
                    armament: 10,
                    stability: 10,
                    gear: 10,
                };
                match zone {
                    0 => health.hull = 5,
                    1 => health.engine = 5,
                    2 => health.rotor = 5,
                    3 => health.avionics = 5,
                    4 => health.armament = 5,
                    5 => health.stability = 8,
                    _ => health.gear = 5,
                }
                let mut frame = cg_render::Frame::new(cell_width, cell_height);
                crate::mfd::draw_aircraft_damage_page(
                    &mut frame,
                    crate::mfd::Rect {
                        x: 0,
                        y: 0,
                        w: cell_width as i32,
                        h: cell_height as i32,
                    },
                    health,
                    &diagram,
                    1,
                    2,
                    3,
                );
                let cell_x = (zone % 2) * cell_width;
                let cell_y = (zone / 2) * cell_height;
                for y in 0..cell_height {
                    let dst = (cell_y + y) * cell_width * 2 + cell_x;
                    let src = y * cell_width;
                    sheet[dst..dst + cell_width]
                        .copy_from_slice(&frame.pixels[src..src + cell_width]);
                }
            }
            let rgb: Vec<u8> = sheet
                .iter()
                .flat_map(|&pixel| match pixel {
                    1 => [35, 170, 35],
                    2 => [255, 190, 32],
                    3 => [220, 40, 32],
                    _ => [0, 0, 0],
                })
                .collect();
            let png = cg_harness::image_file::encode_png_rgb(cell_width * 2, cell_height * 4, &rgb)
                .expect("png encodes");
            std::fs::write(out_dir.join(format!("damage-runtime-{id}.png")), png)
                .expect("runtime damage png writes");
        }
    }
}
