//! 3DO polygon model loader. Spec: `docs/specs/3do-format.md` (byte-level).
//!
//! The oracle relocates file-relative pointers in place; we parse into
//! owned structs with section-relative offsets resolved to INDICES -
//! the same information in idiomatic form, no memory-layout mirroring.
//!
//! Layout facts (all byte-verified in the spec): header 0x5c bytes,
//! magic `3DO1` version 0x101, counts at +0x2c..+0x3c, section offsets
//! at +0x44..+0x54. Faces 0x1c bytes with inline PCX texture names,
//! vertices 0x2c with per-vertex UVs, triangles 0x20, normals 0x10,
//! attachments 0x0c xyz triplets.

const HEADER_LEN: usize = 92;
const SUPPORTED_VERSION: u32 = 257;
const HEADER_DWORD_TABLE_OFFSET: usize = 16;
const COUNT_TABLE_OFFSET: usize = 44;
const SECTION_OFFSET_TABLE_OFFSET: usize = 68;
const FACE_STRIDE: usize = 28;
const VERTEX_STRIDE: usize = 44;
const TRIANGLE_STRIDE: usize = 32;
const NORMAL_STRIDE: usize = 16;
const ATTACHMENT_STRIDE: usize = 12;

fn rd_u32(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn rd_i32(buf: &[u8], off: usize) -> Option<i32> {
    rd_u32(buf, off).map(|v| v as i32)
}

#[derive(Debug)]
pub struct Face {
    /// Embedded PCX texture name, empty = flat-coloured.
    pub texture: String,
    pub tex_wlog2: u8,
    pub tex_hlog2: u8,
    pub transparency_key: u8,
    /// Flat-face RGB as authored (converted to palette indices at runtime
    /// by the oracle; conversion is a palette-cache concern, not the loader's).
    pub rgb: [u8; 3],
    pub specular_enable: u8,
    /// Specular cache selector at face byte +0x15. Oracle lighting uses it
    /// as a byte offset into normal-record cache lanes +0x0c..+0x0f.
    pub specular_cache_index: u8,
    /// Flag word: 0x40 double-sided, 0x80 hi-color, 0x100+ deferred
    /// transparency classes, 0x800 z-mode, 0x1000 specular env term.
    pub flags: u16,
    pub flat_color: u8,
    /// Runtime-resolved texture pixels in the master palette index space.
    /// The file format stores only the external texture name; the game
    /// loader populates this after palette negotiation.
    pub texture_pixels: Option<Vec<u8>>,
    pub texture_width: usize,
    pub texture_height: usize,
    pub anim_frames: u8,
    /// Animation register - nonzero means consecutive face records are
    /// flipbook frames of one surface.
    pub anim_register: u8,
}

#[derive(Debug)]
pub struct Vertex {
    /// Model-space coordinates. NOT pre-shifted - the oracle's <<7 is a
    /// transform-pipeline scale decision, applied at render time.
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub u: i32,
    pub v: i32,
}

#[derive(Debug)]
pub struct Triangle {
    pub flags: u32,
    /// Indices into faces/vertices/normals - resolved from the oracle's
    /// section-relative byte offsets (validated divisible by stride).
    pub face: usize,
    pub verts: [usize; 3],
    pub normals: [usize; 3],
}

#[derive(Debug)]
pub struct Model {
    pub name: String,
    /// Header signed dwords +0x10..+0x2c inclusive. The object-type binder
    /// consumes +0x14 as the vertical extent input for spawn placement and
    /// +0x1c/+0x20/+0x24/+0x28 as horizontal collision extents.
    pub header_dwords: [i32; 7],
    pub faces: Vec<Face>,
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<Triangle>,
    /// xyz per normal record.
    pub normals: Vec<[i32; 3]>,
    /// xyz attachment points, letter-indexed (0 = 'A').
    pub attachments: Vec<[i32; 3]>,
}

#[derive(Debug)]
pub struct TdoError(pub String);

impl std::fmt::Display for TdoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "3DO error: {}", self.0)
    }
}
impl std::error::Error for TdoError {}

