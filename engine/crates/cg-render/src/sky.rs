//! Sky gradient, cloud plane, and cloud-whiteout helpers.
//!
//! Spec: `docs/specs/environment-spec.md` §§2–3 and
//! `docs/specs/voxel-renderer-spec.md` §7.
//!
//! Decoded semantics honored:
//! - SKYGRAD files are palette carriers; the sky is not their 4×4 pixel image
//! - the sky clear is a procedural per-scanline DDA ramp; half-step spans use
//!   the oracle's adjacent-byte 2×2 ordered replication pattern
//! - the cloud plane is horizontal and its world altitude is
//!   `(cloud feet - lowest elevation feet) * 0x15555`, saturated at
//!   `0x1fffffff`; zero disables the plane
//! - cloud texel `0x20` is the transparency key
//! - whiteout inside the cloud layer is a per-pixel shade-table post-process
//!
//! Honest substitutions (spec open items):
//! - cloud compositing uses the caller-provided primary 64×256 shade table,
//!   as byte-decoded; construction of that table belongs to the palette layer
//! - the exact camera-global provenance/units of the cloud scanline quotient
//!   remain camera/projection scope; the renderer implements the oracle
//!   quotient/shift mip reduction once that quotient is formed

use crate::Frame;

/// Number of interpolation levels in the oracle sky ramp: sixteen blue-ramp
/// slots plus the separate horizon/haze slot.
pub const SKY_LEVELS: usize = 17;

/// One DDA color step in the sky accumulator. The oracle clear tests the
/// ramp in `0x1000`-sized steps and saturates at the half-step before level
/// 16 (`0xf800`) when its ordered transition is folded away.
pub const SKY_LEVEL_STEP: i64 = 4_096;

/// Procedural sky gradient in the master palette's index space.
///
/// `levels[1]` through `levels[16]` are the oracle sky bytes (lightest at 1,
/// darkest at 16). `levels[0]` retains the separate horizon/haze color used
/// by fog; oracle byte zero is suppressed in the sky clear itself. `rows`
/// retains the construction order (zenith-to-horizon) for diagnostics and
/// compatibility with the headless debug output.
pub struct SkyGradient {
    /// Palette entries ordered zenith-to-horizon as supplied by the loader.
    pub rows: Vec<u8>,
    /// Palette entries ordered by oracle sky byte: haze donor at 0, lightest
    /// sky at 1, darkest zenith at 16.
    pub levels: Vec<u8>,
    pub haze_index: u8,
}

impl SkyGradient {
    /// Oracle literal sky bytes 1..16.
    ///
    /// Level zero remains zero in this representation but is never emitted:
    /// the protected SKYGRAD insertion makes entries 0..15 land in runtime
    /// palette slots 1..16, and the sky clear suppresses byte zero.
    pub fn oracle_literal() -> Self {
        let levels: Vec<u8> = (0..SKY_LEVELS).map(|index| index as u8).collect();
        let rows = levels.iter().rev().copied().collect();
        SkyGradient {
            rows,
            levels,
            haze_index: 0,
        }
    }

    /// Build from a SKYGRAD palette-carrier strip.
    ///
    /// The oracle does not nearest-match SKYGRAD colors into a static master
    /// palette. Protected dynamic-palette insertion makes the emitted bytes
    /// literally 1..16, so any already-resolved palette indices supplied by a
    /// legacy loader are intentionally ignored. The strip arguments remain in
    /// the signature for loader compatibility until palette negotiation owns
    /// the insertion interface.
    pub fn from_strip(strip_height: usize, strip: &[u8], _screen_height: usize) -> Self {
        let _ = strip_height;
        let mut sky = Self::oracle_literal();
        sky.haze_index = strip.last().copied().unwrap_or(0);
        sky
    }

    /// Construct directly from level-ordered palette indices.
    ///
    /// This is a low-level diagnostic hook for negotiated palette experiments;
    /// oracle mission rendering through [`Self::from_strip`] uses literal sky
    /// bytes 1..16 instead. Level 0 is horizon/haze metadata and is not a sky
    /// byte; the last supplied level is zenith.
    pub fn from_levels(levels: &[u8]) -> Self {
        let mut owned = levels.to_vec();
        owned.resize(SKY_LEVELS, owned.last().copied().unwrap_or(0));
        owned.truncate(SKY_LEVELS);
        let rows = owned.iter().rev().copied().collect();
        let haze_index = owned.first().copied().unwrap_or(0);
        SkyGradient {
            rows,
            levels: owned,
            haze_index,
        }
    }

    pub fn flat(index: u8, screen_height: usize) -> Self {
        let _ = screen_height;
        Self::from_levels(&[index; SKY_LEVELS])
    }

    /// Palette index for a nonnegative sky DDA accumulator when the oracle is
    /// in one of its uniform-color spans. In a half-step transition span this
    /// returns the nearer rounded level for diagnostics; use
    /// [`Self::ordered_pair_at_dda`] for framebuffer writes.
    #[inline]
    pub fn index_at_dda(&self, accumulator: i64) -> u8 {
        if accumulator <= 0 {
            return self.levels.get(1).copied().unwrap_or(0);
        }
        let level = ((accumulator + SKY_LEVEL_STEP / 2) / SKY_LEVEL_STEP)
            .clamp(1, (SKY_LEVELS - 1) as i64) as usize;
        self.levels.get(level).copied().unwrap_or(0)
    }

    /// Oracle packed sky byte pair at a nonnegative DDA accumulator.
    ///
    /// The clear suppresses byte zero: the whole first level is uniform byte
    /// 1. For nonzero levels, the lower half-step alternates bytes `level`
    /// and `level + 1` in four-pixel groups, while the upper half-step is
    /// uniform byte `level + 1`. At `0xf800` and above byte 16 is saturated.
    /// The returned tuple is the oracle's pre-swap `(high byte, low byte)`;
    /// the scanline writer performs the parity swap and little-endian layout.
    #[inline]
    pub fn ordered_pair_at_dda(&self, accumulator: i64) -> (u8, u8) {
        let at = |level: usize| self.levels.get(level).copied().unwrap_or(0);
        if accumulator <= 0 {
            let color = at(1);
            return (color, color);
        }
        if accumulator >= 63_488 {
            let color = at(SKY_LEVELS - 1);
            return (color, color);
        }
        let level = (accumulator >> 12) as usize;
        if accumulator & 2_048 != 0 || level == 0 {
            let color = at((level + 1).min(SKY_LEVELS - 1));
            (color, color)
        } else {
            (at(level), at(level + 1))
        }
    }
}

/// Oracle dark-atmosphere classification from raw SKYGRAD entry zero.
/// The channel sum threshold drives cloud inversion, signed mip bias, and
/// whiteout row inversion.
pub fn skygrad_dark_atmosphere(entry0_rgb: [u8; 3]) -> bool {
    entry0_rgb.iter().map(|&channel| channel as u32).sum::<u32>() < 61
}

/// Oracle `DAT_00454d20` inversion byte for the dark-atmosphere class.
pub fn cloud_inversion_byte(dark_atmosphere: bool) -> u8 {
    if dark_atmosphere { 63 } else { 0 }
}

/// Oracle cloud-plane altitude conversion. The result is in unshifted
/// object/world units (the compositor compares it directly with camera alt).
/// Positive overflow saturates at `0x1fffffff`; zero disables the plane.
pub fn cloud_plane_altitude(cloud_layer_feet: i32, lowest_elevation_feet: i32) -> i32 {
    ((cloud_layer_feet as i64 - lowest_elevation_feet as i64)
        * cg_mission::POSITION_UNITS_PER_FOOT)
        .min((1i64 << 29) - 1) as i32
}

/// Whiteout shade-table level for a camera at `camera_alt` relative to the
/// cloud plane. Both altitudes are unshifted object/world units. With the
/// dark-atmosphere inversion flag set the oracle XORs the level with `0x3f`.
pub fn whiteout_level(cloud_plane_alt: i64, camera_alt: i64, inverted: bool) -> u8 {
    let diff = (cloud_plane_alt as i32).wrapping_sub(camera_alt as i32);
    // Oracle scene whiteout uses xor-with-sign-mask without the compensating
    // subtract. Above the plane (negative diff) the magnitude is -diff-1.
    let magnitude = ((diff as u32) ^ ((diff >> 31) as u32)) >> 17;
    let level = (56i64 - magnitude as i64).clamp(32, 56) as u8;
    if inverted { level ^ 63 } else { level }
}

/// Oracle whiteout gate. The remap exists only when the unclamped level is
/// strictly above 0x20; the XOR inversion happens after that gate, so an
/// inverted atmosphere does not manufacture whiteout outside the layer.
fn active_whiteout_level(cloud_plane_alt: i64, camera_alt: i64, inverted: bool) -> Option<u8> {
    let diff = (cloud_plane_alt as i32).wrapping_sub(camera_alt as i32);
    let magnitude = ((diff as u32) ^ ((diff >> 31) as u32)) >> 17;
    let level = 56i64 - magnitude as i64;
    if level <= 32 {
        return None;
    }
    let level = level.min(56) as u8;
    Some(if inverted { level ^ 63 } else { level })
}

/// Oracle scanline-quotient cloud mip reduction.
///
/// `cloud_width` is the level-0 square texture width. The oracle uses its
/// trailing-zero count plus four as the shift and clamps at mip 8; this is
/// intentionally independent of the terrain renderer's distance thresholds.
#[inline]
pub fn cloud_mip_from_scanline_quotient(scanline_quotient: u64, cloud_width: usize) -> usize {
    let shift = cloud_width.trailing_zeros() + 4;
    ((scanline_quotient >> shift).min(8)) as usize
}

