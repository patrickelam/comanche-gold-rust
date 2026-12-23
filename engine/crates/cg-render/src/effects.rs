//! Ordnance visual effects - oracle-decoded render primitives for
//! explosions, smoke-trail ribbons, cannon tracer dots, and motor flares.
//! Spec: `docs/specs/ordnance-visual-exact-spec.md` (byte-verified),
//! `docs/specs/ordnance-effects-spec.md`.
//!
//! Oracle anchors:
//! - Explosions are camera-facing single-quad textured flipbooks (FACE
//!   primitive): one static two-triangle quad whose consecutive face
//!   records are the animation frames. The quad is a CYLINDRICAL
//!   billboard - attitude yaw := camera yaw, pitch := 0. The texture art
//!   carries the fireball growth; texel zero is punch-through. Face flags
//!   escalate through the deferred blend classes 0x200/0x400/0x600 as the
//!   explosion dissipates.
//! - Rocket smoke trails are STATIONARY velocity-tagged ribbon segments
//!   (GLUE primitive): `tra_h.3do` is three independent two-triangle
//!   quads in a fan cross-section. Head vertices (authored y low bit
//!   clear) translate to the object position, tail vertices (low bit
//!   set) to position − stored velocity (rocket velocity ×4). STRAIL01–05
//!   LZP1 textures, 32-tick lifetime.
//! - Motor flares are FLARE.3DO screen-space textured quads (LF00–07),
//!   frame = 8 − 2×visible_corner_count, scale 0x18000/(depth−10+0x30).
//! - Cannon tracers follow the byte-exact 1PRT/NDOT/FDOT distance
//!   hierarchy: the elongated bullet.3do polygon model near, a one-pixel
//!   opaque-center/blended-neighbour NDOT cross in the middle band, and a
//!   one-pixel blended FDOT far.
//!
//! The module is self-contained (cg-render must not depend on cg-core):
//! all oracle constants are restated here with their spec provenance.

use crate::Frame;
use cg_asset::three_do::Model;

/// Oracle BOOM flipbook move-triple parameters per effect type
/// (asset-extraction-spec effect `.AI` table): `(rate, frames)` where
/// rate is the countdown reload in ticks and frames the despawn frame -
/// equal to the model's texture-frame face-record count.
pub mod flipbook {
    /// AIRBOOM: `airboom.3do`, move `5,1,19` - air explosion, slot 0xb.
    pub const AIRBOOM: (i64, i64) = (5, 19);
    /// DIRTBOOM: `dirtboom.3do`, move `4,2,23` - land explosion, slot 2.
    pub const DIRTBOOM: (i64, i64) = (4, 23);
    /// WETBOOM: `wetu.3do`, move `7,1,16` - water explosion, slot 3.
    pub const WETBOOM: (i64, i64) = (7, 16);
    /// NUKEBOOM: `nuke2.3do`, move `3,6,48` - large explosion, slot 9.
    pub const NUKEBOOM: (i64, i64) = (3, 48);
    /// DIRTHIT: `sparks.3do`, move `5,1,7` - bullet-impact effect, slot 8.
    pub const DIRTHIT: (i64, i64) = (5, 7);
    /// TRAIL: `tra_h.3do`, move `4,3,8` - smoke-trail ribbon, slot 0xf.
    pub const TRAIL: (i64, i64) = (4, 8);
}

/// Oracle BOOM frame advance: the countdown reloads at `rate` ticks and
/// the frame counter increments; the object despawns when the counter
/// reaches `frames`. The visual frame at a given age is therefore
/// `age / rate`, clamped to the final frame for the dying tick.
pub fn flipbook_frame(age: i64, rate: i64, frames: i64) -> i64 {
    if age < 0 || rate <= 0 || frames <= 0 {
        return 0;
    }
    (age / rate).min(frames - 1)
}

/// Effect lifetime in ticks - BOOM despawn at rate × frames.
pub fn flipbook_ttl(rate: i64, frames: i64) -> i64 {
    rate * frames
}

/// File-unit to world-unit conversion shared with the polygon pipeline:
/// the oracle's object matrix diagonals are scale<<9 with vertices
/// shifted <<7 at load, net `v * scale >> 16` at the unit object scale
/// 0x15555 (one foot = 0x15555 world units - effect objects all carry
/// this scale per the byte-verified FLR1/FACE object copies).
pub fn file_to_world(v: i32) -> i64 {
    file_to_world_scaled(v, cg_mission::position_units_for_feet(1))
}

/// Scale-explicit file-unit conversion for effect objects whose scale lane
/// differs from the ordinary one-foot object scale.
pub fn file_to_world_scaled(v: i32, scale: i64) -> i64 {
    (v as i64 * scale) >> 16
}

/// Blend function shape: `(new_color, old_pixel) -> output pixel`. The
/// oracle blends through its 64K translucency table indexed as
/// `blend_table[color*256 + old]`; hosts with a palette should build a
/// closure over such a table. `opaque_blend` is the no-table fallback.
pub type BlendFn<'a> = &'a dyn Fn(u8, u8) -> u8;

/// No-table fallback blending - writes the new color unmodified. Used
/// when the host has not built a translucency table; structure of the
/// draw calls is unchanged so swapping in the oracle table is a pure
/// wiring step.
pub fn opaque_blend(new_color: u8, _old: u8) -> u8 {
    new_color
}

#[inline]
fn plot_blended(frame: &mut Frame, x: i32, y: i32, color: u8, blend: BlendFn, depth_key: Option<u32>) {
    if x < 0 || y < 0 || x as usize >= frame.width || y as usize >= frame.height {
        return;
    }
    let idx = y as usize * frame.width + x as usize;
    if idx >= frame.pixels.len() {
        return;
    }
    if let Some(key) = depth_key {
        if key >= frame.depth[idx] {
            return;
        }
    }
    frame.pixels[idx] = blend(color, frame.pixels[idx]);
}

#[inline]
fn plot_opaque(frame: &mut Frame, x: i32, y: i32, color: u8, depth_key: Option<u32>) {
    if x < 0 || y < 0 || x as usize >= frame.width || y as usize >= frame.height {
        return;
    }
    let idx = y as usize * frame.width + x as usize;
    if idx >= frame.pixels.len() {
        return;
    }
    if let Some(key) = depth_key {
        if key >= frame.depth[idx] {
            return;
        }
    }
    frame.pixels[idx] = color;
}

/// Visibility predicate of oracle tracer projection helper 00438264. The
/// helper z-tests only the dot centre; once it returns a framebuffer
/// pointer, the NDOT neighbour writes are unconditional memory writes.
#[inline]
fn tracer_center_visible(frame: &Frame, x: i32, y: i32, depth_key: Option<u32>) -> bool {
    if x < 0 || y < 0 || x as usize >= frame.width || y as usize >= frame.height {
        return false;
    }
    let idx = y as usize * frame.width + x as usize;
    if idx >= frame.pixels.len() {
        return false;
    }
    depth_key.map_or(true, |key| key < frame.depth[idx])
}

// ---------------------------------------------------------------------------
// Cannon tracer dots - byte-exact NDOT/MDOT/FDOT primitives
// ---------------------------------------------------------------------------

