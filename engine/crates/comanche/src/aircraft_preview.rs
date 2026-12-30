//! Aircraft-selection preview renderer: a static three-quarter portrait of
//! one flyable helicopter for the preflight aircraft page.
//!
//! The renderer reuses the exact ownship presentation the mission uses -
//! the byte-decoded COMA plot for the Comanche, the generic HELO/WOLF/CHIN
//! assembly articulation for every other airframe - driven by a synthetic
//! object parked at the origin with the editorial attitude the map-editor
//! unit preview uses (yaw 135 degrees, pitch -22.5 degrees). Gear and bays
//! stay stowed, rotors stay sharp: the portrait is the in-flight airframe,
//! not a parked aircraft.
//!
//! This is host menu presentation only. Nothing here touches simulation
//! state, and the synthetic object never enters an object arena.

use cg_asset::AssetSource;
use cg_render::Frame;

/// Oracle 16.16 one-foot object scale - the same model-to-world conversion
/// the mission render path and the map-editor preview share.
const OBJ_SCALE: i64 = 0x15555;

/// One rendered preview bitmap in the preflight menu's negotiated palette
/// index space, ready for a plain blit into the 640x480 framebuffer.
pub(crate) struct AircraftPreview {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) pixels: Vec<u8>,
    pub(crate) depth: Vec<u32>,
}

/// Camera attitude for the portrait in u32 full-circle units, applied as
/// the object's own attitude. `THREE_QUARTER` is the editorial front-corner
/// view the map-editor preview uses; `FRONT` is the nose-on loadout band
/// view.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PreviewAttitude {
    pub(crate) yaw: u32,
    pub(crate) pitch: u32,
    pub(crate) roll: u32,
    /// Vertical sink in fifths of the framing radius - the pitched
    /// three-quarter view drops the object so its top surface shows; the
    /// flat front-on band keeps it dead centered.
    pub(crate) sink_fifths: i64,
    /// Frame on the root body part alone instead of the whole assembly.
    /// The front-on band needs this: the rotor disk is edge-on there, so
    /// whole-assembly framing lets the blade radius shrink the fuselage
    /// to a speck. Rotor blades then run off the frame edges naturally,
    /// exactly like the oracle's loadout artwork.
    pub(crate) frame_body_only: bool,
    pub(crate) draw_rotors: bool,
}

impl PreviewAttitude {
    pub(crate) const THREE_QUARTER: Self = Self {
        yaw: 0x6000_0000,
        pitch: 0xF000_0000,
        roll: 0,
        sink_fifths: 2,
        frame_body_only: false,
        draw_rotors: true,
    };
    pub(crate) const FRONT: Self = Self {
        yaw: 0x8000_0000,
        pitch: 0,
        roll: 0,
        sink_fifths: 0,
        frame_body_only: true,
        draw_rotors: true,
    };
    /// Straight-down plan view for the loadout screen's large airframe
    /// render - the orientation the oracle's static artwork uses, nose
    /// toward the top of the frame with the rotor disk unfolded.
    pub(crate) const TOP: Self = Self {
        yaw: 0x8000_0000,
        pitch: 0xC000_0000,
        roll: 0,
        sink_fifths: 0,
        frame_body_only: false,
        draw_rotors: true,
    };
}

/// Render the helicopter type record's visual model into a small indexed
/// bitmap. `palette` is the preflight menu palette the bitmap blits into;
/// `backdrop` fills the pixels no geometry covers. Returns `None` when the
/// model fails to load - the menu page then simply shows no portrait.
/// `zoom_percent` scales the fitted camera distance (100 exactly frames
/// the airframe; larger backs off), `raise_percent` lifts the airframe in
/// frame by that fraction of its fitted radius.
pub(crate) fn render_aircraft_preview(
    assets: &mut dyn AssetSource,
    model_asset: &str,
    palette: &[[u8; 3]; 256],
    width: usize,
    height: usize,
    backdrop: u8,
    attitude: PreviewAttitude,
    zoom_percent: i64,
    raise_percent: i64,
    rotor_angle: u32,
    ground_contact_prev: bool,
) -> Option<AircraftPreview> {
    // No mission context at menu time: the neutral adaptation tuple keeps
    // colors unshifted, and the Green theater is parse_ai's default
    // fall-through for part selection.
    let model = crate::mission_setup::load_player_model(assets, None, palette, model_asset)?;
    render_player_model_preview(
        &model,
        width,
        height,
        backdrop,
        attitude,
        zoom_percent,
        raise_percent,
        rotor_angle,
        ground_contact_prev,
    )
}