/// Cloud layer: horizontal texture plane at a fixed altitude, with a mip
/// pyramid built exactly like the terrain's.
pub struct CloudLayer {
    /// Plane altitude in raw object/world units (same scale as camera alt).
    pub altitude: i32,
    /// Mip pyramid of texel bytes; level 0 full resolution, row-major.
    pub mips: Vec<Vec<u8>>,
    /// Primary shade table, indexed as level<<8 | framebuffer byte.
    pub shade_table: Vec<u8>,
    /// Oracle `DAT_00454d20` atmosphere inversion class, decoded from the
    /// sky carrier's dark/light palette entry. It signs the mip bias and
    /// XORs active whiteout rows with 0x3f.
    pub dark_inversion: bool,
    /// Oracle `DAT_0042cc20` compositing mode. Mode 2 blends/replicates in
    /// two-pixel groups; other nonzero modes use the four-pixel path. The
    /// standard startup configuration byte is 1, so four-pixel compositing is
    /// the default even though mode 2 exists as the high-detail option.
    pub detail_mode: u8,
    pub size: usize,
}

impl CloudLayer {
    pub fn new(size: usize, altitude: i32, texels: &[u8], dark_inversion: bool, shade_table: Vec<u8>) -> Self {
        // A mission `-` cloud binding is an absent plane, not a zero-sized
        // texture. Canonicalize it to altitude zero - the oracle's disable
        // value - so callers can construct the layer unconditionally.
        if size == 0 || texels.len() < size * size {
            return CloudLayer::new(1, 0, &[0], dark_inversion, shade_table);
        }
        let mut mips = vec![texels.to_vec()];
        let mut level_size = size;
        let mut target_mip = 1usize;
        // Oracle chain: exactly eight arithmetic 2x2 downsamples when the
        // source resolution permits them. Each target level adds a small
        // signed bias; coarse levels intentionally turn sparse transparent
        // regions toward haze/shade rather than preserving holes.
        while level_size > 1 && target_mip <= 8 {
            let finer = mips.last().unwrap();
            let coarse_size = level_size / 2;
            let mut coarse = vec![0u8; coarse_size * coarse_size];
            let mut bias = ((target_mip - 1) * 3 >> 2) as i32;
            if dark_inversion {
                bias = -bias;
            }
            for z in 0..coarse_size {
                for x in 0..coarse_size {
                    let sx = 2 * x;
                    let sz = 2 * z;
                    let sum = finer[sz * level_size + sx] as i32
                        + finer[sz * level_size + sx + 1] as i32
                        + finer[(sz + 1) * level_size + sx] as i32
                        + finer[(sz + 1) * level_size + sx + 1] as i32;
                    let avg = (sum + 2) >> 2;
                    let mut out = (avg + bias) as u8;
                    if out > 63 {
                        out = 63;
                    }
                    coarse[z * coarse_size + x] = out;
                }
            }
            mips.push(coarse);
            level_size = coarse_size;
            target_mip += 1;
        }
        CloudLayer {
            altitude,
            mips,
            shade_table,
            dark_inversion,
            detail_mode: 1,
            size,
        }
    }

    /// Return a copy using the oracle cloud compositing detail mode.
    /// Values other than 4 use the normal mode-2 path.
    pub fn with_detail_mode(mut self, detail_mode: u8) -> Self {
        self.detail_mode = detail_mode;
        self
    }

    #[inline]
    pub fn sample(&self, x: i32, z: i32, mip: usize) -> u8 {
        let level_size = (self.size >> mip) as i32;
        // As with terrain, cloud dimensions are powers of two in oracle data;
        // masking is bit-exact Euclidean wrapping there and avoids inner-loop
        // division. Synthetic dimensions retain the general path.
        let power_of_two = level_size & (level_size - 1) == 0;
        let (xw, zw) = if power_of_two {
            (x & (level_size - 1), z & (level_size - 1))
        } else {
            (x.rem_euclid(level_size), z.rem_euclid(level_size))
        };
        self.mips[mip][(zw * level_size + xw) as usize]
    }

    /// Apply the in-cloud whiteout post-process to an indexed framebuffer.
    /// This is the oracle's whole-viewport shade-table remap, not a per-object
    /// or per-cloud-texel effect. The oracle applies no pass at all once the
    /// unclamped whiteout level falls to row `0x20` or below.
    pub fn apply_whiteout(&self, pixels: &mut [u8], camera_alt: i64, inverted: bool) {
        self.apply_whiteout_with_glare(pixels, camera_alt, inverted, 0);
    }

    /// Apply the oracle scene-effects whiteout byte after compositing the sun
    /// lens flare. `sun_glare` is the byte left in DAT_00457cc0 by 004580fa.
    /// When cloud whiteout is independently active, 00457e2c byte-adds the
    /// cloud row to that existing byte and clamps at 0x38 before one whole-
    /// viewport shade remap; it does not apply two independent remaps.
    pub fn apply_whiteout_with_glare(
        &self,
        pixels: &mut [u8],
        camera_alt: i64,
        inverted: bool,
        sun_glare: u8,
    ) {
        let Some(level) = self.composed_whiteout_level(camera_alt, inverted, sun_glare) else {
            return;
        };
        let base = (level as usize) << 8;
        for pixel in pixels {
            *pixel = self.shade_table[base | *pixel as usize];
        }
    }

    /// Apply the composited whiteout byte to the oracle viewport rectangle.
    /// The source loop processes pixel pairs: the row byte count is
    /// `2 * ceil(width / 2)`, intentionally covering one extra byte for an
    /// odd-width viewport. Valid oracle viewports are inside the framebuffer;
    /// extra clipping here only protects the Rust allocation from malformed
    /// caller rectangles.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_whiteout_with_glare_viewport(
        &self,
        pixels: &mut [u8],
        framebuffer_pitch: usize,
        camera_alt: i64,
        inverted: bool,
        sun_glare: u8,
        viewport_x: i64,
        viewport_y: i64,
        viewport_width: i64,
        viewport_height: i64,
    ) {
        let Some(level) = self.composed_whiteout_level(camera_alt, inverted, sun_glare) else {
            return;
        };
        if framebuffer_pitch == 0 || viewport_width <= 0 || viewport_height <= 0 {
            return;
        }
        let base = (level as usize) << 8;
        let pair_bytes = (((viewport_width + 1) / 2) * 2) as usize;
        let left = viewport_x.max(0) as usize;
        let top = viewport_y.max(0) as usize;
        let bottom = viewport_y + viewport_height;
        for row in top..bottom.max(top as i64) as usize {
            let row_start = row.saturating_mul(framebuffer_pitch);
            if row_start >= pixels.len() {
                break;
            }
            let row_allocation_end = (row_start + framebuffer_pitch).min(pixels.len());
            let start = (row_start + left).min(row_allocation_end);
            let end = (start + pair_bytes).min(row_allocation_end);
            for pixel in &mut pixels[start..end] {
                *pixel = self.shade_table[base | *pixel as usize];
            }
        }
    }

    fn composed_whiteout_level(&self, camera_alt: i64, inverted: bool, sun_glare: u8) -> Option<u8> {
        if self.shade_table.len() < 64 * 256 {
            return None;
        }
        // `inverted` is retained for callers modeling a separate view inversion;
        // the oracle atmosphere inversion `DAT_00454d20` is layer data. XORing
        // the two booleans composes independent inversions without double-counting.
        let inverted = inverted ^ self.dark_inversion;
        let cloud_level = if self.altitude == 0 || self.detail_mode == 0 {
            None
        } else {
            active_whiteout_level(self.altitude as i64, camera_alt, inverted)
        };
        let mut level = match cloud_level {
            Some(cloud) => {
                let sum = cloud.wrapping_add(sun_glare);
                // The oracle compares the byte accumulator against 0x38 with
                // a signed JLE. In the reachable range the sum is positive,
                // so this is the ordinary 0x38 clamp.
                if (sum as i8) > 56 { 56 } else { sum }
            }
            None => sun_glare,
        };
        if level >= 64 {
            // Sun glare itself is already clamped to 0x3f and the oracle cloud
            // composition clamps the sum to 0x38. Keep corrupt/out-of-range
            // caller input inside the allocated table rather than panicking.
            level = 63;
        }
        if level == 0 { None } else { Some(level) }
    }
}

/// Transparency key in the cloud texture - byte-decoded constant.
pub const CLOUD_TRANSPARENT: u8 = 32;

/// Initial dword of the oracle star-twinkle LFSR at `DAT_004585d1`.
pub const STARFIELD_SEED_INIT: u32 = 464_881_149;