/// Tracer LOD from the TRACER.AI plot records `1PRT,0,4 / NDOT,0,12 /
/// FDOT,0` - polygon model below the near cutoff, NDOT up to the far
/// cutoff, FDOT beyond. MDOT is an engine-supported one-pixel variant but
/// is not referenced by the shipped TRACER.AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TracerLod {
    /// `1PRT` - close enough for the `bullet.3do` polygon model. This is
    /// not a dot primitive; callers render the polygon part instead.
    Model,
    /// `NDOT` - one opaque centre pixel plus exactly four orthogonal
    /// neighbour pixels blended through the 64K translucency table.
    NearDot,
    /// `MDOT` - one opaque centre pixel.
    MidDot,
    /// `FDOT` - one blended centre pixel.
    FarDot,
}

/// Oracle tracer color: nearest palette to the byte triple
/// (0xd8, 0xc1, 0x68) - warm yellow-white. Byte-identical to the
/// BULLET.3DO flat face colour, so near and far visuals match.
pub const TRACER_RGB: [u8; 3] = [216, 193, 104];

/// LOD selection by scaled depth against the TRACER.AI plot cutoffs.
/// Cutoffs are the oracle template +0xc/+0x18 comparison values in the
/// same scaled-depth space as the plot LOD dispatch.
pub fn tracer_lod(scaled_depth: i64, model_cutoff: i64, dot_cutoff: i64) -> TracerLod {
    if scaled_depth < model_cutoff {
        TracerLod::Model
    } else if scaled_depth < dot_cutoff {
        TracerLod::NearDot
    } else {
        TracerLod::FarDot
    }
}

/// TRACER.AI plot cutoffs: `1PRT,0,4 / NDOT,0,12 / FDOT,0`.
pub const TRACER_MODEL_CUTOFF: i64 = 4;
pub const TRACER_DOT_CUTOFF: i64 = 12;

/// Per-object visibility radius stored for a cannon tracer/BULL object
/// (`DAT_00445ae0` entry). The oracle visibility pass adds this radius to
/// camera-forward depth before the plot-slot comparison, so the nominal
/// 4/12 cutoff units are reached at raw centre depths of about 88/280 feet
/// rather than 96/288 feet. The radius itself is exactly 8 feet.
pub const TRACER_VISIBILITY_RADIUS: i32 = 8 * 87_381;

/// LOD depth scale in the normal cockpit frame at the default optical zoom
/// scalar 0x40000000: `(0x40000000 >> 0x18) << (4 + 1) = 0x800`.
pub const TRACER_DEFAULT_LOD_DEPTH_SCALE: u32 = 2_048;

/// Oracle object-LOD depth scale for the normal cockpit interleave shift
/// (`DAT_004299c9 + DAT_004299c8 = 4 + 1`). `zoom_scalar` is the oracle
/// optical zoom/projection scalar DAT_00429882.
pub fn normal_object_lod_depth_scale(zoom_scalar: u32) -> u32 {
    (zoom_scalar >> 24) << 5
}

/// Select the tracer plot slot from camera-forward depth exactly like the
/// oracle visibility/plot dispatch: add the object radius as a wrapping
/// signed dword, reject the object when that sum is negative, then compare
/// `high32(depth_plus_radius * lod_scale)` with the TRACER.AI cutoffs.
pub fn tracer_lod_at_forward_depth(forward_depth: i32, lod_scale: u32) -> Option<TracerLod> {
    let depth_plus_radius = forward_depth.wrapping_add(TRACER_VISIBILITY_RADIUS);
    if depth_plus_radius < 0 {
        return None;
    }
    let scaled = (((depth_plus_radius as u32) as u64 * lod_scale as u64) >> 32) as u32;
    Some(tracer_lod(scaled as i64, TRACER_MODEL_CUTOFF, TRACER_DOT_CUTOFF))
}

/// Draw one tracer dot at screen position `(x, y)` per its LOD. The oracle
/// primitives are strictly single-pixel operations at every rendering
/// resolution: NDOT is an opaque centre plus four orthogonal neighbours
/// blended once through the translucency table, MDOT is one opaque pixel,
/// and FDOT is one blended pixel. `scale` is retained only for source
/// compatibility with the former resolution-thickening shim and is ignored;
/// passing a value other than one must not make the tracer blocky.
pub fn draw_tracer_dot(
    frame: &mut Frame,
    x: i32,
    y: i32,
    lod: TracerLod,
    color: u8,
    scale: i32,
    blend: BlendFn,
    depth_key: Option<u32>,
) {
    let _ = scale;
    match lod {
        TracerLod::Model => {
            // The 1PRT slot invokes the polygon part. It never passes
            // through a dot rasterizer.
        }
        TracerLod::NearDot => {
            if !tracer_center_visible(frame, x, y, depth_key) {
                return;
            }
            // Oracle 0043832f: neighbours are exactly ±1 pixel and ±1 scan
            // row. They consume the existing framebuffer byte through the
            // palette-pair table and are not depth-tested individually;
            // 00438264 performs the single centre visibility test before
            // returning the base pixel pointer.
            plot_blended(frame, x + 1, y, color, blend, None);
            plot_blended(frame, x - 1, y, color, blend, None);
            plot_blended(frame, x, y + 1, color, blend, None);
            plot_blended(frame, x, y - 1, color, blend, None);
            plot_opaque(frame, x, y, color, None);
        }
        TracerLod::MidDot => {
            // Oracle 00438321: one opaque centre pixel.
            plot_opaque(frame, x, y, color, depth_key);
        }
        TracerLod::FarDot => {
            // Oracle 00438309: one translucency-table centre pixel.
            plot_blended(frame, x, y, color, blend, depth_key);
        }
    }
}

/// Frame-table form of the tracer dot primitive. This is the oracle wiring:
/// NDOT/FDOT blending reads `DAT_00417a00[color<<8 | old_pixel]`. Hosts
/// without a resolved palette table fall back to the structurally identical
/// opaque write, matching the rest of the ordnance effects module.
pub fn draw_tracer_dot_oracle(
    frame: &mut Frame,
    x: i32,
    y: i32,
    lod: TracerLod,
    color: u8,
    depth_key: Option<u32>,
) {
    let blend_table = frame.blend_table.clone();
    let blend = |new_color: u8, old: u8| {
        blend_table
            .as_ref()
            .filter(|table| table.len() >= 1 << 16)
            .map_or(new_color, |table| table[((new_color as usize) << 8) | old as usize])
    };
    draw_tracer_dot(frame, x, y, lod, color, 1, &blend, depth_key);
}

// ---------------------------------------------------------------------------
// Projection camera - shared oracle object-projection chain
// ---------------------------------------------------------------------------

/// Projection camera for the ordnance/effect pass. This is a lightweight
/// copy of the polygon camera's oracle projection scalar fields: effect
/// billboards, tracer dots, GLUE ribbon vertices, and motor flares must use
/// exactly the same rolled focal/shear chain and viewport shear pivot as
/// ordinary polygon objects. In particular the roll focal scaling is already
/// inside `kx`/`ky`; applying a separate composite roll matrix here rotates
/// effects around the wrong centre and double-scales their focal lengths,
/// visibly unanchoring them from terrain and object contact points in banked
/// flight.
#[derive(Debug, Clone)]
pub struct OrdnanceProjection {
    camera: crate::poly::PolyCamera,
}

impl OrdnanceProjection {
    /// Copy the projection-relevant fields of one polygon camera. Lighting
    /// state is deliberately not carried into the effect point-projector.
    pub fn from_poly_camera(cam: &crate::poly::PolyCamera) -> Self {
        Self {
            camera: crate::poly::PolyCamera {
                x: cam.x,
                y: cam.y,
                z: cam.z,
                yaw: cam.yaw,
                object_lighting: None,
                kx: cam.kx,
                ky: cam.ky,
                center_x8: cam.center_x8,
                center_y8: cam.center_y8,
                shear_pivot_y8: cam.shear_pivot_y8,
                depth_scale: cam.depth_scale,
                pitch_roll_cos: cam.pitch_roll_cos,
                roll_shear_a: cam.roll_shear_a,
                roll_shear_b: cam.roll_shear_b,
            },
        }
    }

