//! Unit preview renderer: parses a unit's `.AI` record, expands the
//! high-detail plot assembly exactly like the mission render path
//! (`plot_assembly` + `assembly_joint` + `attachment_displacement`), and
//! rasterizes each part through `cg_render::poly` at a fixed oblique
//! framing — the "back off a few feet, three-quarter view" thumbnail the
//! editor shows in the Selection inspector.

use cg_asset::AssetSource;
use cg_mission::{AssemblyPart, Theater, TransformEntry};
use cg_render::poly::{self, AttitudeEntry, Instance, PolyCamera};
use cg_render::Frame;

/// Default preview frame. The browser downsamples the PNG into the
/// inspector's CSS box, so rendering well above the display size is what
/// keeps the model's rasterized edges smooth; 2x the original 320x200
/// thumbnail is the ship default.
pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 400;
/// Oracle 16.16 one-foot object scale.
const OBJ_SCALE: i64 = 0x15555;

/// Camera attitude for the preview: u32 full-circle angles applied to the
/// root transform entry. `Default` is the editorial 3/4 view (front corner,
/// pitch −22.5° — the chosen drag-rotate resting view).
#[derive(Debug, Clone, Copy)]
pub struct PreviewView {
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
}

impl Default for PreviewView {
    fn default() -> Self {
        PreviewView { yaw: 0x6000_0000, pitch: 0xF000_0000, roll: 0 }
    }
}

impl PreviewView {
    /// Degrees → u32 full-circle units (frontend/API convenience).
    pub fn from_deg(yaw: f64, pitch: f64, roll: f64) -> Self {
        let degrees_to_circle = |degrees: f64| ((degrees / 360.0 * 4294967296.0).round() as i64) as u32;
        PreviewView { yaw: degrees_to_circle(yaw), pitch: degrees_to_circle(pitch), roll: degrees_to_circle(roll) }
    }
}

/// Extract the 256-color palette from a color-map image — `*_c.pcx`
/// files may be LZP1-wrapped (like 3DO textures), so try both decoders.
pub fn palette_from_image(image_bytes: &[u8]) -> Option<[[u8; 3]; 256]> {
    if image_bytes.starts_with(b"LZP1") {
        return cg_asset::lzp1::decode(image_bytes).ok().map(|image| *image.palette);
    }
    cg_asset::pcx::decode(image_bytes).ok().and_then(|image| image.palette.map(|palette| *palette))
}

fn nearest_palette(rgb: [u8; 3], palette: &[[u8; 3]; 256]) -> u8 {
    let mut best_index = 0usize;
    let mut best_distance = i32::MAX;
    for (index, entry) in palette.iter().enumerate() {
        let distance = (rgb[0] as i32 - entry[0] as i32).pow(2)
            + (rgb[1] as i32 - entry[1] as i32).pow(2)
            + (rgb[2] as i32 - entry[2] as i32).pow(2);
        if distance < best_distance {
            best_distance = distance;
            best_index = index;
        }
    }
    best_index as u8
}

/// Load and texture-resolve one 3DO — same recipe as the headless
/// `ordnance_viz` harness.
fn load_model(
    assets: &mut dyn AssetSource,
    name: &str,
    palette: &[[u8; 3]; 256],
) -> Option<cg_asset::three_do::Model> {
    let model_bytes = assets.extract(name).ok().flatten()?;
    let mut model = cg_asset::three_do::parse(&model_bytes).ok()?;
    for face in &mut model.faces {
        if face.texture.is_empty() {
            face.flat_color = nearest_palette(face.rgb, palette);
        } else if let Some(texture_bytes) = assets.extract(&face.texture).ok().flatten() {
            let decoded = if texture_bytes.starts_with(b"LZP1") {
                cg_asset::lzp1::decode(&texture_bytes)
                    .ok()
                    .map(|image| (image.pixels, image.width, image.height, Some(image.palette)))
            } else {
                cg_asset::pcx::decode(&texture_bytes)
                    .ok()
                    .map(|image| (image.pixels, image.width, image.height, image.palette))
            };
            if let Some((pixels, width, height, local_palette)) = decoded {
                let pixels: Vec<u8> = if let Some(local_palette) = local_palette {
                    let mut remap_table = cg_render::palette_remap_table(&local_palette, palette);
                    remap_table[0] = 0;
                    cg_render::remap_pixels(&pixels, &remap_table)
                } else {
                    pixels.to_vec()
                };
                face.texture_pixels = Some(pixels);
                face.texture_width = width;
                face.texture_height = height;
            }
        }
    }
    Some(model)
}