/// Render one `.SKY` star table with the oracle's angular projection,
/// twinkle LFSR, and palette-pair translucency writes.
///
/// `.SKY` data is a flat little-endian dword table. Byte zero is the star
/// magnitude, byte one its elevation coordinate, and the high sixteen bits
/// its full-circle bearing. The oracle culls bearings outside ±0x30000000
/// around the backward camera axis, projects through the polygon camera's
/// KX/KY and roll-shear fields, and blends directly over the framebuffer -
/// there is deliberately no depth test. When a dim star loses the twinkle
/// comparison the oracle terminates the whole pass, preserving the table's
/// magnitude ordering as part of the visible star density.
pub fn render_starfield(
    frame: &mut Frame,
    star_data: &[u8],
    twinkle_seed: &mut u32,
    cam: &crate::poly::PolyCamera,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
) {
    let Some(blend_table) = frame.blend_table.clone() else {
        return;
    };
    if blend_table.len() < 256 * 256 || frame.width == 0 || frame.height == 0 {
        return;
    }

    let stride = frame.width;
    let pitch_displacement8 = cam.center_y8 - cam.shear_pivot_y8;
    let left = viewport_x;
    let right = viewport_x + viewport_width;
    let top = viewport_y;
    let bottom = viewport_y + viewport_height;

    for entry in star_data.chunks_exact(4) {
        let dword = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let bearing = dword & !(u16::MAX as u32);
        let cull = cam
            .yaw
            .wrapping_sub(bearing)
            .wrapping_add(cg_mission::oracle_angle_turn_fraction(11, 16));
        if cull >= cg_mission::oracle_angle_turn_fraction(3, 8) {
            continue;
        }
        let relative = cull.wrapping_sub(cg_mission::oracle_angle_turn_fraction(3, 16));
        let (cos, sin) = cg_mission::trig_pair(relative);
        if cos == 0 {
            continue;
        }

        // Oracle instruction sequence: 32×32 product, SHRD only the low
        // dividend half by one bit (EDX itself is not shifted), then signed
        // EDX:EAX division by cosine. Reproduce that exact bit-level dividend;
        // for normal nonzero product high words it remains effectively the
        // full tangent-scaled KX term rather than a clean arithmetic half.
        let x_product = sin as i64 * cam.kx;
        let x_lo = x_product as u32;
        let x_hi = ((x_product >> 32) as u32).wrapping_shl(31);
        let dividend_lo = (x_lo >> 1) | x_hi;
        let dividend = ((((x_product >> 32) as u32 as u64) << 32) | dividend_lo as u64) as i64;
        let x_quotient = dividend / cos as i64;

        // Byte one is an unsigned elevation coordinate. SHLD edx,eax,25 after
        // the signed multiply is the wrapping low dword of product>>7.
        let elevation_product = entry[1] as i64 * cam.ky;
        let elevation_term = ((elevation_product >> 7) as i32) as i64;
        let ybase = elevation_term
            + pitch_displacement8
            + crate::poly::projection_shear_term(cam.roll_shear_a, x_quotient);
        let screen_x8 = cam.center_x8 + x_quotient
            - crate::poly::projection_shear_term(cam.roll_shear_b, ybase);
        let screen_y8 = cam.shear_pivot_y8 + ybase;
        let x = screen_x8 >> 8;
        let y = screen_y8 >> 8;
        if x + 1 >= right || x <= left || y + 1 >= bottom || y <= top {
            continue;
        }

        // LFSR step at 004585f8: rol9, then add the sign-masked polynomial
        // constant. Only low bits 1..5 participate in the visible random
        // threshold, so the twinkle cadence is a 31-level comparison.
        let rotated = twinkle_seed.rotate_left(9);
        *twinkle_seed = rotated.wrapping_add(((rotated as i32) >> 31) as u32 & 1_751_817);
        let random = (*twinkle_seed as u8 & 62).wrapping_add(1);
        let magnitude = entry[0];
        if magnitude < random {
            break;
        }
        let star_color = ((magnitude - random) >> 3).wrapping_add(32);
        let center = y as usize * stride + x as usize;
        let blend = |frame: &mut Frame, offset: usize, color: u8| {
            let destination = frame.pixels[offset] as usize;
            frame.pixels[offset] = blend_table[(color as usize) << 8 | destination];
        };
        blend(frame, center, star_color);
        if star_color > 48 {
            let neighbor_color = (star_color >> 1).wrapping_add(10);
            blend(frame, center + stride, neighbor_color);
            blend(frame, center - stride, neighbor_color);
            blend(frame, center + 1, neighbor_color);
            blend(frame, center - 1, neighbor_color);
        }
    }
}

/// Raw camera-depth value assigned to all four celestial-billboard vertices
/// by oracle `sun_render` (`MOV EBP,0x7ffffffe` before `billboard_quad_setup`).
pub const CELESTIAL_ORACLE_DEPTH: i64 = i32::MAX as i64 - 1;

/// Far key used for that maximum-positive oracle depth in cg-render's
/// normalized u32 depth representation. The oracle painter runs before
/// terrain; later terrain and object passes therefore remain able to occlude
/// the sky-anchor quad instead of the quad becoming a foreground depth wall.
pub const CELESTIAL_DEPTH_KEY: u32 = u32::MAX - 1;

/// Projected celestial billboard state in oracle 8.8 screen coordinates.
/// Corner order is the exact order written by `00458472` into the first four
/// 3DO vertex records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CelestialBillboard {
    pub center_x8: i64,
    pub center_y8: i64,
    /// DAT_00424464 seed before roll sine/cosine expansion.
    pub scale_seed: i32,
    /// Unscaled horizontal cosine/sine half-extents (ECX/ESI in 00458472).
    pub x_cos: i32,
    pub x_sin: i32,
    /// Vertical-aspect-scaled cosine/sine half-extents (EBP/EDX in 00458472).
    pub y_cos: i32,
    pub y_sin: i32,
    /// `(x8,y8)` corners in oracle write order: top-left, top-right,
    /// bottom-right, bottom-left at zero roll.
    pub corners8: [(i64, i64); 4],
}

#[inline]
fn oracle_shrd1_quotient(product: i64, divisor: i32) -> Option<i32> {
    if divisor == 0 {
        return None;
    }
    // x86 SHRD EAX,EDX,1 leaves EDX intact, shifts the low dividend half,
    // and injects only EDX bit zero into EAX bit 31. The signed EDX:EAX
    // pair is then the IDIV dividend.
    let product_lo = product as u32;
    let product_hi = (product >> 32) as u32;
    let dividend_lo = (product_lo >> 1) | product_hi.wrapping_shl(31);
    let dividend = ((((product_hi as u64) << 32) | dividend_lo as u64)) as i64;
    let quotient = dividend.checked_div(divisor as i64)?;
    if quotient < i32::MIN as i64 || quotient > i32::MAX as i64 {
        return None;
    }
    Some(quotient as i32)
}

#[inline]
fn imul_high32(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}

#[inline]
fn imul_shld16(a: i32, b: i32) -> i32 {
    // SHLD EDX,EAX,16 after IMUL keeps bits 16..47 of the signed product.
    ((a as i64 * b as i64) >> 16) as i32
}

#[inline]
fn celestial_shear_term(coefficient: i32, value: i32) -> i32 {
    // Unlike the ordinary polygon projection-site chain, 00458009 multiplies
    // the high product word by eight after IMUL (`LEA EDX,[EDX*8]`).
    imul_high32(coefficient, value).wrapping_mul(8)
}

/// Project the mission sun/moon object exactly through oracle `00458009`.
///
/// `sun_bearing` is oracle DAT_00424280 and `sun_pitch_angle` DAT_0042427c.
/// The result is a screen-space quad, not a world-space object placement:
/// horizontal position is tangent of the backward-camera relative bearing
/// times KX, vertical position is tangent of the negative sun pitch through
/// the noninterpolated 512-entry table times KY, and both coordinates carry
/// the byte-decoded post-multiply roll shear terms. `aspect_width/height` are
/// the full display-mode dimensions used to derive oracle AY; use framebuffer
/// dimensions even when a cockpit aperture is shorter.
pub fn project_celestial_billboard(
    cam: &crate::poly::PolyCamera,
    roll: u32,
    sun_bearing: u32,
    sun_pitch_angle: u32,
    aspect_width: i64,
    aspect_height: i64,
) -> Option<CelestialBillboard> {
    project_celestial_billboard_scale_shift(
        cam,
        roll,
        sun_bearing,
        sun_pitch_angle,
        aspect_width,
        aspect_height,
        2,
    )
}

/// Project the sun position using oracle `sun_flare_render`'s larger scale
/// seed (`SHR EDX,1`, one bit less reduction than the celestial disc). The
/// bearing, elevation, division, shear, center, and corner chains are the
/// same byte operations as `00458009`; only this scale shift differs.
pub fn project_sun_flare_billboard(
    cam: &crate::poly::PolyCamera,
    roll: u32,
    sun_bearing: u32,
    sun_pitch_angle: u32,
    aspect_width: i64,
    aspect_height: i64,
) -> Option<CelestialBillboard> {
    project_celestial_billboard_scale_shift(
        cam,
        roll,
        sun_bearing,
        sun_pitch_angle,
        aspect_width,
        aspect_height,
        1,
    )
}

