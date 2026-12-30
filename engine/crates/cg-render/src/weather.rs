//! Oracle precipitation system - snow and rain particles.
//!
//! Byte anchors: mode load `00436b9b` into `DAT_00436228`, count setup
//! `00457764`, spawn helper `0045779d`, per-tick motion `00457860`/
//! `00457a30`/`00457b30`, visibility/respawn pass `00457895`, pixel painter
//! `00457970`/`00457a80`, projection/depth helper `00438279`, camera transform
//! `0042ca84`, and projected-pixel setup `00425aa0`.
//!
//! Positions are three parallel dword streams in the oracle: x at `00456260`,
//! z at `00456960`, and altitude at `00457060`. They are raw object-position
//! units. No initialization pass exists; the zeroed arrays are culled or
//! respawned by the first visibility pass.

use crate::poly::{projection_shear_term, PolyCamera};
use crate::{object_delta32, Frame};
use cg_mission::position_units_for_feet as feet;

/// Maximum backing particles in the oracle arrays and the count at width >= 300.
pub const WEATHER_PARTICLE_CAPACITY: usize = 448;
/// Count selected for oracle display widths in `[150, 300)`.
pub const WEATHER_PARTICLE_COUNT_SMALL: usize = 224;
/// Snow vertical speed: 0.05 ft per simulation tick (`z -= 0x1111`).
pub const SNOW_FALL_STEP: i32 = feet(1) as i32 / 20;
/// Rain vertical speed: 0.15 ft per simulation tick (`z -= 0x3333`).
pub const RAIN_FALL_STEP: i32 = (feet(1) * 3 / 20) as i32;
/// Inclusive horizontal/frustum shell limit used by `00457895`.
pub const WEATHER_VISIBILITY_LIMIT: i32 = feet(24) as i32;
/// Spawn-coordinate acceptance limit. A triple is accepted only when at least
/// one lane is strictly outside `[-0xffffc, 0xffffc]`.
pub const WEATHER_SPAWN_LIMIT: i32 = feet(12) as i32;
/// Oracle near plane `DAT_0041e778` consumed by `00425aa0`.
pub const WEATHER_NEAR_DEPTH: i32 = 278_528;
/// Initial state of the shared oracle visual LFSR at `DAT_00455900`.
pub const VISUAL_RNG_SEED: u32 = 1_544_871_453;

const MODE_SNOW: i32 = 1;
const MODE_RAIN: i32 = 2;

/// Snow RGB probe written byte-for-byte by oracle palette setup `0045878f`.
pub const SNOW_RGB: [u8; 3] = [u8::MAX, u8::MAX, u8::MAX];
/// Rain RGB probe written byte-for-byte by oracle palette setup `0045878f`.
pub const RAIN_RGB: [u8; 3] = [128, 128, u8::MAX];

/// Oracle palette color selection for precipitation. The oracle resolves
/// [`SNOW_RGB`] and [`RAIN_RGB`] once during palette initialization and
/// stores the resulting palette bytes at `0045878d/e`.
/// Palette resolution belongs to the host; this struct carries those bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeatherColors {
    pub snow: u8,
    pub rain: u8,
}

impl WeatherColors {
    /// Resolve the oracle probes into a mission master palette. This is the
    /// palette-setup order at `0045878f`: adaptation `0041b4f1` first, then
    /// nearest-match `00417740` for each adapted probe.
    pub fn resolve(
        palette: &[[u8; 3]; 256],
        brightness: u8,
        saturation: u8,
        rgb: [u8; 3],
    ) -> Self {
        let mut probes = [[0u8; 3]; 256];
        probes[0] = SNOW_RGB;
        probes[1] = RAIN_RGB;
        let probes = crate::palette::adapt_palette(&probes, brightness, saturation, rgb);
        let matcher = crate::palette::PaletteMatcher::new(palette);
        Self {
            snow: matcher.nearest(probes[0]),
            rain: matcher.nearest(probes[1]),
        }
    }
}

/// Shared oracle visual LFSR at `DAT_00455900`.
///
/// Weather respawns consume this stream, but it is not weather-private in the
/// oracle: helpers in the visual-effects path consume the same dword when
/// their effects are active. Keeping the stream outside [`WeatherSystem`]
/// preserves the correct sharing point for those consumers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualRng {
    pub state: u32,
}

impl VisualRng {
    pub fn new() -> Self {
        Self { state: VISUAL_RNG_SEED }
    }