/// Render an already-loaded player model with the same camera and articulation
/// inputs as [`render_aircraft_preview`]. Mission construction uses this to
/// derive presentation artifacts without loading the same `.AI` assembly twice.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_player_model_preview(
    model: &crate::mission_objects::PlayerModel,
    width: usize,
    height: usize,
    backdrop: u8,
    attitude: PreviewAttitude,
    zoom_percent: i64,
    raise_percent: i64,
    rotor_angle: u32,
    ground_contact_prev: bool,
) -> Option<AircraftPreview> {
    // Frame the airframe exactly like the map-editor unit preview: radius
    // covers scaled vertex extents, the camera backs off two radii, and the
    // object sinks so the pitched-down top surface shows.
    // Screen-space framing extents: vertices rotate through the portrait
    // attitude exactly like the vertex transform does, and only the
    // view-plane displacements count - depth extent must not shrink a
    // front-on airframe whose length points into the screen. Model raw
    // axes map x lateral, y longitudinal, z vertical into the transform
    // domain's (x, z, y) order.
    let mut extent_x = (i64::MAX, i64::MIN);
    let mut extent_y = (i64::MAX, i64::MIN);
    let mut accumulate = |part: &cg_asset::three_do::Model| {
        for vertex in &part.vertices {
            let scaled_x = (i64::from(vertex.x) * OBJ_SCALE) >> 16;
            let scaled_z = (i64::from(vertex.y) * OBJ_SCALE) >> 16;
            let scaled_y = (i64::from(vertex.z) * OBJ_SCALE) >> 16;
            let (screen_x, _depth, screen_y) = crate::mission_objects::attitude_rotate_offset(
                scaled_x,
                scaled_z,
                scaled_y,
                attitude.pitch,
                attitude.roll,
                attitude.yaw,
            );
            extent_x.0 = extent_x.0.min(screen_x);
            extent_x.1 = extent_x.1.max(screen_x);
            extent_y.0 = extent_y.0.min(screen_y);
            extent_y.1 = extent_y.1.max(screen_y);
        }
    };
    match &model.kind {
        crate::mission_objects::PlayerModelKind::Coma(parts) => {
            if attitude.frame_body_only {
                if let Some(body) = parts.first() {
                    accumulate(body);
                }
            } else {
                for (part_index, part) in parts.iter().enumerate() {
                    if !attitude.draw_rotors && matches!(part_index, 1..=3) {
                        continue;
                    }
                    accumulate(part);
                }
            }
        }
        crate::mission_objects::PlayerModelKind::Assembly { parts, .. } => {
            if attitude.frame_body_only {
                if let Some(body) = parts.first() {
                    accumulate(&body.model);
                }
            } else {
                for part in parts {
                    if !attitude.draw_rotors
                        && matches!(
                            part.assembly.role,
                            cg_mission::AssemblyRole::MainRotor { .. }
                                | cg_mission::AssemblyRole::TailRotor { .. }
                                | cg_mission::AssemblyRole::CoaxialRotor { .. }
                        )
                    {
                        continue;
                    }
                    accumulate(&part.model);
                }
            }
        }
    }
    if extent_x.0 > extent_x.1 || extent_y.0 > extent_y.1 {
        return None;
    }
    // Fit the limiting frame dimension with the editor preview's
    // two-radii margin. Horizontal fit backs off inside the 45-degree
    // half-FOV; vertical fit scales by the frame aspect because the
    // isotropic projection's vertical half-angle is atan(h/w). Wide-short
    // frames like the loadout band are vertically limited, so the
    // airframe fits the strip height and centers with empty width beside
    // it - exactly where the hardpoint ordnance sprites overlay.
    let radius_x = (extent_x.1 - extent_x.0) / 2;
    let radius_y = (extent_y.1 - extent_y.0) / 2;
    let center_x = (extent_x.0 + extent_x.1) / 2;
    let center_y = (extent_y.0 + extent_y.1) / 2;
    let camera_distance = ((radius_x * 2)
        .max(radius_y * 6 / 5 * width as i64 / height as i64)
        .clamp(25 * OBJ_SCALE, 400 * OBJ_SCALE))
        * zoom_percent.max(1)
        / 100;
    let radius = radius_x.max(radius_y);
    let sink_offset = radius * attitude.sink_fifths / 5;
    let raise_offset = radius * raise_percent / 100;

    // The synthetic portrait object: editorial three-quarter attitude, no
    // rotor spin, no lift (sharp rotor meshes), gear/bay rails at zero so
    // the airframe reads as a clean in-flight machine. World placement puts
    // the object in front of the origin camera along its forward axis.
    let mut object = cg_core::Object {
        generation: 0,
        alive: true,
        behavior: cg_core::object::Behavior::Helicopter,
        unit: None,
        x: -center_x,
        z: -camera_distance,
        alt: -center_y - sink_offset + raise_offset,
        flags: 0,
        damage: 0,
        hull: 0,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: attitude.pitch,
        yaw: attitude.yaw,
        roll: attitude.roll,
        rotor: 0,
        blast_radius: 0,
        dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
    };
    object.dynamics.lift_inst = 0;
    object.dynamics.rotor_angle = rotor_angle;
    object.dynamics.ground_contact_prev = ground_contact_prev;

    let mut frame = Frame::new(width, height);
    for depth in frame.depth.iter_mut() {
        *depth = u32::MAX;
    }
    for pixel in frame.pixels.iter_mut() {
        *pixel = backdrop;
    }
    let camera = cg_render::poly::PolyCamera {
        x: 0,
        y: 0,
        z: 0,
        yaw: 0,
        object_lighting: None,
        // Isotropic projection: the editor preview derives the vertical
        // focal from the frame height, which vertically compresses wide-
        // aspect frames like the loadout band into illegibility. Matching
        // the vertical focal to the horizontal one keeps the airframe's
        // proportions true at any aspect; at near-4:3 the two recipes
        // coincide anyway.
        kx: 128 * width as i64,
        ky: -128 * width as i64,
        center_x8: (width * 128) as i64,
        center_y8: (height * 128) as i64,
        shear_pivot_y8: (height * 128) as i64,
        depth_scale: cg_render::voxel::DEFAULT_OBJECT_DEPTH_SCALE,
        pitch_roll_cos: 1 << 30,
        roll_shear_a: 0,
        roll_shear_b: 0,
    };
    crate::mission_objects::render_player_ownship(
        &mut frame,
        &model,
        &object,
        0,
        false,
        &camera,
        None,
        0,
        0,
        attitude.draw_rotors,
        None,
    );
    Some(AircraftPreview {
        width,
        height,
        pixels: frame.pixels,
        depth: frame.depth,
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn encode_indexed_png(
        width: usize,
        height: usize,
        pixels: &[u8],
        palette: &[[u8; 3]; 256],
    ) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(pixels.len() * 3);
        for &index in pixels {
            rgb.extend_from_slice(&palette[index as usize]);
        }
        cg_harness::image_file::encode_png_rgb(width, height, &rgb).expect("png encodes")
    }

    fn write_png(path: &Path, width: usize, height: usize, rgb: &[u8]) {
        let png = cg_harness::image_file::encode_png_rgb(width, height, rgb).expect("png encodes");
        std::fs::write(path, png).expect("png writes");
    }

    fn silhouette_pixels(pixels: &[u8], backdrop: u8) -> Vec<u8> {
        pixels
            .iter()
            .map(|&pixel| u8::from(pixel != backdrop))
            .collect()
    }

    fn foreground_bounds(pixels: &[u8], width: usize, height: usize) -> Option<(usize, usize, usize, usize)> {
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

    fn outline_pixels(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
        let mut outline = vec![0u8; pixels.len()];
        for y in 0..height {
            for x in 0..width {
                if pixels[y * width + x] == 0 {
                    continue;
                }
                let edge = x == 0
                    || y == 0
                    || x + 1 == width
                    || y + 1 == height
                    || pixels[y * width + x - 1] == 0
                    || pixels[y * width + x + 1] == 0
                    || pixels[(y - 1) * width + x] == 0
                    || pixels[(y + 1) * width + x] == 0;
                if edge {
                    outline[y * width + x] = 1;
                }
            }
        }
        outline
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

    fn outline_cell(rendered: &super::AircraftPreview, backdrop: u8, cell_width: usize, cell_height: usize) -> Vec<u8> {
        let silhouette = silhouette_pixels(&rendered.pixels, backdrop);
        let Some(bounds) = foreground_bounds(&silhouette, rendered.width, rendered.height) else {
            return vec![0u8; cell_width * cell_height];
        };
        let (cropped, cropped_width, cropped_height) = crop_pixels(&silhouette, rendered.width, bounds);
        let outline = outline_pixels(&cropped, cropped_width, cropped_height);
        fit_nearest(&outline, cropped_width, cropped_height, cell_width, cell_height)
    }

    fn detail_outline_cell(
        rendered: &super::AircraftPreview,
        backdrop: u8,
        palette: &[[u8; 3]; 256],
        cell_width: usize,
        cell_height: usize,
        threshold: i32,
    ) -> Vec<u8> {
        let silhouette = silhouette_pixels(&rendered.pixels, backdrop);
        let Some(bounds) = foreground_bounds(&silhouette, rendered.width, rendered.height) else {
            return vec![0u8; cell_width * cell_height];
        };
        let (cropped_mask, cropped_width, cropped_height) = crop_pixels(&silhouette, rendered.width, bounds);
        let (cropped_colors, _, _) = crop_pixels(&rendered.pixels, rendered.width, bounds);
        let luminance = |pixel: u8| {
            let rgb = palette[pixel as usize];
            i32::from(rgb[0]) * 3 + i32::from(rgb[1]) * 6 + i32::from(rgb[2])
        };
        let mut outline = vec![0u8; cropped_mask.len()];
        for y in 0..cropped_height {
            for x in 0..cropped_width {
                let index = y * cropped_width + x;
                if cropped_mask[index] == 0 {
                    continue;
                }
                let mut edge = x == 0
                    || y == 0
                    || x + 1 == cropped_width
                    || y + 1 == cropped_height
                    || cropped_mask[y * cropped_width + x - 1] == 0
                    || cropped_mask[y * cropped_width + x + 1] == 0
                    || cropped_mask[(y - 1) * cropped_width + x] == 0
                    || cropped_mask[(y + 1) * cropped_width + x] == 0;
                if !edge {
                    let center = luminance(cropped_colors[index]);
                    for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                        let nx = x + dx;
                        let ny = y + dy;
                        if nx >= cropped_width || ny >= cropped_height {
                            continue;
                        }
                        let neighbor = ny * cropped_width + nx;
                        if cropped_mask[neighbor] != 0
                            && (center - luminance(cropped_colors[neighbor])).abs() >= threshold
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
        fit_nearest(&outline, cropped_width, cropped_height, cell_width, cell_height)
    }

    fn depth_outline_cell(
        rendered: &super::AircraftPreview,
        backdrop: u8,
        cell_width: usize,
        cell_height: usize,
        range_divisor: u32,
    ) -> Vec<u8> {
        let silhouette = silhouette_pixels(&rendered.pixels, backdrop);
        let Some(bounds) = foreground_bounds(&silhouette, rendered.width, rendered.height) else {
            return vec![0u8; cell_width * cell_height];
        };
        let (cropped_mask, cropped_width, cropped_height) = crop_pixels(&silhouette, rendered.width, bounds);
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
        let threshold = ((max_depth - min_depth) / range_divisor.max(1)).max(1);
        let mut outline = vec![0u8; cropped_mask.len()];
        for y in 0..cropped_height {
            for x in 0..cropped_width {
                let index = y * cropped_width + x;
                if cropped_mask[index] == 0 {
                    continue;
                }
                let source_index = |x: usize, y: usize| (bounds.1 + y) * rendered.width + bounds.0 + x;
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
        fit_nearest(&outline, cropped_width, cropped_height, cell_width, cell_height)
    }

    fn damage_zone_hit(zone: usize, view: &str, nx: f32, ny: f32) -> bool {
        let top = view == "top";
        match zone {
            0 => false,
            1 => {
                if top {
                    nx >= 0.84
                } else {
                    nx >= 0.84 && ny >= 0.25
                }
            }
            2 => {
                !top && nx >= 0.34 && nx <= 0.58 && ny >= 0.34 && ny <= 0.60
            }
            3 => {
                if top {
                    nx <= 0.14
                } else {
                    nx <= 0.16 && ny >= 0.25 && ny <= 0.86
                }
            }
            4 => {
                if top {
                    (nx >= 0.18 && nx <= 0.62 && (ny <= 0.18 || ny >= 0.82))
                        || (nx <= 0.09 && ny >= 0.42 && ny <= 0.58)
                } else {
                    (nx <= 0.16 && ny >= 0.52) || (nx >= 0.20 && nx <= 0.62 && ny >= 0.74)
                }
            }
            5 => {
                if top {
                    let ex = (nx - 0.38) / 0.11;
                    let ey = (ny - 0.50) / 0.25;
                    ex * ex + ey * ey <= 1.0
                } else {
                    nx <= 0.82 && ny <= 0.32
                }
            }
            _ => {
                !top && ny >= 0.68 && ((nx >= 0.16 && nx <= 0.38) || (nx >= 0.62 && nx <= 0.88))
            }
        }
    }

    fn damage_zone_cell(
        depth_outline: &[u8],
        hull_outline: &[u8],
        width: usize,
        height: usize,
        view: &str,
        zone: usize,
    ) -> Vec<u8> {
        let mut cell = vec![0u8; depth_outline.len()];
        let Some((left, top, right, bottom)) = foreground_bounds(depth_outline, width, height) else {
            return cell;
        };
        let x_span = (right - left).max(1) as f32;
        let y_span = (bottom - top).max(1) as f32;
        for y in 0..height {
            for x in 0..width {
                let index = y * width + x;
                if depth_outline[index] == 0 {
                    continue;
                }
                let nx = (x - left) as f32 / x_span;
                let ny = (y - top) as f32 / y_span;
                let highlighted = if zone == 0 {
                    hull_outline[index] != 0 && !(view == "side" && nx <= 0.82 && ny <= 0.32)
                } else {
                    damage_zone_hit(zone, view, nx, ny)
                };
                cell[index] = if highlighted { 2 } else { 1 };
            }
        }
        cell
    }

    fn write_damage_zones_png(path: &Path, width: usize, height: usize, pixels: &[u8]) {
        let rgb: Vec<u8> = pixels
            .iter()
            .flat_map(|&pixel| match pixel {
                1 => [35, 170, 35],
                2 => [255, 190, 32],
                _ => [0, 0, 0],
            })
            .collect();
        write_png(path, width, height, &rgb);
    }

    fn paste_cell(
        sheet: &mut [u8],
        sheet_width: usize,
        cell: &[u8],
        cell_width: usize,
        cell_height: usize,
        cell_x: usize,
        cell_y: usize,
    ) {
        for row in 0..cell_height {
            let dst = (cell_y + row) * sheet_width + cell_x;
            let src = row * cell_width;
            sheet[dst..dst + cell_width].copy_from_slice(&cell[src..src + cell_width]);
        }
    }

    fn render_pose(
        vfs: &mut dyn cg_asset::AssetSource,
        model_asset: &str,
        palette: &[[u8; 3]; 256],
        attitude: super::PreviewAttitude,
        rotor_angle: u32,
    ) -> Option<super::AircraftPreview> {
        super::render_aircraft_preview(
            vfs,
            model_asset,
            palette,
            640,
            400,
            18,
            attitude,
            100,
            0,
            rotor_angle,
            true,
        )
    }

    fn render_attempt_dir() -> PathBuf {
        let out_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../analysis/render-attempts");
        std::fs::create_dir_all(&out_dir).expect("render-attempts directory");
        out_dir
    }

    fn write_damage_reference(out_dir: &Path) {
        let mut frame = cg_render::Frame::new(640, 480);
        let health = crate::mfd::DamageHealth {
            hull: 20,
            engine: 10,
            rotor: 10,
            avionics: 10,
            armament: 10,
            stability: 10,
            gear: 10,
        };
        crate::mfd::draw_damage_page(
            &mut frame,
            crate::mfd::Rect { x: 0, y: 0, w: 640, h: 480 },
            health,
            true,
            1,
            1,
            1,
        );
        let mut rgb = Vec::with_capacity(frame.pixels.len() * 3);
        for pixel in frame.pixels {
            rgb.extend_from_slice(&if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] });
        }
        write_png(&out_dir.join("mfd-damage-reference.png"), 640, 480, &rgb);
    }

    #[test]
    #[ignore]
    fn damage_outline_render_attempts() {
        let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return;
        }
        let out_dir = render_attempt_dir();
        write_damage_reference(&out_dir);
        let mut vfs = crate::asset_stack::build_vfs(archive.to_str().unwrap());
        let palette = crate::preflight_screens::build_menu_palette();

        let mut probe_cells = Vec::new();
        let probe_width = 320usize;
        let probe_height = 170usize;
        let probes = [
            ("top-p000-y090-r090", 0x4000_0000, 0, 0x4000_0000),
            ("top-p000-y270-r090", 0xC000_0000, 0, 0x4000_0000),
            ("top-p000-y090-r270", 0x4000_0000, 0, 0xC000_0000),
            ("top-p000-y270-r270", 0xC000_0000, 0, 0xC000_0000),
            ("top-p180-y090-r090", 0x4000_0000, 0x8000_0000, 0x4000_0000),
            ("top-p180-y270-r090", 0xC000_0000, 0x8000_0000, 0x4000_0000),
            ("top-p180-y090-r270", 0x4000_0000, 0x8000_0000, 0xC000_0000),
            ("top-p180-y270-r270", 0xC000_0000, 0x8000_0000, 0xC000_0000),
            ("side-y000-p000", 0, 0, 0),
            ("side-y090-p000", 0x4000_0000, 0, 0),
            ("side-y180-p000", 0x8000_0000, 0, 0),
            ("side-y270-p000", 0xC000_0000, 0, 0),
        ];
        for (name, yaw, pitch, roll) in probes {
            let attitude = super::PreviewAttitude {
                yaw,
                pitch,
                roll,
                sink_fifths: 0,
                frame_body_only: false,
                draw_rotors: true,
            };
            let Some(rendered) = render_pose(&mut vfs, "PLAYER.AI", &palette, attitude, 0) else {
                continue;
            };
            let outline = outline_cell(&rendered, 18, probe_width, probe_height);
            probe_cells.push(outline.clone());
            let mut rgb = Vec::with_capacity(outline.len() * 3);
            for pixel in outline {
                rgb.extend_from_slice(&if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] });
            }
            write_png(&out_dir.join(format!("comanche-probe-{name}.png")), probe_width, probe_height, &rgb);
        }
        let columns = 4usize;
        let rows = probe_cells.len().div_ceil(columns);
        let mut probe_sheet = vec![0u8; probe_width * columns * probe_height * rows];
        for (index, cell) in probe_cells.iter().enumerate() {
            paste_cell(
                &mut probe_sheet,
                probe_width * columns,
                cell,
                probe_width,
                probe_height,
                (index % columns) * probe_width,
                (index / columns) * probe_height,
            );
        }
        let probe_rgb: Vec<u8> = probe_sheet
            .iter()
            .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
            .collect();
        write_png(
            &out_dir.join("comanche-orientation-probes.png"),
            probe_width * columns,
            probe_height * rows,
            &probe_rgb,
        );

        let rotor_attitude = super::PreviewAttitude {
            yaw: 0x4000_0000,
            pitch: 0,
            roll: 0x4000_0000,
            sink_fifths: 0,
            frame_body_only: false,
            draw_rotors: true,
        };
        let rotor_angles = [
            0,
            0x0200_0000,
            0x0400_0000,
            0x0600_0000,
            0x0800_0000,
        ];
        let mut rotor_cells = Vec::new();
        for (index, rotor_angle) in rotor_angles.iter().copied().enumerate() {
            let Some(rendered) = render_pose(&mut vfs, "PLAYER.AI", &palette, rotor_attitude, rotor_angle) else {
                continue;
            };
            let outline = outline_cell(&rendered, 18, probe_width, probe_height);
            rotor_cells.push(outline.clone());
            let rgb: Vec<u8> = outline
                .iter()
                .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
                .collect();
            write_png(
                &out_dir.join(format!("comanche-rotor-probe-{index}.png")),
                probe_width,
                probe_height,
                &rgb,
            );
        }
        let mut rotor_sheet = vec![0u8; probe_width * rotor_cells.len() * probe_height];
        for (index, cell) in rotor_cells.iter().enumerate() {
            paste_cell(
                &mut rotor_sheet,
                probe_width * rotor_cells.len(),
                cell,
                probe_width,
                probe_height,
                index * probe_width,
                0,
            );
        }
        let rotor_rgb: Vec<u8> = rotor_sheet
            .iter()
            .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
            .collect();
        write_png(
            &out_dir.join("comanche-rotor-probes.png"),
            probe_width * rotor_cells.len(),
            probe_height,
            &rotor_rgb,
        );

        let detail_views = [
            (
                "top",
                super::PreviewAttitude {
                    draw_rotors: false,
                    ..rotor_attitude
                },
                0x0800_0000u32,
            ),
            (
                "side",
                super::PreviewAttitude {
                    yaw: 0x4000_0000,
                    pitch: 0,
                    roll: 0,
                    sink_fifths: 0,
                    frame_body_only: false,
                    draw_rotors: true,
                },
                0u32,
            ),
        ];
        let detail_thresholds = [24, 48, 72];
        let mut detail_sheet = vec![0u8; probe_width * 3 * probe_height * 2];
        for (row, (view, attitude, rotor_angle)) in detail_views.iter().enumerate() {
            let Some(rendered) = render_pose(&mut vfs, "PLAYER.AI", &palette, *attitude, *rotor_angle) else {
                continue;
            };
            for (column, threshold) in detail_thresholds.iter().copied().enumerate() {
                let outline = detail_outline_cell(
                    &rendered,
                    18,
                    &palette,
                    probe_width,
                    probe_height,
                    threshold,
                );
                paste_cell(
                    &mut detail_sheet,
                    probe_width * 3,
                    &outline,
                    probe_width,
                    probe_height,
                    column * probe_width,
                    row * probe_height,
                );
                let rgb: Vec<u8> = outline
                    .iter()
                    .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
                    .collect();
                write_png(
                    &out_dir.join(format!("comanche-detail-{view}-t{threshold}.png")),
                    probe_width,
                    probe_height,
                    &rgb,
                );
            }
        }
        let detail_rgb: Vec<u8> = detail_sheet
            .iter()
            .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
            .collect();
        write_png(
            &out_dir.join("comanche-detail-thresholds.png"),
            probe_width * 3,
            probe_height * 2,
            &detail_rgb,
        );

        let depth_divisors = [16u32, 32, 64];
        let mut depth_sheet = vec![0u8; probe_width * 3 * probe_height * 2];
        for (row, (view, attitude, rotor_angle)) in detail_views.iter().enumerate() {
            let Some(rendered) = render_pose(&mut vfs, "PLAYER.AI", &palette, *attitude, *rotor_angle) else {
                continue;
            };
            for (column, divisor) in depth_divisors.iter().copied().enumerate() {
                let outline = depth_outline_cell(&rendered, 18, probe_width, probe_height, divisor);
                paste_cell(
                    &mut depth_sheet,
                    probe_width * 3,
                    &outline,
                    probe_width,
                    probe_height,
                    column * probe_width,
                    row * probe_height,
                );
                let rgb: Vec<u8> = outline
                    .iter()
                    .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
                    .collect();
                write_png(
                    &out_dir.join(format!("comanche-depth-{view}-d{divisor}.png")),
                    probe_width,
                    probe_height,
                    &rgb,
                );
            }
        }
        let depth_rgb: Vec<u8> = depth_sheet
            .iter()
            .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
            .collect();
        write_png(
            &out_dir.join("comanche-depth-thresholds.png"),
            probe_width * 3,
            probe_height * 2,
            &depth_rgb,
        );

        let models = [
            ("comanche", "PLAYER.AI"),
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
        let cell_width = 560usize;
        let cell_height = 180usize;
        let views = [
            (
                "top",
                super::PreviewAttitude {
                    yaw: 0x4000_0000,
                    pitch: 0,
                    roll: 0x4000_0000,
                    sink_fifths: 0,
                    frame_body_only: false,
                    draw_rotors: false,
                },
                0x0800_0000u32,
            ),
            (
                "side",
                super::PreviewAttitude {
                    yaw: 0x4000_0000,
                    pitch: 0,
                    roll: 0,
                    sink_fifths: 0,
                    frame_body_only: false,
                    draw_rotors: true,
                },
                0u32,
            ),
        ];
        let zone_names = ["hull", "fantail-engine", "rotor-mast", "avionics-nose", "armament", "stability-rotor", "gear"];
        let sheet_cells = cell_width * 2 * cell_height * models.len();
        let mut sheet = vec![0u8; sheet_cells];
        let mut depth_sheet = vec![0u8; sheet_cells];
        let mut zone_sheets = vec![vec![0u8; sheet_cells]; zone_names.len()];
        for (row, (id, model_asset)) in models.iter().enumerate() {
            let mut aircraft_zone_sheet = vec![0u8; cell_width * 2 * cell_height * zone_names.len()];
            let mut zone_examples = vec![vec![0u8; cell_width * cell_height]; zone_names.len() * 2];
            for (column, (view, attitude, rotor_angle)) in views.iter().enumerate() {
                let Some(rendered) = render_pose(&mut vfs, model_asset, &palette, *attitude, *rotor_angle) else {
                    eprintln!("{model_asset}: no render");
                    continue;
                };
                let outline = outline_cell(&rendered, 18, cell_width, cell_height);
                paste_cell(
                    &mut sheet,
                    cell_width * 2,
                    &outline,
                    cell_width,
                    cell_height,
                    column * cell_width,
                    row * cell_height,
                );
                let depth_outline = depth_outline_cell(&rendered, 18, cell_width, cell_height, 16);
                paste_cell(
                    &mut depth_sheet,
                    cell_width * 2,
                    &depth_outline,
                    cell_width,
                    cell_height,
                    column * cell_width,
                    row * cell_height,
                );
                for zone in 0..zone_names.len() {
                    let zone_cell = damage_zone_cell(
                        &depth_outline,
                        &outline,
                        cell_width,
                        cell_height,
                        view,
                        zone,
                    );
                    zone_examples[zone * 2 + column] = zone_cell.clone();
                    paste_cell(
                        &mut zone_sheets[zone],
                        cell_width * 2,
                        &zone_cell,
                        cell_width,
                        cell_height,
                        column * cell_width,
                        row * cell_height,
                    );
                    paste_cell(
                        &mut aircraft_zone_sheet,
                        cell_width * 2,
                        &zone_cell,
                        cell_width,
                        cell_height,
                        column * cell_width,
                        zone * cell_height,
                    );
                }
                let png = encode_indexed_png(cell_width, cell_height, &outline, &[[0, 0, 0], [80, 255, 80], [0, 0, 0]].into_iter().chain(std::iter::repeat([0, 0, 0])).take(256).collect::<Vec<_>>().try_into().unwrap());
                std::fs::write(out_dir.join(format!("damage-outline-{id}-{view}.png")), png)
                    .expect("outline png writes");
                let depth_png = encode_indexed_png(cell_width, cell_height, &depth_outline, &[[0, 0, 0], [80, 255, 80], [0, 0, 0]].into_iter().chain(std::iter::repeat([0, 0, 0])).take(256).collect::<Vec<_>>().try_into().unwrap());
                std::fs::write(out_dir.join(format!("damage-outline-depth-{id}-{view}.png")), depth_png)
                    .expect("depth outline png writes");
            }
            for (zone, zone_name) in zone_names.iter().enumerate() {
                let mut example = vec![0u8; cell_width * 2 * cell_height];
                paste_cell(
                    &mut example,
                    cell_width * 2,
                    &zone_examples[zone * 2],
                    cell_width,
                    cell_height,
                    0,
                    0,
                );
                paste_cell(
                    &mut example,
                    cell_width * 2,
                    &zone_examples[zone * 2 + 1],
                    cell_width,
                    cell_height,
                    cell_width,
                    0,
                );
                write_damage_zones_png(
                    &out_dir.join(format!("damage-example-{id}-{zone_name}.png")),
                    cell_width * 2,
                    cell_height,
                    &example,
                );
            }
            write_damage_zones_png(
                &out_dir.join(format!("damage-zones-{id}.png")),
                cell_width * 2,
                cell_height * zone_names.len(),
                &aircraft_zone_sheet,
            );
        }
        let sheet_rgb: Vec<u8> = sheet
            .iter()
            .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
            .collect();
        write_png(
            &out_dir.join("damage-outline-contact-sheet.png"),
            cell_width * 2,
            cell_height * models.len(),
            &sheet_rgb,
        );
        let depth_sheet_rgb: Vec<u8> = depth_sheet
            .iter()
            .flat_map(|&pixel| if pixel == 0 { [0, 0, 0] } else { [80, 255, 80] })
            .collect();
        write_png(
            &out_dir.join("damage-outline-depth-contact-sheet.png"),
            cell_width * 2,
            cell_height * models.len(),
            &depth_sheet_rgb,
        );
        for (zone, zone_sheet) in zone_sheets.iter().enumerate() {
            write_damage_zones_png(
                &out_dir.join(format!("damage-zone-{}-contact-sheet.png", zone_names[zone])),
                cell_width * 2,
                cell_height * models.len(),
                zone_sheet,
            );
        }
    }

    /// Manual orientation-verification harness: renders each flyable
    /// airframe at eight yaw steps (pitch zero) into one contact-sheet PNG
    /// per airframe under `analysis/`, so the FRONT/THREE_QUARTER attitude
    /// constants are validated against the actual geometry rather than
    /// guessed. Ignored by default; run explicitly with the asset-tests
    /// feature and a game install present:
    ///
    /// ```text
    /// cargo test -p comanche --release --features asset-tests \
    ///     aircraft_preview_orientation -- --ignored
    /// ```
    #[test]
    #[ignore]
    fn aircraft_preview_orientation_contact_sheets() {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return;
        }
        let out_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../analysis");
        std::fs::create_dir_all(&out_dir).expect("analysis directory");
        let mut vfs = crate::asset_stack::build_vfs(archive.to_str().unwrap());
        let palette = crate::preflight_screens::build_menu_palette();
        for model_asset in ["PLAYER.AI", "APACHE.AI"] {
            let cell_w = 200usize;
            let cell_h = 150usize;
            let mut sheet = vec![0u8; cell_w * 4 * cell_h * 2];
            for step in 0..8usize {
                // 0x2000_0000 is exactly one eighth of the u32 full circle:
                // steps run 0, 45, 90, ... 315 degrees.
                let attitude = super::PreviewAttitude {
                    yaw: (step as u32).wrapping_mul(0x2000_0000),
                    pitch: 0,
                    roll: 0,
                    sink_fifths: 2,
                    frame_body_only: false,
                    draw_rotors: true,
                };
                let Some(rendered) = super::render_aircraft_preview(
                    &mut vfs,
                    model_asset,
                    &palette,
                    cell_w,
                    cell_h,
                    18,
                    attitude,
                    100,
                    0,
                    0,
                    false,
                ) else {
                    eprintln!("{model_asset}: no render at yaw step {step}");
                    continue;
                };
                let cell_x = (step % 4) * cell_w;
                let cell_y = (step / 4) * cell_h;
                for row in 0..cell_h {
                    let dest = (cell_y + row) * cell_w * 4 + cell_x;
                    let src = row * cell_w;
                    sheet[dest..dest + cell_w]
                        .copy_from_slice(&rendered.pixels[src..src + cell_w]);
                }
            }
            // Palette-indexed sheet → RGB PNG. Rows go 0..7 counterclockwise
            // in u32 full-circle eighths: 0, 45, 90, ... 315 degrees.
            let mut rgb = Vec::with_capacity(sheet.len() * 3);
            for &index in &sheet {
                rgb.extend_from_slice(&palette[index as usize]);
            }
            let png = cg_harness::image_file::encode_png_rgb(cell_w * 4, cell_h * 2, &rgb)
                .expect("png encodes");
            let stem = model_asset.trim_end_matches(".AI").to_ascii_lowercase();
            std::fs::write(out_dir.join(format!("aircraft-yaw-sweep-{stem}.png")), png)
                .expect("contact sheet writes");
            // The loadout band itself, plus a 2x magnification for legibility.
            if let Some(band) = super::render_aircraft_preview(
                &mut vfs,
                model_asset,
                &palette,
                369,
                58,
                18,
                super::PreviewAttitude::FRONT,
                100,
                0,
                0,
                false,
            ) {
                let mut magnified = vec![0u8; band.width * 2 * band.height * 2];
                for row in 0..band.height * 2 {
                    for column in 0..band.width * 2 {
                        magnified[row * band.width * 2 + column] =
                            band.pixels[(row / 2) * band.width + column / 2];
                    }
                }
                let mut rgb = Vec::with_capacity(magnified.len() * 3);
                for &index in &magnified {
                    rgb.extend_from_slice(&palette[index as usize]);
                }
                let png = cg_harness::image_file::encode_png_rgb(
                    band.width * 2,
                    band.height * 2,
                    &rgb,
                )
                .expect("png encodes");
                std::fs::write(out_dir.join(format!("aircraft-band-{stem}.png")), png)
                    .expect("band sheet writes");
            }
            // The loadout plan view at its screen size, for orientation
            // verification against the oracle's static artwork.
            if let Some(top) = super::render_aircraft_preview(
                &mut vfs,
                model_asset,
                &palette,
                476,
                403,
                18,
                super::PreviewAttitude::TOP,
                100,
                0,
                0,
                false,
            ) {
                let mut rgb = Vec::with_capacity(top.pixels.len() * 3);
                for &index in &top.pixels {
                    rgb.extend_from_slice(&palette[index as usize]);
                }
                let png = cg_harness::image_file::encode_png_rgb(top.width, top.height, &rgb)
                    .expect("png encodes");
                std::fs::write(out_dir.join(format!("aircraft-top-{stem}.png")), png)
                    .expect("top sheet writes");
            }
        }
    }
}