#[allow(clippy::too_many_arguments)]
fn project_celestial_billboard_scale_shift(
    cam: &crate::poly::PolyCamera,
    roll: u32,
    sun_bearing: u32,
    sun_pitch_angle: u32,
    aspect_width: i64,
    aspect_height: i64,
    scale_shift: u32,
) -> Option<CelestialBillboard> {
    let cull = cam
        .yaw
        .wrapping_sub(sun_bearing)
        .wrapping_add(cg_mission::oracle_angle_turn_fraction(11, 16));
    if cull >= cg_mission::oracle_angle_turn_fraction(3, 8) {
        return None;
    }
    let relative = cull.wrapping_sub(cg_mission::oracle_angle_turn_fraction(3, 16));
    let (bearing_cos, bearing_sin) = cg_mission::trig_pair(relative);
    let x_quotient = oracle_shrd1_quotient(
        bearing_sin as i64 * cam.kx as i32 as i64,
        bearing_cos,
    )?;

    let elevation_gate = sun_pitch_angle
        .wrapping_neg()
        .wrapping_add(cg_mission::oracle_angle_turn_fraction(1, 4));
    if elevation_gate >= 1 << 31 {
        return None;
    }
    let elevation_angle = elevation_gate.wrapping_sub(cg_mission::oracle_angle_turn_fraction(1, 4));
    let elevation_index = (elevation_angle >> 23) as usize;
    let elevation_sin = cg_mission::sin512_entry(elevation_index);
    let elevation_cos = cg_mission::sin512_entry(elevation_index + 128);
    let y_quotient = oracle_shrd1_quotient(
        elevation_sin as i64 * cam.ky as i32 as i64,
        elevation_cos,
    )?;

    let vertical_shear = celestial_shear_term(cam.roll_shear_a, x_quotient);
    let pitch_displacement = (cam.center_y8 as i32).wrapping_sub(cam.shear_pivot_y8 as i32);
    let ybase = y_quotient
        .wrapping_add(vertical_shear)
        .wrapping_add(pitch_displacement);
    let horizontal_shear = celestial_shear_term(cam.roll_shear_b, ybase);
    let center_x8 = (cam.center_x8 as i32)
        .wrapping_add(x_quotient)
        .wrapping_sub(horizontal_shear) as i64;
    let center_y8 = (cam.shear_pivot_y8 as i32).wrapping_add(ybase) as i64;

    let (roll_cos, roll_sin) = cg_mission::trig_pair(crate::camera::clamped_roll(roll));
    // MOV EAX,KX; IMUL roll_cos; SHR EDX,scale_shift. The logical shift is
    // observable only if a sign bit ever appears; normal oracle roll clamping
    // keeps the cosine positive, but preserve the byte-level operation anyway.
    let scale_product = cam.kx as i32 as i64 * roll_cos as i64;
    let scale_seed = (((scale_product >> 32) as u32) >> scale_shift) as i32;
    let x_cos = imul_high32(scale_seed, roll_cos);
    let x_sin = imul_high32(scale_seed, roll_sin);
    let aspect_y = crate::camera::aspect_y(aspect_width, aspect_height);
    let y_cos = imul_shld16(x_cos, aspect_y);
    let y_sin = imul_shld16(x_sin, aspect_y);

    let cx = center_x8 as i32;
    let cy = center_y8 as i32;
    let corner = |x: i32, y: i32| (x as i64, y as i64);
    let corners8 = [
        corner(
            cx.wrapping_sub(x_cos).wrapping_add(x_sin),
            cy.wrapping_sub(y_cos).wrapping_sub(y_sin),
        ),
        corner(
            cx.wrapping_add(x_cos).wrapping_add(x_sin),
            cy.wrapping_sub(y_cos).wrapping_add(y_sin),
        ),
        corner(
            cx.wrapping_add(x_cos).wrapping_sub(x_sin),
            cy.wrapping_add(y_cos).wrapping_add(y_sin),
        ),
        corner(
            cx.wrapping_sub(x_cos).wrapping_sub(x_sin),
            cy.wrapping_add(y_cos).wrapping_sub(y_sin),
        ),
    ];

    Some(CelestialBillboard {
        center_x8,
        center_y8,
        scale_seed,
        x_cos,
        x_sin,
        y_cos,
        y_sin,
        corners8,
    })
}

#[inline]
fn oracle_screen_cross32(points: [(i64, i64); 3]) -> i32 {
    let x1 = points[0].0 as i32;
    let y1 = points[0].1 as i32;
    let x2 = points[1].0 as i32;
    let y2 = points[1].1 as i32;
    let x3 = points[2].0 as i32;
    let y3 = points[2].1 as i32;
    let first = imul_shld16(
        y2.wrapping_sub(y1),
        x3.wrapping_sub(x1),
    );
    let second = imul_shld16(
        x2.wrapping_sub(x1),
        y3.wrapping_sub(y1),
    );
    first.wrapping_sub(second)
}

/// Restore the deterministic outside-aperture state after a celestial pass.
/// The voxel sky setup clears the whole frame to zero and maximum depth before
/// painting only the world aperture, so bytes outside that aperture have this
/// state regardless of cockpit artwork composited much later.
fn clip_celestial_to_viewport(
    frame: &mut Frame,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
) {
    let width = frame.width as i64;
    let height = frame.height as i64;
    let left = viewport_x.max(0);
    let right = (viewport_x + viewport_width).min(width).max(left);
    let top = viewport_y.max(0);
    let bottom = (viewport_y + viewport_height).min(height).max(top);
    for row in 0..height {
        let row_start = row as usize * frame.width;
        if row < top || row >= bottom {
            frame.pixels[row_start..row_start + frame.width].fill(0);
            frame.depth[row_start..row_start + frame.width].fill(u32::MAX);
            continue;
        }
        if left > 0 {
            let end = left.min(width) as usize;
            frame.pixels[row_start..row_start + end].fill(0);
            frame.depth[row_start..row_start + end].fill(u32::MAX);
        }
        if right < width {
            let start = row_start + right.max(0) as usize;
            let end = row_start + frame.width;
            frame.pixels[start..end].fill(0);
            frame.depth[start..end].fill(u32::MAX);
        }
    }
}

/// Render the mission celestial 3DO through the oracle screen-space billboard
/// path. The object asset supplies triangles, UVs, flat colors, texture and
/// deferred-blend class bits; its model-space vertex coordinates are ignored
/// exactly as in `00458472`, which overwrites the projected-position fields of
/// the first four vertex records before calling the low-level polygon walker.
#[allow(clippy::too_many_arguments)]
pub fn render_celestial_object(
    frame: &mut Frame,
    model: &cg_asset::three_do::Model,
    cam: &crate::poly::PolyCamera,
    roll: u32,
    sun_bearing: u32,
    sun_pitch_angle: u32,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
) {
    if model.vertices.len() < 4 {
        return;
    }
    let Some(billboard) = project_celestial_billboard(
        cam,
        roll,
        sun_bearing,
        sun_pitch_angle,
        frame.width as i64,
        frame.height as i64,
    ) else {
        return;
    };

    for triangle in &model.triangles {
        if triangle.verts.iter().any(|&index| index >= 4) {
            continue;
        }
        let Some(face) = model.faces.get(triangle.face) else {
            continue;
        };
        let points = triangle.verts.map(|index| billboard.corners8[index]);
        // 00424be4: negative reduced cross-product culls unless face flag
        // 0x40 marks the surface double-sided. Positive orientation draws in
        // authored order; negative double-sided orientation only reverses the
        // emitter walk, which covers the same pixels in this rasterizer.
        if oracle_screen_cross32(points) < 0 && face.flags & (1 << 6) == 0 {
            continue;
        }
        let uv = triangle.verts.map(|index| {
            (model.vertices[index].u as i64, model.vertices[index].v as i64)
        });
        let texture = face.texture_pixels.as_ref().filter(|pixels| {
            face.texture_width != 0
                && face.texture_height != 0
                && pixels.len() >= face.texture_width * face.texture_height
        });
        crate::poly::fill_triangle(
            frame,
            [points[0].0, points[1].0, points[2].0],
            [points[0].1, points[1].1, points[2].1],
            [CELESTIAL_ORACLE_DEPTH, CELESTIAL_ORACLE_DEPTH, CELESTIAL_ORACLE_DEPTH],
            uv,
            face.flat_color,
            texture.map(|pixels| {
                (
                    pixels.as_slice(),
                    face.texture_width,
                    face.texture_height,
                    face.transparency_key,
                )
            }),
            CELESTIAL_DEPTH_KEY,
            face.flags,
            None,
            None,
        );
    }

    clip_celestial_to_viewport(
        frame,
        viewport_x,
        viewport_y,
        viewport_width,
        viewport_height,
    );
}

// ---------------------------------------------------------------------------
// Sun lens-flare ghost chain - oracle 004580fa plus helpers 00458472/00458526/
// 0045857b. This is a screen-space FLARE.3DO pass in the effects phase, not
// part of the pre-terrain celestial disc painter.
// ---------------------------------------------------------------------------

/// Camera depth written into the four generated FLARE.3DO vertex records by
/// the oracle. This is the ordinary polygon near-plane dword DAT_0041e778;
/// equality is intentionally inside the polygon clipper, and the depth key is
/// then derived through the same per-face key chain as other polygons.
pub const SUN_FLARE_ORACLE_DEPTH: i64 = 278_528;

/// Occlusion-sampling key forced by `sun_flare_render`. The predicate counts
/// a sample visible only when the u32 depth entry is greater than or equal to
/// this value, so in practice only untouched sky depth counts.
pub const SUN_FLARE_VISIBILITY_KEY: u32 = u32::MAX;

/// One generated ghost sprite in oracle draw order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SunFlareGhost {
    pub center_x8: i32,
    pub center_y8: i32,
    /// DAT_00424464 scale seed for this ghost, before roll/aspect expansion.
    pub scale_seed: i32,
    /// FLARE.3DO flipbook frame selected through animation register 1.
    pub frame_index: u8,
}