    /// One exact oracle step: rotate left nine, then add `0x1abb09` masked by
    /// the rotated sign bit. Returns the new state.
    #[inline]
    pub fn next(&mut self) -> u32 {
        cg_mission::ai::advance_oracle_rng(&mut self.state)
    }
}

impl Default for VisualRng {
    fn default() -> Self {
        Self::new()
    }
}

/// Particle count selected by `00457764` for oracle display modes.
///
/// Width >= 300 selects `0x1c0`; width in `[150,300)` selects `0xe0`. The
/// oracle byte stream recursively rewrites `0xe0` forever below width 150,
/// while dead bytes immediately after that loop contain an unrealized `0x70`
/// third tier. Retail display modes never enter the sub-150 domain. The host
/// uses the evident intended `0x70` value there so small headless test frames
/// remain useful; this does not affect any oracle-valid resolution.
pub fn particle_count(framebuffer_width: usize) -> usize {
    if framebuffer_width < 150 {
        112
    } else if framebuffer_width < 300 {
        WEATHER_PARTICLE_COUNT_SMALL
    } else {
        WEATHER_PARTICLE_CAPACITY
    }
}

/// Viewport clip rectangle in integer pixels. Bounds follow oracle
/// `DAT_0041e380..8c`: left/top are inclusive origins and right/bottom are
/// exclusive ends before the precipitation helper's tightened edge tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeatherViewport {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WeatherParticle {
    x: i32,
    z: i32,
    alt: i32,
}

/// Oracle precipitation state. `mode` is the raw dword mission-header value:
/// exactly 1 selects snow, exactly 2 selects rain, and every other value
/// disables both the movement and visibility/render passes.
pub struct WeatherSystem {
    mode: i32,
    colors: WeatherColors,
    active_count: usize,
    particles: Vec<WeatherParticle>,
}

impl WeatherSystem {
    pub fn new(mode: i32, framebuffer_width: usize, colors: WeatherColors) -> Self {
        Self {
            mode,
            colors,
            active_count: particle_count(framebuffer_width),
            particles: vec![WeatherParticle::default(); WEATHER_PARTICLE_CAPACITY],
        }
    }

    pub fn mode(&self) -> i32 {
        self.mode
    }

    /// Replace the precipitation mode (lobby `weather_override`). Only the
    /// mode dword changes - particle positions keep their deterministic
    /// state, so every peer stays consistent under the shared mode value.
    pub fn set_mode(&mut self, mode: i32) {
        self.mode = mode;
    }

    pub fn active_count(&self) -> usize {
        self.active_count
    }