/// Parse a 3DO file. Validation mirrors the oracle: magic and version
/// are hard errors; section strides must divide exactly.
pub fn parse(data: &[u8]) -> Result<Model, TdoError> {
    let err = |m: &str| TdoError(m.to_string());
    if data.len() < HEADER_LEN {
        return Err(err("truncated header"));
    }
    if rd_u32(data, 0) != Some(u32::from_le_bytes(*b"3DO1")) {
        return Err(err("bad magic - not 3DO1"));
    }
    if rd_u32(data, 4) != Some(SUPPORTED_VERSION) {
        return Err(err("unsupported version"));
    }
    let name_bytes = &data[8..16];
    let name = name_bytes
        .iter()
        .take_while(|&&b| b != 0 && b != b' ')
        .map(|&b| b as char)
        .collect();

    let mut header_dwords = [0i32; 7];
    for (i, slot) in header_dwords.iter_mut().enumerate() {
        *slot = rd_i32(data, HEADER_DWORD_TABLE_OFFSET + i * 4).unwrap_or(0);
    }

    let count = |i: usize| rd_u32(data, COUNT_TABLE_OFFSET + i * 4).unwrap_or(0) as usize;
    let off = |i: usize| rd_u32(data, SECTION_OFFSET_TABLE_OFFSET + i * 4).unwrap_or(0) as usize;
    let (nface, nvert, npoly, nnorm, natt) = (count(0), count(1), count(2), count(3), count(4));
    let (oface, overt, opoly, onorm, oatt) = (off(0), off(1), off(2), off(3), off(4));

    let section = |base: usize, n: usize, stride: usize| -> Result<(), TdoError> {
        if base + n * stride > data.len() {
            return Err(err("section overruns file"));
        }
        Ok(())
    };
    section(oface, nface, FACE_STRIDE)?;
    section(overt, nvert, VERTEX_STRIDE)?;
    section(opoly, npoly, TRIANGLE_STRIDE)?;
    section(onorm, nnorm, NORMAL_STRIDE)?;
    // NOTE: no length validation of the attachment section. The oracle
    // loader (obj3do_load 00425b06) validates ONLY magic/version and then
    // relocates section pointers in place - it never bounds-checks any
    // section against file size, and attachment consumers bounds-check only
    // the index against the count dword. Retail ARA_H1/H2/M1/M2.3DO and
    // ARB_H1/H2/M1/M2.3DO ship physically 8 bytes short of their own
    // attachment section (count 2, stride 0x0c, but only 16 bytes present
    // after the section offset): attachment record 0 is complete, record 1
    // contributes only its first dword. The oracle reads the bytes that are
    // present and whatever memory follows the load buffer. Heap content past
    // end-of-file is unobservable allocator state in the oracle, so the
    // deterministic oracle-equivalent is zero-fill - matching fresh
    // zero pages - implemented per-byte below.

    let mut faces = Vec::with_capacity(nface);
    for i in 0..nface {
        let b = oface + i * FACE_STRIDE;
        // inline null-terminated texture name in the first 13 bytes
        let tex: String = data[b..b + 13]
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as char)
            .collect();
        faces.push(Face {
            texture: tex,
            tex_wlog2: data[b + 13],
            tex_hlog2: data[b + 14],
            transparency_key: data[b + 15],
            rgb: [data[b + 16], data[b + 17], data[b + 18]],
            specular_enable: data[b + 20],
            specular_cache_index: data[b + 21],
            flags: u16::from_le_bytes([data[b + 22], data[b + 23]]),
            flat_color: data[b + 24],
            texture_pixels: None,
            texture_width: 0,
            texture_height: 0,
            anim_frames: data[b + 25],
            anim_register: data[b + 26],
        });
    }

    let mut vertices = Vec::with_capacity(nvert);
    for i in 0..nvert {
        let b = overt + i * VERTEX_STRIDE;
        vertices.push(Vertex {
            x: rd_i32(data, b).unwrap_or(0),
            y: rd_i32(data, b + 4).unwrap_or(0),
            z: rd_i32(data, b + 8).unwrap_or(0),
            u: rd_i32(data, b + 32).unwrap_or(0),
            v: rd_i32(data, b + 36).unwrap_or(0),
        });
    }

    // section-relative byte offset → index, stride-validated
    let to_index = |byte_off: i32, stride: usize, n: usize| -> Result<usize, TdoError> {
        if byte_off < 0 || byte_off as usize % stride != 0 {
            return Err(err("unaligned section pointer"));
        }
        let idx = byte_off as usize / stride;
        if idx >= n {
            return Err(err("section pointer out of range"));
        }
        Ok(idx)
    };
    let mut triangles = Vec::with_capacity(npoly);
    for i in 0..npoly {
        let b = opoly + i * TRIANGLE_STRIDE;
        let rd = |o: usize| rd_i32(data, b + o).unwrap_or(0);
        triangles.push(Triangle {
            flags: rd(0) as u32,
            face: to_index(rd(4), FACE_STRIDE, nface)?,
            verts: [
                to_index(rd(8), VERTEX_STRIDE, nvert)?,
                to_index(rd(12), VERTEX_STRIDE, nvert)?,
                to_index(rd(16), VERTEX_STRIDE, nvert)?,
            ],
            normals: [
                to_index(rd(20), NORMAL_STRIDE, nnorm)?,
                to_index(rd(24), NORMAL_STRIDE, nnorm)?,
                to_index(rd(28), NORMAL_STRIDE, nnorm)?,
            ],
        });
    }

    let mut normals = Vec::with_capacity(nnorm);
    for i in 0..nnorm {
        let b = onorm + i * NORMAL_STRIDE;
        normals.push([
            rd_i32(data, b).unwrap_or(0),
            rd_i32(data, b + 4).unwrap_or(0),
            rd_i32(data, b + 8).unwrap_or(0),
        ]);
    }

    // Per-byte zero-filling dword read: the oracle reads exactly the bytes
    // present in the file; bytes past EOF are deterministic zero-fill (see
    // the attachment-section note above).
    let rd_i32_zfill = |off: usize| -> i32 {
        let mut b = [0u8; 4];
        for (k, slot) in b.iter_mut().enumerate() {
            *slot = data.get(off + k).copied().unwrap_or(0);
        }
        i32::from_le_bytes(b)
    };
    let mut attachments = Vec::with_capacity(natt);
    for i in 0..natt {
        let b = oatt + i * ATTACHMENT_STRIDE;
        attachments.push([
            rd_i32_zfill(b),
            rd_i32_zfill(b + 4),
            rd_i32_zfill(b + 8),
        ]);
    }

    Ok(Model { name, header_dwords, faces, vertices, triangles, normals, attachments })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_airboom_parses() {
        // AIRBOOM per spec: 4 verts, 2 triangles, 19 animation faces
        let pff_path = std::path::Path::new("../../game/install/Cgold.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut pff = crate::pff::Pff::open(file).unwrap();
        // try the likely archive names - LOD suffix variants exist
        let mut parsed = None;
        for name in ["AIRBOOM", "AIRBOOM.3DO", "AIRBOOM_H", "AIRBOOM_H.3DO"] {
            if let Ok(Some(raw)) = pff.extract(name) {
                parsed = Some(parse(&raw).expect("AIRBOOM parses"));
                break;
            }
        }
        let Some(m) = parsed else { return }; // not in archive under these names
        assert_eq!(m.vertices.len(), 4, "spec: AIRBOOM has 4 vertices");
        assert_eq!(m.triangles.len(), 2, "spec: AIRBOOM has 2 triangles");
        assert!(m.faces.len() >= 19, "spec: 19 animation frame faces");
        assert!(m.faces[0].texture.to_uppercase().contains("3EX_"), "embedded texture names");
    }

    /// Extract a member from RESOURCE.PFF when the game data is present.
    fn resource_member(name: &str) -> Option<Vec<u8>> {
        let pff_path = std::path::Path::new("../../game/install/Resource.pff");
        if !pff_path.exists() {
            return None;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut pff = crate::pff::Pff::open(file).unwrap();
        pff.extract(name).ok().flatten()
    }

    /// Retail ground truth: the eight ARA/ARB artillery parts ship physically
    /// 8 bytes short of their own attachment section (count 2, stride 0x0c,
    /// 16 bytes present). The oracle loader performs no file-length validation
    /// and accepts them; the parser must too.
    #[test]
    fn retail_truncated_ara_arb_artillery_parts_parse() {
        let names = [
            "ARA_H1.3DO", "ARA_H2.3DO", "ARA_M1.3DO", "ARA_M2.3DO",
            "ARB_H1.3DO", "ARB_H2.3DO", "ARB_M1.3DO", "ARB_M2.3DO",
        ];
        let mut checked = 0;
        for name in names {
            let Some(raw) = resource_member(name) else { continue };
            let m = parse(&raw).unwrap_or_else(|e| panic!("{name} must parse oracle-faithfully: {e}"));
            assert_eq!(m.attachments.len(), 2, "{name}: header attachment count is 2");
            checked += 1;
        }
        if checked > 0 {
            assert_eq!(checked, 8, "all eight retail artillery parts present");
        }
    }

    /// Byte-exact attachment semantics for truncated files: bytes physically
    /// present in the file are read verbatim; bytes past EOF are zero-filled
    /// (the deterministic oracle-equivalent of the oracle's unvalidating
    /// in-place relocation read).
    #[test]
    fn truncated_ara_h1_attachment_values_are_present_bytes_plus_zero_fill() {
        let Some(raw) = resource_member("ARA_H1.3DO") else { return };
        let m = parse(&raw).expect("ARA_H1.3DO parses");
        // Tail bytes at the attachment section: c0ffffff 00000000 0ad70100 | 001d984c
        // Record 0 is complete; record 1 contributes only its first dword.
        assert_eq!(m.attachments[0], [-0x40, 0, 0x1d70a]);
        assert_eq!(m.attachments[1], [0x4c981d00, 0, 0]);
    }

    #[test]
    fn truncated_ara_h2_attachment_values_are_present_bytes_plus_zero_fill() {
        let Some(raw) = resource_member("ARA_H2.3DO") else { return };
        let m = parse(&raw).expect("ARA_H2.3DO parses");
        // Tail bytes: 00000000 001cffff 28aa0100 | 401d984c
        assert_eq!(m.attachments[0], [0, -0xe400, 0x1aa28]);
        assert_eq!(m.attachments[1], [0x4c981d40, 0, 0]);
    }

    /// Well-formed sibling files are unaffected: ARA_H3 carries two complete
    /// attachment records and must keep reading them exactly.
    #[test]
    fn wellformed_ara_h3_attachments_read_exactly() {
        let Some(raw) = resource_member("ARA_H3.3DO") else { return };
        let m = parse(&raw).expect("ARA_H3.3DO parses");
        assert_eq!(m.attachments.len(), 2);
        assert_eq!(
            m.attachments[0],
            [
                i32::from_le_bytes([0x80, 0x66, 0xfe, 0xff]),
                i32::from_le_bytes([0x00, 0xc0, 0xf1, 0xff]),
                0x2398,
            ]
        );
        assert_eq!(
            m.attachments[1],
            [
                0x1b880,
                i32::from_le_bytes([0x00, 0xc0, 0xf1, 0xff]),
                0x2398,
            ]
        );
    }

    /// Synthetic truncation: partial dwords zero-fill per byte, mirroring the
    /// oracle reading exactly the bytes present in the file.
    #[test]
    fn synthetic_truncated_attachment_zero_fills_per_byte() {
        let mut buf = vec![0u8; 0x5c];
        buf[0..4].copy_from_slice(&0x314f4433u32.to_le_bytes());
        buf[4..8].copy_from_slice(&0x101u32.to_le_bytes());
        // attachment count 1 at +0x3c, attachment offset 0x5c at +0x54
        buf[0x3c..0x40].copy_from_slice(&1u32.to_le_bytes());
        buf[0x54..0x58].copy_from_slice(&0x5cu32.to_le_bytes());
        // only 3 bytes of the first attachment dword present: 01 02 03
        buf.extend_from_slice(&[0x01, 0x02, 0x03]);
        let m = parse(&buf).expect("truncated attachment file parses");
        assert_eq!(m.attachments.len(), 1);
        assert_eq!(m.attachments[0], [0x00030201, 0, 0]);
    }
}