    /// Project one world position to integer screen pixels plus camera depth.
    /// Returns None behind the near plane. The transform is the same
    /// fixed-point oracle projection recurrence consumed by polygon vertices;
    /// only the final effect-rasterizer vertex coordinate is rounded to whole
    /// pixels because the textured-effect rasterizer is integer-pixel based.
    pub fn project(&self, x: i64, y: i64, z: i64) -> Option<(i32, i32, i64)> {
        let cyaw = crate::voxel::cos32(self.camera.yaw) as i64;
        let syaw = crate::voxel::sin32(self.camera.yaw) as i64;
        let dx = crate::voxel::object_delta32(x - self.camera.x);
        let dz = crate::voxel::object_delta32(z - self.camera.z);
        let dy = y - self.camera.y;
        let cx = (dx * cyaw - dz * syaw) >> 30;
        // Oracle visibility depth is `-dz*cos(yaw) - dx*sin(yaw)`.
        let cz = -(dx * syaw + dz * cyaw) >> 30;
        // Oracle near-plane clip threshold `DAT_0041e778` - byte-verified
        // 0x44000, matching the polygon pipeline in poly.rs.
        if cz < 278_528 {
            return None;
        }
        let (sx8, sy8, cz) =
            crate::poly::oracle_project_camera_point(&self.camera, (cx, dy, cz));
        Some((((sx8 + 128) >> 8) as i32, ((sy8 + 128) >> 8) as i32, cz))
    }

    /// Horizontal focal length in integer pixels. This compatibility value is
    /// used only by the motor-flare size chain; point projection itself uses
    /// the unrounded oracle `kx` coefficient.
    pub fn focal_x(&self) -> i64 {
        (self.camera.kx + 128) >> 8
    }

    /// Per-frame object depth scale in the shared normalized depth space.
    pub fn depth_scale(&self) -> u32 {
        self.camera.depth_scale
    }

    /// Depth key using this frame's oracle projection-dependent scale.
    pub fn depth_key(&self, cz: i64) -> u32 {
        ordnance_depth_key_scaled(cz, self.camera.depth_scale)
    }
}

/// Oracle object depth key for a point at camera depth `cz` with an explicit
/// per-frame scale, in the shared u32 terrain/object depth space (same
/// convention as the polygon path's per-triangle key: z-sum × depth_scale >>
/// 32, one point = 3z). Values inside the old u16 span are numerically
/// unchanged; farther values retain ordering instead of wrapping.
pub fn ordnance_depth_key_scaled(cz: i64, depth_scale: u32) -> u32 {
    if cz <= 0 {
        return 0;
    }
    let scaled = ((cz as u128) * 3 * (depth_scale as u128)) >> 32;
    scaled.min((u32::MAX - 1) as u128) as u32
}

/// Compatibility wrapper using the default-zoom constant. New frame
/// setup should use `ordnance_depth_key_scaled` or
/// `OrdnanceProjection::depth_key` with the oracle P/S chain value.
pub fn ordnance_depth_key(cz: i64) -> u32 {
    ordnance_depth_key_scaled(cz, crate::voxel::DEFAULT_OBJECT_DEPTH_SCALE)
}

// ---------------------------------------------------------------------------
// Textured triangle rasterizer - shared primitive for all effect quads
// ---------------------------------------------------------------------------

/// Deferred blend-class screen-door fallback weights in permille of source
/// coverage. The byte-exact implementation is the nested DAT_00417a00
/// palette-pair lookup implemented below when the host supplies that table;
/// ordered screen-door coverage at the inferred approximate weights
/// (3/4, 1/2, 1/4 source) remains the no-table fallback for isolated
/// renderer use.
fn blend_class_coverage(flags: u16) -> i64 {
    match flags & (3 << 9) {
        x if x == 1 << 9 => 750,
        x if x == 2 << 9 => 500,
        x if x == 3 << 9 => 250,
        _ => 1000,
    }
}

/// Affine screen-space textured triangle with per-pixel depth test. Vertex
/// positions are integer pixels; UVs are 16.16 normalized texture
/// coordinates exactly as authored in the 3DO vertex records. Ordinary
/// paletted frames use texel-zero punch-through. Hi-color `0x80` frames are
/// shade-row filters over the existing framebuffer. Deferred blend classes
/// in `flags` (0x200/0x400/0x600) use the nested palette-pair table when
/// present, with ordered screen-door coverage as the no-table fallback.
#[allow(clippy::too_many_arguments)]
pub fn fill_textured_triangle(
    frame: &mut Frame,
    px: [i32; 3],
    py: [i32; 3],
    uv: [(i64, i64); 3],
    texture: &[u8],
    tex_w: usize,
    tex_h: usize,
    flags: u16,
    depth_key: Option<u32>,
) {
    if tex_w == 0 || tex_h == 0 || texture.len() < tex_w * tex_h {
        return;
    }
    let w = frame.width as i32;
    let h = frame.height as i32;
    let min_x = px.iter().copied().min().unwrap().max(0);
    let max_x = px.iter().copied().max().unwrap().min(w - 1);
    let min_y = py.iter().copied().min().unwrap().max(0);
    let max_y = py.iter().copied().max().unwrap().min(h - 1);
    if min_x > max_x || min_y > max_y {
        return;
    }
    let denom = (px[1] - px[0]) as i64 * (py[2] - py[0]) as i64
        - (px[2] - px[0]) as i64 * (py[1] - py[0]) as i64;
    if denom == 0 {
        return;
    }
    let coverage = blend_class_coverage(flags);
    let blend_table = frame
        .blend_table
        .as_ref()
        .filter(|table| table.len() >= 1 << 16)
        .cloned();
    let shade_table = frame
        .shade_table
        .as_ref()
        .filter(|table| table.len() >= 64 * 256)
        .cloned();
    for sy in min_y..=max_y {
        for sx in min_x..=max_x {
            let w0 = (px[1] - sx) as i64 * (py[2] - sy) as i64
                - (px[2] - sx) as i64 * (py[1] - sy) as i64;
            let w1 = (px[2] - sx) as i64 * (py[0] - sy) as i64
                - (px[0] - sx) as i64 * (py[2] - sy) as i64;
            let inside = if denom > 0 {
                w0 >= 0 && w1 >= 0 && (denom - w0 - w1) >= 0
            } else {
                w0 <= 0 && w1 <= 0 && (denom - w0 - w1) <= 0
            };
            if !inside {
                continue;
            }
            // Ordered screen-door coverage is only the no-translucency-table
            // fallback. With DAT_00417a00 available, coverage comes from the
            // byte-exact nested table equations rather than dropped pixels.
            if coverage < 1000 && blend_table.is_none() {
                let phase = ((sx & 1) + ((sy & 1) << 1)) as i64 * 250 + 125;
                if phase >= coverage {
                    continue;
                }
            }
            let idx = (sy * w + sx) as usize;
            if let Some(key) = depth_key {
                if key >= frame.depth[idx] {
                    continue;
                }
            }
            let w2 = denom - w0 - w1;
            let tu = (uv[0].0 * w0 + uv[1].0 * w1 + uv[2].0 * w2) / denom;
            let tv = (uv[0].1 * w0 + uv[1].1 * w1 + uv[2].1 * w2) / denom;
            let tx = ((tu * tex_w as i64) >> 16).rem_euclid(tex_w as i64) as usize;
            let ty = ((tv * tex_h as i64) >> 16).rem_euclid(tex_h as i64) as usize;
            let texel = texture[ty * tex_w + tx];

            // Hi-color/filter textures carry primary-shade rows after oracle
            // ingest. They filter the existing pixel through L(row,old), have
            // no texel-zero hole, and never become color values.
            if flags & (1 << 7) != 0 {
                if let Some(table) = shade_table.as_ref() {
                    let old = frame.pixels[idx] as usize;
                    frame.pixels[idx] = table[((texel as usize) << 8) | old];
                }
                continue;
            }

            if texel == 0 {
                continue; // ordinary palette-zero punch-through
            }
            let blend_class = flags & (3 << 9);
            if blend_class != 0 {
                if let Some(blend) = blend_table.as_ref() {
                    let old = frame.pixels[idx];
                    let b = |s: u8, d: u8| blend[((s as usize) << 8) | d as usize];
                    frame.pixels[idx] = match blend_class {
                        x if x == 1 << 9 => b(texel, b(texel, old)),
                        x if x == 2 << 9 => b(texel, old),
                        x if x == 3 << 9 => b(b(texel, old), old),
                        _ => texel,
                    };
                } else {
                    frame.pixels[idx] = texel;
                }
            } else {
                frame.pixels[idx] = texel;
            }
        }
    }
}

