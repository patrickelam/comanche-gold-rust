use crate::json::{push_i32_array, push_string};
use cg_asset::three_do::{self, Face, Model};
use cg_harness::image_file::encode_png_rgb;
use std::collections::{BTreeMap, BTreeSet};

fn push_u8_array(out: &mut String, values: &[u8]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
    out.push(']');
}

fn push_usize_array(out: &mut String, values: &[usize]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
    out.push(']');
}

fn push_i32_triplet(out: &mut String, values: &[i32; 3]) {
    push_i32_array(out, values);
}

fn push_model_summary(out: &mut String, model: &Model) {
    let mut texture_census = BTreeMap::<String, usize>::new();
    let mut animation_registers = BTreeSet::<u8>::new();
    let mut animated_face_count = 0usize;
    for face in &model.faces {
        *texture_census.entry(face.texture.clone()).or_insert(0) += 1;
        if face.anim_register != 0 {
            animation_registers.insert(face.anim_register);
            animated_face_count += 1;
        }
    }

    out.push_str("{\"name\":");
    push_string(out, &model.name);
    out.push_str(",\"header_dwords\":");
    push_i32_array(out, &model.header_dwords);
    out.push_str(",\"face_count\":");
    out.push_str(&model.faces.len().to_string());
    out.push_str(",\"vertex_count\":");
    out.push_str(&model.vertices.len().to_string());
    out.push_str(",\"triangle_count\":");
    out.push_str(&model.triangles.len().to_string());
    out.push_str(",\"normal_count\":");
    out.push_str(&model.normals.len().to_string());
    out.push_str(",\"attachment_count\":");
    out.push_str(&model.attachments.len().to_string());
    out.push_str(",\"texture_name_census\":[");
    for (index, (texture, count)) in texture_census.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"texture\":");
        push_string(out, texture);
        out.push_str(",\"count\":");
        out.push_str(&count.to_string());
        out.push('}');
    }
    out.push_str("],\"animation_register_count\":");
    out.push_str(&animation_registers.len().to_string());
    out.push_str(",\"animated_face_count\":");
    out.push_str(&animated_face_count.to_string());
}

pub fn three_do_inspect_json(data: &[u8]) -> Result<String, String> {
    let model = three_do::parse(data).map_err(|e| e.to_string())?;
    let mut out = String::new();
    push_model_summary(&mut out, &model);
    out.push('}');
    Ok(out)
}

pub fn three_do_export_json(data: &[u8]) -> Result<String, String> {
    let model = three_do::parse(data).map_err(|e| e.to_string())?;
    let mut out = String::new();
    push_model_summary(&mut out, &model);

    out.push_str(",\"faces\":[");
    for (index, face) in model.faces.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"texture\":");
        push_string(&mut out, &face.texture);
        out.push_str(",\"tex_wlog2\":");
        out.push_str(&face.tex_wlog2.to_string());
        out.push_str(",\"tex_hlog2\":");
        out.push_str(&face.tex_hlog2.to_string());
        out.push_str(",\"transparency_key\":");
        out.push_str(&face.transparency_key.to_string());
        out.push_str(",\"rgb\":");
        push_u8_array(&mut out, &face.rgb);
        out.push_str(",\"specular_enable\":");
        out.push_str(&face.specular_enable.to_string());
        out.push_str(",\"specular_cache_index\":");
        out.push_str(&face.specular_cache_index.to_string());
        out.push_str(",\"flags\":");
        out.push_str(&face.flags.to_string());
        out.push_str(",\"flat_color\":");
        out.push_str(&face.flat_color.to_string());
        out.push_str(",\"anim_frames\":");
        out.push_str(&face.anim_frames.to_string());
        out.push_str(",\"anim_register\":");
        out.push_str(&face.anim_register.to_string());
        out.push('}');
    }

    out.push_str("],\"vertices\":[");
    for (index, vertex) in model.vertices.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"x\":");
        out.push_str(&vertex.x.to_string());
        out.push_str(",\"y\":");
        out.push_str(&vertex.y.to_string());
        out.push_str(",\"z\":");
        out.push_str(&vertex.z.to_string());
        out.push_str(",\"u\":");
        out.push_str(&vertex.u.to_string());
        out.push_str(",\"v\":");
        out.push_str(&vertex.v.to_string());
        out.push('}');
    }

    out.push_str("],\"triangles\":[");
    for (index, triangle) in model.triangles.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"flags\":");
        out.push_str(&triangle.flags.to_string());
        out.push_str(",\"face\":");
        out.push_str(&triangle.face.to_string());
        out.push_str(",\"verts\":");
        push_usize_array(&mut out, &triangle.verts);
        out.push_str(",\"normals\":");
        push_usize_array(&mut out, &triangle.normals);
        out.push('}');
    }

    out.push_str("],\"normals\":[");
    for (index, normal) in model.normals.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"xyz\":");
        push_i32_triplet(&mut out, normal);
        out.push('}');
    }

    out.push_str("],\"attachments\":[");
    for (index, attachment) in model.attachments.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"xyz\":");
        push_i32_triplet(&mut out, attachment);
        out.push('}');
    }

    out.push_str("]}");
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct PilotViewOptions {
    pub width: usize,
    pub height: usize,
    /// Eye position in model-space feet: x right, y aft-positive,
    /// z negative-up. The view faces the nose (negative y).
    pub eye: [f32; 3],
    pub horizontal_fov_degrees: f32,
    pub faces: Option<BTreeSet<usize>>,
    pub all_edges: bool,
}

