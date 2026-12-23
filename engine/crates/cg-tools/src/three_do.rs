use crate::json::{push_i32_array, push_string};
use cg_asset::three_do::{self, Model};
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