/// Draw a mesh's triangles as a world-space textured effect primitive:
/// the caller supplies per-vertex world positions (already transformed
/// by the effect's oracle placement rule), and every triangle is
/// projected through the ordnance camera and rasterized with the given
/// flipbook frame texture. UVs are taken from the model's authored
/// vertex records - they are what makes the texture orientation exact.
#[allow(clippy::too_many_arguments)]
pub fn draw_world_textured_mesh(
    frame: &mut Frame,
    cam: &OrdnanceProjection,
    model: &Model,
    world_verts: &[(i64, i64, i64)],
    texture: &[u8],
    tex_w: usize,
    tex_h: usize,
    flags: u16,
) {
    // Project every vertex once; a single constant depth key per effect
    // (the oracle keys quads per-face, one depth key per triangle - for
    // the two-coplanar-triangle effect quads the object-centre key is
    // the same value).
    let mut projected: Vec<Option<(i32, i32, i64)>> = Vec::with_capacity(world_verts.len());
    for &(x, y, z) in world_verts {
        projected.push(cam.project(x, y, z));
    }
    for tri in &model.triangles {
        let pts: Vec<(i32, i32, i64)> = tri
            .verts
            .iter()
            .filter_map(|&vi| projected.get(vi).copied().flatten())
            .collect();
        if pts.len() < 3 {
            continue; // at least one corner behind the camera plane
        }
        let key = Some(cam.depth_key((pts[0].2 + pts[1].2 + pts[2].2) / 3));
        let uvs: [(i64, i64); 3] = [
            (model.vertices[tri.verts[0]].u as i64, model.vertices[tri.verts[0]].v as i64),
            (model.vertices[tri.verts[1]].u as i64, model.vertices[tri.verts[1]].v as i64),
            (model.vertices[tri.verts[2]].u as i64, model.vertices[tri.verts[2]].v as i64),
        ];
        fill_textured_triangle(
            frame,
            [pts[0].0, pts[1].0, pts[2].0],
            [pts[0].1, pts[1].1, pts[2].1],
            uvs,
            texture,
            tex_w,
            tex_h,
            flags,
            key,
        );
    }
}

/// Extract the flipbook frame texture for one frame index from an effect
/// model: consecutive face records ARE the frames (oracle face-pointer
/// plus frame×0x1c arithmetic). Returns pixels/dims/flags.
pub fn flipbook_frame_texture(model: &Model, frame_index: i64) -> Option<(&[u8], usize, usize, u16)> {
    let face = model.faces.get(frame_index.max(0) as usize)?;
    let pixels = face.texture_pixels.as_ref()?;
    if face.texture_width == 0 || face.texture_height == 0 {
        return None;
    }
    Some((pixels.as_slice(), face.texture_width, face.texture_height, face.flags))
}

// ---------------------------------------------------------------------------
// Explosion flipbook billboards - FACE cylindrical camera-facing quads
// ---------------------------------------------------------------------------

/// Oracle FACE-verb vertex placement: attitude yaw := camera yaw, pitch
/// := 0 - a cylindrical billboard. Because object yaw equals camera yaw,
/// the horizontal object/camera rotations cancel exactly: the authored
/// file-x offsets land on the camera-right axis and the file-z offsets
/// are vertical. File y (longitudinal) offsets drop onto the camera
/// forward axis with the polygon pipeline's sign convention (file +y is
/// the model's tail/back direction, i.e. away from the viewer for a
/// facing card). Positions are world-space effect centre plus scaled
/// file offsets.
pub fn cylindrical_billboard_verts(
    cam: &OrdnanceProjection,
    model: &Model,
    x: i64,
    y: i64,
    z: i64,
) -> Vec<(i64, i64, i64)> {
    cylindrical_billboard_verts_scaled(
        cam,
        model,
        x,
        y,
        z,
        cg_mission::position_units_for_feet(1),
    )
}

/// Scale-explicit cylindrical billboard placement for FIRE and persistent
/// smoke children, whose object scale lanes are not the ordinary unit scale.
pub fn cylindrical_billboard_verts_scaled(
    cam: &OrdnanceProjection,
    model: &Model,
    x: i64,
    y: i64,
    z: i64,
    scale: i64,
) -> Vec<(i64, i64, i64)> {
    let cyaw = crate::voxel::cos32(cam.camera.yaw);
    let syaw = crate::voxel::sin32(cam.camera.yaw);
    model
        .vertices
        .iter()
        .map(|v| {
            let fx = file_to_world_scaled(v.x, scale);
            let fy = file_to_world_scaled(v.y, scale);
            let fz = file_to_world_scaled(v.z, scale);
            // camera-right axis in world x/z is (cos yaw, −sin yaw);
            // oracle camera forward is (−sin yaw, −cos yaw).
            let lateral = fx;
            let longitudinal = -fy;
            let wx = x + ((lateral * cyaw) >> 30) - ((longitudinal * syaw) >> 30);
            let wz = z - ((lateral * syaw) >> 30) - ((longitudinal * cyaw) >> 30);
            let wy = y + fz;
            (wx, wy, wz)
        })
        .collect()
}

/// Draw one explosion/effect flipbook billboard at the object's world
/// position. `model` is the extracted effect 3DO (airboom/dirtboom/wetu/
/// nuke2/sparks), `frame_index` the BOOM countdown frame. Cylindrical
/// billboard, real texture artwork, texel-zero punch-through for ordinary
/// paletted frames, hi-color shade filtering for 0x80 frames, and the exact
/// nested blend-table equations (or documented screen-door fallback) for
/// deferred blend classes.
pub fn draw_flipbook_effect(
    frame: &mut Frame,
    cam: &OrdnanceProjection,
    model: &Model,
    x: i64,
    y: i64,
    z: i64,
    frame_index: i64,
) {
    draw_flipbook_effect_scaled(
        frame,
        cam,
        model,
        x,
        y,
        z,
        frame_index,
        cg_mission::position_units_for_feet(1),
    );
}