/// Result of a rendered lens-flare pass. `ghosts` is in exact oracle draw
/// order: sun position, screen-center mirror, mirror-side 5/8, sun-side 5/8,
/// sun-side 45/64, mirror-side 45/64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SunLensFlareReport {
    pub visible_count: u8,
    /// Occlusion count `9 - visible_count`, also the first four ghosts'
    /// flipbook frame.
    pub base_frame: u8,
    /// Register-byte transformation used for the final two small ghosts.
    pub small_frame: u8,
    /// Sun-glare contribution left in oracle DAT_00457cc0. Zero means no
    /// post-process contribution; nonzero rows are in the primary shade-table
    /// whiteout space and are later added to any in-cloud whiteout level.
    pub glare_level: u8,
    pub ghosts: [SunFlareGhost; 6],
}

/// Oracle register-byte transform executed between the fourth and fifth
/// ghost draws: `al ^= 7; al >>= 1; al ^= 7`.
pub fn sun_flare_small_frame(frame: u8) -> u8 {
    ((frame ^ 7) >> 1) ^ 7
}

#[inline]
fn oracle_mirror_about_center(position: i32, center: i32) -> i32 {
    // sub position,center; neg; add center - wrapping dword arithmetic.
    center.wrapping_add(position.wrapping_sub(center).wrapping_neg())
}

#[inline]
fn oracle_five_eighths_about_center(position: i32, center: i32) -> i32 {
    // delta*5 through LEA, then arithmetic SAR 3, then re-center.
    let delta = position.wrapping_sub(center);
    center.wrapping_add(delta.wrapping_add(delta.wrapping_mul(4)) >> 3)
}

#[inline]
fn oracle_nine_eighths_about_center(position: i32, center: i32) -> i32 {
    // delta + (delta SAR 3), then re-center.
    let delta = position.wrapping_sub(center);
    center.wrapping_add(delta.wrapping_add(delta >> 3))
}

#[inline]
fn oracle_shr1_i32(value: i32) -> i32 {
    ((value as u32) >> 1) as i32
}

/// Construct the six ghost placements exactly as the mutable dword center and
/// scale globals are rewritten in `004580fa`. `screen_center_x8/y8` are the
/// unpitched viewport-center globals DAT_00424474/78, not the pitch-displaced
/// sun projection row.
pub fn sun_flare_ghost_chain(
    sun_center_x8: i32,
    sun_center_y8: i32,
    screen_center_x8: i32,
    screen_center_y8: i32,
    scale_seed: i32,
    base_frame: u8,
) -> [SunFlareGhost; 6] {
    let small_frame = sun_flare_small_frame(base_frame);
    let mut ghosts = [SunFlareGhost::default(); 6];
    let mut x = sun_center_x8;
    let mut y = sun_center_y8;
    let mut scale = scale_seed;

    ghosts[0] = SunFlareGhost { center_x8: x, center_y8: y, scale_seed: scale, frame_index: base_frame };

    x = oracle_mirror_about_center(x, screen_center_x8);
    y = oracle_mirror_about_center(y, screen_center_y8);
    ghosts[1] = SunFlareGhost { center_x8: x, center_y8: y, scale_seed: scale, frame_index: base_frame };

    x = oracle_five_eighths_about_center(x, screen_center_x8);
    y = oracle_five_eighths_about_center(y, screen_center_y8);
    scale = oracle_shr1_i32(scale);
    ghosts[2] = SunFlareGhost { center_x8: x, center_y8: y, scale_seed: scale, frame_index: base_frame };

    x = oracle_mirror_about_center(x, screen_center_x8);
    y = oracle_mirror_about_center(y, screen_center_y8);
    ghosts[3] = SunFlareGhost { center_x8: x, center_y8: y, scale_seed: scale, frame_index: base_frame };

    x = oracle_nine_eighths_about_center(x, screen_center_x8);
    y = oracle_nine_eighths_about_center(y, screen_center_y8);
    scale = oracle_shr1_i32(scale);
    ghosts[4] = SunFlareGhost { center_x8: x, center_y8: y, scale_seed: scale, frame_index: small_frame };

    x = oracle_mirror_about_center(x, screen_center_x8);
    y = oracle_mirror_about_center(y, screen_center_y8);
    ghosts[5] = SunFlareGhost { center_x8: x, center_y8: y, scale_seed: scale, frame_index: small_frame };

    ghosts
}

/// Nine depth-sample positions in oracle order: the center point, four corners
/// of the full-size inset square, then four corners after halving both rotation
/// coefficients. The coefficients are the billboard's unscaled horizontal roll
/// components `x_cos/x_sin` converted by arithmetic shifts `SAR 9` and `SAR 1`,
/// exactly as in `004580fa`/`00458526` - not the aspect-scaled vertical corner
/// components and not a floating-point geometric construction.
pub fn sun_flare_visibility_samples(
    center_x8: i32,
    center_y8: i32,
    x_cos: i32,
    x_sin: i32,
) -> [(i32, i32); 9] {
    let cx = center_x8 >> 8;
    let cy = center_y8 >> 8;
    let mut samples = [(cx, cy); 9];
    let mut c = x_cos >> 9;
    let mut s = x_sin >> 9;
    let mut out = 1;
    for _ in 0..2 {
        let corners = [
            (c.wrapping_neg().wrapping_add(s), c.wrapping_neg().wrapping_sub(s)),
            (c.wrapping_add(s), c.wrapping_neg().wrapping_add(s)),
            (c.wrapping_sub(s), c.wrapping_add(s)),
            (c.wrapping_neg().wrapping_sub(s), c.wrapping_sub(s)),
        ];
        for &(dx, dy) in &corners {
            samples[out] = (cx.wrapping_add(dx), cy.wrapping_add(dy));
            out += 1;
        }
        c >>= 1;
        s >>= 1;
    }
    samples
}

/// Count visible flare samples against the shared u32 depth buffer. Viewport
/// bounds reproduce the oracle's inclusive min/max comparisons, including the
/// one-past-edge right/bottom values written by camera setup. Coordinates that
/// would fall outside cg-render's allocation are treated as occluded; the
/// oracle's allocation padding bytes have no defined framebuffer meaning.
#[allow(clippy::too_many_arguments)]
pub fn count_sun_flare_visible(
    depth: &[u32],
    pitch: usize,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    samples: &[(i32, i32); 9],
) -> u8 {
    let left = viewport_x;
    let top = viewport_y;
    let right = viewport_x.wrapping_add(viewport_width);
    let bottom = viewport_y.wrapping_add(viewport_height);
    let mut count = 0u8;
    for &(x, y) in samples {
        if x < left || x > right || y < top || y > bottom {
            continue;
        }
        let linear = y as i64 * pitch as i64 + x as i64;
        if linear >= 0
            && (linear as usize) < depth.len()
            && depth[linear as usize] >= SUN_FLARE_VISIBILITY_KEY
        {
            count += 1;
        }
    }
    count
}

/// Oracle depth key for the flare card vertices in cg-render's normalized u32
/// depth space. The face flags do not select the min-z form, so the source is
/// the three-vertex sum `3 * DAT_0041e778` times the frame depth scale.
pub fn sun_flare_depth_key(depth_scale: u32) -> u32 {
    let scaled = ((SUN_FLARE_ORACLE_DEPTH as u128) * 3 * (depth_scale as u128)) >> 32;
    scaled.min((u32::MAX - 1) as u128) as u32
}

/// Oracle sun-glare level calculation at the `004580fa` tail. The vector is
/// the final mirrored ghost's displacement from the unpitched viewport center,
/// reduced by the oracle's unsigned xor-absolute octagonal approximation and
/// quantized through the framebuffer pitch. `occlusion_frame` is the original
/// `9 - visible_count` byte stored in DAT_00457cc0 at 00458232, not the later
/// small-ghost animation-register transformation; the tail reloads DAT_00457cc0
/// directly at 00458441. Return zero when the signed level gate produces no
/// whiteout contribution.
pub fn sun_flare_glare_level(
    final_center_x8: i32,
    final_center_y8: i32,
    screen_center_x8: i32,
    screen_center_y8: i32,
    occlusion_frame: u8,
    framebuffer_pitch: u32,
) -> u8 {
    if framebuffer_pitch == 0 {
        return 0;
    }
    let dx = final_center_x8.wrapping_sub(screen_center_x8);
    let dy = final_center_y8.wrapping_sub(screen_center_y8);
    // Oracle's cheap absolute-value idiom is XOR with the sign mask without
    // the final subtract: negative inputs become -x-1. Compare/order unsigned.
    let ax = (dx as u32) ^ ((dx >> 31) as u32);
    let ay = (dy as u32) ^ ((dy >> 31) as u32);
    let (major, minor) = if ax >= ay { (ax, ay) } else { (ay, ax) };
    let octagonal = major.wrapping_add(minor.wrapping_mul(5) >> 4);

    // SHR EAX,6; MUL 0x40; unsigned DIV pitch. Preserve the wide product even
    // though ordinary screen sizes leave its high dword zero.
    let ratio = ((((octagonal >> 6) as u64) * 64) / framebuffer_pitch as u64) as u32;
    let center_term = 32u32.wrapping_sub(ratio) as i32;
    let visibility_factor = (occlusion_frame ^ 7) as i32;
    let mut level = center_term
        .wrapping_mul(visibility_factor)
        .wrapping_add(4)
        >> 3;
    level = level.wrapping_add(32);
    if level > 63 {
        level = 63;
    }
    if level <= 32 {
        0
    } else {
        level as u8
    }
}