impl Default for PilotViewOptions {
    fn default() -> Self {
        Self {
            width: 640,
            height: 480,
            eye: [0.0, -2.0, -5.0],
            horizontal_fov_degrees: 90.0,
            faces: None,
            all_edges: false,
        }
    }
}

pub struct PilotViewRender {
    pub png: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub triangles_included: usize,
    pub edges_drawn: usize,
}

#[derive(Clone, Copy)]
struct PilotCameraPoint {
    x: f32,
    depth: f32,
    vertical: f32,
}

fn pilot_camera_point(vertex: &cg_asset::three_do::Vertex, eye: [f32; 3]) -> PilotCameraPoint {
    const MODEL_FIXED_ONE: f32 = 65_536.0;
    let x = vertex.x as f32 / MODEL_FIXED_ONE;
    let y = vertex.y as f32 / MODEL_FIXED_ONE;
    let z = vertex.z as f32 / MODEL_FIXED_ONE;
    PilotCameraPoint {
        x: x - eye[0],
        depth: eye[1] - y,
        vertical: z - eye[2],
    }
}

fn clip_pilot_segment(
    a: PilotCameraPoint,
    b: PilotCameraPoint,
    near: f32,
) -> Option<(PilotCameraPoint, PilotCameraPoint)> {
    let a_inside = a.depth >= near;
    let b_inside = b.depth >= near;
    if a_inside && b_inside {
        return Some((a, b));
    }
    if !a_inside && !b_inside {
        return None;
    }
    let t = (near - a.depth) / (b.depth - a.depth);
    let clipped = PilotCameraPoint {
        x: a.x + (b.x - a.x) * t,
        depth: near,
        vertical: a.vertical + (b.vertical - a.vertical) * t,
    };
    if a_inside {
        Some((a, clipped))
    } else {
        Some((clipped, b))
    }
}

fn pilot_face_color(face: &Face) -> [u8; 3] {
    if face.texture.is_empty() {
        if face.rgb != [0, 0, 0] {
            [70, 180, 255]
        } else if face.transparency_key != 0 {
            [70, 220, 180]
        } else {
            [72, 72, 82]
        }
    } else if face.transparency_key != 0
        || matches!(face.texture.as_str(), "COM08.PCX" | "COM09.PCX" | "COM10.PCX")
    {
        [70, 230, 190]
    } else {
        [132, 132, 132]
    }
}

fn plot_pilot_pixel(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    color: [u8; 3],
) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    let offset = (y as usize * width + x as usize) * 3;
    pixels[offset..offset + 3].copy_from_slice(&color);
}