/// Scale-explicit effect-flipbook draw. `scale` is the effect object's scale
/// lane in the same 16.16 unit system as polygon object rendering.
#[allow(clippy::too_many_arguments)]
pub fn draw_flipbook_effect_scaled(
    frame: &mut Frame,
    cam: &OrdnanceProjection,
    model: &Model,
    x: i64,
    y: i64,
    z: i64,
    frame_index: i64,
    scale: i64,
) {
    let Some((pixels, tw, th, flags)) = flipbook_frame_texture(model, frame_index) else {
        return;
    };
    let verts = cylindrical_billboard_verts_scaled(cam, model, x, y, z, scale);
    draw_world_textured_mesh(frame, cam, model, &verts, pixels, tw, th, flags);
}

// ---------------------------------------------------------------------------
// Smoke trail - GLUE velocity-stretched ribbon, STRAIL textures
// ---------------------------------------------------------------------------

/// Oracle GLUE vertex placement (ordnance-effects spec §GLUE): vertices
/// whose authored y low bit is set (post-shift bit 0x80 after the
/// loader's <<7, i.e. file bit 0) translate to position − stored
/// velocity; ordinary vertices translate to the object position. The
/// authored x/z file offsets form the ribbon cross-section - three
/// quads in a fan so the ribbon reads from every direction without any
/// camera-facing rotation. File x maps to world x, file z to world
/// vertical; the authored y along-axis coordinate is fully replaced by
/// the head/tail translation, which is what makes adjacent segments
/// chain into one continuous stationary ribbon.
#[allow(clippy::too_many_arguments)]
pub fn glue_ribbon_verts(
    model: &Model,
    x: i64,
    y: i64,
    z: i64,
    vx: i64,
    vy: i64,
    vz: i64,
) -> Vec<(i64, i64, i64)> {
    model
        .vertices
        .iter()
        .map(|v| {
            let (tx, ty, tz) = if v.y & 1 != 0 {
                (x - vx, y - vy, z - vz)
            } else {
                (x, y, z)
            };
            (tx + file_to_world(v.x), ty + file_to_world(v.z), tz)
        })
        .collect()
}

/// Draw one stationary smoke-trail ribbon segment with the STRAIL
/// flipbook texture for the object's current frame. Never moves the
/// segment - both translations are fixed in world space at spawn.
#[allow(clippy::too_many_arguments)]
pub fn draw_glue_trail(
    frame: &mut Frame,
    cam: &OrdnanceProjection,
    model: &Model,
    x: i64,
    y: i64,
    z: i64,
    vx: i64,
    vy: i64,
    vz: i64,
    frame_index: i64,
) {
    let Some((pixels, tw, th, flags)) = flipbook_frame_texture(model, frame_index) else {
        return;
    };
    let verts = glue_ribbon_verts(model, x, y, z, vx, vy, vz);
    draw_world_textured_mesh(frame, cam, model, &verts, pixels, tw, th, flags);
}

// ---------------------------------------------------------------------------
// Motor flare - FLARE.3DO screen-space textured quad, LF00–07 frames
// ---------------------------------------------------------------------------

/// Oracle flare scale divisor chain (byte-verified at 004560b9):
/// `half-scale = 0x18000 div (max(depth_key − 10, 0) + 0x30)` - unsigned
/// division, depth key clamped at zero.
pub fn flare_scale(depth_key: i64) -> i64 {
    let divisor = (depth_key - 10).max(0) + 48;
    (3 << 15) / divisor
}

/// Draw the rocket/missile motor flare at projected screen position
/// `(sx, sy)` with camera depth `cz`. The flare is the FLARE.3DO quad
/// textured with the LF00–07 flipbook; the animation mechanism is the
/// oracle's occlusion-driven frame selection - four depth samples at
/// the flare centre (±1 pixel in x/y), frame = 8 − 2×visible count,
/// fully occluded flares not drawn. `flare_frames` are the eight LF
/// frame textures in order `(pixels, w, h)`.
///
/// Approximations, documented per spec open items: the perspective-to-
/// screen scale conversion uses the projection focal lengths (the
/// oracle's exact polymgr scale-input chain is undecoded), and the
/// camera-roll rotation of the flare card is omitted because this
/// pipeline post-rotates the whole framebuffer for roll. The RNG
/// position jitter is a deterministic per-position hash rather than the
/// oracle's DAT_0045900 stream.
pub fn draw_motor_flare_textured(
    frame: &mut Frame,
    sx: i32,
    sy: i32,
    cz: i64,
    focal: i64,
    flare_frames: &[Option<(&[u8], usize, usize)>; 8],
) {
    draw_motor_flare_textured_scaled(
        frame,
        sx,
        sy,
        cz,
        focal,
        crate::voxel::DEFAULT_OBJECT_DEPTH_SCALE,
        flare_frames,
    );
}

/// Frame-scale-exact form of [`draw_motor_flare_textured`]. `depth_scale`
/// must be the same oracle P/S-chain value installed in the polygon camera.
#[allow(clippy::too_many_arguments)]
pub fn draw_motor_flare_textured_scaled(
    frame: &mut Frame,
    sx: i32,
    sy: i32,
    cz: i64,
    focal: i64,
    depth_scale: u32,
    flare_frames: &[Option<(&[u8], usize, usize)>; 8],
) {
    let key = ordnance_depth_key_scaled(cz, depth_scale);
    // Oracle occlusion-driven frame selection: visibility predicate
    // increments when the shared depth at the pixel >= flare depth key.
    // Note the oracle tests the flare CENTRE with ±1 adjustments, so
    // all four samples sit within the flare footprint.
    let mut visible = 0i64;
    for &(dx, dy) in &[(-1i32, -1i32), (1, -1), (-1, 1), (1, 1)] {
        let x = sx + dx;
        let y = sy + dy;
        if x < 0 || y < 0 || x as usize >= frame.width || y as usize >= frame.height {
            visible += 1; // off-screen corners cannot occlude
            continue;
        }
        let idx = y as usize * frame.width + x as usize;
        if frame.depth[idx] >= key {
            visible += 1;
        }
    }
    let frame_index = 8 - visible * 2;
    if frame_index > 7 {
        return; // zero corners visible - oracle skips drawing entirely
    }
    let frame_index = frame_index.max(0) as usize;
    let Some(Some((pixels, tw, th))) = flare_frames.get(frame_index) else {
        return;
    };
    // Flare size. The byte-exact oracle scale chain is
    // `0x18000 div (max(key−10,0)+0x30)`, evaluated here exactly - but the
    // chain's quotient is a polymgr scale input for the oracle's
    // screen-space FLARE.3DO render, and its unit-to-pixel relationship
    // is inside the undecoded span templates. Treating it as object-scale
    // units renders the flare invisibly small at every depth. Documented
    // approximation (spec §5 open items): the chain's depth-reciprocal
    // falloff shape is preserved exactly - the flare IS screen-space, so
    // no additional perspective division applies - and the quotient is
    // mapped to pixels so a zero-depth flare spans a sixteenth of the
    // focal width, flooring at one pixel.
    let oracle_scale = flare_scale(key as i64);
    let zero_depth_scale = flare_scale(0);
    let half_px = ((oracle_scale * focal / 8) / zero_depth_scale.max(1)).max(1) as i32;
    // Deterministic jitter proportional to scale, standing in for the
    // oracle's render-RNG jitter (DAT_0045900 stepping is a golden-
    // output open item; magnitude matches the spec's ±scale proportion).
    let oracle_rng_feedback = 1_751_817u32;
    let golden_ratio_hash_mix = 2_654_435_769u32;
    let hash = ((sx as u32).wrapping_mul(oracle_rng_feedback) ^ (sy as u32).wrapping_mul(golden_ratio_hash_mix)) as i32;
    let jx = if half_px > 2 { (hash % half_px).abs() / 2 } else { 0 };
    let jy = if half_px > 2 { ((hash >> 8) % half_px).abs() / 2 } else { 0 };
    let cx = sx + jx - (jy / 2);
    let cy = sy + jy - (jx / 2);
    // Screen-space axis-aligned textured quad - FLARE.3DO is a flat
    // square with UVs spanning the full texture.
    let uvs = [(0i64, 0i64), (65535, 0), (65535, 65535)];
    let tris = [
        ([cx - half_px, cx + half_px, cx + half_px], [cy - half_px, cy - half_px, cy + half_px], uvs),
        (
            [cx - half_px, cx + half_px, cx - half_px],
            [cy - half_px, cy + half_px, cy + half_px],
            [(0i64, 0i64), (65535, 65535), (0, 65535)],
        ),
    ];
    for (px, py, uv) in tris {
        fill_textured_triangle(frame, px, py, uv, pixels, *tw, *th, (1 << 7) | (1 << 6) | (1 << 3), None);
    }
}