/// Expand one ghost's mutable scale seed into the four screen corners written
/// by `billboard_quad_setup` (`00458472`). The return order is the oracle write
/// order shared with the celestial billboard.
pub fn sun_flare_quad_corners(
    center_x8: i32,
    center_y8: i32,
    scale_seed: i32,
    roll: u32,
    aspect_width: i64,
    aspect_height: i64,
) -> ([(i64, i64); 4], i32, i32) {
    let (roll_cos, roll_sin) = cg_mission::trig_pair(crate::camera::clamped_roll(roll));
    let x_cos = imul_high32(scale_seed, roll_cos);
    let x_sin = imul_high32(scale_seed, roll_sin);
    let aspect_y = crate::camera::aspect_y(aspect_width, aspect_height);
    let y_cos = imul_shld16(x_cos, aspect_y);
    let y_sin = imul_shld16(x_sin, aspect_y);
    let corners = [
        (
            center_x8.wrapping_sub(x_cos).wrapping_add(x_sin) as i64,
            center_y8.wrapping_sub(y_cos).wrapping_sub(y_sin) as i64,
        ),
        (
            center_x8.wrapping_add(x_cos).wrapping_add(x_sin) as i64,
            center_y8.wrapping_sub(y_cos).wrapping_add(y_sin) as i64,
        ),
        (
            center_x8.wrapping_add(x_cos).wrapping_sub(x_sin) as i64,
            center_y8.wrapping_add(y_cos).wrapping_add(y_sin) as i64,
        ),
        (
            center_x8.wrapping_sub(x_cos).wrapping_sub(x_sin) as i64,
            center_y8.wrapping_add(y_cos).wrapping_sub(y_sin) as i64,
        ),
    ];
    (corners, x_cos, x_sin)
}

/// Resolve the oracle face-record flipbook. `sun_flare_render` writes only
/// animation register byte 1 (DAT_00421caa); the consecutive-record offset is
/// intentionally not clamped or modulo-wrapped here, matching the polymgr.
fn flare_animated_face<'a>(
    model: &'a cg_asset::three_do::Model,
    base_face: usize,
    frame_index: u8,
) -> Option<&'a cg_asset::three_do::Face> {
    let face = model.faces.get(base_face)?;
    if face.anim_register == 1 && face.anim_frames != 0 {
        model.faces.get(base_face + frame_index as usize)
    } else {
        Some(face)
    }
}

/// Render one generated ghost through the same textured-triangle path the
/// oracle reaches by rewriting FLARE.3DO's first four vertices and calling the
/// polygon walker. Hi-color face bit 0x80 therefore filters the existing scene
/// through the primary shade table and does not write depth.
fn render_sun_flare_ghost(
    frame: &mut Frame,
    model: &cg_asset::three_do::Model,
    ghost: &SunFlareGhost,
    roll: u32,
    depth_key: u32,
) {
    if model.vertices.len() < 4 {
        return;
    }
    let (corners8, _, _) = sun_flare_quad_corners(
        ghost.center_x8,
        ghost.center_y8,
        ghost.scale_seed,
        roll,
        frame.width as i64,
        frame.height as i64,
    );
    for triangle in &model.triangles {
        if triangle.verts.iter().any(|&index| index >= 4) {
            continue;
        }
        let Some(face) = flare_animated_face(model, triangle.face, ghost.frame_index) else {
            continue;
        };
        let points = triangle.verts.map(|index| corners8[index]);
        if oracle_screen_cross32(points) < 0 && face.flags & (1 << 6) == 0 {
            continue;
        }
        let uv = triangle.verts.map(|index| {
            (model.vertices[index].u as i64, model.vertices[index].v as i64)
        });
        let texture = face.texture_pixels.as_ref().filter(|pixels| {
            face.texture_width != 0
                && face.texture_height != 0
                && pixels.len() >= face.texture_width * face.texture_height
        });
        crate::poly::fill_triangle(
            frame,
            [points[0].0, points[1].0, points[2].0],
            [points[0].1, points[1].1, points[2].1],
            [SUN_FLARE_ORACLE_DEPTH, SUN_FLARE_ORACLE_DEPTH, SUN_FLARE_ORACLE_DEPTH],
            uv,
            face.flat_color,
            texture.map(|pixels| {
                (
                    pixels.as_slice(),
                    face.texture_width,
                    face.texture_height,
                    face.transparency_key,
                )
            }),
            depth_key,
            face.flags,
            None,
            None,
        );
    }
}