fn draw_pilot_line(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: [u8; 3],
) {
    let mut x0 = x0.round() as i32;
    let mut y0 = y0.round() as i32;
    let x1 = x1.round() as i32;
    let y1 = y1.round() as i32;
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        for ox in 0..2 {
            for oy in 0..2 {
                plot_pilot_pixel(pixels, width, height, x0 + ox, y0 + oy, color);
            }
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = err * 2;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

pub fn render_pilot_view(
    model: &Model,
    options: &PilotViewOptions,
) -> Result<PilotViewRender, String> {
    if options.width == 0 || options.height == 0 {
        return Err("pilot-view dimensions must be nonzero".to_string());
    }
    if !(20.0..=150.0).contains(&options.horizontal_fov_degrees) {
        return Err("horizontal FOV must be between 20 and 150 degrees".to_string());
    }
    let mut pixels = vec![0u8; options.width * options.height * 3];
    let focal = options.width as f32 * 0.5
        / (options.horizontal_fov_degrees.to_radians() * 0.5).tan();
    let center_x = options.width as f32 * 0.5;
    let center_y = options.height as f32 * 0.5;
    let near = 0.08f32;
    let mut triangles_included = 0usize;
    let mut edge_census: BTreeMap<(usize, usize), (usize, BTreeSet<usize>)> = BTreeMap::new();
    for triangle in &model.triangles {
        if let Some(faces) = &options.faces {
            if !faces.contains(&triangle.face) {
                continue;
            }
        }
        triangles_included += 1;
        for edge in 0..3 {
            let a = triangle.verts[edge];
            let b = triangle.verts[(edge + 1) % 3];
            let key = if a < b { (a, b) } else { (b, a) };
            let entry = edge_census.entry(key).or_insert_with(|| (0, BTreeSet::new()));
            entry.0 += 1;
            entry.1.insert(triangle.face);
        }
    }
    let camera_points: Vec<PilotCameraPoint> = model
        .vertices
        .iter()
        .map(|vertex| pilot_camera_point(vertex, options.eye))
        .collect();
    let mut edges_drawn = 0usize;
    for ((a_index, b_index), (use_count, face_indices)) in edge_census {
        if !options.all_edges && use_count == 2 && face_indices.len() == 1 {
            continue;
        }
        let face_index = face_indices.iter().next().copied().unwrap_or(usize::MAX);
        let color = model
            .faces
            .get(face_index)
            .map(pilot_face_color)
            .unwrap_or([255, 80, 220]);
        let Some((a, b)) = clip_pilot_segment(
            camera_points[a_index],
            camera_points[b_index],
            near,
        ) else {
            continue;
        };
        let x0 = center_x + focal * a.x / a.depth;
        let y0 = center_y + focal * a.vertical / a.depth;
        let x1 = center_x + focal * b.x / b.depth;
        let y1 = center_y + focal * b.vertical / b.depth;
        draw_pilot_line(
            &mut pixels,
            options.width,
            options.height,
            x0,
            y0,
            x1,
            y1,
            color,
        );
        edges_drawn += 1;
    }
    let png = encode_png_rgb(options.width, options.height, &pixels)?;
    Ok(PilotViewRender {
        png,
        width: options.width,
        height: options.height,
        triangles_included,
        edges_drawn,
    })
}

pub fn pilot_view_png(data: &[u8], options: &PilotViewOptions) -> Result<PilotViewRender, String> {
    let model = three_do::parse(data).map_err(|e| e.to_string())?;
    render_pilot_view(&model, options)
}

pub struct PilotTexturedRender {
    pub png: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub triangles_included: usize,
    pub textures_resolved: usize,
    pub textures_missing: Vec<String>,
}

fn diagnostic_master_palette() -> [[u8; 3]; 256] {
    let mut palette = [[0u8; 3]; 256];
    let levels = [0u8, 51, 102, 153, 204, 255];
    let mut index = 1usize;
    for r in levels {
        for g in levels {
            for b in levels {
                if index <= 216 {
                    palette[index] = [r, g, b];
                    index += 1;
                }
            }
        }
    }
    while index < 256 {
        let gray = ((index - 217) * 255 / 38) as u8;
        palette[index] = [gray, gray, gray];
        index += 1;
    }
    palette
}

fn remap_texture_to_master(
    pixels: &[u8],
    local_palette: &[[u8; 3]; 256],
    matcher: &cg_render::PaletteMatcher,
) -> Vec<u8> {
    let mut table = [0u8; 256];
    for (index, rgb) in local_palette.iter().enumerate() {
        table[index] = matcher.nearest(*rgb);
    }
    table[0] = 0;
    pixels.iter().map(|&pixel| table[pixel as usize]).collect()
}

fn decode_texture_indexed(
    bytes: &[u8],
    matcher: &cg_render::PaletteMatcher,
) -> Option<(Vec<u8>, usize, usize)> {
    let (pixels, width, height, palette) = if bytes.starts_with(b"LZP1") {
        let image = cg_asset::lzp1::decode(bytes).ok()?;
        (
            image.pixels,
            image.width,
            image.height,
            *image.palette,
        )
    } else {
        let image = cg_asset::pcx::decode(bytes).ok()?;
        let palette = image.palette.as_ref().map(|palette| **palette)?;
        (image.pixels, image.width, image.height, palette)
    };
    Some((
        remap_texture_to_master(&pixels, &palette, matcher),
        width,
        height,
    ))
}

pub fn render_pilot_textured_view(
    data: &[u8],
    options: &PilotViewOptions,
    mut resolve_texture: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<PilotTexturedRender, String> {
    if options.width == 0 || options.height == 0 {
        return Err("pilot-view dimensions must be nonzero".to_string());
    }
    let mut model = three_do::parse(data).map_err(|e| e.to_string())?;
    if let Some(faces) = &options.faces {
        model.triangles.retain(|triangle| faces.contains(&triangle.face));
    }
    let triangles_included = model.triangles.len();
    let palette = diagnostic_master_palette();
    let matcher = cg_render::PaletteMatcher::new(&palette);
    let mut textures_resolved = 0usize;
    let mut textures_missing = Vec::new();
    for face in &mut model.faces {
        face.flags |= 0x40;
        if face.texture.is_empty() {
            face.flat_color = matcher.nearest(face.rgb);
            continue;
        }
        let Some(bytes) = resolve_texture(&face.texture) else {
            if !textures_missing.contains(&face.texture) {
                textures_missing.push(face.texture.clone());
            }
            continue;
        };
        if let Some((pixels, width, height)) = decode_texture_indexed(&bytes, &matcher) {
            face.texture_pixels = Some(pixels);
            face.texture_width = width;
            face.texture_height = height;
            textures_resolved += 1;
        } else if !textures_missing.contains(&face.texture) {
            textures_missing.push(face.texture.clone());
        }
    }

    let mut frame = cg_render::Frame::new(options.width, options.height);
    let unit = cg_mission::position_units_for_feet(1) as f32;
    let (base_kx, base_ky) = cg_render::poly::projection_coefficients(
        options.width as i64,
        options.height as i64,
    );
    let fov_scale = 1.0 / (options.horizontal_fov_degrees.to_radians() * 0.5).tan();
    let camera = cg_render::poly::PolyCamera {
        x: (options.eye[0] * unit) as i64,
        y: (options.eye[2] * unit) as i64,
        z: (options.eye[1] * unit) as i64,
        yaw: 0,
        object_lighting: None,
        kx: (base_kx as f32 * fov_scale) as i64,
        ky: (base_ky as f32 * fov_scale) as i64,
        center_x8: (options.width * 128) as i64,
        center_y8: (options.height * 128) as i64,
        shear_pivot_y8: (options.height * 128) as i64,
        depth_scale: cg_render::object_depth_scale_normalized(
            options.width as i64,
            options.height as i64,
            1,
            4,
            0,
        ),
        pitch_roll_cos: 1 << 30,
        roll_shear_a: 0,
        roll_shear_b: 0,
    };
    frame.blend_table = Some(std::sync::Arc::new(cg_render::build_palette_blend_table(
        &palette,
    )));
    let instance = cg_render::poly::Instance {
        model: &model,
        x: 0,
        y: 0,
        z: 0,
        yaw: 0,
    };
    cg_render::poly::render_instance(
        &mut frame,
        &instance,
        &camera,
        cg_render::voxel_sin,
        cg_render::voxel_cos,
    );
    let mut rgb = Vec::with_capacity(frame.pixels.len() * 3);
    for pixel in frame.pixels {
        rgb.extend_from_slice(&palette[pixel as usize]);
    }
    let png = encode_png_rgb(options.width, options.height, &rgb)?;
    Ok(PilotTexturedRender {
        png,
        width: options.width,
        height: options.height,
        triangles_included,
        textures_resolved,
        textures_missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_model() -> Vec<u8> {
        let mut data = vec![0u8; 0x5c];
        data[0..4].copy_from_slice(b"3DO1");
        data[4..8].copy_from_slice(&0x101u32.to_le_bytes());
        data[8..13].copy_from_slice(b"MODEL");
        data[0x10..0x14].copy_from_slice(&7i32.to_le_bytes());
        data[0x2c..0x30].copy_from_slice(&1u32.to_le_bytes());
        data[0x44..0x48].copy_from_slice(&0x5cu32.to_le_bytes());
        let mut face = [0u8; 0x1c];
        face[0..5].copy_from_slice(b"A.PCX");
        face[0x10..0x13].copy_from_slice(&[10, 20, 30]);
        face[0x16..0x18].copy_from_slice(&0x40u16.to_le_bytes());
        face[0x18] = 9;
        face[0x19] = 3;
        face[0x1a] = 2;
        data.extend_from_slice(&face);
        data
    }

    #[test]
    fn three_do_inspect_reports_counts_and_texture_census() {
        assert_eq!(
            three_do_inspect_json(&synthetic_model()).unwrap(),
            "{\"name\":\"MODEL\",\"header_dwords\":[7,0,0,0,0,0,0],\"face_count\":1,\"vertex_count\":0,\"triangle_count\":0,\"normal_count\":0,\"attachment_count\":0,\"texture_name_census\":[{\"texture\":\"A.PCX\",\"count\":1}],\"animation_register_count\":1,\"animated_face_count\":1}"
        );
    }

    #[test]
    fn three_do_export_includes_decoded_face_records() {
        let json = three_do_export_json(&synthetic_model()).unwrap();
        assert!(json.contains("\"faces\":[{\"index\":0"));
        assert!(json.contains("\"texture\":\"A.PCX\""));
        assert!(json.contains("\"rgb\":[10,20,30]"));
        assert!(json.contains("\"flags\":64"));
        assert!(json.contains("\"flat_color\":9"));
        assert!(json.contains("\"vertices\":[]"));
        assert!(json.contains("\"triangles\":[]"));
        assert!(json.contains("\"attachments\":[]"));
    }
}