/// Camera-facing textured billboard - retained primitive for hosts that
/// already hold indexed texture frames. `texture` is one frame's
/// indexed pixels, row-major `tex_w × tex_h`; palette-zero texels are
/// cutout (not drawn), matching the key-byte `0x80` transparency of the
/// explosion face records. The quad is centered at `(sx, sy)` with
/// half-size `half_w`/`half_h` screen pixels.
#[allow(clippy::too_many_arguments)]
pub fn draw_textured_billboard(
    frame: &mut Frame,
    sx: i32,
    sy: i32,
    half_w: i32,
    half_h: i32,
    texture: &[u8],
    tex_w: usize,
    tex_h: usize,
    blend: BlendFn,
    depth_key: Option<u32>,
) {
    if half_w <= 0 || half_h <= 0 || tex_w == 0 || tex_h == 0 || texture.len() < tex_w * tex_h {
        return;
    }
    let _ = blend;
    for py in -half_h..=half_h {
        for px in -half_w..=half_w {
            let tx = (((px + half_w) as i64 * tex_w as i64) / (2 * half_w as i64 + 1)) as usize;
            let ty = (((py + half_h) as i64 * tex_h as i64) / (2 * half_h as i64 + 1)) as usize;
            let texel = texture[ty.min(tex_h - 1) * tex_w + tx.min(tex_w - 1)];
            if texel == 0 {
                continue; // palette-zero cutout, oracle key byte 0x80
            }
            plot_blended(frame, sx + px, sy + py, texel, blend, depth_key);
        }
    }
}