/// One evaluated assembly node: position in object units (x, z, y —
/// oracle axis order) plus the root-to-leaf transform stack consumed by
/// `render_instance_attitude`.
#[derive(Clone)]
struct PartPose {
    x: i64,
    z: i64,
    y: i64,
    entries: Vec<TransformEntry>,
}

/// Mirrors `mission_objects::evaluate_part_pose`: a child's displacement
/// is the parent attachment rotated through the parent's transform depth,
/// then the child's own joint is appended. Positions accumulate down the
/// chain.
fn evaluate_pose(
    parts: &[AssemblyPart],
    models: &[Option<cg_asset::three_do::Model>],
    index: usize,
    root_entry: TransformEntry,
    state: &cg_mission::ArticulationState,
    pose_memo: &mut Vec<Option<PartPose>>,
) -> Option<PartPose> {
    if let Some(done_pose) = pose_memo.get(index).and_then(|entry| entry.as_ref()) {
        return Some(done_pose.clone());
    }
    let part = parts.get(index)?;
    let joint = cg_mission::assembly_joint(part.role, state);
    let (base_pos, mut entries) = if let Some(parent_index) = part.attach_parent {
        let parent = evaluate_pose(parts, models, parent_index, root_entry, state, pose_memo)?;
        let attachment = parts
            .get(parent_index)
            .and_then(|part| models.get(part.part_index))
            .and_then(|model| model.as_ref())
            .and_then(|model| model.attachments.get(part.attachment))
            .copied()
            .unwrap_or([0; 3]);
        let (dx, dz, dy) = cg_mission::attachment_displacement(
            attachment,
            OBJ_SCALE as i32,
            &parent.entries,
            parent.entries.len(),
        );
        (
            (
                parent.x.wrapping_add(i64::from(dx)),
                parent.z.wrapping_add(i64::from(dz)),
                parent.y.wrapping_add(i64::from(dy)),
            ),
            parent.entries.clone(),
        )
    } else {
        ((0, 0, 0), vec![root_entry])
    };
    if joint != TransformEntry::default() {
        entries.push(joint);
    }
    let pose = PartPose {
        x: base_pos.0,
        z: base_pos.1,
        y: base_pos.2,
        entries,
    };
    if pose_memo.len() <= index {
        pose_memo.resize(index + 1, None);
    }
    pose_memo[index] = Some(pose.clone());
    Some(pose)
}

/// Render the unit's high-detail plot assembly to a PNG at the default
/// resolution. `camo` selects the theater (Green/Desert/Snow part
/// fall-through); `palette` is the mission's color-map palette. Models
/// that fail to load are skipped; returns `Err` only when nothing
/// renderable exists.
pub fn render_unit_preview_png(
    ai_text: &str,
    camo: &str,
    assets: &mut dyn AssetSource,
    palette: &[[u8; 3]; 256],
    view: PreviewView,
) -> Result<Vec<u8>, String> {
    render_unit_preview_png_sized(ai_text, camo, assets, palette, view, WIDTH, HEIGHT)
}