/// Render the sun lens-flare/ghost chain from oracle `004580fa` and return its
/// placement/occlusion report. `enabled` is the composited oracle gate
/// `(sun-name flag DAT_00457fa8) & (camera-mode byte DAT_00457fa7)`.
///
/// The pass must run after terrain/object rendering because it samples the
/// shared depth buffer, and before cockpit art/HUD compositing. It does not
/// itself apply the returned glare row; oracle `scene_render_effects` adds that
/// byte to any active cloud-whiteout row before the whole-viewport shade remap.
#[allow(clippy::too_many_arguments)]
pub fn render_sun_lens_flare(
    frame: &mut Frame,
    model: &cg_asset::three_do::Model,
    cam: &crate::poly::PolyCamera,
    roll: u32,
    sun_bearing: u32,
    sun_pitch_angle: u32,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
    enabled: bool,
) -> Option<SunLensFlareReport> {
    if !enabled {
        return None;
    }
    let projected = project_sun_flare_billboard(
        cam,
        roll,
        sun_bearing,
        sun_pitch_angle,
        frame.width as i64,
        frame.height as i64,
    )?;
    let center_x8 = projected.center_x8 as i32;
    let center_y8 = projected.center_y8 as i32;
    let samples = sun_flare_visibility_samples(
        center_x8,
        center_y8,
        projected.x_cos,
        projected.x_sin,
    );
    let visible_count = count_sun_flare_visible(
        &frame.depth,
        frame.width,
        viewport_x as i32,
        viewport_y as i32,
        viewport_width as i32,
        viewport_height as i32,
        &samples,
    );
    // EAX = 9-visible_count. Unsigned values 8/9 exit before the draw, so at
    // least two of the center-plus-eight-corner samples must remain at sky
    // depth. Otherwise the occlusion count is directly flipbook frame 0..7.
    let base_frame = 9u8.wrapping_sub(visible_count);
    if base_frame > 7 {
        return None;
    }

    let screen_center_x8 = cam.center_x8 as i32;
    let screen_center_y8 = cam.shear_pivot_y8 as i32;
    let ghosts = sun_flare_ghost_chain(
        center_x8,
        center_y8,
        screen_center_x8,
        screen_center_y8,
        projected.scale_seed,
        base_frame,
    );
    let depth_key = sun_flare_depth_key(cam.depth_scale);
    for ghost in &ghosts {
        render_sun_flare_ghost(frame, model, ghost, roll, depth_key);
    }

    let small_frame = sun_flare_small_frame(base_frame);
    let last = ghosts[5];
    let glare_level = sun_flare_glare_level(
        last.center_x8,
        last.center_y8,
        screen_center_x8,
        screen_center_y8,
        base_frame,
        frame.width as u32,
    );
    Some(SunLensFlareReport {
        visible_count,
        base_frame,
        small_frame,
        glare_level,
        ghosts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sky_dda_byte_pair_matches_oracle_half_steps() {
        // Distinct level entries: 30 is the fog/haze donor at byte 0, while
        // 20..=35 are oracle sky bytes 1..=16. Byte zero itself is suppressed.
        let mut ordered = vec![30u8];
        ordered.extend(20..=35);
        ordered.truncate(SKY_LEVELS);
        let sky = SkyGradient::from_levels(&ordered);
        assert_eq!(sky.ordered_pair_at_dda(0), (20, 20), "byte zero is never emitted");
        assert_eq!(sky.ordered_pair_at_dda(0x7ff), (20, 20));
        assert_eq!(sky.ordered_pair_at_dda(0xfff), (20, 20), "all of level zero is uniform byte 1");
        assert_eq!(sky.ordered_pair_at_dda(0x1000), (20, 21), "lower half-step carries adjacent bytes");
        assert_eq!(sky.ordered_pair_at_dda(0x17ff), (20, 21));
        assert_eq!(sky.ordered_pair_at_dda(0x1800), (21, 21), "upper half-step is uniform next byte");
        assert_eq!(sky.ordered_pair_at_dda(0xf7ff), (34, 35), "final lower transition");
        assert_eq!(sky.ordered_pair_at_dda(0xf800), (35, 35), "saturated zenith entry");
        assert_eq!(sky.ordered_pair_at_dda(0x10000), (35, 35), "above-range accumulators clamp");
    }

    #[test]
    fn skygrad_strip_yields_literal_oracle_sky_bytes() {
        // Legacy loaders may pass nearest-matched master-palette indices. The
        // oracle never consumes those indices in the sky clear: protected
        // insertion makes the emitted bytes literally 1..16 and suppresses 0.
        let strip: Vec<u8> = (20..=36u8).rev().collect();
        let sky = SkyGradient::from_strip(strip.len(), &strip, 200);
        assert_eq!(sky.levels[0], 0, "byte zero is suppressed rather than emitted");
        for level in 1..=16usize {
            assert_eq!(sky.levels[level], level as u8);
        }
    }

    #[test]
    fn dark_atmosphere_threshold_and_inversion_byte_match_oracle() {
        assert!(skygrad_dark_atmosphere([20, 20, 20]));
        assert!(!skygrad_dark_atmosphere([21, 20, 20]));
        assert_eq!(cloud_inversion_byte(true), 0x3f);
        assert_eq!(cloud_inversion_byte(false), 0);
    }

    #[test]
    fn cloud_mip_uses_oracle_quotient_shift_and_clamp() {
        let width = 512usize;
        let shift = width.trailing_zeros() + 4;
        assert_eq!(cloud_mip_from_scanline_quotient(0, width), 0);
        assert_eq!(cloud_mip_from_scanline_quotient(1 << shift, width), 1);
        assert_eq!(cloud_mip_from_scanline_quotient(7 << shift, width), 7);
        assert_eq!(cloud_mip_from_scanline_quotient(8 << shift, width), 8);
        assert_eq!(cloud_mip_from_scanline_quotient(255 << shift, width), 8);
    }

    #[test]
    fn cloud_mip_chain_has_oracle_eight_downsamples() {
        let texels = vec![0x10u8; 512 * 512];
        let cloud = CloudLayer::new(512, 1, &texels, false, Vec::new());
        assert_eq!(cloud.mips.len(), 9, "level 0 plus eight oracle downsample passes");
        assert_eq!(cloud.mips[8].len(), 2 * 2, "512 twice halved eight times is 2x2");
    }

    #[test]
    fn cloud_altitude_is_oracle_scaled_and_saturated() {
        assert_eq!(cloud_plane_altitude(1250, 600), 650 * 87_381);
        assert_eq!(cloud_plane_altitude(600, 600), 0);
        assert_eq!(cloud_plane_altitude(100_000, 0), 0x1fff_ffff);
    }

    #[test]
    fn whiteout_level_clamps_and_inverts() {
        let plane = 1000i64 * 87_381;
        assert_eq!(whiteout_level(plane, plane, false), 0x38);
        assert_eq!(whiteout_level(plane, plane - (0x18 << 0x11), false), 0x20);
        assert_eq!(whiteout_level(plane, plane - (0x40 << 0x11), false), 0x20);
        assert_eq!(
            whiteout_level(plane, plane + (0x18 << 0x11), false),
            0x21,
            "above-plane negative differences use the oracle xor-only magnitude (-diff-1)"
        );
        assert_eq!(whiteout_level(plane, plane, true), 0x38 ^ 0x3f);
    }

    #[test]
    fn whiteout_apply_is_whole_frame_shade_remap() {
        let mut table = vec![0u8; 64 * 256];
        for level in 0..64usize {
            for color in 0..256usize {
                table[level * 256 + color] = color as u8;
            }
        }
        table[0x38 * 256 + 7] = 99;
        table[0x30 * 256 + 7] = 66;
        table[0x21 * 256 + 7] = 44;
        table[0x20 * 256 + 7] = 77;
        table[0x07 * 256 + 7] = 55;
        let altitude = 1000 * 87_381;
        let cloud = CloudLayer::new(4, altitude, &[0; 16], false, table.clone());
        let mut pixels = vec![7u8, 8];
        cloud.apply_whiteout(&mut pixels, altitude as i64 - (0x18 << 0x11), false);
        assert_eq!(pixels, vec![7, 8], "the oracle gate applies no remap at or below row 0x20");
        cloud.apply_whiteout(&mut pixels, altitude as i64, false);
        assert_eq!(pixels, vec![99, 8], "inside the cloud the dense level remaps every pixel");

        let mut mixed_pixels = vec![7u8];
        cloud.apply_whiteout_with_glare(
            &mut mixed_pixels,
            altitude as i64 - (0x10 << 0x11),
            false,
            8,
        );
        assert_eq!(mixed_pixels, vec![66], "cloud row 0x28 plus glare row 8 composes to one 0x30 remap");
        let mut glare_only_pixels = vec![7u8];
        cloud.apply_whiteout_with_glare(
            &mut glare_only_pixels,
            altitude as i64 - (0x40 << 0x11),
            false,
            0x21,
        );
        assert_eq!(glare_only_pixels, vec![44], "sun glare still remaps when cloud whiteout is inactive");

        let mut viewport_pixels = vec![7u8; 8];
        cloud.apply_whiteout_with_glare_viewport(
            &mut viewport_pixels,
            4,
            altitude as i64,
            false,
            0,
            1,
            0,
            2,
            1,
        );
        assert_eq!(
            viewport_pixels,
            vec![7, 99, 99, 7, 7, 7, 7, 7],
            "the scene post-process is limited to the oracle viewport rectangle"
        );

        let dark_cloud = CloudLayer::new(4, altitude, &[0; 16], true, table);
        let mut dark_pixels = vec![7u8];
        dark_cloud.apply_whiteout(&mut dark_pixels, altitude as i64, false);
        assert_eq!(dark_pixels, vec![55], "dark atmosphere inversion XORs the active row with 0x3f");
    }

    #[test]
    fn starfield_projects_center_star_and_twinkle_cross() {
        let mut frame = Frame::new(32, 20);
        let mut blend = vec![0u8; 256 * 256];
        for source in 0..256usize {
            for destination in 0..256usize {
                blend[(source << 8) | destination] = source as u8;
            }
        }
        frame.blend_table = Some(std::sync::Arc::new(blend));
        let cam = crate::poly::PolyCamera {
            x: 0,
            y: 0,
            z: 0,
            yaw: 0,
            object_lighting: None,
            kx: 128 * 32,
            ky: -2560,
            center_x8: 16 * 256,
            center_y8: 10 * 256,
            shear_pivot_y8: 10 * 256,
            depth_scale: 1,
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        };
        // Bearing 0x80000000 is the oracle's centered backward-camera axis;
        // elevation 64 lands five rows above the simple camera center with
        // this KY. Magnitude 255 survives the first twinkle threshold 0x37.
        let star = [255u8, 64, 0x00, 0x80];
        let mut seed = STARFIELD_SEED_INIT;
        render_starfield(&mut frame, &star, &mut seed, &cam, 0, 0, 32, 20);
        let center = 5 * 32 + 16;
        assert_eq!(frame.pixels[center], 0x39);
        assert_eq!(frame.pixels[center - 1], 0x26);
        assert_eq!(frame.pixels[center + 1], 0x26);
        assert_eq!(frame.pixels[center - 32], 0x26);
        assert_eq!(frame.pixels[center + 32], 0x26);
        assert_ne!(seed, STARFIELD_SEED_INIT);
    }

    fn celestial_test_cam() -> crate::poly::PolyCamera {
        crate::poly::PolyCamera {
            x: 0,
            y: 0,
            z: 0,
            yaw: 0,
            object_lighting: None,
            kx: 0x4000,
            ky: -2560,
            center_x8: 16 * 256,
            center_y8: 10 * 256,
            shear_pivot_y8: 10 * 256,
            depth_scale: 1,
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        }
    }

    #[test]
    fn celestial_projection_uses_square_pixel_vertical_extent() {
        // Backward-axis bearing center, zero elevation/pitch/roll. The exact
        // oracle amplitude is 0x7fffffff rather than 2^31, making the
        // KX=0x4000 scale chain 2047 -> xhalf 1023. At the legacy 32×20
        // logical aspect the live square-pixel presentation deliberately does
        // not apply the retail physical-display AY compression, so yhalf
        // matches xhalf instead of becoming 852.
        let billboard = project_celestial_billboard(
            &celestial_test_cam(),
            0,
            0x8000_0000,
            0,
            32,
            20,
        )
        .expect("backward-axis celestial object is inside the oracle cull window");
        assert_eq!(billboard.scale_seed, 2047);
        assert_eq!(billboard.x_cos, 1023);
        assert_eq!(billboard.x_sin, 0);
        assert_eq!(billboard.y_cos, 1023);
        assert_eq!(billboard.y_sin, 0);
        assert_eq!(billboard.center_x8, 16 * 256);
        assert_eq!(billboard.center_y8, 10 * 256);
        assert_eq!(
            billboard.corners8,
            [
                (16 * 256 - 1023, 10 * 256 - 1023),
                (16 * 256 + 1023, 10 * 256 - 1023),
                (16 * 256 + 1023, 10 * 256 + 1023),
                (16 * 256 - 1023, 10 * 256 + 1023),
            ],
        );
    }

    #[test]
    fn celestial_projection_culls_forward_axis_and_raises_negative_sun_pitch() {
        assert!(
            project_celestial_billboard(&celestial_test_cam(), 0, 0, 0, 32, 20).is_none(),
            "the byte gate is centered on the backward camera axis",
        );
        // DAT_0042427c is the oracle's negative converted slope. A negative
        // 45-degree angle therefore indexes positive table sine at -pitch;
        // with negative KY the disc moves upward from the unpitched center.
        let raised = project_celestial_billboard(
            &celestial_test_cam(),
            0,
            0x8000_0000,
            0xe000_0000,
            32,
            20,
        )
        .expect("45-degree negative sun pitch remains inside the elevation gate");
        assert!(raised.center_y8 < 10 * 256, "center_y8={}", raised.center_y8);
    }

    fn celestial_quad_model(flags: u16) -> cg_asset::three_do::Model {
        let face = |flags| cg_asset::three_do::Face {
            texture: String::new(),
            tex_wlog2: 0,
            tex_hlog2: 0,
            transparency_key: 0,
            rgb: [0; 3],
            specular_enable: 0,
            specular_cache_index: 0,
            flags,
            flat_color: 42,
            texture_pixels: None,
            texture_width: 0,
            texture_height: 0,
            anim_frames: 0,
            anim_register: 0,
        };
        let vertex = |u, v| cg_asset::three_do::Vertex { x: 0, y: 0, z: 0, u, v };
        cg_asset::three_do::Model {
            name: "CELEST".into(),
            header_dwords: [0; 7],
            faces: vec![face(flags)],
            vertices: vec![
                vertex(0, 0),
                vertex(0x1_0000, 0),
                vertex(0x1_0000, 0x1_0000),
                vertex(0, 0x1_0000),
            ],
            triangles: vec![
                cg_asset::three_do::Triangle { flags: 0, face: 0, verts: [0, 1, 2], normals: [0, 0, 0] },
                cg_asset::three_do::Triangle { flags: 0, face: 0, verts: [0, 2, 3], normals: [0, 0, 0] },
            ],
            normals: vec![[0, 0, 0]],
            attachments: Vec::new(),
        }
    }

    #[test]
    fn celestial_renderer_plots_model_and_clips_to_world_viewport() {
        let cam = celestial_test_cam();
        let model = celestial_quad_model(0x40);
        let mut frame = Frame::new(32, 20);
        render_celestial_object(
            &mut frame,
            &model,
            &cam,
            0,
            0x8000_0000,
            0,
            0,
            0,
            32,
            20,
        );
        let center = 10 * 32 + 16;
        assert_eq!(frame.pixels[center], 42);
        assert_eq!(frame.depth[center], CELESTIAL_DEPTH_KEY);

        let mut clipped = Frame::new(32, 20);
        render_celestial_object(
            &mut clipped,
            &model,
            &cam,
            0,
            0x8000_0000,
            0,
            0,
            0,
            32,
            8,
        );
        assert_eq!(clipped.pixels[center], 0, "viewport-excluded disc rows are restored");
        assert_eq!(clipped.depth[center], u32::MAX);

        let mut culled = Frame::new(32, 20);
        render_celestial_object(
            &mut culled,
            &model,
            &cam,
            0,
            0,
            0,
            0,
            0,
            32,
            20,
        );
        assert!(culled.pixels.iter().all(|&pixel| pixel == 0));
    }

    #[test]
    fn sun_flare_projection_uses_oracle_larger_scale_seed() {
        let flare = project_sun_flare_billboard(
            &celestial_test_cam(),
            0,
            0x8000_0000,
            0,
            32,
            20,
        )
        .expect("flare uses the celestial bearing and elevation gates");
        // Same fixture as the celestial disc, but 004580fa executes SHR EDX,1
        // rather than SHR EDX,2: 4095 rather than 2047 before roll expansion.
        assert_eq!(flare.scale_seed, 4095);
        assert_eq!(flare.x_cos, 2047);
        assert_eq!(flare.x_sin, 0);
        assert_eq!(flare.y_cos, 2047);
        assert_eq!(flare.y_sin, 0);
        assert_eq!(flare.center_x8, 16 * 256);
        assert_eq!(flare.center_y8, 10 * 256);
    }

    #[test]
    fn sun_flare_ghost_chain_matches_oracle_mutable_center_sequence() {
        let ghosts = sun_flare_ghost_chain(
            20 * 256,
            7 * 256,
            16 * 256,
            10 * 256,
            4096,
            2,
        );
        let positions: Vec<(i32, i32)> = ghosts
            .iter()
            .map(|ghost| (ghost.center_x8, ghost.center_y8))
            .collect();
        assert_eq!(
            positions,
            vec![
                (20 * 256, 7 * 256),  // sun position
                (12 * 256, 13 * 256), // full mirror through viewport center
                (13 * 256 + 128, 11 * 256 + 224), // mirror side, 5/8 from center
                (18 * 256 + 128, 8 * 256 + 32),   // sun side, 5/8 from center
                (18 * 256 + 208, 7 * 256 + 228),  // sun side, 45/64 from center
                (13 * 256 + 48, 12 * 256 + 28),   // mirror side, 45/64 from center
            ],
        );
        assert_eq!(
            ghosts.iter().map(|ghost| ghost.scale_seed).collect::<Vec<_>>(),
            vec![4096, 4096, 2048, 2048, 1024, 1024],
        );
        assert_eq!(
            ghosts.iter().map(|ghost| ghost.frame_index).collect::<Vec<_>>(),
            vec![2, 2, 2, 2, 5, 5],
        );
        assert_eq!(sun_flare_small_frame(2), 5);
    }

    #[test]
    fn sun_flare_visibility_samples_match_rotated_inset_square_order() {
        let samples = sun_flare_visibility_samples(16 * 256, 10 * 256, 1024, 512);
        assert_eq!(
            samples,
            [
                (16, 10),
                (15, 7),
                (19, 9),
                (17, 13),
                (13, 11),
                (15, 9),
                (17, 9),
                (17, 11),
                (15, 11),
            ],
        );
    }

    #[test]
    fn sun_flare_visibility_counts_only_max_depth_and_uses_inclusive_bounds() {
        let samples = [(4, 4); 9];
        let mut depth = vec![u32::MAX; 32 * 20];
        assert_eq!(count_sun_flare_visible(&depth, 32, 4, 4, 0, 0, &samples), 9);
        depth[4 * 32 + 4] = u32::MAX - 1;
        assert_eq!(
            count_sun_flare_visible(&depth, 32, 4, 4, 0, 0, &samples),
            0,
            "terrain/object depth below the forced 0xffff key is occluded",
        );
        // Camera setup stores x0+width and y0+height and the oracle compares
        // inclusively. At an interior viewport edge that adjacent linear pixel
        // can therefore still participate in the sample count.
        let samples = [(8, 4); 9];
        let depth = vec![u32::MAX; 32 * 20];
        assert_eq!(count_sun_flare_visible(&depth, 32, 4, 4, 4, 4, &samples), 9);
    }

    #[test]
    fn sun_flare_glare_tail_matches_octagonal_pitch_fixture() {
        // Final mirror ghost displacement (-720,+540) in 8.8 units. The
        // negative x input uses the oracle xor-only absolute idiom (719, not
        // 720), giving octagonal distance 887 and level 34 at pitch 32 with
        // occlusion frame 5.
        assert_eq!(
            sun_flare_glare_level(
                13 * 256 + 48,
                12 * 256 + 28,
                16 * 256,
                10 * 256,
                5,
                32,
            ),
            34,
        );
        assert_eq!(
            sun_flare_glare_level(16 * 256, 10 * 256, 16 * 256, 10 * 256, 5, 32),
            40,
            "a centered sun axis maximizes rather than suppresses the glare contribution",
        );
        assert_eq!(
            sun_flare_glare_level(16 * 256, 10 * 256, 16 * 256, 10 * 256, 0, 32),
            60,
            "the glare tail consumes the original occlusion frame, not small-ghost frame 4",
        );
    }

    fn flare_test_model() -> cg_asset::three_do::Model {
        let mut model = celestial_quad_model(0xc8);
        model.name = "FLARE".into();
        model.faces = (0..8)
            .map(|index| cg_asset::three_do::Face {
                texture: format!("LF{index:02}.PCX"),
                tex_wlog2: 6,
                tex_hlog2: 6,
                transparency_key: 0x80,
                rgb: [0; 3],
                specular_enable: 0,
                specular_cache_index: 0,
                flags: 0xc8,
                flat_color: 0,
                texture_pixels: Some(vec![1; 64 * 64]),
                texture_width: 64,
                texture_height: 64,
                anim_frames: if index == 0 { 8 } else { 0 },
                anim_register: if index == 0 { 1 } else { 0 },
            })
            .collect();
        model
    }

    #[test]
    fn sun_flare_renderer_applies_occlusion_gate_and_filter_model() {
        let cam = celestial_test_cam();
        let model = flare_test_model();
        let projected = project_sun_flare_billboard(&cam, 0, 0x8000_0000, 0, 32, 20).unwrap();
        let samples = sun_flare_visibility_samples(
            projected.center_x8 as i32,
            projected.center_y8 as i32,
            projected.x_cos,
            projected.x_sin,
        );

        let mut shade = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for old in 0..256usize {
                shade[row * 256 + old] = if row == 1 { 90 } else { old as u8 };
            }
        }
        let mut frame = Frame::new(32, 20);
        frame.shade_table = Some(std::sync::Arc::new(shade));
        let report = render_sun_lens_flare(
            &mut frame,
            &model,
            &cam,
            0,
            0x8000_0000,
            0,
            0,
            0,
            32,
            20,
            true,
        )
        .expect("all nine untouched sky-depth samples are visible");
        assert_eq!(report.visible_count, 9);
        assert_eq!(report.base_frame, 0);
        assert_eq!(report.small_frame, 4);
        assert_eq!(report.glare_level, 60, "the centered fixture uses the original occlusion frame for maximum sun glare");
        assert_eq!(frame.pixels[10 * 32 + 16], 90, "LF hi-color rows filter the existing pixel");

        let mut occluded = Frame::new(32, 20);
        occluded.shade_table = frame.shade_table.clone();
        for &(x, y) in &samples {
            occluded.depth[y as usize * 32 + x as usize] = 0;
        }
        assert!(
            render_sun_lens_flare(
                &mut occluded,
                &model,
                &cam,
                0,
                0x8000_0000,
                0,
                0,
                0,
                32,
                20,
                true,
            )
            .is_none(),
            "zero or one visible sample exits before any ghost draw",
        );
        assert!(occluded.pixels.iter().all(|&pixel| pixel == 0));
    }
}