/// Palette-index colors the host resolves once per frame.
#[derive(Debug, Clone, Copy)]
pub struct OrdnanceColors {
    /// Tracer dot - oracle warm yellow-white (0xd8, 0xc1, 0x68).
    pub tracer: u8,
    /// Smoke trail gray - retained for fallback pens.
    pub smoke: u8,
    /// Explosion hot core (white-yellow) - retained fallback pen.
    pub fire_core: u8,
    /// Explosion flame mid (orange) - retained fallback pen.
    pub fire_mid: u8,
    /// Explosion smoke rim (dark gray-brown) - retained fallback pen.
    pub fire_smoke: u8,
    /// Motor flare bright yellow-white - retained fallback pen.
    pub flare: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame::new(32, 32)
    }

    #[test]
    fn ordnance_projection_matches_polygon_chain_under_roll_and_cockpit_pivot() {
        // Regression contract for world anchoring in banked flight: effect
        // points are ordinary polygon-projection points. The forward cockpit
        // aperture intentionally has shear pivot row 379/2 inside a 480-row
        // framebuffer; using the framebuffer centre here was enough to make
        // smoke/explosion sprites orbit away from their terrain contact points.
        let roll = 0x1000_0000u32;
        let yaw = 0x0800_0000u32;
        let (kx, ky, shear_a, shear_b) =
            crate::poly::rolled_projection_coefficients_zoom(640, 480, 0x4000_0000, 0, roll);
        let pitch8 = crate::camera::object_pitch_displacement8(
            640,
            480,
            0x4000_0000,
            0,
            roll,
            0x1000_0000,
        );
        let pcam = crate::poly::PolyCamera {
            x: 1_000_000,
            y: 40_000,
            z: 2_000_000,
            yaw,
            object_lighting: None,
            kx,
            ky,
            center_x8: 640 * 128,
            center_y8: 379 * 128 + pitch8 as i64,
            shear_pivot_y8: 379 * 128,
            depth_scale: crate::camera::object_depth_scale_normalized(
                640,
                480,
                0x4000_0000,
                0,
                roll,
            ),
            pitch_roll_cos: 1 << 30,
            roll_shear_a: shear_a,
            roll_shear_b: shear_b,
        };
        let effects_cam = OrdnanceProjection::from_poly_camera(&pcam);

        // Place the point 120 feet down the oracle camera-forward axis and
        // 15 feet to camera-right. At yaw zero forward is negative world z;
        // nonzero yaw exercises the same camera-space basis as turning flight.
        let distance = 120 * 0x15555i64;
        let lateral = 15 * 0x15555i64;
        let syaw = crate::voxel::sin32(yaw);
        let cyaw = crate::voxel::cos32(yaw);
        let x = pcam.x + ((-syaw * distance + cyaw * lateral) >> 30);
        let z = pcam.z + ((-cyaw * distance - syaw * lateral) >> 30);
        let y = pcam.y + 5 * 87_381;

        let dx = crate::voxel::object_delta32(x - pcam.x);
        let dz = crate::voxel::object_delta32(z - pcam.z);
        let cx = (dx * cyaw - dz * syaw) >> 30;
        let cz = -(dx * syaw + dz * cyaw) >> 30;
        let (sx8, sy8, _) = crate::poly::oracle_project_camera_point(&pcam, (cx, y - pcam.y, cz));
        let expected = (((sx8 + 0x80) >> 8) as i32, ((sy8 + 0x80) >> 8) as i32, cz);
        assert_eq!(effects_cam.project(x, y, z), Some(expected));
    }

    fn fixture_depth_scale() -> u32 {
        crate::camera::oracle_projection(64, 48, 1, 4, 0).object_depth_scale_normalized
    }

    fn fixture_terrain_key(cells: i64) -> u32 {
        crate::camera::normalized_terrain_depth(cells * 64 << 10, 2048)
    }

    fn fixture_ordnance_key(cells: i64) -> u32 {
        ordnance_depth_key_scaled(cells << 19, fixture_depth_scale())
    }

    #[test]
    fn distant_ordnance_point_depth_test_does_not_wrap_behind_far_terrain() {
        let hill = fixture_terrain_key(1100);
        let far_key = fixture_ordnance_key(1300);
        let near_key = fixture_ordnance_key(900);
        assert!(far_key > hill, "far ordnance key {far_key} must stay behind hill key {hill}");
        assert!(near_key < hill, "near ordnance key {near_key} must stay in front of hill key {hill}");

        let mut occluded = frame();
        occluded.depth.fill(hill);
        plot_opaque(&mut occluded, 16, 16, 42, Some(far_key));
        assert_eq!(occluded.pixels[16 * 32 + 16], 0, "far tracer/effect point must stay hidden");

        let mut visible = frame();
        visible.depth.fill(hill);
        plot_opaque(&mut visible, 16, 16, 42, Some(near_key));
        assert_eq!(visible.pixels[16 * 32 + 16], 42, "near tracer/effect point must draw");
    }

    #[test]
    fn distant_textured_effect_triangle_depth_test_does_not_wrap() {
        let texture = [7u8; 4];
        let draw = |key| {
            let mut frame = frame();
            frame.depth.fill(fixture_terrain_key(1100));
            fill_textured_triangle(
                &mut frame,
                [8, 20, 8],
                [8, 8, 20],
                [(0, 0), (0x1_0000, 0), (0, 0x1_0000)],
                &texture,
                2,
                2,
                0,
                Some(key),
            );
            frame.pixels.iter().filter(|&&p| p == 7).count()
        };
        assert_eq!(draw(fixture_ordnance_key(1300)), 0, "far textured effect must stay hidden");
        assert!(draw(fixture_ordnance_key(900)) > 0, "near textured effect must draw");
    }

    #[test]
    fn flipbook_constants_match_extracted_move_triples() {
        assert_eq!(flipbook::AIRBOOM, (5, 19));
        assert_eq!(flipbook::DIRTBOOM, (4, 23));
        assert_eq!(flipbook::WETBOOM, (7, 16));
        assert_eq!(flipbook::NUKEBOOM, (3, 48));
        assert_eq!(flipbook::TRAIL, (4, 8));
    }

    #[test]
    fn flipbook_frame_timing_follows_boom_countdown() {
        let (rate, frames) = flipbook::TRAIL;
        assert_eq!(flipbook_frame(0, rate, frames), 0);
        assert_eq!(flipbook_frame(3, rate, frames), 0);
        assert_eq!(flipbook_frame(4, rate, frames), 1);
        assert_eq!(flipbook_frame(28, rate, frames), 7);
        assert_eq!(flipbook_frame(31, rate, frames), 7);
        assert_eq!(flipbook_ttl(rate, frames), 32);
        assert_eq!(flipbook_ttl(flipbook::DIRTBOOM.0, flipbook::DIRTBOOM.1), 92);
        assert_eq!(flipbook_ttl(flipbook::AIRBOOM.0, flipbook::AIRBOOM.1), 95);
    }

    #[test]
    fn tracer_lod_thresholds_follow_tracer_ai_plots() {
        // TRACER.AI: 1PRT,0,4 / NDOT,0,12 / FDOT,0
        assert_eq!(tracer_lod(3, TRACER_MODEL_CUTOFF, TRACER_DOT_CUTOFF), TracerLod::Model);
        assert_eq!(tracer_lod(4, TRACER_MODEL_CUTOFF, TRACER_DOT_CUTOFF), TracerLod::NearDot);
        assert_eq!(tracer_lod(11, TRACER_MODEL_CUTOFF, TRACER_DOT_CUTOFF), TracerLod::NearDot);
        assert_eq!(tracer_lod(12, TRACER_MODEL_CUTOFF, TRACER_DOT_CUTOFF), TracerLod::FarDot);
        assert_eq!(tracer_lod(400, TRACER_MODEL_CUTOFF, TRACER_DOT_CUTOFF), TracerLod::FarDot);
    }

    #[test]
    fn tracer_distance_lod_uses_radius_in_oracle_scaled_depth() {
        assert_eq!(normal_object_lod_depth_scale(0x4000_0000), TRACER_DEFAULT_LOD_DEPTH_SCALE);
        assert_eq!(TRACER_DEFAULT_LOD_DEPTH_SCALE, 0x800);
        // With scale 0x800 each cutoff unit is exactly 0x200000 world
        // units. The visibility pass adds the BULL radius 0xaaaa8 before
        // multiplying, moving the raw centre-depth boundaries inward.
        let scale = TRACER_DEFAULT_LOD_DEPTH_SCALE;
        let near_edge = 4 * 0x20_0000 - TRACER_VISIBILITY_RADIUS;
        let far_edge = 12 * 0x20_0000 - TRACER_VISIBILITY_RADIUS;
        assert_eq!(near_edge, 7_689_560);
        assert_eq!(far_edge, 24_466_776);
        assert_eq!(near_edge / 0x15555, 88, "near boundary in feet");
        assert_eq!(far_edge / 0x15555, 280, "far boundary in feet");
        assert_eq!(tracer_lod_at_forward_depth(near_edge - 1, scale), Some(TracerLod::Model));
        assert_eq!(tracer_lod_at_forward_depth(near_edge, scale), Some(TracerLod::NearDot));
        assert_eq!(tracer_lod_at_forward_depth(far_edge - 1, scale), Some(TracerLod::NearDot));
        assert_eq!(tracer_lod_at_forward_depth(far_edge, scale), Some(TracerLod::FarDot));
        assert_eq!(
            tracer_lod_at_forward_depth(-TRACER_VISIBILITY_RADIUS - 1, scale),
            None,
            "oracle visibility rejects when forward depth + radius is negative",
        );
    }

    #[test]
    fn tracer_lod_scale_tracks_oracle_zoom_scalar() {
        // DAT_0042988a = (DAT_00429882 >> 0x18) << 5 in the normal cockpit
        // interleave configuration. Zooming in lowers the scalar and keeps
        // the polygonal tracer bolt visible to a larger world distance.
        assert_eq!(normal_object_lod_depth_scale(0x4000_0000), 0x800);
        assert_eq!(normal_object_lod_depth_scale(0x2aaa_aa80), 0x540);
    }

    #[test]
    fn ndot_pattern_is_opaque_center_plus_blended_neighbors() {
        let mut f = frame();
        // Blend that darkens: returns 99 regardless - lets us distinguish
        // blended writes (99) from opaque writes (color 7). A large legacy
        // scale value must still produce the oracle's single-pixel cross.
        let blend = |_new: u8, _old: u8| 99u8;
        draw_tracer_dot(&mut f, 16, 16, TracerLod::NearDot, 7, 8, &blend, None);
        assert_eq!(f.pixels[16 * 32 + 16], 7, "opaque center");
        assert_eq!(f.pixels[16 * 32 + 17], 99, "blended +x neighbor");
        assert_eq!(f.pixels[16 * 32 + 15], 99, "blended -x neighbor");
        assert_eq!(f.pixels[15 * 32 + 16], 99, "blended -y neighbor");
        assert_eq!(f.pixels[17 * 32 + 16], 99, "blended +y neighbor");
        assert_eq!(f.pixels[15 * 32 + 15], 0, "diagonal untouched");
        assert_eq!(f.pixels[16 * 32 + 18], 0, "no resolution-thickened horizontal footprint");
        assert_eq!(f.pixels[18 * 32 + 16], 0, "no resolution-thickened vertical footprint");
    }

    #[test]
    fn ndot_neighbours_follow_single_center_depth_test() {
        let mut f = frame();
        let center = 16 * 32 + 16;
        f.depth[center] = 100;
        // These neighbour depths would reject key 50 if tested per pixel.
        // Oracle helper 00438264 tests only the centre; 0043832f then writes
        // the four neighbours directly.
        for idx in [16 * 32 + 17, 16 * 32 + 15, 15 * 32 + 16, 17 * 32 + 16] {
            f.depth[idx] = 1;
        }
        let blend = |_new: u8, _old: u8| 99u8;
        draw_tracer_dot(&mut f, 16, 16, TracerLod::NearDot, 7, 1, &blend, Some(50));
        assert_eq!(f.pixels[center], 7);
        assert_eq!(f.pixels[16 * 32 + 17], 99, "neighbour is not independently z-tested");

        let mut occluded = frame();
        occluded.depth[center] = 10;
        draw_tracer_dot(&mut occluded, 16, 16, TracerLod::NearDot, 7, 1, &blend, Some(50));
        assert!(occluded.pixels.iter().all(|&p| p == 0), "occluded centre suppresses the whole NDOT cross");
    }

    #[test]
    fn oracle_dot_wiring_uses_palette_pair_table() {
        let mut f = frame();
        let mut table = vec![0u8; 0x1_0000];
        table[(7usize << 8) | 3] = 99;
        f.pixels[8 * 32 + 8] = 3;
        f.blend_table = Some(std::sync::Arc::new(table));
        draw_tracer_dot_oracle(&mut f, 8, 8, TracerLod::FarDot, 7, None);
        assert_eq!(f.pixels[8 * 32 + 8], 99, "table[color<<8 | old]");
    }

    #[test]
    fn mdot_is_single_opaque_pixel_and_fdot_single_blended() {
        let mut f = frame();
        let blend = |_new: u8, _old: u8| 99u8;
        draw_tracer_dot(&mut f, 16, 16, TracerLod::MidDot, 7, 1, &blend, None);
        assert_eq!(f.pixels[16 * 32 + 16], 7);
        assert_eq!(f.pixels[16 * 32 + 17], 0, "no neighbors for MDOT");
        draw_tracer_dot(&mut f, 8, 8, TracerLod::FarDot, 7, 1, &blend, None);
        assert_eq!(f.pixels[8 * 32 + 8], 99, "FDOT center is blended");
        assert_eq!(f.pixels[8 * 32 + 9], 0, "no neighbors for FDOT");
    }

    #[test]
    fn textured_triangle_draws_and_keys_out_zero_texels() {
        let mut f = frame();
        // 2×2 texture: texel (0,0) zero (punch-through), rest 9.
        let tex = [0u8, 9, 9, 9];
        fill_textured_triangle(
            &mut f,
            [4, 12, 4],
            [4, 4, 12],
            [(0, 0), (65535, 0), (0, 65535)],
            &tex,
            2,
            2,
            0,
            None,
        );
        let written = f.pixels.iter().filter(|&&p| p == 9).count();
        assert!(written > 8, "triangle interior is textured, got {written}");
        assert_eq!(f.pixels[4 * 32 + 4], 0, "zero-texel corner is cutout");
    }

    #[test]
    fn textured_triangle_depth_keys_against_buffer() {
        let mut f = frame();
        f.depth[6 * 32 + 6] = 10; // closer terrain pixel
        let tex = [9u8, 9, 9, 9];
        fill_textured_triangle(
            &mut f,
            [4, 12, 4],
            [4, 4, 12],
            [(0, 0), (65535, 0), (0, 65535)],
            &tex,
            2,
            2,
            0,
            Some(20),
        );
        assert_eq!(f.pixels[6 * 32 + 6], 0, "occluded pixel not written");
        assert_eq!(f.pixels[5 * 32 + 5], 9, "unoccluded pixel written");
    }

    #[test]
    fn blend_classes_screen_door_coverage() {
        // 0x200 class should cover more pixels than 0x600 class.
        let count = |flags: u16| {
            let mut f = frame();
            let tex = [9u8, 9, 9, 9];
            fill_textured_triangle(
                &mut f,
                [2, 20, 2],
                [2, 2, 20],
                [(0, 0), (65535, 0), (0, 65535)],
                &tex,
                2,
                2,
                flags,
                None,
            );
            f.pixels.iter().filter(|&&p| p == 9).count()
        };
        let opaque = count(0);
        let b200 = count(0x200);
        let b600 = count(0x600);
        assert_eq!(opaque, count(0), "opaque coverage deterministic");
        assert!(b200 < opaque && b200 > b600, "200={b200} 600={b600} opaque={opaque}");
    }

    #[test]
    fn textured_triangle_hicolor_filters_existing_pixels() {
        let mut f = frame();
        f.pixels.fill(200);
        let mut shade = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                shade[row * 256 + color] = if row == 0x20 { color as u8 } else { (color / 2) as u8 };
            }
        }
        f.shade_table = Some(std::sync::Arc::new(shade));
        let tex = [0x10u8, 0x10, 0x10, 0x10];
        fill_textured_triangle(
            &mut f,
            [4, 12, 4],
            [4, 4, 12],
            [(0, 0), (65535, 0), (0, 65535)],
            &tex,
            2,
            2,
            0x80,
            None,
        );
        let filtered = f.pixels.iter().filter(|&&p| p == 100).count();
        assert!(filtered > 8, "hi-color texels are shade rows over old pixels, got {filtered}");
    }

    #[test]
    fn textured_triangle_uses_nested_palette_pair_blend_table() {
        let mut f = frame();
        f.pixels.fill(40);
        let mut blend = vec![0u8; 256 * 256];
        for source in 0..256usize {
            for old in 0..256usize {
                blend[source * 256 + old] = ((source + old) / 2) as u8;
            }
        }
        f.blend_table = Some(std::sync::Arc::new(blend));
        let tex = [100u8, 100, 100, 100];
        fill_textured_triangle(
            &mut f,
            [2, 20, 2],
            [2, 2, 20],
            [(0, 0), (65535, 0), (0, 65535)],
            &tex,
            2,
            2,
            0x400,
            None,
        );
        // B(100,40)=70 with the exact table above. No screen-door pixels are
        // dropped when the translucency table exists.
        let count70 = f.pixels.iter().filter(|&&p| p == 70).count();
        assert!(count70 > 20, "expected broad 0x400 blended coverage, got {count70}");
        assert_eq!(f.pixels.iter().filter(|&&p| p == 100).count(), 0, "source is never written opaquely");
    }

    #[test]
    fn flare_scale_matches_oracle_division_chain() {
        // 0x18000 div (max(key−10,0)+0x30): at key 0 the divisor is 0x30.
        assert_eq!(flare_scale(0), 0x18000 / 0x30);
        assert_eq!(flare_scale(10), 0x18000 / 0x30, "key clamped at zero below 10");
        assert_eq!(flare_scale(10 + 0x30), 0x18000 / (0x30 + 0x30));
    }

    #[test]
    fn glue_head_tail_split_by_low_bit() {
        // Head verts (even y) sit at the object position, tail verts
        // (odd y) at position − velocity - the GLUE chaining rule.
        use cg_asset::three_do::{Face, Model, Triangle, Vertex};
        let model = Model {
            name: "tra_h".into(),
            header_dwords: [0; 7],
            faces: vec![Face {
                texture: "STRAIL01.PCX".into(),
                tex_wlog2: 8,
                tex_hlog2: 8,
                transparency_key: 0x80,
                rgb: [0; 3],
                specular_enable: 0,
                specular_cache_index: 0,
                flags: 0xc8,
                flat_color: 0,
                texture_pixels: None,
                texture_width: 0,
                texture_height: 0,
                anim_frames: 11,
                anim_register: 3,
            }],
            vertices: vec![
                Vertex { x: 0, y: 684, z: 0, u: 0, v: 0 },
                Vertex { x: 0, y: 110601, z: 0, u: 0, v: 0 },
            ],
            triangles: vec![Triangle { flags: 0, face: 0, verts: [0, 1, 0], normals: [0, 0, 0] }],
            normals: vec![[0; 3]],
            attachments: vec![],
        };
        let verts = glue_ribbon_verts(&model, 1000, 2000, 3000, 400, 500, 600);
        assert_eq!(verts[0], (1000, 2000, 3000), "head at object position");
        assert_eq!(verts[1], (600, 1500, 2400), "tail at position − velocity");
    }
}
