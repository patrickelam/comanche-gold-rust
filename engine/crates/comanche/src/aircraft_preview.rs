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
}

impl PreviewAttitude {
    pub(crate) const THREE_QUARTER: Self = Self {
        yaw: 0x6000_0000,
        pitch: 0xF000_0000,
        roll: 0,
        sink_fifths: 2,
        frame_body_only: false,
    };
    pub(crate) const FRONT: Self = Self {
        yaw: 0x8000_0000,
        pitch: 0,
        roll: 0,
        sink_fifths: 0,
        frame_body_only: true,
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
) -> Option<AircraftPreview> {
    // No mission context at menu time: the neutral adaptation tuple keeps
    // colors unshifted, and the Green theater is parse_ai's default
    // fall-through for part selection.
    let model = crate::mission_setup::load_player_model(assets, None, palette, model_asset)?;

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
                for part in parts {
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
    object.dynamics.rotor_angle = 0;
    object.dynamics.ground_contact_prev = false;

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
    );
    Some(AircraftPreview {
        width,
        height,
        pixels: frame.pixels,
    })
}

#[cfg(test)]
mod tests {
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