    pub fn particle_positions(&self) -> impl Iterator<Item = (i32, i32, i32)> + '_ {
        self.particles[..self.active_count]
            .iter()
            .map(|particle| (particle.x, particle.z, particle.alt))
    }

    /// Palette byte selected for the active precipitation mode. Disabled and
    /// unrecognized modes have no presentable color.
    pub fn active_color(&self) -> Option<u8> {
        match self.mode {
            MODE_SNOW => Some(self.colors.snow),
            MODE_RAIN => Some(self.colors.rain),
            _ => None,
        }
    }

    /// Exact visibility-frustum forward depth for one active particle. This
    /// exposes the same dword depth that selects the oracle painter size tier
    /// without exposing the private parallel-array particle representation.
    pub fn particle_forward_depth(&self, index: usize, cam: &PolyCamera) -> Option<i32> {
        self.particles
            .get(index)
            .filter(|_| index < self.active_count)
            .and_then(|particle| visibility_forward(particle, cam))
    }

    /// Per-simulation-tick movement, oracle call site `00450a07` into
    /// `00457860`. Both modes add `wind_x << 7` to x, subtract
    /// `wind_z << 7` from z, and subtract the mode fall step from altitude.
    pub fn tick(&mut self, wind_x: i32, wind_z: i32) {
        let fall = match self.mode {
            MODE_SNOW => SNOW_FALL_STEP,
            MODE_RAIN => RAIN_FALL_STEP,
            _ => return,
        };
        let drift_x = wind_x.wrapping_shl(7);
        let drift_z = wind_z.wrapping_shl(7);
        for particle in &mut self.particles[..self.active_count] {
            particle.x = particle.x.wrapping_add(drift_x);
            particle.z = particle.z.wrapping_sub(drift_z);
            particle.alt = particle.alt.wrapping_sub(fall);
        }
    }

    /// Respawn one particle around the camera, byte-exact `0045779d`.
    ///
    /// Three successive post-step states are arithmetic-shifted right ten.
    /// If all three lanes lie inside the inclusive box `±0xffffc`, the whole
    /// triple is discarded and three new draws are consumed. Accepted offsets
    /// are then added with dword wrapping to camera x/z/alt.
    pub fn spawn_particle(
        &mut self,
        index: usize,
        camera_x: i64,
        camera_z: i64,
        camera_alt: i64,
        rng: &mut VisualRng,
    ) {
        loop {
            let xoff = (rng.next() as i32) >> 10;
            let zoff = (rng.next() as i32) >> 10;
            let altoff = (rng.next() as i32) >> 10;
            let outside = |value: i32| value > WEATHER_SPAWN_LIMIT || value < -WEATHER_SPAWN_LIMIT;
            if !(outside(xoff) || outside(zoff) || outside(altoff)) {
                continue;
            }
            self.particles[index] = WeatherParticle {
                x: (camera_x as i32).wrapping_add(xoff),
                z: (camera_z as i32).wrapping_add(zoff),
                alt: (camera_alt as i32).wrapping_add(altoff),
            };
            return;
        }
    }

    /// Visibility/respawn half of oracle `00457895`: every active particle is
    /// brought inside the visibility frustum, respawning through the shared
    /// visual LFSR until `visibility_forward` accepts it. This mutates only
    /// particle state and the supplied RNG - never the frame - so hosts can
    /// run it before handing the frame to [`WeatherSystem::paint`].
    pub fn advance_visibility(&mut self, cam: &PolyCamera, rng: &mut VisualRng) {
        if self.mode != MODE_SNOW && self.mode != MODE_RAIN {
            return;
        }
        for index in 0..self.active_count {
            while visibility_forward(&self.particles[index], cam).is_none() {
                self.spawn_particle(index, cam.x, cam.z, cam.y, rng);
            }
        }
    }

    /// Paint half of oracle `00457895`: strictly read-only with respect to
    /// weather state - no RNG draws, no respawns, no particle writes. Each
    /// particle is re-projected and depth-tested against the current frame
    /// before its tiered pixel pattern is written. Because the painters only
    /// touch `frame.pixels` (never `frame.depth`), repainting the same state
    /// against the same buffers is deterministic.
    pub fn paint(&self, frame: &mut Frame, cam: &PolyCamera, viewport: WeatherViewport) {
        if !self.paint_ready(frame) {
            return;
        }
        let Some(blend_table) = frame.blend_table.clone() else {
            return;
        };
        for index in 0..self.active_count {
            let particle = self.particles[index];
            let Some(forward) = visibility_forward(&particle, cam) else {
                continue;
            };
            let Some(projected) = project_and_depth_test(frame, cam, viewport, particle) else {
                continue;
            };
            if self.mode == MODE_RAIN {
                draw_rain(frame, projected.index, forward, self.colors.rain, &blend_table);
            } else {
                draw_snow(frame, projected.index, forward, self.colors.snow, &blend_table);
            }
        }
    }

    /// Combined visibility+paint pass, oracle `00457895`. This is the last
    /// world-space pass in the oracle compositor: terrain, objects, clouds,
    /// ordnance and effects are already present in the pixel/depth buffers.
    /// The frame-readiness gates run before any RNG is consumed, matching the
    /// original fused pass's early returns exactly.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        cam: &PolyCamera,
        viewport: WeatherViewport,
        rng: &mut VisualRng,
    ) {
        if !self.paint_ready(frame) {
            return;
        }
        self.advance_visibility(cam, rng);
        self.paint(frame, cam, viewport);
    }

    /// Shared early-out for the paint half: disabled modes and frames without
    /// a full palette-pair blend table or a non-empty raster draw nothing.
    fn paint_ready(&self, frame: &Frame) -> bool {
        if self.mode != MODE_SNOW && self.mode != MODE_RAIN {
            return false;
        }
        match frame.blend_table.as_ref() {
            Some(table) => table.len() >= 256 * 256 && frame.width != 0 && frame.height != 0,
            None => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProjectedParticle {
    index: usize,
}

/// Exact sign-masked pseudoabsolute value used throughout `00457895`: sign
/// XOR without the subtraction that would form a mathematical absolute value.
/// Negative magnitudes are therefore one lower than their positive mirror,
/// and `i32::MIN` becomes `0x7fffffff`.
#[inline]
fn oracle_pseudoabs(value: i32) -> u32 {
    (value ^ (value >> 31)) as u32
}

#[inline]
fn imul_high32(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}

/// Horizontal dword-distance and octagonal shell tests at `004578bd`-
/// `00457903`. Inputs are `particle.x - camera.x` and `camera.z - particle.z`.
fn horizontal_outside_shell(dx: i32, zneg: i32) -> bool {
    let ax = oracle_pseudoabs(dx);
    let az = oracle_pseudoabs(zneg);
    let limit = WEATHER_VISIBILITY_LIMIT as u32;
    if ax >= limit || az >= limit {
        return true;
    }
    let (major, minor) = if ax >= az { (ax, az) } else { (az, ax) };
    major.wrapping_add((minor >> 4).wrapping_mul(5)) >= limit
}

/// Full visibility frustum at `00457905`-`0045795a`. Returns the exact ESI
/// forward-depth value later consumed for painter size tiers.
fn visibility_forward(particle: &WeatherParticle, cam: &PolyCamera) -> Option<i32> {
    let camera_x = cam.x as i32;
    let camera_z = cam.z as i32;
    let camera_alt = cam.y as i32;
    let dx = particle.x.wrapping_sub(camera_x);
    let zneg = camera_z.wrapping_sub(particle.z);
    if horizontal_outside_shell(dx, zneg) {
        return None;
    }

    let x2 = dx.wrapping_add(dx);
    let z2 = zneg.wrapping_add(zneg);
    let (yaw_cos, yaw_sin) = cg_mission::trig_pair(cam.yaw);
    let forward = imul_high32(yaw_cos, z2).wrapping_sub(imul_high32(yaw_sin, x2));
    // The oracle uses unsigned JA here. Negative forward depths therefore
    // reject as large unsigned magnitudes, exactly like distances beyond the
    // shell limit.
    if (forward as u32) > WEATHER_VISIBILITY_LIMIT as u32 {
        return None;
    }
    // Byte order at 0045791f-00457931 is cosine*x2 plus sine*z2. This is
    // the same camera-right basis used by object visibility; swapping the
    // multiply lanes makes the lateral test almost tautological at yaw zero.
    let lateral = imul_high32(yaw_cos, x2)
        .wrapping_add(imul_high32(yaw_sin, z2))
        >> 1;
    if lateral > forward || lateral.wrapping_neg() > forward {
        return None;
    }
    let vertical = particle.alt.wrapping_sub(camera_alt);
    let vertical_scaled = oracle_pseudoabs(vertical) >> 2;
    if (vertical_scaled as i32) > forward {
        return None;
    }
    Some(forward)
}

/// Exact tightened clip at `004382ab`-`004382e2`. The integer-projected
/// center must satisfy `x+1 < right`, `x > left`, `y+1 < bottom`, and
/// `y-1 > top`.
fn weather_clip(x: i32, y: i32, viewport: WeatherViewport) -> bool {
    let right = viewport.x.wrapping_add(viewport.width);
    let bottom = viewport.y.wrapping_add(viewport.height);
    x.wrapping_add(1) < right
        && x > viewport.x
        && y.wrapping_add(1) < bottom
        && y.wrapping_sub(1) > viewport.y
}

/// Unsigned depth key multiplication at `00438291`-`0043829f`: form
/// `depth*3`, multiply by `DAT_0042995a`, and keep the high dword in the
/// shared u32 depth space. Positive near/weather values inside the oracle
/// u16 span are numerically unchanged.
fn weather_depth_key(depth: i32, depth_scale: u32) -> u32 {
    let scaled = ((depth.max(0) as u128) * 3 * (depth_scale as u128)) >> 32;
    scaled.min((u32::MAX - 1) as u128) as u32
}

/// Byte-exact projection chain `0042ca84` + `00425aa0` followed by the
/// weather helper's viewport and depth-buffer test at `00438279`.
fn project_and_depth_test(
    frame: &Frame,
    cam: &PolyCamera,
    viewport: WeatherViewport,
    particle: WeatherParticle,
) -> Option<ProjectedParticle> {
    // Halved horizontal deltas, four signed high-multiplies, negated lateral
    // intermediate, then ×4. This intermediate rounding is observable and is
    // deliberately not the continuous polygon-instance transform.
    let rx = object_delta32(cam.x - i64::from(particle.x)) as i32;
    let rz = object_delta32(cam.z - i64::from(particle.z)) as i32;
    let rxh = rx >> 1;
    let rzh = rz >> 1;
    let (yaw_cos, yaw_sin) = cg_mission::trig_pair(cam.yaw);
    let lateral = imul_high32(yaw_sin, rzh)
        .wrapping_sub(imul_high32(yaw_cos, rxh))
        .wrapping_mul(4);
    let depth = imul_high32(yaw_cos, rzh)
        .wrapping_add(imul_high32(yaw_sin, rxh))
        .wrapping_mul(4);
    if depth < WEATHER_NEAR_DEPTH {
        return None;
    }
    let vertical = object_delta32(i64::from(particle.alt) - cam.y) as i32;

    let depth64 = i64::from(depth);
    let xraw = ((cam.kx * i64::from(lateral)) / depth64) as i32;
    let yr = ((cam.ky * i64::from(vertical)) / depth64) as i32;
    // `cam.center_y8` already contains oracle DAT_00429936; recover the
    // additive displacement by subtracting the unpitched shear-pivot row.
    let pitch_displacement8 = (cam.center_y8 - cam.shear_pivot_y8) as i32;
    let ybase = yr
        .wrapping_add(pitch_displacement8)
        .wrapping_add(projection_shear_term(cam.roll_shear_a, i64::from(xraw)) as i32);
    let screen_x8 = (cam.center_x8 as i32)
        .wrapping_add(xraw)
        .wrapping_sub(projection_shear_term(cam.roll_shear_b, i64::from(ybase)) as i32);
    let screen_y8 = (cam.shear_pivot_y8 as i32).wrapping_add(ybase);
    let x = screen_x8 >> 8;
    let y = screen_y8 >> 8;
    if !weather_clip(x, y, viewport) {
        return None;
    }
    if x < 0 || y < 0 || x as usize >= frame.width || y as usize >= frame.height {
        return None;
    }
    let index = y as usize * frame.width + x as usize;
    let key = weather_depth_key(depth, cam.depth_scale);
    if frame.depth[index] <= key {
        return None;
    }
    Some(ProjectedParticle { index })
}

#[inline]
fn blend_once(table: &[u8], color: u8, old: u8) -> u8 {
    table[(usize::from(color) << 8) | usize::from(old)]
}

#[inline]
fn write_blend(frame: &mut Frame, index: usize, color: u8, table: &[u8]) {
    frame.pixels[index] = blend_once(table, color, frame.pixels[index]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnowTier {
    NearCross,
    Solid,
    SingleBlend,
    DoubleBlend,
}

pub fn snow_tier(forward_depth: i32) -> SnowTier {
    if forward_depth <= feet(8) as i32 {
        SnowTier::NearCross
    } else if forward_depth <= feet(14) as i32 {
        SnowTier::Solid
    } else if forward_depth <= feet(20) as i32 {
        SnowTier::SingleBlend
    } else {
        SnowTier::DoubleBlend
    }
}

fn draw_snow(frame: &mut Frame, center: usize, forward_depth: i32, color: u8, table: &[u8]) {
    let pitch = frame.width;
    match snow_tier(forward_depth) {
        SnowTier::NearCross => {
            // Oracle write order at 004579ea: right, left, one row down,
            // one row up, then the solid center byte.
            write_blend(frame, center + 1, color, table);
            write_blend(frame, center - 1, color, table);
            write_blend(frame, center + pitch, color, table);
            write_blend(frame, center - pitch, color, table);
            frame.pixels[center] = color;
        }
        SnowTier::Solid => {
            frame.pixels[center] = color;
        }
        SnowTier::SingleBlend => {
            write_blend(frame, center, color, table);
        }
        SnowTier::DoubleBlend => {
            // The oracle reuses the first blended byte as the source lane of
            // the second table lookup while retaining the same destination.
            let first = blend_once(table, color, frame.pixels[center]);
            frame.pixels[center] = blend_once(table, first, frame.pixels[center]);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RainTier {
    NearStreak,
    MiddleThree,
    FarTwo,
}

pub fn rain_tier(forward_depth: i32) -> RainTier {
    if forward_depth <= feet(12) as i32 {
        RainTier::NearStreak
    } else if forward_depth <= feet(20) as i32 {
        RainTier::MiddleThree
    } else {
        RainTier::FarTwo
    }
}

fn draw_rain(frame: &mut Frame, center: usize, forward_depth: i32, color: u8, table: &[u8]) {
    let pitch = frame.width;
    match rain_tier(forward_depth) {
        RainTier::NearStreak => {
            // Positive pitch is downward. Oracle write order at 00457af5:
            // solid lower pixel, blended center, blended one row up, blended
            // two rows up.
            frame.pixels[center + pitch] = color;
            write_blend(frame, center, color, table);
            write_blend(frame, center - pitch, color, table);
            write_blend(frame, center - 2 * pitch, color, table);
        }
        RainTier::MiddleThree => {
            write_blend(frame, center + pitch, color, table);
            write_blend(frame, center, color, table);
            write_blend(frame, center - pitch, color, table);
        }
        RainTier::FarTwo => {
            write_blend(frame, center, color, table);
            write_blend(frame, center + pitch, color, table);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_colors() -> WeatherColors {
        WeatherColors { snow: 0x30, rain: 0x31 }
    }

    fn blend_fixture(color: u8, old: u8) -> Vec<u8> {
        let mut table = vec![0u8; 256 * 256];
        table[(usize::from(color) << 8) | usize::from(old)] = 0x61;
        table[(0x61usize << 8) | usize::from(old)] = 0x62;
        table
    }

    #[test]
    fn palette_probes_match_oracle_color_setup_bytes() {
        assert_eq!(SNOW_RGB, [0xff, 0xff, 0xff]);
        assert_eq!(RAIN_RGB, [0x80, 0x80, 0xff]);
    }

    #[test]
    fn color_resolution_adapts_probes_before_nearest_matching() {
        let mut palette = [[0u8; 3]; 256];
        palette[7] = [254, 254, 254];
        palette[9] = [128, 128, 254];
        // Neutral brightness/saturation/gain still runs the oracle filter.
        // Its neutral 0x80 channel scaler doubles the high product byte, so
        // odd 255 channels become 254 while even 128 channels are unchanged.
        let colors = WeatherColors::resolve(&palette, 0x80, 0x80, [0x80; 3]);
        assert_eq!(colors, WeatherColors { snow: 7, rain: 9 });
    }

    #[test]
    fn count_setup_matches_valid_oracle_width_tiers() {
        assert_eq!(particle_count(32), 0x70);
        assert_eq!(particle_count(149), 0x70);
        assert_eq!(particle_count(150), 0xe0);
        assert_eq!(particle_count(200), 0xe0);
        assert_eq!(particle_count(299), 0xe0);
        assert_eq!(particle_count(300), 0x1c0);
        assert_eq!(particle_count(320), 0x1c0);
        assert_eq!(particle_count(640), 0x1c0);
    }

    #[test]
    fn first_spawn_consumes_exact_oracle_lfsr_triple() {
        let mut weather = WeatherSystem::new(MODE_SNOW, 640, test_colors());
        let mut rng = VisualRng::new();
        weather.spawn_particle(0, 0x1000, 0x2000, 0x3000, &mut rng);
        assert_eq!(rng.state, 0xeafb_61f9);
        assert_eq!(weather.particles[0].x, 0x000a_7f0e);
        assert_eq!(weather.particles[0].z, 0x001e_3d5c);
        assert_eq!(weather.particles[0].alt, 0xfffa_eed8u32 as i32);
    }

    #[test]
    fn spawn_rejects_only_when_all_three_lanes_are_inside_the_inclusive_box() {
        let outside = |value: i32| value > WEATHER_SPAWN_LIMIT || value < -WEATHER_SPAWN_LIMIT;
        assert!(!outside(0xf_fffc));
        assert!(!outside(-0xf_fffc));
        assert!(outside(0x10_0000));
        assert!(outside(-0x10_0000));
    }

    #[test]
    fn snow_and_rain_motion_match_oracle_wind_and_fall_steps() {
        let mut snow = WeatherSystem::new(MODE_SNOW, 640, test_colors());
        snow.particles[0] = WeatherParticle { x: 10, z: 20, alt: 30 };
        snow.tick(2, -3);
        assert_eq!(snow.particles[0].x, 10 + (2 << 7));
        assert_eq!(snow.particles[0].z, 20 - (-3 << 7));
        assert_eq!(snow.particles[0].alt, 30 - 0x1111);

        let mut rain = WeatherSystem::new(MODE_RAIN, 640, test_colors());
        rain.particles[0] = WeatherParticle { x: 10, z: 20, alt: 30 };
        rain.tick(2, -3);
        assert_eq!(rain.particles[0].x, 10 + (2 << 7));
        assert_eq!(rain.particles[0].z, 20 - (-3 << 7));
        assert_eq!(rain.particles[0].alt, 30 - 0x3333);

        let mut off = WeatherSystem::new(0, 640, test_colors());
        off.particles[0] = WeatherParticle { x: 10, z: 20, alt: 30 };
        off.tick(2, -3);
        assert_eq!(off.particles[0], WeatherParticle { x: 10, z: 20, alt: 30 });
    }

    #[test]
    fn visibility_shell_uses_oracle_pseudoabs_and_octagonal_limit() {
        assert_eq!(oracle_pseudoabs(5), 5);
        assert_eq!(oracle_pseudoabs(-5), 4);
        assert_eq!(oracle_pseudoabs(i32::MIN), 0x7fff_ffff);
        assert!(horizontal_outside_shell(0x1f_fff8, 0));
        assert!(!horizontal_outside_shell(-0x1f_fff8, 0), "negative pseudoabs is one lower");
        assert!(horizontal_outside_shell(0x19_0000, 0x19_0000), "octagonal sum crosses the shell");
        assert!(!horizontal_outside_shell(0x10_0000, 0x10_0000));
    }

    #[test]
    fn visibility_lateral_uses_cosine_x_plus_sine_z_byte_order() {
        let mut cam = capture_camera();
        cam.x = 0;
        cam.y = 0;
        cam.z = 0;
        cam.yaw = 0;
        // At yaw zero the oracle forward lane is approximately camera.z-z,
        // while the lateral lane is approximately x/2 after the byte SAR.
        // x=600 therefore passes at z=-1000, but x=2200 rejects. The swapped
        // cosine-z/sine-x lane order would incorrectly accept both.
        let near_side = WeatherParticle { x: 600, z: -1000, alt: 0 };
        let far_side = WeatherParticle { x: 2200, z: -1000, alt: 0 };
        assert_eq!(visibility_forward(&near_side, &cam), Some(999));
        assert_eq!(visibility_forward(&far_side, &cam), None);
    }

    #[test]
    fn size_tier_boundaries_are_exact_inclusive_dword_compares() {
        assert_eq!(snow_tier(0xa_aaa8), SnowTier::NearCross);
        assert_eq!(snow_tier(0xa_aaa9), SnowTier::Solid);
        assert_eq!(snow_tier(0x12_aaa6), SnowTier::Solid);
        assert_eq!(snow_tier(0x12_aaa7), SnowTier::SingleBlend);
        assert_eq!(snow_tier(0x1a_aaa4), SnowTier::SingleBlend);
        assert_eq!(snow_tier(0x1a_aaa5), SnowTier::DoubleBlend);

        assert_eq!(rain_tier(0xf_fffc), RainTier::NearStreak);
        assert_eq!(rain_tier(0xf_fffd), RainTier::MiddleThree);
        assert_eq!(rain_tier(0x1a_aaa4), RainTier::MiddleThree);
        assert_eq!(rain_tier(0x1a_aaa5), RainTier::FarTwo);
    }

    #[test]
    fn snow_pixel_patterns_match_oracle_write_order_and_blends() {
        let color = 0x30;
        let table = blend_fixture(color, 7);
        let mut frame = Frame::new(16, 16);
        let center = 8 * 16 + 8;
        frame.pixels[center] = 7;
        frame.pixels[center + 1] = 7;
        frame.pixels[center - 1] = 7;
        frame.pixels[center + 16] = 7;
        frame.pixels[center - 16] = 7;
        draw_snow(&mut frame, center, 0, color, &table);
        assert_eq!(frame.pixels[center], color);
        assert_eq!(frame.pixels[center + 1], 0x61);
        assert_eq!(frame.pixels[center - 1], 0x61);
        assert_eq!(frame.pixels[center + 16], 0x61);
        assert_eq!(frame.pixels[center - 16], 0x61);

        frame.pixels[center] = 7;
        draw_snow(&mut frame, center, 0x1a_aaa5, color, &table);
        assert_eq!(frame.pixels[center], 0x62, "far snow is a chained double blend");
    }

    #[test]
    fn rain_pixel_patterns_match_oracle_streak_layout() {
        let color = 0x31;
        let table = blend_fixture(color, 7);
        let mut frame = Frame::new(16, 16);
        let center = 8 * 16 + 8;
        for offset in [center + 16, center, center - 16, center - 32] {
            frame.pixels[offset] = 7;
        }
        draw_rain(&mut frame, center, 0, color, &table);
        assert_eq!(frame.pixels[center + 16], color, "lower streak pixel is solid");
        assert_eq!(frame.pixels[center], 0x61);
        assert_eq!(frame.pixels[center - 16], 0x61);
        assert_eq!(frame.pixels[center - 32], 0x61);

        frame.pixels[center] = 7;
        frame.pixels[center + 16] = 7;
        draw_rain(&mut frame, center, 0x1a_aaa5, color, &table);
        assert_eq!(frame.pixels[center], 0x61);
        assert_eq!(frame.pixels[center + 16], 0x61);
    }

    fn capture_camera() -> PolyCamera {
        PolyCamera {
            x: -1261844442,
            y: 15285299,
            z: 1832877315,
            yaw: 0x5b10_cc59,
            object_lighting: None,
            kx: 0x14a06,
            ky: -0x1377e,
            center_x8: 640 * 128,
            center_y8: 0xba00 + 0x15c7,
            shear_pivot_y8: 0xba00,
            depth_scale: 0,
            pitch_roll_cos: 1 << 30,
            roll_shear_a: -86920256,
            roll_shear_b: -173850624,
        }
    }

    #[test]
    fn projection_matches_oracle_hud_capture_control_dwords() {
        let cam = capture_camera();
        // Live oracle capture through the same 0042ca84+00425aa0 chain:
        // input target x/z/alt -1342177280/1901068288/5639488 produces
        // depth 06469644 and integer screen coordinate (0x143,0xee).
        let particle = WeatherParticle {
            x: -1342177280,
            z: 1901068288,
            alt: 5639488,
        };
        let frame = Frame::new(640, 480);
        let viewport = WeatherViewport { x: 0, y: 0, width: 640, height: 480 };
        let projected = project_and_depth_test(&frame, &cam, viewport, particle)
            .expect("captured point is inside the weather viewport");
        assert_eq!(projected.index, 0xee * 640 + 0x143);
    }

    #[test]
    fn projection_rejects_oracle_near_plane() {
        let mut cam = capture_camera();
        cam.x = 0;
        cam.y = 0;
        cam.z = 0;
        cam.yaw = 0;
        cam.roll_shear_a = 0;
        cam.roll_shear_b = 0;
        cam.center_y8 = cam.shear_pivot_y8;
        let particle = WeatherParticle { x: 0, z: -0x43000, alt: 0 };
        let frame = Frame::new(640, 480);
        let viewport = WeatherViewport { x: 0, y: 0, width: 640, height: 480 };
        assert!(project_and_depth_test(&frame, &cam, viewport, particle).is_none());
    }

    #[test]
    fn helper_clip_and_depth_key_match_byte_edges() {
        let viewport = WeatherViewport { x: 2, y: 2, width: 16, height: 16 };
        assert!(weather_clip(8, 8, viewport));
        assert!(!weather_clip(2, 8, viewport), "left edge rejects");
        assert!(!weather_clip(17, 8, viewport), "x+1 must remain below right");
        assert!(!weather_clip(8, 3, viewport), "y-1 must remain above top");
        assert!(!weather_clip(8, 17, viewport), "y+1 must remain below bottom");
        assert_eq!(weather_depth_key(0x10_0000, 0x1234_5678), 0x0003_69d0);
    }

    fn paint_camera() -> PolyCamera {
        PolyCamera {
            x: 0,
            y: 0,
            z: 0,
            yaw: 0,
            object_lighting: None,
            kx: 0x8000,
            ky: 0x8000,
            center_x8: 64 * 128,
            center_y8: 48 * 128,
            shear_pivot_y8: 48 * 128,
            depth_scale: 0,
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        }
    }

    fn paint_frame() -> Frame {
        let mut frame = Frame::new(64, 48);
        // Blend table returns the source lane so blended writes land on the
        // weather color byte instead of collapsing to zero.
        let mut table = vec![0u8; 256 * 256];
        for source in 0..256usize {
            for old in 0..256usize {
                table[(source << 8) | old] = source as u8;
            }
        }
        frame.blend_table = Some(std::sync::Arc::new(table));
        frame
    }

    #[test]
    fn paint_is_deterministic_and_leaves_particles_unchanged() {
        let mut weather = WeatherSystem::new(MODE_SNOW, 640, test_colors());
        for particle in &mut weather.particles {
            *particle = WeatherParticle { x: 0, z: -900_000, alt: 0 };
        }
        weather.particles[1] = WeatherParticle { x: 500, z: -900_000, alt: 0 };
        weather.particles[2] = WeatherParticle { x: -700, z: -1_500_000, alt: 2_000 };
        weather.particles[3] = WeatherParticle { x: 0, z: -600_000, alt: -3_000 };
        let cam = paint_camera();
        let viewport = WeatherViewport { x: 0, y: 0, width: 64, height: 48 };
        weather.advance_visibility(&cam, &mut VisualRng::new());
        let positions_before: Vec<_> = weather.particle_positions().collect();

        let mut first = paint_frame();
        let mut second = paint_frame();
        weather.paint(&mut first, &cam, viewport);
        weather.paint(&mut second, &cam, viewport);

        assert!(first.pixels.iter().any(|&p| p != 0), "fixture must actually paint");
        assert_eq!(first.pixels, second.pixels);
        assert_eq!(first.depth, second.depth);
        assert_eq!(positions_before, weather.particle_positions().collect::<Vec<_>>());
    }
}