/// Resolution-parameterized preview render. The rasterizer re-resolves
/// every polygon edge at the requested size, so larger frames genuinely
/// sharpen the model rather than upscaling a small one.
pub fn render_unit_preview_png_sized(
    ai_text: &str,
    camo: &str,
    assets: &mut dyn AssetSource,
    palette: &[[u8; 3]; 256],
    view: PreviewView,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let theater = Theater::from_camo(camo).unwrap_or(Theater::Green);
    let object = cg_mission::ai::parse_ai(ai_text, theater)
        .map_err(|err| format!("AI parse: {err:?}"))?;
    let plot = object
        .plot
        .first()
        .ok_or_else(|| "AI has no plot slots".to_string())?;
    let mut assembly = cg_mission::plot_assembly(plot, object.parts.len());
    if assembly.is_empty() {
        assembly.push(AssemblyPart {
            part_index: 0,
            role: cg_mission::AssemblyRole::Rigid,
            attach_parent: None,
            attachment: 0,
        });
    }

    // Load only the part indices the assembly references.
    let mut models: Vec<Option<cg_asset::three_do::Model>> = Vec::new();
    models.resize_with(object.parts.len(), || None);
    for part in &assembly {
        if models[part.part_index].is_none() {
            models[part.part_index] = load_model(assets, &object.parts[part.part_index], palette);
        }
    }
    if assembly.iter().all(|assembly_part| models[assembly_part.part_index].is_none()) {
        return Err("no 3DO parts resolvable".to_string());
    }

    // The caller picks the attitude: the default is yaw 135° (front
    // corner) at pitch −22.5° — the resting view chosen via drag-rotate.
    // Angles are u32 full-circle units.
    let root_entry = TransformEntry {
        pitch: view.pitch,
        roll: view.roll,
        yaw: view.yaw,
    };
    let state = cg_mission::ArticulationState::default();
    let mut pose_memo: Vec<Option<PartPose>> = Vec::new();
    let mut nodes = Vec::new();
    for (assembly_index, part) in assembly.iter().enumerate() {
        if !cg_mission::assembly_role_visible(part.role, &state) {
            continue;
        }
        if models[part.part_index].is_none() {
            continue;
        }
        if let Some(pose) = evaluate_pose(&assembly, &models, assembly_index, root_entry, &state, &mut pose_memo) {
            nodes.push((part.part_index, pose));
        }
    }
    if nodes.is_empty() {
        return Err("assembly expanded to nothing".to_string());
    }

    // Frame the assembly: radius covers vertex extents plus node
    // displacement, then back the camera off ~2.5 radii and sink the
    // object so the pitched-down top shows.
    let mut radius: i64 = 0;
    for part in &assembly {
        if let Some(model) = &models[part.part_index] {
            for vertex in &model.vertices {
                for coordinate in [vertex.x, vertex.y, vertex.z] {
                    let scaled = (i64::from(coordinate) * OBJ_SCALE) >> 16;
                    radius = radius.max(scaled.abs());
                }
            }
        }
    }
    for (_, pose) in &nodes {
        radius = radius.max(pose.x.abs()).max(pose.z.abs()).max(pose.y.abs());
    }
    let camera_distance = (radius * 2).clamp(25 * OBJ_SCALE, 400 * OBJ_SCALE);
    let sink_offset = radius * 2 / 5;

    let cam = PolyCamera {
        x: 0,
        y: 0,
        z: 0,
        yaw: 0,
        object_lighting: None,
        kx: 128 * width as i64,
        ky: -256 * (2 * height / 3) as i64,
        center_x8: (width * 128) as i64,
        center_y8: (height * 128) as i64,
        shear_pivot_y8: (height * 128) as i64,
        depth_scale: cg_render::voxel::DEFAULT_OBJECT_DEPTH_SCALE,
        pitch_roll_cos: 1 << 30,
        roll_shear_a: 0,
        roll_shear_b: 0,
    };
    let mut frame = Frame::new(width, height);
    for depth in frame.depth.iter_mut() {
        *depth = u32::MAX;
    }
    let backdrop = nearest_palette([48, 58, 68], palette);
    for pixel in frame.pixels.iter_mut() {
        *pixel = backdrop;
    }

    let zero_registers = [0u8; 8];
    for (part_index, pose) in &nodes {
        let Some(model) = &models[*part_index] else {
            continue;
        };
        let attitude: Vec<AttitudeEntry> = pose
            .entries
            .iter()
            .map(|entry| AttitudeEntry {
                pitch: entry.pitch,
                roll: entry.roll,
                yaw: entry.yaw,
            })
            .collect();
        let instance = Instance {
            model,
            x: pose.x,
            y: pose.y - sink_offset,
            z: pose.z - camera_distance,
            yaw: 0,
        };
        poly::render_instance_attitude(
            &mut frame,
            &instance,
            &cam,
            cg_render::voxel_sin,
            cg_render::voxel_cos,
            &zero_registers,
            &attitude,
        );
    }

    let mut rgb = Vec::with_capacity(width * height * 3);
    for &palette_index in &frame.pixels {
        let rgb_entry = palette[palette_index as usize];
        rgb.extend_from_slice(&rgb_entry);
    }
    Ok(crate::terrain_map::encode_png_rgb(width, height, &rgb))
}
