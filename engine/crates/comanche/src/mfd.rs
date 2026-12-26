//! Cockpit multifunction-display pages.
//!
//! Byte-decoded oracle structure implemented here (docs/specs/mfd-spec.md):
//! exactly two page implementations exist. Page 0 is the heading-up moving
//! map fed by the packed terrain mip pyramid (macro color in byte 0). Page 1
//! selects a TADS scene render when a target link and terrain LOS are valid,
//! otherwise a rotor/cockpit-state instrument while its countdown is nonzero,
//! otherwise the persistent severe-damage systems display, otherwise the
//! monochrome nearest-neighbor copy of the already-rendered pilot view.
//!
//! TADS accepts the oracle type-record radius and vertical center as inputs so
//! this page module remains independent of mission asset loading. Subsystem
//! health is available for the byte-decoded damage selector. The systems
//! diagram uses the oracle's byte-decoded 640-unit vector scripts: upper
//! top-view and lower side-view schematics, raw thresholded health channels,
//! and no proportional health bars.

use cg_asset::FntFont;
use cg_mission::position_units_for_feet as feet;
use cg_render::{Frame, Terrain};

/// The two page implementations in the oracle page table at 0x4b4d14.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    MovingMap = 0,
    SensorTads = 1,
}

/// Physical cockpit assignment. The oracle stores the right-MFD page index at
/// 0x4b4d1c (initially map) and the left-MFD page index at 0x4b4d20
/// (initially sensor/TADS). There are exactly two page implementations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageState {
    pub left: Page,
    pub right: Page,
}

impl Default for PageState {
    fn default() -> Self {
        PageState {
            left: Page::SensorTads,
            right: Page::MovingMap,
        }
    }
}

impl PageState {
    pub fn closeup_left(self) -> Page {
        self.left
    }

    pub fn closeup_right(self) -> Page {
        self.right
    }
}

/// Page 1's internal per-frame render selection. This is not a third MFD
/// page: it is the sensor/TADS selector inside oracle page implementation 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorTadsSelection {
    Tads,
    /// Rotor/cockpit-state instrument variant selected by the nonzero
    /// DAT_004b3b3c countdown at 004b5ce3. This is not damage-driven.
    RotorInstrument,
    /// Color-coded helicopter-systems damage page at 004b5c1a/004b65e0.
    DamageStatus,
    Sensor,
}

/// Health inputs consumed by page 1's damage selector and diagram. Subsystem
/// ordering follows the oracle arrays: engine/rear aa460, main rotor aa488,
/// nose/avionics aa4b0, armament aa4d8, stability aa500, gear aa528.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageHealth {
    pub hull: i32,
    pub engine: i32,
    pub rotor: i32,
    pub avionics: i32,
    pub armament: i32,
    pub stability: i32,
    pub gear: i32,
}

/// Generated non-Comanche systems diagram in the same 640-unit design space
/// as the oracle Comanche vector scripts. Zone numbers are one-based in the
/// `DamageHealth` field order: hull, engine, rotor, avionics, armament,
/// stability, gear. Points are grouped so small-panel downscaling keeps a
/// deterministic subsystem overdraw order.
#[derive(Clone, Debug)]
pub struct AircraftDamageDiagram {
    pub width: i32,
    pub height: i32,
    pub zone_points: [Vec<(i32, i32)>; 7],
}

impl AircraftDamageDiagram {
    pub fn new(width: i32, height: i32) -> Self {
        Self {
            width,
            height,
            zone_points: std::array::from_fn(|_| Vec::new()),
        }
    }

    pub fn add_point(&mut self, zone: u8, x: i32, y: i32) {
        if (1..=7).contains(&zone) && x >= 0 && x < self.width && y >= 0 && y < self.height {
            self.zone_points[usize::from(zone - 1)].push((x, y));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.zone_points.iter().all(Vec::is_empty)
    }
}

/// Byte-decoded page-1 decision chain. A valid target link selects TADS;
/// otherwise the rotor/cockpit-state countdown selects its fixed-green
/// instrument variant, the severe-subsystem scan selects the color-coded
/// systems page, and a healthy aircraft falls through to the sensor copy.
pub fn select_sensor_tads(
    valid_target: bool,
    rotor_instrument: bool,
    health: DamageHealth,
) -> SensorTadsSelection {
    if valid_target {
        return SensorTadsSelection::Tads;
    }
    if rotor_instrument {
        return SensorTadsSelection::RotorInstrument;
    }
    // Oracle scan: ordinary slots compare against 5; stability aa500 is the
    // one slot compared against 8.
    if health.hull <= 5
        || health.engine <= 5
        || health.rotor <= 5
        || health.avionics <= 5
        || health.armament <= 5
        || health.stability <= 8
        || health.gear <= 5
    {
        SensorTadsSelection::DamageStatus
    } else {
        SensorTadsSelection::Sensor
    }
}

/// Integer rectangle in an indexed-color frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Oracle marker-scan viewport rectangles after `004c05dc` scaling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CockpitViewportRects {
    pub forward_world: Rect,
    pub right_panel: Rect,
    pub left_panel: Rect,
    pub closeup: Rect,
    pub left_cockpit_aperture: Rect,
    pub right_cockpit_aperture: Rect,
}

fn ceil_div_positive(numerator: i32, denominator: i32) -> i32 {
    (numerator + denominator - 1) / denominator
}

/// Scale one raw artwork-marker rectangle through the byte-decoded
/// `004c05dc` sequence. The marker-scan source art is 640×480. The forward
/// CC_PIT scan uses extended scan height
/// `screen_height + ((screen_height+0x10)>>5)`; the other scans use ordinary
/// screen height. Vertical size has the oracle's explicit post-scale `+1`.
fn scale_marker_rect(raw_rect: Rect, width: i32, height: i32, forward_scan: bool, align4: bool) -> Rect {
    let scan_height = if forward_scan {
        height + ((height + 16) >> 5)
    } else {
        height
    };
    let mut x = raw_rect.x * width / 640;
    let mut w = ceil_div_positive(raw_rect.w * width, 640);
    let y = raw_rect.y * scan_height / 480;
    let h = ceil_div_positive(raw_rect.h * scan_height, 480) + 1;
    if align4 {
        let misalignment = x & 3;
        x &= !3;
        w = (w + misalignment + 3) & !3;
    }
    Rect { x, y, w, h }
}

/// Marker-scan viewport rectangles for the current output resolution. The
/// constants below are the byte-decoded raw scan rectangles for CC_PIT,
/// CC_WIN, CC_LT, and CC_RT. Slots 1-3 receive horizontal four-byte
/// alignment with compensating width expansion; slot 0 is then forced to
/// x=0/y=0/full width while retaining its scanned height.
pub fn cockpit_viewport_rects(width: i32, height: i32) -> CockpitViewportRects {
    let mut forward_world = scale_marker_rect(
        Rect {
            x: 0,
            y: 0,
            w: 642,
            h: 366,
        },
        width,
        height,
        true,
        false,
    );
    forward_world.x = 0;
    forward_world.y = 0;
    forward_world.w = width;
    CockpitViewportRects {
        forward_world,
        right_panel: scale_marker_rect(
            Rect {
                x: 343,
                y: 336,
                w: 146,
                h: 108,
            },
            width,
            height,
            true,
            true,
        ),
        left_panel: scale_marker_rect(
            Rect {
                x: 153,
                y: 337,
                w: 145,
                h: 107,
            },
            width,
            height,
            true,
            true,
        ),
        closeup: scale_marker_rect(
            Rect {
                x: 84,
                y: 66,
                w: 472,
                h: 349,
            },
            width,
            height,
            false,
            false,
        ),
        left_cockpit_aperture: scale_marker_rect(
            Rect {
                x: 0,
                y: 0,
                w: 641,
                h: 459,
            },
            width,
            height,
            false,
            false,
        ),
        right_cockpit_aperture: scale_marker_rect(
            Rect {
                x: 0,
                y: 0,
                w: 641,
                h: 448,
            },
            width,
            height,
            false,
            false,
        ),
    }
}

/// Forward cockpit panel-slide offset. `smoothed_pitch` is the oracle
/// full-circle angular value after `state += (pitch-state)>>5`. These are
/// the byte-exact `004b5441` constants and operations: bias by +22°
/// (`0x0fa4fa40`), clamp the wrapped sum to the nonnegative angular interval
/// `0..=0x1f49f480` (+44°), multiply `(t << 3)` by
/// `((screen_height+0x10)>>5)+1`, and store the negative high dword.
pub fn forward_panel_slide(smoothed_pitch: i32, screen_height: i32) -> i32 {
    let mut wrapped_angle = (smoothed_pitch as u32)
        .wrapping_add(cg_mission::oracle_angle_degrees(22));
    if (wrapped_angle as i32) < 0 {
        wrapped_angle = 0;
    }
    let slide_limit = cg_mission::oracle_angle_degrees(44);
    if wrapped_angle > slide_limit {
        wrapped_angle = slide_limit;
    }
    let rows = (((screen_height + 16) >> 5) + 1).max(0) as u64;
    let product = ((wrapped_angle as u64) << 3).wrapping_mul(rows);
    -((product >> 32) as i32)
}

/// Object data consumed by the byte-decoded map blip pass.
#[derive(Clone, Copy, Debug)]
pub struct MapObject {
    /// Oracle object-table slot. The terrain-line-of-sight probe is indexed
    /// by slot, not by position or generation.
    pub slot: usize,
    pub x: i64,
    pub z: i64,
    pub vx: i64,
    pub vz: i64,
    pub flags: u32,
    pub target: bool,
    /// Type-record byte +0xac. The map font marker is this value plus one.
    pub object_class: u8,
    /// Wingman / player-slot color override (oracle color 0x4181ba).
    pub mission_or_player: bool,
    /// Self color override (oracle color 0x4181b4).
    pub is_self: bool,
    /// Mission tracked-count gate result for the oracle filled backing square.
    pub mission_tracked: bool,
}

/// Oracle moving-map zoom scalar state. This is the world-unit half-span at
/// 0x4aa2f8, not a whole-width span and not a units-per-pixel value.
pub const MAP_ZOOM_INITIAL: i64 = feet(1_200);
pub const MAP_ZOOM_MIN: i64 = feet(75);
pub const MAP_ZOOM_MAX: i64 = feet(3_800);

/// Byte-decoded `<` zoom-out update: `z += z >> 6`, capped at 0x13caa5b8.
pub fn map_zoom_out(z: i64) -> i64 {
    (z + (z >> 6)).min(MAP_ZOOM_MAX)
}

/// Byte-decoded `>` zoom-in update: `z -= z >> 6`, with the oracle's signed
/// lower clamp just below 0x640000.
pub fn map_zoom_in(z: i64) -> i64 {
    let next = z - (z >> 6);
    if next < MAP_ZOOM_MIN {
        z
    } else {
        next
    }
}

/// The unsigned division at 004b1a98: zoom half-span / viewport width.
pub fn map_units_per_pixel(zoom_half_span: i64, viewport_width: i32) -> i64 {
    if viewport_width <= 0 || zoom_half_span <= 0 {
        0
    } else {
        zoom_half_span / i64::from(viewport_width)
    }
}

/// Camera-frame trig with exact cardinal values, matching the camera system's
/// oracle-table behavior. CORDIC is otherwise within one fixed-point ulp.
fn trig_sin(angle: u32) -> i64 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 | 2 => 0,
            1 => 1 << 30,
            _ => -(1 << 30),
        }
    } else {
        cg_render::voxel_sin(angle)
    }
}

fn trig_cos(angle: u32) -> i64 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 => 1 << 30,
            2 => -(1 << 30),
            _ => 0,
        }
    } else {
        cg_render::voxel_cos(angle)
    }
}

/// Compute a world-space map delta from a screen-space delta for the
/// heading-up map orientation. The oracle rotator's positive longitudinal
/// axis is aft: `(sin(yaw), cos(yaw))`; screen right is the right-hand ground
/// vector `(cos(yaw), -sin(yaw))`. The byte-decoded affine map sampler
/// advances positive longitudinal down-screen. Positive longitudinal is aft,
/// so positive screen y is aft and the aircraft nose is up-screen, matching
/// a conventional track-up map layout.
///
/// Inputs and output use raw object/world units. `units_per_pixel` is the
/// oracle quotient `zoom / viewport_width`. The terrain affine chain shifts
/// world positions left by 3, multiplies by `units_per_pixel << 5`, and keeps
/// only high fixed-point halves; at the normal 16.16 aspect value its world
/// advance is exactly twice this quotient per output pixel. Production scan
/// conversion uses the hoisted-trig form below; this wrapper remains the small
/// public transform used by tests and non-scanline callers.
#[allow(dead_code)]
pub fn heading_up_world_delta(
    screen_dx: i32,
    screen_dy: i32,
    yaw: u32,
    units_per_pixel: i64,
) -> (i64, i64) {
    let sin = trig_sin(yaw);
    let cos = trig_cos(yaw);
    heading_up_world_delta_with_trig(screen_dx, screen_dy, sin, cos, units_per_pixel)
}

/// Same transform as [`heading_up_world_delta`] with the invariant yaw trig
/// already evaluated. The moving-map scan uses this to avoid recomputing the
/// byte-exact CORDIC trig for every output pixel.
fn heading_up_world_delta_with_trig(
    screen_dx: i32,
    screen_dy: i32,
    sin: i64,
    cos: i64,
    units_per_pixel: i64,
) -> (i64, i64) {
    let terrain_units_per_pixel = units_per_pixel.saturating_mul(2);
    let right = screen_dx as i64 * terrain_units_per_pixel;
    let longitudinal = screen_dy as i64 * terrain_units_per_pixel;
    (
        ((right * cos + longitudinal * sin) >> 30) as i64,
        ((-right * sin + longitudinal * cos) >> 30) as i64,
    )
}

/// The map renderer's 31-bit interpolating trig amplitude. Its table peaks
/// at +/-0x7fffffff rather than the voxel renderer's 2.30 +/-0x40000000.
fn map_trig_sin(angle: u32) -> i64 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 | 2 => 0,
            1 => i32::MAX as i64,
            _ => -(i32::MAX as i64),
        }
    } else {
        (trig_sin(angle) * 2).clamp(-(i32::MAX as i64), i32::MAX as i64)
    }
}

fn map_trig_cos(angle: u32) -> i64 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 => i32::MAX as i64,
            2 => -(i32::MAX as i64),
            _ => 0,
        }
    } else {
        (trig_cos(angle) * 2).clamp(-(i32::MAX as i64), i32::MAX as i64)
    }
}

#[inline]
fn high32_signed(a: i64, b: i64) -> i64 {
    ((a as i128 * b as i128) >> 32) as i64
}

/// Fixed-point multiplication by a 16.16 aspect value followed by the
/// oracle's SHRD low-word extraction (`bits 16..47`, wrapped to 32 bits).
#[inline]
fn aspect_mul16(value: i64, aspect: i64) -> i64 {
    (((value as i128 * aspect as i128) >> 16) as i32) as i64
}

/// Byte-exact object/waypoint projection core. The reciprocal is the
/// unsigned `2^32 / units_per_pixel` quotient at 004b1afe; both the sine and
/// cosine coefficients then keep only the high half of a signed 32×32→64
/// product. Consequently a world displacement projects at about
/// `delta / (2 * units_per_pixel)` pixels, matching the terrain sampler.
fn map_screen_delta_exact(
    world_dx: i64,
    world_dz: i64,
    yaw: u32,
    units_per_pixel: i64,
    vertical_aspect: i64,
) -> (i32, i32) {
    if units_per_pixel <= 0 {
        return (0, 0);
    }
    let dx = cg_render::object_delta32(world_dx) as i32 as i64;
    let dz = cg_render::object_delta32(world_dz) as i32 as i64;
    let reciprocal = ((1u64 << 32) / units_per_pixel as u64) as u32 as i32 as i64;
    let sin_coef = high32_signed(map_trig_sin(yaw), reciprocal) as i32 as i64;
    let cos_coef = high32_signed(map_trig_cos(yaw), reciprocal) as i32 as i64;
    let unscaled_y = high32_signed(cos_coef, dz) + high32_signed(sin_coef, dx);
    let screen_y = aspect_mul16(unscaled_y, vertical_aspect);
    let screen_x = high32_signed(cos_coef, dx) - high32_signed(sin_coef, dz);
    (screen_x as i32, screen_y as i32)
}

/// Stock byte-decoded value of shared vertical-aspect scalar
/// `DAT_004e4258` used by the moving-map object, waypoint, memory-marker,
/// and active-lock projections. This is the same stock aspect lane used by
/// the round radar scope; it is not unity square-pixel scaling.
/// Retained for tests that pin the fixed-point multiply in isolation;
/// production callers derive the value from the frame resolution through
/// `cg_render::camera::aspect_y` - unity at 640x480.
#[cfg(test)]
pub const MAP_VERTICAL_ASPECT_Q16: i64 = 54613;

/// Object/waypoint blip projection. Returns screen pixels relative to
/// ownship at the map center after the oracle's vertical-aspect multiply.
/// `vertical_aspect` is the mode-setup `DAT_004e4258` lane
/// (`cg_render::camera::aspect_y` of the output framebuffer).
pub fn heading_up_screen_delta(
    world_dx: i64,
    world_dz: i64,
    yaw: u32,
    units_per_pixel: i64,
    vertical_aspect: i64,
) -> (i32, i32) {
    map_screen_delta_exact(world_dx, world_dz, yaw, units_per_pixel, vertical_aspect)
}

/// Choose a terrain pyramid level for a map scale. The oracle affine blitter
/// receives `scale = units_per_pixel << 5`. Below `0x100000` it uses a
/// magnification/detail path (level 0 here); otherwise its byte sequence is
/// `bsr((scale >> 0x17) + 1)`, capped at mip 9. One terrain cell is 2^19
/// object units at mip 0.
pub fn map_mip_level(units_per_pixel: i64, available_levels: usize) -> usize {
    if available_levels == 0 {
        return 0;
    }
    let scale = units_per_pixel.saturating_mul(32);
    let level = if scale < 1 << 20 {
        0
    } else {
        let selector = ((scale >> 23) + 1) as u64;
        (63 - selector.leading_zeros() as usize).min(9)
    };
    level.min(available_levels - 1)
}

fn put(frame: &mut Frame, x: i32, y: i32, color: u8) {
    if x >= 0 && y >= 0 && x < frame.width as i32 && y < frame.height as i32 {
        frame.pixels[y as usize * frame.width + x as usize] = color;
    }
}

fn fill(frame: &mut Frame, rect: Rect, color: u8) {
    for y in rect.y.max(0)..(rect.y + rect.h).min(frame.height as i32) {
        for x in rect.x.max(0)..(rect.x + rect.w).min(frame.width as i32) {
            frame.pixels[y as usize * frame.width + x as usize] = color;
        }
    }
}

/// Affine step setup produced by the oracle's self-modifying terrain loops.
/// Coordinates are wrapping signed dwords in world units ×8.
#[derive(Clone, Copy, Debug)]
pub struct MapAffine {
    pub start_x: i32,
    pub start_z: i32,
    pub right_x: i32,
    pub right_z: i32,
    pub down_x: i32,
    pub down_z: i32,
    pub mip: usize,
}

#[inline]
fn low32_product(a: i32, b: i32) -> i32 {
    a.wrapping_mul(b)
}

/// Byte-exact affine setup shared by detail modes 0041bea0/0041c470/0041c610.
/// `horizontal_aspect` is DAT_004e4254 (normally 0x10000).
pub fn map_affine_setup(
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    horizontal_aspect: i64,
    available_levels: usize,
) -> Option<MapAffine> {
    if rect.w <= 0 || rect.h <= 0 || units_per_pixel <= 0 {
        return None;
    }
    let scale = ((units_per_pixel as u32) << 5) as i32 as i64;
    let mip = map_mip_level(units_per_pixel, available_levels);
    let sin = map_trig_sin(yaw);
    let cos = map_trig_cos(yaw);
    // 0041bf25..39: high halves of scale*trig. EBP receives scale*cos and
    // ESI receives negated scale*sin; the inner loop adds them to x and z.
    let right_x = high32_signed(scale, cos) as i32;
    let right_z = (-high32_signed(scale, sin)) as i32;
    // The vertical row step is aspect-corrected through DAT_004e4254 and the
    // SHRD bits-16..47 extraction. At the end of a row the oracle adds the
    // cosine product to z and subtracts the negative-sine product from x.
    let cos_aspect = aspect_mul16(i64::from(right_x), horizontal_aspect) as i32;
    let neg_sin_aspect = aspect_mul16(i64::from(right_z), horizontal_aspect) as i32;
    let down_x = neg_sin_aspect.wrapping_neg();
    let down_z = cos_aspect;
    let half_w = ((rect.w as u32) >> 1) as i32;
    let half_h = ((rect.h as u32) >> 1) as i32;
    let mut x = (own_x as i32).wrapping_shl(3);
    let mut z = (own_z as i32).wrapping_shl(3);
    x = x.wrapping_sub(low32_product(half_w, right_x));
    z = z.wrapping_sub(low32_product(half_w, right_z));
    x = x.wrapping_sub(low32_product(half_h, down_x));
    z = z.wrapping_sub(low32_product(half_h, down_z));
    Some(MapAffine {
        start_x: x,
        start_z: z,
        right_x,
        right_z,
        down_x,
        down_z,
        mip,
    })
}

/// Contour elevation classification shared by detail modes 0 and 1. The
/// thresholds are the player/camera height <<3 and that value minus
/// 0xf00000 saturated at zero; comparisons are unsigned dword carries.
fn contour_class(packed: u32, own_alt: i64) -> usize {
    let camera_height = ((own_alt as i32) << 3) as u32;
    let lower = camera_height.saturating_sub((30 * (1 << 19)) as u32);
    let low_carry = usize::from(packed < lower);
    let high_carry = usize::from(packed < camera_height);
    (low_carry << 1) | high_carry
}

/// Heading-up moving-map terrain pass. Detail 2 writes packed-texel byte 0
/// directly; detail 0 writes the four-entry elevation/contour pen table;
/// detail 1 uses the same class pen as the low byte of the 256×256 palette
/// pair table with the macro color as the high byte (`0041c610`).
#[allow(clippy::too_many_arguments)]
pub fn draw_moving_map_oracle(
    frame: &mut Frame,
    terrain: &Terrain,
    rect: Rect,
    own_x: i64,
    own_z: i64,
    own_alt: i64,
    yaw: u32,
    units_per_pixel: i64,
    detail: u8,
    horizontal_aspect: i64,
    contour_colors: [u8; 4],
) {
    let Some(affine) = map_affine_setup(
        rect,
        own_x,
        own_z,
        yaw,
        units_per_pixel,
        horizontal_aspect,
        terrain.mips.len(),
    ) else {
        return;
    };
    let blend_table = frame.blend_table.clone();
    let shift = 22 + affine.mip as u32;
    let mut row_x = affine.start_x;
    let mut row_z = affine.start_z;
    for screen_y in rect.y..rect.y + rect.h {
        let mut fixed_x = row_x;
        let mut fixed_z = row_z;
        for screen_x in rect.x..rect.x + rect.w {
            let cell_x = ((fixed_x as u32) >> shift) as i32;
            let cell_z = ((fixed_z as u32) >> shift) as i32;
            let packed = terrain.sample(cell_x, cell_z, affine.mip);
            let color = match detail {
                0 => contour_colors[contour_class(packed, own_alt)],
                1 => {
                    let class_color = contour_colors[contour_class(packed, own_alt)];
                    blend_table
                        .as_ref()
                        .filter(|table| table.len() >= 65_536)
                        .map(|table| table[((packed as usize & 255) << 8) | class_color as usize])
                        .unwrap_or(class_color)
                }
                _ => packed as u8,
            };
            if screen_x >= 0 && screen_y >= 0 && screen_x < frame.width as i32 && screen_y < frame.height as i32 {
                frame.pixels[screen_y as usize * frame.width + screen_x as usize] = color;
            }
            fixed_x = fixed_x.wrapping_add(affine.right_x);
            fixed_z = fixed_z.wrapping_add(affine.right_z);
        }
        row_x = row_x.wrapping_add(affine.down_x);
        row_z = row_z.wrapping_add(affine.down_z);
    }
}

fn clipped_line(frame: &mut Frame, rect: Rect, x0: i32, y0: i32, x1: i32, y1: i32, color: u8) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs());
    if steps == 0 {
        if x0 >= rect.x && x0 <= rect.x + rect.w && y0 >= rect.y && y0 <= rect.y + rect.h {
            put(frame, x0, y0, color);
        }
        return;
    }
    for step in 0..=steps {
        let x = x0 + dx * step / steps;
        let y = y0 + dy * step / steps;
        if x >= rect.x && x <= rect.x + rect.w && y >= rect.y && y <= rect.y + rect.h {
            put(frame, x, y, color);
        }
    }
}

/// Draw one FNT glyph in the oracle font mode-1 centered form, clipped to
/// the map viewport rather than merely to the physical framebuffer.
fn draw_map_glyph(frame: &mut Frame, rect: Rect, font: &FntFont, character: u8, x: i32, y: i32, pen: u8) {
    let Some(glyph) = font.glyph(character) else {
        put(frame, x, y, pen);
        return;
    };
    // Mode 1 subtracts half the MEASURED string width: the oracle layout
    // drops the trailing horizontal-spacing count, so a one-glyph marker
    // measures `width` pixels - not `width + spacing` (`advance_width`).
    // Both object and waypoint passes write `screen_y - cell_height +
    // baseline_offset` as FONTMGR's coordinate, which is the glyph-cell
    // TOP row - not a baseline needing another `baseline_offset`
    // subtraction.
    let left = x - (i32::from(glyph.width) >> 1);
    let top = y - i32::from(font.cell_height)
        + i32::from(font.baseline_offset)
        + i32::from(glyph.y_offset);
    for row in 0..glyph.rows as usize {
        for column in 0..glyph.width as usize {
            if glyph.pixel(column, row) == 0 {
                continue;
            }
            let pixel_x = left + column as i32;
            let pixel_y = top + row as i32;
            if pixel_x >= rect.x && pixel_x <= rect.x + rect.w && pixel_y >= rect.y && pixel_y <= rect.y + rect.h {
                put(frame, pixel_x, pixel_y, pen);
            }
        }
    }
}

/// Palette-resolved object-pass pens in oracle standard-table order.
#[derive(Clone, Copy, Debug)]
pub struct MapObjectPens {
    /// 0x4181c1 - normal object glyph.
    pub normal: u8,
    /// 0x4181b8 - flags bit 0x20 only.
    pub scan_valid: u8,
    /// 0x4181b6 - flags bits 0x20 and 0x40 together.
    pub scan_hostile: u8,
    /// 0x4181ba - mission target and player slots below ten.
    pub mission_or_player: u8,
    /// 0x4181b4 - the player object itself.
    pub self_pen: u8,
    /// 0x4181c2 - velocity vectors.
    pub velocity: u8,
    /// 0x4181bf - filled backing rectangle for a mission-tracked unit.
    pub objective_backing: u8,
    /// 0x4181be - line toward ownship when the object is targeting the player.
    pub threat: u8,
}

/// Byte-decoded map object pass shape: eligibility mask 0xe0, zoom-extent
/// culling, wrapping signed positions, high-half reciprocal rotation,
/// centered type glyphs, velocity vectors, threat lines, and mission-tracked
/// filled backing squares.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_objects(
    frame: &mut Frame,
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    cull_zoom_half_span: i64,
    objects: &[MapObject],
    font: Option<&FntFont>,
    pens: MapObjectPens,
    terrain_mask: bool,
    terrain_los: Option<&dyn Fn(&MapObject) -> bool>,
) {
    if units_per_pixel <= 0 {
        return;
    }
    let center_x = rect.x + rect.w / 2;
    let center_y = rect.y + rect.h / 2;
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    // Use the original zoom scalar from 0x4aa2f8 rather than reconstructing
    // it from the lossy integer units-per-pixel quotient.
    let cull_extent = cull_zoom_half_span + (cull_zoom_half_span >> 4);
    for object in objects {
        if object.flags & cg_core::object_flags::SCAN_IDENTITY == 0 {
            continue;
        }
        let dx = cg_render::object_delta32(object.x - own_x);
        let dz = cg_render::object_delta32(object.z - own_z);
        if !map_cull_components_in_range(dx, dz, cull_extent) {
            continue;
        }
        let (screen_x, screen_y) = heading_up_screen_delta(dx, dz, yaw, units_per_pixel, vertical_aspect);
        let x = center_x + screen_x;
        let y = center_y + screen_y;
        // Oracle viewport endpoints are inclusive (`right=x0+width`).
        if x < rect.x || x > rect.x + rect.w || y < rect.y || y > rect.y + rect.h {
            continue;
        }
        // DAT_0043621e gates the same terrain-only LOS probe here as in the
        // round radar scope. The probe occurs only after eligibility, range
        // culling, projection, and center clipping; this ordering preserves
        // its oracle paint-timer side-effect domain.
        if terrain_mask && terrain_los.is_some_and(|probe| !probe(object)) {
            continue;
        }
        let mut pen = pens.normal;
        if object.flags & cg_core::object_flags::HIGH_PRIORITY_TARGET != 0 {
            pen = pens.scan_valid;
            if object.flags & cg_core::object_flags::BAD_TEAM_GOOD_TARGET != 0 {
                pen = pens.scan_hostile;
            }
        }
        if object.mission_or_player {
            pen = pens.mission_or_player;
        }
        if object.is_self {
            pen = pens.self_pen;
        }
        // Velocity components are shifted left seven before entering the same
        // reciprocal/rotation chain. Velocity lines always use 0x4181c2.
        let vx = object.vx << 7;
        let vz = object.vz << 7;
        let (velocity_screen_x, velocity_screen_y) =
            heading_up_screen_delta(vx, vz, yaw, units_per_pixel, vertical_aspect);
        if velocity_screen_x != 0 || velocity_screen_y != 0 {
            clipped_line(
                frame,
                rect,
                x,
                y,
                x + velocity_screen_x,
                y + velocity_screen_y,
                pens.velocity,
            );
        }
        // When the object's target link is the player slot, the oracle leaves
        // the object as the line start and replaces the endpoint with the map
        // center, producing an orange threat line toward ownship.
        if object.target {
            clipped_line(frame, rect, x, y, center_x, center_y, pens.threat);
        }
        if object.mission_tracked {
            // Primitive 00451ea9 is a filled rectangle (`rep stosd`/`rep
            // stosb` row fills), not the outline described by earlier loose
            // wording. The glyph pass afterward overpaints the backing.
            let (left, top, right, bottom) = map_font_metric_square(font, x, y);
            for pixel_y in top..=bottom {
                for pixel_x in left..=right {
                    viewport_put(frame, rect, pixel_x, pixel_y, pens.objective_backing);
                }
            }
        }
        // The one-character type glyph is drawn last, after vectors/boxes.
        let glyph = object.object_class.wrapping_add(1);
        if let Some(font) = font {
            draw_map_glyph(frame, rect, font, glyph, x, y, pen);
        } else {
            put(frame, x, y, pen);
        }
    }
}

#[inline]
fn pseudoabs32(value: i32) -> u32 {
    (value ^ (value >> 31)) as u32
}

/// Oracle object/waypoint zoom-extent cull. Inputs are already wrapped to
/// signed dwords; the negative-side pseudo-absolute value is `abs(v)-1`,
/// and the comparison is unsigned. This is intentionally not `i64::abs`.
fn map_cull_components_in_range(dx: i64, dz: i64, cull_extent: i64) -> bool {
    let extent = cull_extent as u32;
    pseudoabs32(dx as i32) <= extent && pseudoabs32(dz as i32) <= extent
}

/// Independent x/z pseudoabs cull shared by the moving-map memory-marker and
/// active-lock passes. Unlike the ordinary map object scan there is no
/// combined octagonal range term.
fn map_marker_components_in_range(dx: i32, dz: i32, range: i64) -> bool {
    let range = range as u32;
    pseudoabs32(dx) <= range && pseudoabs32(dz) <= range
}

/// Font-metric square used by memory corner ticks and the active-lock corner
/// bracket. For HUD8 `(metric,baseline)=(7,3)` this is x±3, y-4..y+2.
pub fn map_font_metric_square(font: Option<&FntFont>, x: i32, y: i32) -> (i32, i32, i32, i32) {
    let metric = font.map(|font| i32::from(font.cell_height)).unwrap_or(7);
    let baseline = font
        .map(|font| i32::from(font.baseline_offset))
        .unwrap_or(3);
    let half_metric = metric >> 1;
    let anchor_y = y - metric + baseline;
    let left = x - half_metric;
    (left, anchor_y, left + (metric - 1), anchor_y + (metric - 1))
}

fn viewport_put(frame: &mut Frame, rect: Rect, x: i32, y: i32, color: u8) {
    if x >= rect.x && x <= rect.x + rect.w && y >= rect.y && y <= rect.y + rect.h {
        put(frame, x, y, color);
    }
}

/// Marker primitive 004aecd4: four vertical two-row ticks, each two pixels
/// wide because the oracle stores a duplicated color word.
fn draw_map_memory_tick_marker(
    frame: &mut Frame,
    rect: Rect,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    color: u8,
) {
    for x in [left, right] {
        for edge_y in [top, bottom - 1] {
            for y in edge_y..=edge_y + 1 {
                viewport_put(frame, rect, x, y, color);
                viewport_put(frame, rect, x + 1, y, color);
            }
        }
    }
}

/// Conditional moving-map memory pass 004b25fd. `memory_positions` are the
/// six occupied memory entries in logical slot order; the caller preserves
/// the oracle owner-0 indexing quirk. Occupancy alone gates drawing - valid
/// bytes, type pointers, and current-target identity are deliberately not
/// tested here.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_memory_markers(
    frame: &mut Frame,
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    cull_range: i64,
    memory_positions: &[Option<(i64, i64)>; 6],
    font: Option<&FntFont>,
    color: u8,
) {
    if units_per_pixel <= 0 {
        return;
    }
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    for memory in memory_positions.iter().flatten() {
        let dx = cg_render::object_delta32(memory.0 - own_x) as i32;
        let dz = cg_render::object_delta32(memory.1 - own_z) as i32;
        if !map_marker_components_in_range(dx, dz, cull_range) {
            continue;
        }
        let (screen_x, screen_y) = project_map_point(
            rect,
            own_x,
            own_z,
            yaw,
            units_per_pixel,
            vertical_aspect,
            memory.0,
            memory.1,
        );
        if screen_x < rect.x || screen_x > rect.x + rect.w || screen_y < rect.y || screen_y > rect.y + rect.h {
            continue;
        }
        let (left, top, right, bottom) = map_font_metric_square(font, screen_x, screen_y);
        draw_map_memory_tick_marker(frame, rect, left, top, right, bottom, color);
    }
}

fn draw_map_corner_bracket(
    frame: &mut Frame,
    rect: Rect,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    color: u8,
) {
    let width = right - left;
    let height = bottom - top;
    let arm_x = width >> 2;
    let arm_y = height >> 2;
    // Horizontal arms, endpoints inclusive.
    clipped_line(frame, rect, left, top, left + arm_x, top, color);
    clipped_line(frame, rect, right - arm_x, top, right, top, color);
    clipped_line(frame, rect, left, bottom, left + arm_x, bottom, color);
    clipped_line(frame, rect, right - arm_x, bottom, right, bottom, color);
    // Vertical arms, endpoints inclusive.
    clipped_line(frame, rect, left, top, left, top + arm_y, color);
    clipped_line(frame, rect, left, bottom - arm_y, left, bottom, color);
    clipped_line(frame, rect, right, top, right, top + arm_y, color);
    clipped_line(frame, rect, right, bottom - arm_y, right, bottom, color);
}

/// Moving-map active-target pass 004b2729. This is unconditional with respect
/// to memory mode; `tracking_position` is the owner target-tracking cache's
/// x/z pair and existence has already been gated by the current-target link.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_active_target_bracket(
    frame: &mut Frame,
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    cull_range: i64,
    tracking_position: Option<(i64, i64)>,
    font: Option<&FntFont>,
    color: u8,
) {
    let Some((point_x, point_z)) = tracking_position else {
        return;
    };
    if units_per_pixel <= 0 {
        return;
    }
    let dx = cg_render::object_delta32(point_x - own_x) as i32;
    let dz = cg_render::object_delta32(point_z - own_z) as i32;
    if !map_marker_components_in_range(dx, dz, cull_range) {
        return;
    }
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    let (screen_x, screen_y) = project_map_point(
        rect,
        own_x,
        own_z,
        yaw,
        units_per_pixel,
        vertical_aspect,
        point_x,
        point_z,
    );
    if screen_x < rect.x || screen_x > rect.x + rect.w || screen_y < rect.y || screen_y > rect.y + rect.h {
        return;
    }
    let (left, top, right, bottom) = map_font_metric_square(font, screen_x, screen_y);
    draw_map_corner_bracket(frame, rect, left, top, right, bottom, color);
}

fn project_map_point(
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    vertical_aspect: i64,
    point_x: i64,
    point_z: i64,
) -> (i32, i32) {
    let center_x = rect.x + rect.w / 2;
    let center_y = rect.y + rect.h / 2;
    let (screen_x, screen_y) = heading_up_screen_delta(
        point_x - own_x,
        point_z - own_z,
        yaw,
        units_per_pixel,
        vertical_aspect,
    );
    (center_x + screen_x, center_y + screen_y)
}

/// Byte-decoded route overlay 004b2068. With at least one waypoint it draws
/// current-waypoint -> ownship; with at least two it additionally draws
/// current -> next (wrapping the next index at the waypoint count). Both use
/// color 0x4181c2 and the clipped vector primitive.
#[allow(clippy::too_many_arguments)]
pub fn draw_route_lines(
    frame: &mut Frame,
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    waypoints: &[(i64, i64)],
    current: usize,
    color: u8,
) {
    if units_per_pixel <= 0 || waypoints.is_empty() {
        return;
    }
    let current = current.min(waypoints.len() - 1);
    let (center_x, center_y) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    let start = project_map_point(
        rect,
        own_x,
        own_z,
        yaw,
        units_per_pixel,
        vertical_aspect,
        waypoints[current].0,
        waypoints[current].1,
    );
    clipped_line(frame, rect, start.0, start.1, center_x, center_y, color);
    if waypoints.len() >= 2 {
        let next = if current + 1 >= waypoints.len() {
            0
        } else {
            current + 1
        };
        let end = project_map_point(
            rect,
            own_x,
            own_z,
            yaw,
            units_per_pixel,
            vertical_aspect,
            waypoints[next].0,
            waypoints[next].1,
        );
        clipped_line(frame, rect, start.0, start.1, end.0, end.1, color);
    }
}

/// Byte-decoded waypoint pass 004b1e19. Every waypoint uses glyph
/// `(index & 0x0f) + 0x10`; the active route waypoint is color 0x4181c1 and
/// every inactive waypoint is 0x4181c4. Positions share the object-pass
/// wrapping delta, culling margin, high-half rotation, and inclusive clipping.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_waypoints(
    frame: &mut Frame,
    rect: Rect,
    own_x: i64,
    own_z: i64,
    yaw: u32,
    units_per_pixel: i64,
    cull_zoom_half_span: i64,
    waypoints: &[(i64, i64)],
    current: usize,
    font: Option<&FntFont>,
    active_color: u8,
    inactive_color: u8,
) {
    if units_per_pixel <= 0 {
        return;
    }
    let cull_extent = cull_zoom_half_span + (cull_zoom_half_span >> 4);
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    for (index, &(point_x, point_z)) in waypoints.iter().enumerate() {
        let dx = cg_render::object_delta32(point_x - own_x);
        let dz = cg_render::object_delta32(point_z - own_z);
        if !map_cull_components_in_range(dx, dz, cull_extent) {
            continue;
        }
        let (x, y) = project_map_point(
            rect,
            own_x,
            own_z,
            yaw,
            units_per_pixel,
            vertical_aspect,
            point_x,
            point_z,
        );
        if x < rect.x || x > rect.x + rect.w || y < rect.y || y > rect.y + rect.h {
            continue;
        }
        let color = if index == current {
            active_color
        } else {
            inactive_color
        };
        let glyph = ((index as u8) & 15).wrapping_add(16);
        if let Some(font) = font {
            draw_map_glyph(frame, rect, font, glyph, x, y, color);
        } else {
            put(frame, x, y, color);
        }
    }
}

/// Oracle palette nearest-match helper 00417740. Palette entries are halved,
/// entries 1-255 are selection-sorted by the green half-channel, and the
/// weighted squared error is `(30dr)^2 + (45dg)^2 + (25db)^2`. Palette index
/// zero stays in sorted position zero and is therefore not a candidate. The
/// scan order below is the oracle's outward order around the target green;
/// total-error ties keep the first encountered candidate.
pub fn oracle_nearest_palette_index(rgb: [u8; 3], palette: &[[u8; 3]; 256]) -> u8 {
    let mut halved = [[0u8; 3]; 256];
    let mut indices = [0u8; 256];
    for index in 0..256 {
        halved[index] = [palette[index][0] >> 1, palette[index][1] >> 1, palette[index][2] >> 1];
        indices[index] = index as u8;
    }
    // 00417620 selection-sorts positions 1..254 by green only, scanning
    // through position 255 and using strict less-than. Its swaps are not a
    // stable sort, so reproduce the selection sort rather than sorting keys.
    for pos in 1..255usize {
        let mut best_pos = pos;
        let mut best_green = u8::MAX;
        for scan in pos..256usize {
            let green = halved[scan][1];
            if green < best_green {
                best_green = green;
                best_pos = scan;
            }
        }
        halved.swap(pos, best_pos);
        indices.swap(pos, best_pos);
    }

    let target = [rgb[0] >> 1, rgb[1] >> 1, rgb[2] >> 1];
    // DAT_004175a0 starts at the first sorted position whose green is at
    // least the target green. The exact end sentinel only affects tie order
    // for out-of-range greens; clamping to the nearest end has the same
    // candidate set and the same nearest-first tie behavior.
    let mut start = 255usize;
    for pos in 1..256usize {
        if halved[pos][1] >= target[1] {
            start = pos;
            break;
        }
    }
    // The oracle scan expands outward from the green-sorted start position
    // and prunes each direction as soon as the green-channel partial error
    // exceeds the best total. The prune is mostly an optimization because the
    // remaining error terms are nonnegative, but it also bounds the exact
    // candidate visitation order. Down is evaluated before up in each oracle
    // iteration, so exact ties retain the same candidate as the byte code.
    let mut best_pos = 0usize;
    let mut best_dist = u32::MAX;
    let mut down_active = start >= 1;
    let mut up_active = start + 1 <= 255;
    let mut down = start;
    let mut up = start + 1;
    while down_active || up_active {
        for downward in [true, false] {
            let (active, pos) = if downward {
                (down_active, down)
            } else {
                (up_active, up)
            };
            if !active {
                continue;
            }
            let candidate = halved[pos];
            let delta_green = i32::from(candidate[1]) - i32::from(target[1]);
            let green_weighted = 45 * delta_green;
            let green_error = (green_weighted * green_weighted) as u32;
            if green_error > best_dist {
                if downward {
                    down_active = false;
                } else {
                    up_active = false;
                }
                continue;
            }
            let delta_red = i32::from(candidate[0]) - i32::from(target[0]);
            let red_weighted = 30 * delta_red;
            let red_error = (red_weighted * red_weighted) as u32;
            let partial = green_error + red_error;
            if partial < best_dist {
                let delta_blue = i32::from(candidate[2]) - i32::from(target[2]);
                let blue_weighted = 25 * delta_blue;
                let blue_error = (blue_weighted * blue_weighted) as u32;
                let total = partial + blue_error;
                if total < best_dist {
                    best_dist = total;
                    best_pos = pos;
                    if total == 0 {
                        return indices[pos];
                    }
                }
            }
            if downward {
                if down <= 1 {
                    down_active = false;
                } else {
                    down -= 1;
                }
            } else if up >= 255 {
                up_active = false;
            } else {
                up += 1;
            }
        }
    }
    indices[best_pos]
}

/// Build the oracle lighting lookup at 0x451840. For each source palette
/// entry it computes luminance `(2r+g+b+0xc)>>2`, saturates that to a byte,
/// and nearest-matches the pure-green target `(0,luminance,0)` through the
/// weighted palette resolver. This is the green FLIR-style translation used
/// by the narrow sensor MFD; it is not a grayscale remap.
pub fn build_sensor_remap(palette: &[[u8; 3]; 256]) -> [u8; 256] {
    let mut out = [0u8; 256];
    for (index, rgb) in palette.iter().enumerate() {
        let luminance = ((2 * rgb[0] as u32 + rgb[1] as u32 + rgb[2] as u32 + 12) >> 2).min(u8::MAX as u32) as u8;
        out[index] = oracle_nearest_palette_index([0, luminance, 0], palette);
    }
    out
}

/// Fixed-point step pair produced by the oracle's double-divide idiom. The
/// first division gives the integer step and remainder; the second divides
/// `remainder:quotient` by the destination size, leaving a 32-bit fractional
/// step. Keeping the quotient in the low dword is intentional byte behavior.
fn sensor_scale_step(source_size: usize, dest_size: usize) -> (usize, u32) {
    let source = source_size as u64;
    let dest = dest_size as u64;
    let integer = source / dest;
    let remainder = source % dest;
    let fraction = (((remainder << 32) | integer) / dest) as u32;
    (integer as usize, fraction)
}

/// Sensor feed 004b6e5f: nearest-neighbor downscale/copy of the already
/// rendered pilot framebuffer into the display rectangle, each source index
/// translated through the monochrome lighting lookup. Horizontally the whole
/// framebuffer pitch is sampled. Vertically the oracle samples only
/// `height - floor(3*height/8)` (the top five eighths), excluding the cockpit
/// panel area. Both axes use centered half-step fixed-point accumulation.
pub fn draw_sensor_copy(
    frame: &mut Frame,
    source: &[u8],
    source_width: usize,
    source_height: usize,
    rect: Rect,
    remap: &[u8; 256],
) {
    if rect.w <= 0 || rect.h <= 0 || source_width == 0 || source_height == 0 {
        return;
    }
    let sampled_height = source_height - ((source_height * 3) >> 3);
    if sampled_height == 0 {
        return;
    }
    let (x_integer_step, x_fraction_step) = sensor_scale_step(source_width, rect.w as usize);
    let (y_integer_step, y_fraction_step) = sensor_scale_step(sampled_height, rect.h as usize);
    let mut source_y = 0usize;
    let mut y_fraction = y_fraction_step >> 1;
    for y in 0..rect.h {
        let dest_y = rect.y + y;
        if dest_y >= 0 && dest_y < frame.height as i32 && source_y < source_height {
            let mut source_x = 0usize;
            let mut x_fraction = x_fraction_step >> 1;
            let source_row_base = source_y * source_width;
            for x in 0..rect.w {
                let dest_x = rect.x + x;
                if dest_x >= 0 && dest_x < frame.width as i32 && source_x < source_width {
                    let source_color = source[source_row_base + source_x];
                    frame.pixels[dest_y as usize * frame.width + dest_x as usize] =
                        remap[source_color as usize];
                }
                let (next_x_fraction, carry) = x_fraction.overflowing_add(x_fraction_step);
                x_fraction = next_x_fraction;
                source_x = source_x.saturating_add(x_integer_step + usize::from(carry));
            }
        }
        let (next_y_fraction, carry) = y_fraction.overflowing_add(y_fraction_step);
        y_fraction = next_y_fraction;
        source_y = source_y.saturating_add(y_integer_step + usize::from(carry));
    }
}

/// Byte-decoded TADS/inset camera geometry. Positions are raw world units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TadsCamera {
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub yaw: u32,
    pub pitch: i32,
    pub pullback: i64,
}

/// Combined angle/octant-distance result of oracle helper 00453c63.
pub(crate) struct OracleAngleDistance {
    pub angle: u32,
    /// ECX-side octant magnitude in the original unsubdivided object-unit
    /// scale: `2·(major_half + 5·(minor_half>>4))`.
    pub distance: i32,
}

const ANGLE_QUADRANT_XOR: [u32; 8] = [
    (1 << 30) - 1,
    0,
    3 * (1 << 30),
    u32::MAX,
    1 << 30,
    (1 << 31) - 1,
    3 * (1 << 30) - 1,
    1 << 31,
];

/// The oracle's 1025-entry arctangent table is the truncated mathematical
fn oracle_atan_table_entry(index: u32) -> u32 {
    cg_core::atan_table::atan_table_entry(index as usize)
}

fn half_sign_xor_abs(value: i32) -> u32 {
    let half_value = value >> 1;
    (half_value ^ (half_value >> 31)) as u32
}

/// Byte-faithful combined bearing/magnitude helper. `first` is the EAX-side
/// longitudinal input and `second` the ECX-side lateral/vertical input. The
/// angular result is the atan2 angle of `(second, first)` in 2^32-turn units.
pub(crate) fn oracle_angle_distance(first: i32, second: i32) -> OracleAngleDistance {
    let first_abs = half_sign_xor_abs(first);
    let second_abs = half_sign_xor_abs(second);
    let mut quadrant = if first < 0 { 4usize } else { 0 } | if second < 0 { 2 } else { 0 };
    let (minor, major) = if second_abs <= first_abs {
        quadrant += 1;
        (second_abs, first_abs)
    } else {
        (first_abs, second_abs)
    };
    let base = ANGLE_QUADRANT_XOR[quadrant];
    let angle = if major == 0 {
        base
    } else if minor.wrapping_mul(3) < minor {
        // Large-magnitude path. The oracle scales both axes by 0xb5040000
        // before forming the quotient to avoid unsigned 32-bit overflow.
        let scaled_major = ((major as u64 * 3_036_938_240u64) >> 32) as u32;
        let scaled_minor = ((minor as u64 * 3_036_938_240u64) >> 32) as u32;
        let difference = scaled_major.wrapping_sub(scaled_minor);
        let sum = scaled_major.wrapping_add(scaled_minor);
        if sum == 0 {
            base
        } else {
            let index = (((difference as u64) << 10) / sum as u64).min(1024) as u32;
            base ^ oracle_atan_table_entry(index) ^ ((1 << 29) - 1)
        }
    } else {
        let index = (((minor as u64) << 10) / major as u64).min(1024) as u32;
        base ^ oracle_atan_table_entry(index)
    };
    let half_distance = major.wrapping_add((minor >> 4).wrapping_mul(5));
    OracleAngleDistance {
        angle,
        distance: half_distance.wrapping_mul(2) as i32,
    }
}

/// Terrain-only line-of-sight ray used by the TADS page gate, after the
/// caller has applied the oracle type+0x9c endpoint raises. This follows
/// 004506e7's scaled adaptive march rather than resampling a straight line at
/// arbitrary floating-point fractions: halve each delta with `(d+1) sar 1`
/// at least once until both horizontal components fit ±0x63018c, then walk
/// `2^n-1` interior samples in positions scaled by eight with the half-cell
/// x/z bias.
pub fn oracle_line_of_sight_clear(
    terrain: &Terrain,
    origin_x: i64,
    origin_y: i64,
    origin_z: i64,
    target_x: i64,
    target_y: i64,
    target_z: i64,
) -> bool {
    const STEP_THRESHOLD: i32 = cg_core::sim::LOS_STEP_THRESHOLD;
    let mut dx = cg_render::object_delta32(target_x - origin_x) as i32;
    let mut dz = cg_render::object_delta32(target_z - origin_z) as i32;
    let mut dy = cg_render::object_delta32(target_y - origin_y) as i32;
    let mut count = 1i32;
    loop {
        dx = dx.wrapping_add(1) >> 1;
        dz = dz.wrapping_add(1) >> 1;
        dy = dy.wrapping_add(1) >> 1;
        count = count.wrapping_mul(2);
        if dx <= STEP_THRESHOLD
            && dz <= STEP_THRESHOLD
            && dx >= -STEP_THRESHOLD
            && dz >= -STEP_THRESHOLD
        {
            break;
        }
    }
    count -= 1;
    let step_x = (dx as i64) << 3;
    let step_z = (dz as i64) << 3;
    let step_y = (dy as i64) << 3;
    let mut march_x = (origin_x as i32 as i64) * 8 + (1 << 21);
    let mut march_z = (origin_z as i32 as i64) * 8 + (1 << 21);
    let mut march_y = (origin_y as i32 as i64) * 8;
    for _ in 0..count {
        march_x += step_x;
        march_z += step_z;
        march_y += step_y;
        let sample_x = (march_x >> 3) as i32;
        let sample_z = (march_z >> 3) as i32;
        let terrain_scaled = terrain.probe_world(sample_x, sample_z).direct_height as i64 * 8;
        if terrain_scaled > march_y {
            return false;
        }
    }
    true
}

/// Fixed four-byte type-class strings embedded at oracle 004b3bb0. The first
/// four bytes are copied as one dword over the `XXX` prefix of the caption
/// template; bit 0x20000000 is then ORed into that dword. Since the first
/// three string bytes are uppercase ASCII and bit 5 of the fourth byte is
/// already zero/NUL, the visible result is these exact strings.
pub fn tads_class_string(object_class: i32) -> &'static str {
    match object_class {
        1 => "TRK",
        2 => "WNG",
        3 => "AIR",
        4 => "GUN",
        5 => "MSL",
        6 => "PAD",
        _ => "XXX",
    }
}

/// Oracle caption template at 004b3ba2: three type letters, space-dash-space,
/// a four-digit decimal range, then lowercase `ft`.
pub fn format_tads_caption(object_class: i32, range: i32) -> String {
    format!(
        "{} - {:04} ft",
        tads_class_string(object_class),
        range.max(0)
    )
}

/// Exact unsigned-high-word range conversion at 004b50c4:
/// `high32(0x18006 * clamped_octant_distance)`.
pub fn tads_range_units(clamped_octant_distance: i32) -> i32 {
    (((clamped_octant_distance as u32 as u64) * (3 * (1u64 << 15) + 6)) >> 32) as i32
}

/// Camera at the target, with its positive longitudinal/aft axis oriented
/// toward the player, then displaced by the oracle rotation helper applied to
/// `(0, 3·radius, 0)`. Because physical camera forward is negative
/// longitudinal, the pullback lands on the player side of the target while the
/// camera faces back toward the target. The byte-exact helper result is added
/// directly to the camera x/z/altitude globals.
pub fn tads_camera(
    target_x: i64,
    target_z: i64,
    target_alt: i64,
    target_vertical_offset: i64,
    target_radius: i64,
    player_x: i64,
    player_z: i64,
    player_alt: i64,
) -> TadsCamera {
    let base_alt = target_alt + target_vertical_offset;
    // Oracle page-1 geometry: EAX=player_z-target_z and ECX=player_x-target_x
    // for the bearing helper. The helper's ECX output is the octant horizontal
    // distance reused as the EAX input of the pitch helper; the pitch ECX
    // input is target_center_y-player_y in that order. Positive camera pitch
    // is upward: positive pitch sine moves the horizon down-screen in the
    // byte-decoded projection.
    let z_delta = cg_render::object_delta32(player_z - target_z) as i32;
    let x_delta = cg_render::object_delta32(player_x - target_x) as i32;
    let horizontal_measure = oracle_angle_distance(z_delta, x_delta);
    let yaw = horizontal_measure.angle;
    let vertical_delta = cg_render::object_delta32(base_alt - player_alt) as i32;
    let pitch = oracle_angle_distance(horizontal_measure.distance, vertical_delta).angle as i32;
    let pullback = target_radius.max(0) * 3;
    let pitch_sin = trig_sin(pitch as u32);
    let pitch_cos = trig_cos(pitch as u32);
    let horizontal = (pullback * pitch_cos) >> 30;
    let back_x = (horizontal * trig_sin(yaw)) >> 30;
    let back_z = (horizontal * trig_cos(yaw)) >> 30;
    let vertical = (pullback * pitch_sin) >> 30;
    TadsCamera {
        // The oracle adds the rotated pullback vector directly to the camera
        // x/z globals. At zero roll the rotation of input `(0,3r,0)` is
        // x=`3r·cos(pitch)·sin(yaw)`, z=`3r·cos(pitch)·cos(yaw)`.
        x: target_x + back_x,
        z: target_z + back_z,
        // The same rotation produces altitude `-3r·sin(pitch)`, so positive
        // camera pitch lowers the pullback endpoint.
        alt: base_alt - vertical,
        yaw,
        pitch,
        pullback,
    }
}

/// Oracle damage-system colour thresholds: ordinary subsystems are healthy
/// above 5, damaged at 1..=5, and destroyed at or below zero. Stability uses
/// the byte-decoded special case healthy above 8, damaged at 5..=8, and
/// destroyed at or below 4.
pub fn subsystem_color(value: i32, stability: bool, healthy: u8, damaged: u8, destroyed: u8) -> u8 {
    if stability {
        if value > 8 {
            healthy
        } else if value >= 5 {
            damaged
        } else {
            destroyed
        }
    } else if value > 5 {
        healthy
    } else if value >= 1 {
        damaged
    } else {
        destroyed
    }
}

/// DAT_004b3b3c countdown update. While the signed rotor-rail plus cockpit
/// channel sum remains below the byte-decoded threshold the cell is reloaded
/// to 0x78; after the rotor is up it decrements once per cockpit update and
/// clamped zero stops selecting the instrument variant.
pub fn rotor_instrument_countdown(current: i32, rotor_rail: i32, cockpit_channel: i32) -> i32 {
    if rotor_rail.wrapping_add(cockpit_channel) <= (1 << 30) - (1 << 14) {
        120
    } else {
        (current - 1).max(0)
    }
}

// Rotor-instrument vector card, oracle 004b3460. Coordinates are positive
// 640-unit design-space dwords extracted byte-for-byte from the executable.
// Each tuple is `(x0,y0,x1,y1)`. The first pass is dark-green rectangle-edge
// geometry: panel divisions, scale ticks, and the engine/rotor legends.
const ROTOR_STATIC_RECTS: &[(i32, i32, i32, i32)] = &[
    (148, 35, 148, 54),
    (148, 54, 156, 54),
    (162, 35, 162, 54),
    (162, 35, 170, 35),
    (162, 44, 170, 44),
    (162, 54, 170, 54),
    (176, 35, 176, 54),
    (176, 35, 184, 35),
    (176, 44, 184, 44),
    (190, 35, 200, 35),
    (195, 35, 195, 54),
    (434, 35, 434, 54),
    (434, 35, 443, 44),
    (449, 35, 449, 54),
    (455, 35, 455, 54),
    (455, 35, 465, 35),
    (465, 35, 465, 38),
    (455, 54, 465, 54),
    (465, 54, 465, 45),
    (461, 45, 465, 45),
    (471, 35, 471, 54),
    (482, 35, 482, 54),
    (471, 44, 482, 44),
    (487, 35, 497, 35),
    (492, 35, 492, 54),
    (280, 35, 280, 54),
    (280, 35, 288, 35),
    (280, 44, 288, 44),
    (280, 54, 288, 54),
    (294, 35, 294, 54),
    (306, 35, 306, 54),
    (312, 35, 312, 54),
    (312, 35, 322, 35),
    (322, 35, 322, 38),
    (312, 54, 322, 54),
    (322, 54, 322, 45),
    (318, 45, 322, 45),
    (328, 35, 328, 54),
    (334, 35, 334, 54),
    (346, 35, 346, 54),
    (352, 35, 352, 54),
    (352, 35, 360, 35),
    (352, 44, 360, 44),
    (352, 54, 360, 54),
    (69, 369, 69, 388),
    (69, 369, 77, 369),
    (69, 378, 77, 378),
    (83, 369, 83, 388),
    (83, 388, 93, 388),
    (93, 369, 93, 388),
    (99, 369, 99, 388),
    (99, 369, 107, 369),
    (99, 378, 107, 378),
    (99, 388, 107, 388),
    (113, 369, 113, 388),
    (113, 388, 121, 388),
    (138, 369, 138, 388),
    (138, 369, 146, 369),
    (138, 378, 146, 378),
    (152, 369, 152, 388),
    (152, 388, 160, 388),
    (165, 369, 175, 388),
    (181, 369, 181, 388),
    (181, 388, 193, 388),
    (193, 369, 193, 388),
    (187, 380, 187, 388),
    (101, 24, 538, 68),
    (246, 24, 246, 68),
    (393, 24, 393, 68),
    (17, 111, 123, 349),
    (35, 182, 57, 336),
    (83, 182, 105, 336),
    (149, 182, 171, 336),
    (197, 182, 219, 336),
    (246, 160, 269, 380),
    (287, 160, 310, 380),
    (329, 160, 352, 380),
    (370, 160, 393, 380),
    (420, 182, 442, 336),
    (468, 182, 490, 336),
    (534, 182, 556, 336),
    (582, 182, 604, 336),
    (427, 360, 447, 432),
    (463, 360, 483, 432),
    (516, 111, 622, 349),
    (54, 131, 64, 150),
    (72, 131, 72, 150),
    (80, 131, 80, 150),
    (80, 150, 88, 150),
    (553, 131, 563, 150),
    (571, 131, 571, 150),
    (579, 131, 579, 150),
    (579, 150, 587, 150),
    (135, 222, 149, 222),
    (171, 222, 197, 222),
    (219, 222, 246, 222),
    (269, 222, 287, 222),
    (310, 222, 329, 222),
    (352, 222, 370, 222),
    (393, 222, 420, 222),
    (442, 222, 468, 222),
    (490, 222, 504, 222),
];

// Second-pass dark-green DDA strokes. These include the diagonal legend
// serifs that the rectangle-edge primitive cannot represent.
const ROTOR_STATIC_LINES: &[(i32, i32, i32, i32)] = &[
    (438, 44, 443, 54),
    (294, 35, 306, 54),
    (334, 35, 346, 54),
    (120, 407, 130, 432),
    (130, 432, 140, 407),
];

// Fourteen rotor-driven bar cells. Their static design rectangles are part
// of the dark card above; this table is the oracle's dynamic endpoint input.
const ROTOR_DYNAMIC_SEGMENTS: &[(i32, i32, i32, i32)] = &[
    (35, 182, 57, 336),
    (83, 182, 105, 336),
    (149, 182, 171, 336),
    (197, 182, 219, 336),
    (246, 160, 269, 380),
    (287, 160, 310, 380),
    (329, 160, 352, 380),
    (370, 160, 393, 380),
    (420, 182, 442, 336),
    (468, 182, 490, 336),
    (534, 182, 556, 336),
    (582, 182, 604, 336),
    (427, 360, 447, 432),
    (463, 360, 483, 432),
];

#[inline]
fn mulhi_u32(a: u32, b: u32) -> u32 {
    ((u64::from(a) * u64::from(b)) >> 32) as u32
}

/// Rotor-output scalar derivation at 004b5ce3. The first twelve entries are
/// bit-mirrored product terms; entries twelve and thirteen retain the
/// byte-visible initial constants 0x40000000 and 0x20000000.
pub fn rotor_instrument_scalars(rotor_out: i32) -> [u32; 14] {
    let raw_bits = rotor_out as u32;
    let shifted = raw_bits << 2;
    // SHL by two leaves the original bit 30 in CF. When that bit is clear
    // the oracle uses bitwise-NOT(rotor<<2); when set the base is zero.
    let base = if raw_bits & (1 << 30) == 0 { !shifted } else { 0 };
    let mirror = !mulhi_u32(base, !base);
    let mirror_product_input = !mirror;
    let cubic = !mulhi_u32(mirror_product_input, mirror_product_input);
    let square_hi = mulhi_u32(base, base);
    let three_quarter_complement = !((!square_hi >> 2).wrapping_mul(3));
    let fourth = mulhi_u32(square_hi, square_hi);
    [
        three_quarter_complement,
        cubic,
        base,
        mirror,
        fourth,
        base,
        mirror,
        fourth,
        mirror,
        base,
        cubic,
        three_quarter_complement,
        1 << 30,
        1 << 29,
    ]
}

fn rotor_rect_edges(frame: &mut Frame, clip: Rect, x0: i32, y0: i32, x1: i32, y1: i32, color: u8) {
    // 00452094 is four clipped horizontal/vertical edge passes with
    // inclusive endpoints, not a filled rectangle.
    damage_line(frame, clip, x0, y0, x1, y0, color);
    damage_line(frame, clip, x0, y1, x1, y1, color);
    damage_line(frame, clip, x0, y0, x0, y1, color);
    damage_line(frame, clip, x1, y0, x1, y1, color);
}

/// Rotor/cockpit-state instrument variant at 004b5ce3/004b3460. This is a
/// fixed-green bar-graph engine/rotor card, not a dial: a static 640-unit
/// dark-green vector card plus fourteen bright-green rotor-scaled bar cells.
/// `bright` is standard table entry 004181b8 (33ff33) and `dark` entry
/// 004181b9 (1d921d), both resolved into the mission palette by the caller.
pub fn draw_rotor_instrument_page(
    frame: &mut Frame,
    rect: Rect,
    rotor_out: i32,
    bright: u8,
    dark: u8,
) {
    draw_rotor_instrument_page_impl(frame, rect, rotor_out, bright, dark, false);
}

/// Non-oracle layout variant for cockpit experiments with tall square CRT
/// apertures. The byte-exact page above keeps its width-derived vertical
/// scale; this variant independently fits the 480-unit card height into the
/// aperture so the engine/rotor page uses the lower half of a tall display.
pub(crate) fn draw_rotor_instrument_page_fill_height(
    frame: &mut Frame,
    rect: Rect,
    rotor_out: i32,
    bright: u8,
    dark: u8,
) {
    draw_rotor_instrument_page_impl(frame, rect, rotor_out, bright, dark, true);
}

fn draw_rotor_instrument_page_impl(
    frame: &mut Frame,
    rect: Rect,
    rotor_out: i32,
    bright: u8,
    dark: u8,
    fill_height: bool,
) {
    if rect.w <= 8 || rect.h <= 8 {
        return;
    }
    fill(frame, rect, 0);

    // Oracle viewport adjustment: width loses one eighth and is centered by
    // half of that removed amount; the y origin shifts down by height/16.
    // Height itself is not reduced in the byte stream.
    let width_margin = rect.w >> 3;
    let origin_x = rect.x + (width_margin >> 1);
    let origin_y = rect.y + (rect.h >> 4);
    let design_width = rect.w - width_margin;
    if design_width <= 0 {
        return;
    }
    let scale_x_q16 = ((i64::from(design_width)) << 16) / 640;
    // DAT_004e4258's live presentation successor is the shared vertical-aspect
    // scalar: unity on square-pixel framebuffers and therefore identical
    // to the retail value at native 4:3 modes.
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    let scale_y_q16 = if fill_height {
        let available_height = rect.h - (rect.h >> 4);
        ((i64::from(available_height)) << 16) / 480
    } else {
        ((scale_x_q16 * vertical_aspect) + (1 << 15)) >> 16
    };
    let map_x = |value: i32| origin_x + round16_product(value, scale_x_q16);
    let map_y = |value: i32| origin_y + round16_product(value, scale_y_q16);

    for &(x0, y0, x1, y1) in ROTOR_STATIC_RECTS {
        rotor_rect_edges(
            frame,
            rect,
            map_x(x0),
            map_y(y0),
            map_x(x1),
            map_y(y1),
            dark,
        );
    }
    for &(x0, y0, x1, y1) in ROTOR_STATIC_LINES {
        damage_line(
            frame,
            rect,
            map_x(x0),
            map_y(y0),
            map_x(x1),
            map_y(y1),
            dark,
        );
    }

    let scalars = rotor_instrument_scalars(rotor_out);
    for (index, &(x0, y0, x1, y1)) in ROTOR_DYNAMIC_SEGMENTS.iter().enumerate() {
        // Exact 004b3610 arithmetic: widen x by one quarter of its width at
        // both ends. The vertical bar baseline is the unsigned-high product
        // of the design height and this cell's rotor scalar, biased by that
        // same quarter width; total dynamic height is twice the quarter.
        let x_delta = x1 - x0;
        let quarter = x_delta >> 2;
        let dynamic_x0 = x0 - quarter;
        let dynamic_x1 = x1 + quarter;
        let height = (y1 - y0) as u32;
        let scaled_height = mulhi_u32(height, scalars[index]) as i32;
        let dynamic_y0 = scaled_height + y0 - quarter;
        let dynamic_y1 = dynamic_y0 + quarter * 2;
        rotor_rect_edges(
            frame,
            rect,
            map_x(dynamic_x0),
            map_y(dynamic_y0),
            map_x(dynamic_x1),
            map_y(dynamic_y1),
            bright,
        );
    }
}

type DamageScript = &'static [i32];

// Byte-decoded 004b65e0 vector scripts. Each script is the oracle's flat
// dword stream: a positive x begins a polyline and is followed by y; x=0
// inside a polyline terminates that polyline; x=0 at an element boundary is
// an ellipse whose following dwords are horizontal radius, center x, center
// y; a negative x terminates the script. Coordinates are 640-unit design
// coordinates, not screen pixels.
const DAMAGE_SCRIPT_0: DamageScript = &[
    65, 331, 115, 296, 198, 291, 187, 291, 201, 275, 269, 273, 308, 283, 323, 298, 0, 85, 318, 101,
    345, 193, 322, 0, 384, 322, 510, 326, 588, 248, 623, 248, 588, 308, 629, 350, 606, 376, 584,
    388, 546, 391, 0, 447, 380, 230, 388, 0, 239, 387, 228, 358, 330, 360, 340, 383, 0, 160, 401,
    80, 406, 71, 389, 0, 145, 393, 77, 391, 39, 377, -1,
];
const DAMAGE_SCRIPT_1: DamageScript = &[
    40, 336, 51, 337, 64, 331, 61, 327, 40, 321, 34, 327, 40, 336, 25, 357, 39, 377, 63, 376, 69,
    357, 51, 337, -1,
];
const DAMAGE_SCRIPT_2: DamageScript = &[0, 29, 564, 346, -1];
const DAMAGE_SCRIPT_3: DamageScript = &[
    145, 371, 146, 398, 224, 407, 229, 388, 225, 371, 145, 371, 0, 160, 402, 188, 417, 0, 0, 13,
    200, 421, 174, 402, 190, 413, 0, 452, 370, 447, 384, 545, 402, 545, 387, 521, 372, 490, 375,
    452, 370, 0, 0, 11, 514, 416, 507, 396, 510, 406, 0, 512, 397, 514, 405, -1,
];
const DAMAGE_SCRIPT_4: DamageScript = &[
    61, 386, 65, 399, 77, 401, 0, 62, 389, 7, 379, 7, 384, 63, 394, -1,
];
const DAMAGE_SCRIPT_5: DamageScript = &[
    7, 278, 152, 264, 192, 265, 221, 273, 0, 152, 263, 194, 253, 234, 248, 282, 249, 320, 250, 507,
    234, 0, 320, 251, 280, 262, 257, 272, -1,
];
const DAMAGE_SCRIPT_6: DamageScript = &[
    68, 92, 186, 72, 381, 72, 530, 98, 0, 596, 94, 541, 94, 495, 119, 495, 125, 551, 143, 596, 143,
    0, 628, 46, 597, 46, 597, 182, 628, 182, 628, 46, 0, 530, 138, 381, 164, 186, 164, 68, 144, 0,
    203, 105, 199, 94, 143, 90, 94, 98, 84, 107, 84, 129, 94, 138, 143, 146, 199, 142, 203, 131, 0,
    201, 129, 124, 125, 84, 129, 0, 84, 107, 124, 111, 201, 107, 0, 325, 111, 309, 99, 253, 85,
    233, 85, 220, 90, 193, 115, 193, 121, 220, 146, 233, 151, 253, 151, 309, 137, 325, 125, 325,
    111, 0, 307, 97, 312, 94, 335, 94, 325, 111, 0, 325, 125, 335, 142, 312, 142, 307, 139, 0, 363,
    94, 363, 102, 389, 102, 389, 94, 363, 94, 0, 363, 134, 363, 142, 389, 142, 389, 134, 363, 134,
    0, 501, 115, 421, 115, 421, 121, 494, 121, -1,
];
const DAMAGE_SCRIPT_7: DamageScript = &[
    68, 92, 56, 89, 41, 93, 30, 103, 26, 116, 26, 120, 30, 133, 41, 143, 56, 147, 68, 144, 0, 66,
    116, 61, 112, 44, 116, 44, 120, 61, 124, 66, 120, 66, 116, -1,
];
const DAMAGE_SCRIPT_8: DamageScript = &[
    596, 108, 592, 106, 565, 102, 543, 107, 536, 112, 536, 116, 543, 120, 565, 124, 587, 121, 596,
    116, -1,
];
const DAMAGE_SCRIPT_9: DamageScript = &[
    224, 71, 224, 11, 272, 11, 272, 71, 0, 223, 15, 207, 15, 207, 24, 223, 24, 0, 223, 32, 207, 32,
    207, 41, 223, 41, 0, 224, 165, 224, 225, 272, 225, 272, 165, 0, 223, 195, 207, 195, 207, 204,
    223, 204, 0, 223, 212, 207, 212, 207, 221, 223, 221, -1,
];
const DAMAGE_SCRIPT_A: DamageScript = &[25, 116, 7, 116, 7, 120, 25, 120, -1];
const DAMAGE_SCRIPT_B: DamageScript = &[0, 25, 239, 118, -1];
const DAMAGE_SCRIPT_C: DamageScript = &[
    198, 291, 193, 322, 299, 348, 341, 348, 384, 322, 331, 300, 247, 290, 198, 291, 0, 208, 311,
    230, 323, 319, 331, 356, 326, 331, 319, 229, 304, 208, 311, -1,
];

const DAMAGE_SCRIPTS: [DamageScript; 13] = [
    DAMAGE_SCRIPT_0,
    DAMAGE_SCRIPT_1,
    DAMAGE_SCRIPT_2,
    DAMAGE_SCRIPT_3,
    DAMAGE_SCRIPT_4,
    DAMAGE_SCRIPT_5,
    DAMAGE_SCRIPT_6,
    DAMAGE_SCRIPT_7,
    DAMAGE_SCRIPT_8,
    DAMAGE_SCRIPT_9,
    DAMAGE_SCRIPT_A,
    DAMAGE_SCRIPT_B,
    DAMAGE_SCRIPT_C,
];

fn damage_script_color(
    index: usize,
    health: DamageHealth,
    healthy: u8,
    damaged: u8,
    destroyed: u8,
) -> u8 {
    match index {
        0 | 6 | 9 => subsystem_color(health.hull, false, healthy, damaged, destroyed),
        1 | 7 => subsystem_color(health.avionics, false, healthy, damaged, destroyed),
        2 | 8 => subsystem_color(health.engine, false, healthy, damaged, destroyed),
        3 => subsystem_color(health.gear, false, healthy, damaged, destroyed),
        4 | 10 => subsystem_color(health.armament, false, healthy, damaged, destroyed),
        5 | 11 => subsystem_color(health.stability, true, healthy, damaged, destroyed),
        _ => subsystem_color(health.rotor, false, healthy, damaged, destroyed),
    }
}

fn generated_damage_zone_color(
    zone: usize,
    health: DamageHealth,
    healthy: u8,
    damaged: u8,
    destroyed: u8,
) -> u8 {
    match zone {
        0 => subsystem_color(health.hull, false, healthy, damaged, destroyed),
        1 => subsystem_color(health.engine, false, healthy, damaged, destroyed),
        2 => subsystem_color(health.rotor, false, healthy, damaged, destroyed),
        3 => subsystem_color(health.avionics, false, healthy, damaged, destroyed),
        4 => subsystem_color(health.armament, false, healthy, damaged, destroyed),
        5 => subsystem_color(health.stability, true, healthy, damaged, destroyed),
        _ => subsystem_color(health.gear, false, healthy, damaged, destroyed),
    }
}

#[inline]
fn round16_product(value: i32, scale_q16: i64) -> i32 {
    (((value as i64 * scale_q16) + (1 << 15)) >> 16) as i32
}

#[inline]
fn damage_plot(frame: &mut Frame, clip: Rect, x: i32, y: i32, color: u8) {
    if x >= clip.x && x < clip.x + clip.w && y >= clip.y && y < clip.y + clip.h {
        put(frame, x, y, color);
    }
}

fn damage_line(frame: &mut Frame, clip: Rect, x0: i32, y0: i32, x1: i32, y1: i32, color: u8) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs());
    if steps == 0 {
        damage_plot(frame, clip, x0, y0, color);
        return;
    }
    for step in 0..=steps {
        damage_plot(
            frame,
            clip,
            x0 + dx * step / steps,
            y0 + dy * step / steps,
            color,
        );
    }
}

/// Oracle-style ellipse outline in screen pixels. The horizontal radius is
/// supplied after x scaling; the vertical radius applies DAT_004e4258 here,
/// matching the division of labor in the byte-decoded primitive.
fn damage_ellipse(
    frame: &mut Frame,
    clip: Rect,
    center_x: i32,
    center_y: i32,
    rx: i32,
    aspect: i64,
    color: u8,
) {
    if rx <= 0 {
        return;
    }
    let rx64 = i64::from(rx);
    let ry = (((rx64 * aspect) + (1 << 15)) >> 16).max(1) as i32;
    let ry64 = i64::from(ry);
    for dx in 0..=rx {
        let root = ((rx64 * rx64 - i64::from(dx) * i64::from(dx)) as u128).isqrt() as i64;
        let dy = ((root * ry64) / rx64) as i32;
        for (screen_x, screen_y) in [
            (center_x + dx, center_y + dy),
            (center_x - dx, center_y + dy),
            (center_x + dx, center_y - dy),
            (center_x - dx, center_y - dy),
        ] {
            damage_plot(frame, clip, screen_x, screen_y, color);
        }
    }
    for dy in 0..=ry {
        let root = ((ry64 * ry64 - i64::from(dy) * i64::from(dy)) as u128).isqrt() as i64;
        let dx = ((root * rx64) / ry64) as i32;
        for (screen_x, screen_y) in [
            (center_x + dx, center_y + dy),
            (center_x - dx, center_y + dy),
            (center_x + dx, center_y - dy),
            (center_x - dx, center_y - dy),
        ] {
            damage_plot(frame, clip, screen_x, screen_y, color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_damage_script(
    frame: &mut Frame,
    clip: Rect,
    origin_x: i32,
    origin_y: i32,
    xscale: i64,
    yscale: i64,
    vertical_aspect: i64,
    script: DamageScript,
    color: u8,
) {
    let transform = |x: i32, y: i32| {
        (
            origin_x + round16_product(x, xscale),
            origin_y + round16_product(y, yscale),
        )
    };
    let mut pos = 0usize;
    while pos < script.len() {
        let x = script[pos];
        if x < 0 {
            break;
        }
        if x == 0 {
            if pos + 3 >= script.len() {
                break;
            }
            let radius = script[pos + 1];
            let center_x = script[pos + 2];
            let center_y = script[pos + 3];
            let (screen_x, screen_y) = transform(center_x, center_y);
            damage_ellipse(
                frame,
                clip,
                screen_x,
                screen_y,
                round16_product(radius, xscale),
                vertical_aspect,
                color,
            );
            pos += 4;
            continue;
        }
        if pos + 1 >= script.len() {
            break;
        }
        let (mut prev_x, mut prev_y) = transform(x, script[pos + 1]);
        pos += 2;
        while pos + 1 < script.len() && script[pos] > 0 {
            let (next_x, next_y) = transform(script[pos], script[pos + 1]);
            damage_line(frame, clip, prev_x, prev_y, next_x, next_y, color);
            prev_x = next_x;
            prev_y = next_y;
            pos += 2;
        }
        if pos < script.len() && script[pos] == 0 {
            pos += 1;
        }
    }
}

/// Color-coded helicopter-systems damage diagram, oracle 004b5c1a/004b65e0.
/// Geometry is the byte-decoded 13-script vector table in a 640-unit design
/// space: indices 0..8 are the upper top-view and lower side-view fuselage
/// regions, 9 is the EFAMS-only external-fit overlay, a/b/c are armament,
/// stability rotor disk/blades, and main-rotor mast respectively. Hull is
/// compared as raw hitpoints; there is no normalization and there are no
/// proportional health bars. The original slot rectangle remains the clip
/// rectangle while the oracle origin/width inset transform is applied.
pub fn draw_damage_page(
    frame: &mut Frame,
    rect: Rect,
    health: DamageHealth,
    efams: bool,
    healthy: u8,
    damaged: u8,
    destroyed: u8,
) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    // 004b5c1a fills the original slot viewport with color zero, then insets
    // only the rendering origin/extent. The clipping rectangle itself does
    // not move.
    fill(frame, rect, 0);
    let origin_x = rect.x + ((rect.w >> 3) >> 1);
    let width = rect.w - (rect.w >> 3);
    let origin_y = rect.y + (rect.h >> 4);
    if width <= 0 {
        return;
    }
    let xscale = ((width as i64) << 16) / 640;
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    let yscale = ((xscale * vertical_aspect) + (1 << 15)) >> 16;
    for (index, script) in DAMAGE_SCRIPTS.iter().enumerate() {
        if index == 9 && !efams {
            continue;
        }
        let color = damage_script_color(index, health, healthy, damaged, destroyed);
        draw_damage_script(
            frame,
            rect,
            origin_x,
            origin_y,
            xscale,
            yscale,
            vertical_aspect,
            script,
            color,
        );
    }
}

/// Draw a generated non-Comanche systems diagram through the same viewport
/// inset, design-space scaling, clip rectangle, and raw health thresholds as
/// the oracle Comanche page. The oracle vector scripts remain authoritative
/// for PLAYER.AI; this path exists only for host-added alternate airframes.
pub fn draw_aircraft_damage_page(
    frame: &mut Frame,
    rect: Rect,
    health: DamageHealth,
    diagram: &AircraftDamageDiagram,
    healthy: u8,
    damaged: u8,
    destroyed: u8,
) {
    if rect.w <= 0 || rect.h <= 0 || diagram.width <= 0 || diagram.height <= 0 {
        return;
    }
    fill(frame, rect, 0);
    let origin_x = rect.x + ((rect.w >> 3) >> 1);
    let width = rect.w - (rect.w >> 3);
    let origin_y = rect.y + (rect.h >> 4);
    if width <= 0 {
        return;
    }
    // Generated geometry normally uses the oracle's 640-unit design width;
    // keeping the width data-driven also makes small synthetic diagrams
    // testable without changing the oracle transform shape.
    let xscale = ((width as i64) << 16) / i64::from(diagram.width);
    let vertical_aspect = i64::from(cg_render::camera::aspect_y(
        frame.width as i64,
        frame.height as i64,
    ));
    let yscale = ((xscale * vertical_aspect) + (1 << 15)) >> 16;
    let x_repeat = (((xscale + 0xffff) >> 16).max(1)) as i32;
    let y_repeat = (((yscale + 0xffff) >> 16).max(1)) as i32;
    for (zone_index, points) in diagram.zone_points.iter().enumerate() {
        let color = generated_damage_zone_color(zone_index, health, healthy, damaged, destroyed);
        for &(design_x, design_y) in points {
            let screen_x = origin_x + round16_product(design_x, xscale);
            let screen_y = origin_y + round16_product(design_y, yscale);
            for dy in 0..y_repeat {
                for dx in 0..x_repeat {
                    damage_plot(frame, rect, screen_x + dx, screen_y + dy, color);
                }
            }
        }
    }
}

/// Copy a rendered page frame into a destination rectangle using nearest
/// sampling. This is intentionally separate from the sensor remap path: TADS
/// is a true scene render and must not be passed through the sensor lookup.
pub fn blit_nearest(frame: &mut Frame, source: &Frame, rect: Rect) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    for y in 0..rect.h {
        let source_y = (y as usize * source.height) / rect.h as usize;
        let dest_y = rect.y + y;
        if dest_y < 0 || dest_y >= frame.height as i32 {
            continue;
        }
        for x in 0..rect.w {
            let source_x = (x as usize * source.width) / rect.w as usize;
            let dest_x = rect.x + x;
            if dest_x < 0 || dest_x >= frame.width as i32 {
                continue;
            }
            frame.pixels[dest_y as usize * frame.width + dest_x as usize] =
                source.pixels[source_y * source.width + source_x];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_render::Terrain;

    #[test]
    fn cockpit_viewport_scaler_matches_byte_result_pairs() {
        let rects_640 = cockpit_viewport_rects(640, 480);
        assert_eq!(
            rects_640.forward_world,
            Rect {
                x: 0,
                y: 0,
                w: 640,
                h: 379
            }
        );
        assert_eq!(
            rects_640.right_panel,
            Rect {
                x: 340,
                y: 346,
                w: 152,
                h: 113
            }
        );
        assert_eq!(
            rects_640.left_panel,
            Rect {
                x: 152,
                y: 347,
                w: 148,
                h: 112
            }
        );
        assert_eq!(
            rects_640.closeup,
            Rect {
                x: 84,
                y: 66,
                w: 472,
                h: 350
            }
        );
        assert_eq!(
            rects_640.left_cockpit_aperture,
            Rect {
                x: 0,
                y: 0,
                w: 641,
                h: 460
            }
        );
        assert_eq!(
            rects_640.right_cockpit_aperture,
            Rect {
                x: 0,
                y: 0,
                w: 641,
                h: 449
            }
        );

        let rects_320 = cockpit_viewport_rects(320, 200);
        assert_eq!(
            rects_320.right_panel,
            Rect {
                x: 168,
                y: 144,
                w: 76,
                h: 48
            }
        );
        assert_eq!(
            rects_320.left_panel,
            Rect {
                x: 76,
                y: 144,
                w: 76,
                h: 47
            }
        );
        assert_eq!(
            rects_320.closeup,
            Rect {
                x: 42,
                y: 27,
                w: 236,
                h: 147
            }
        );
    }

    #[test]
    fn forward_panel_slide_matches_oracle_screen_height_ranges() {
        assert_eq!(
            forward_panel_slide(0, 480),
            -7,
            "neutral pitch includes the +22 degree bias"
        );
        // Large signed pitches exercise the two clamp endpoints.
        assert_eq!(forward_panel_slide(-0x4000_0000, 480), 0);
        assert_eq!(forward_panel_slide(0x4000_0000, 480), -15);
        assert_eq!(forward_panel_slide(0x4000_0000, 200), -6);
    }

    #[test]
    fn exactly_two_oracle_pages_and_required_physical_assignment() {
        assert_eq!(Page::MovingMap as u8, 0);
        assert_eq!(Page::SensorTads as u8, 1);
        let state = PageState::default();
        assert_eq!(state.left, Page::SensorTads);
        assert_eq!(state.right, Page::MovingMap);
        assert_eq!(state.closeup_left(), Page::SensorTads);
        assert_eq!(state.closeup_right(), Page::MovingMap);
    }

    #[test]
    fn page_one_internal_selector_is_target_damage_then_sensor() {
        let healthy = DamageHealth {
            hull: 500,
            engine: 10,
            rotor: 10,
            avionics: 10,
            armament: 10,
            stability: 10,
            gear: 10,
        };
        assert_eq!(
            select_sensor_tads(true, true, healthy),
            SensorTadsSelection::Tads
        );
        assert_eq!(
            select_sensor_tads(false, true, healthy),
            SensorTadsSelection::RotorInstrument
        );
        assert_eq!(
            select_sensor_tads(false, false, healthy),
            SensorTadsSelection::Sensor
        );
        let rotor_hit = DamageHealth {
            rotor: 5,
            ..healthy
        };
        assert_eq!(
            select_sensor_tads(false, false, rotor_hit),
            SensorTadsSelection::DamageStatus
        );
        let stability_hit = DamageHealth {
            stability: 8,
            ..healthy
        };
        assert_eq!(
            select_sensor_tads(false, false, stability_hit),
            SensorTadsSelection::DamageStatus
        );
    }

    #[test]
    fn damage_colors_use_oracle_stability_exception() {
        assert_eq!(subsystem_color(6, false, 1, 2, 3), 1);
        assert_eq!(subsystem_color(5, false, 1, 2, 3), 2);
        assert_eq!(subsystem_color(0, false, 1, 2, 3), 3);
        assert_eq!(subsystem_color(9, true, 1, 2, 3), 1);
        assert_eq!(subsystem_color(8, true, 1, 2, 3), 2);
        assert_eq!(subsystem_color(4, true, 1, 2, 3), 3);
    }

    fn stock_damage_frame() -> Frame {
        Frame::new(640, 480)
    }

    fn stock_damage_rect() -> Rect {
        Rect {
            x: 152,
            y: 347,
            w: 148,
            h: 112,
        }
    }

    fn damage_health(hull: i32) -> DamageHealth {
        DamageHealth {
            hull,
            engine: 10,
            rotor: 10,
            avionics: 10,
            armament: 10,
            stability: 10,
            gear: 10,
        }
    }

    #[test]
    fn damage_page_thresholds_raw_hull_without_normalization() {
        // Hull hitpoints are not rescaled to the 0..10 subsystem counter: at
        // the documented player maximum of 20, raw hull 6 is already healthy
        // green just like hull 20. Dropping to raw 5 recolors hull-owned
        // strokes amber, and raw 0 recolors them red.
        let render = |hull| {
            let mut frame = stock_damage_frame();
            draw_damage_page(
                &mut frame,
                stock_damage_rect(),
                damage_health(hull),
                false,
                11,
                22,
                33,
            );
            frame.pixels
        };
        let full = render(20);
        assert_eq!(
            render(6),
            full,
            "raw hull 6 remains healthy without normalization"
        );
        let amber = render(5);
        assert_ne!(
            amber, full,
            "raw hull 5 crosses the ordinary damaged threshold"
        );
        assert!(
            amber.iter().any(|&pixel| pixel == 22),
            "hull-owned strokes use the amber pen"
        );
        let destroyed = render(0);
        assert!(
            destroyed.iter().any(|&pixel| pixel == 33),
            "hull-owned strokes use the destroyed pen"
        );
    }

    #[test]
    fn damage_page_long_blades_belong_to_stability_not_main_rotor() {
        let mut health = damage_health(20);
        health.rotor = 0;
        health.stability = 10;
        let mut frame = stock_damage_frame();
        draw_damage_page(&mut frame, stock_damage_rect(), health, false, 11, 22, 33);
        assert_eq!(
            frame.pixels[410 * 640 + 165],
            11,
            "long blade remains stability-healthy with failed main rotor"
        );
        assert_eq!(
            frame.pixels[420 * 640 + 222],
            33,
            "compact mast/transmission script carries main-rotor failure"
        );

        health.stability = 4;
        let mut frame = stock_damage_frame();
        draw_damage_page(&mut frame, stock_damage_rect(), health, false, 11, 22, 33);
        assert_eq!(
            frame.pixels[410 * 640 + 165],
            33,
            "long blade is red only when stability itself is destroyed"
        );
    }

    #[test]
    fn damage_page_efams_overlay_is_conditional() {
        let health = damage_health(20);
        let mut frame = stock_damage_frame();
        draw_damage_page(&mut frame, stock_damage_rect(), health, false, 11, 22, 33);
        assert_eq!(
            frame.pixels[356 * 640 + 207],
            0,
            "EFAMS script absent without mission flag"
        );
        let mut frame = stock_damage_frame();
        draw_damage_page(&mut frame, stock_damage_rect(), health, true, 11, 22, 33);
        assert_eq!(
            frame.pixels[356 * 640 + 207],
            11,
            "EFAMS script uses hull color when present"
        );
    }

    #[test]
    fn generated_damage_page_colors_points_by_their_own_subsystem() {
        let mut diagram = AircraftDamageDiagram::new(640, 480);
        diagram.add_point(2, 320, 100);
        diagram.add_point(6, 320, 300);
        let mut health = damage_health(20);
        health.engine = 0;
        health.stability = 10;
        let mut frame = stock_damage_frame();
        draw_aircraft_damage_page(
            &mut frame,
            stock_damage_rect(),
            health,
            &diagram,
            11,
            22,
            33,
        );
        assert_eq!(
            frame.pixels.iter().filter(|&&pixel| pixel == 33).count(),
            1,
            "the engine-owned point uses the destroyed pen"
        );
        assert_eq!(
            frame.pixels.iter().filter(|&&pixel| pixel == 11).count(),
            1,
            "the stability-owned point remains healthy"
        );

        health.engine = 10;
        health.stability = 4;
        let mut frame = stock_damage_frame();
        draw_aircraft_damage_page(
            &mut frame,
            stock_damage_rect(),
            health,
            &diagram,
            11,
            22,
            33,
        );
        assert_eq!(
            frame.pixels.iter().filter(|&&pixel| pixel == 33).count(),
            1,
            "the stability-owned point uses its oracle destroyed threshold"
        );
        assert_eq!(
            frame.pixels.iter().filter(|&&pixel| pixel == 11).count(),
            1,
            "the engine-owned point remains healthy"
        );
    }

    #[test]
    fn rotor_instrument_countdown_follows_rotor_rail_threshold_not_damage() {
        assert_eq!(rotor_instrument_countdown(0, 0, 0), 0x78);
        assert_eq!(rotor_instrument_countdown(20, 0x3fff_c000, 0), 0x78);
        assert_eq!(rotor_instrument_countdown(20, 0x3fff_c001, 0), 19);
        assert_eq!(rotor_instrument_countdown(0, 0x4000_0000, 0), 0);
    }

    #[test]
    fn oracle_map_yaw_zero_maps_screen_down_to_world_positive_longitudinal() {
        let (dx, dz) = heading_up_world_delta(0, 10, 0, 1 << 19);
        assert_eq!(dx, 0);
        assert_eq!(dz, 20 << 19);
        let (dx, dz) = heading_up_world_delta(10, 0, 0, 1 << 19);
        assert_eq!(dx, 20 << 19);
        assert_eq!(dz, 0);
    }

    #[test]
    fn oracle_map_quarter_turn_rotates_screen_down_to_world_x() {
        // yaw=quarter circle: positive longitudinal/aft is +x in the oracle
        // ground-plane convention.
        let (dx, dz) = heading_up_world_delta(0, 10, 0x4000_0000, 1 << 19);
        assert!((dx - (20 << 19)).abs() < 32, "dx={dx:x}");
        assert!(dz.abs() < 32, "dz={dz:x}");
    }

    #[test]
    fn screen_delta_inverts_world_delta_cardinal_case() {
        // The oracle object projection contains an additional high-half
        // fixed-point multiplication, so the intuitive 20-pixel horizontal
        // case truncates to 9 pixels at exact cardinal trig after both
        // coefficient products. Vertical displacement then receives the
        // stock DAT_004e4258 aspect multiply (54613/65536), truncating to 7.
        // The aspect is pinned explicitly here; production callers derive it
        // from the frame resolution via cg_render::camera::aspect_y.
        let (screen_x, screen_y) = heading_up_screen_delta(0, 20 << 19, 0, 1 << 19, MAP_VERTICAL_ASPECT_Q16);
        assert_eq!((screen_x, screen_y), (0, 7));
        let (screen_x, screen_y) = heading_up_screen_delta(20 << 19, 0, 0, 1 << 19, MAP_VERTICAL_ASPECT_Q16);
        assert_eq!((screen_x, screen_y), (9, 0));
    }

    #[test]
    fn screen_delta_uses_wrapping_object_position_difference() {
        // The signed-dword torus delta between these positions is +512 object
        // units even though the host i64 subtraction is a huge negative value.
        // At units-per-pixel 512 that is a half object-projection pixel and
        // truncates to zero in the oracle's high-half multiplication chain.
        let own_x = i32::MAX as i64 - 255;
        let object_x = -own_x;
        let (screen_x, screen_y) =
            heading_up_screen_delta(object_x - own_x, 0, 0, 512, MAP_VERTICAL_ASPECT_Q16);
        assert_eq!((screen_x, screen_y), (0, 0));
        let (screen_x, screen_y) =
            heading_up_screen_delta((object_x - own_x) * 4, 0, 0, 512, MAP_VERTICAL_ASPECT_Q16);
        assert_eq!((screen_x, screen_y), (1, 0));
    }

    #[test]
    fn zoom_state_matches_oracle_exponential_limits() {
        assert_eq!(MAP_ZOOM_INITIAL, 0x063f_fe70);
        assert_eq!(map_zoom_out(64 << 19), (64 << 19) + ((64 << 19) >> 6));
        let mut z = MAP_ZOOM_INITIAL;
        for _ in 0..256 {
            z = map_zoom_in(z);
        }
        assert!(z >= MAP_ZOOM_MIN);
        let mut z = MAP_ZOOM_INITIAL;
        for _ in 0..256 {
            z = map_zoom_out(z);
        }
        assert_eq!(z, MAP_ZOOM_MAX);
    }

    #[test]
    fn mip_level_matches_oracle_bsr_selector_and_caps() {
        assert_eq!(map_mip_level(0x7fff, 10), 0, "below the affine mip path");
        assert_eq!(map_mip_level((1 << 18) - 1, 10), 0);
        assert_eq!(
            map_mip_level(1 << 18, 10),
            1,
            "half cell per pixel selects mip 1"
        );
        assert_eq!(map_mip_level(1 << 19, 10), 1);
        assert_eq!(map_mip_level(3 << 18, 10), 2);
        assert_eq!(map_mip_level(8 << 19, 10), 4);
        assert_eq!(map_mip_level(4096 << 19, 3), 2);
    }

    #[test]
    fn moving_map_uses_oracle_positive_longitudinal_down_screen_orientation() {
        // 8x8 terrain: color equals x + z*8. At yaw 0 the byte-decoded affine
        // row step is +z down-screen, so rows below ownship sample positive
        // longitudinal/aft terrain.
        let heights = vec![0u8; 64];
        let colors: Vec<u8> = (0..64).map(|index| index as u8).collect();
        let terrain = Terrain::new(8, &heights, &colors);
        let mut frame = Frame::new(8, 8);
        let rect = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 8,
        };
        draw_moving_map_oracle(
            &mut frame,
            &terrain,
            rect,
            (4 << 19) + (1 << 18),
            (3 << 19) + (1 << 18),
            0,
            0,
            0x1ffff,
            2,
            0x1_0000,
            [0; 4],
        );
        let center = frame.pixels[4 * 8 + 4];
        let top = frame.pixels[4];
        let bottom = frame.pixels[7 * 8 + 4];
        assert_eq!(center, 4 + 24);
        assert_eq!(top, 4 + 8);
        assert_eq!(bottom, 4 + 32);
    }

    #[test]
    fn sensor_remap_uses_pure_green_weighted_oracle_match() {
        let mut palette = [[255u8, 0, 255]; 256];
        palette[0] = [0, 0, 0];
        palette[1] = [0, 0, 0]; // index zero is excluded, so this duplicate is the black result
        palette[2] = [0, 128, 0];
        palette[3] = [0, 255, 0];
        palette[9] = [255, 255, 255];
        let table = build_sensor_remap(&palette);
        assert_eq!(
            table[0], 1,
            "black remaps to the duplicate black candidate, not excluded index zero"
        );
        assert_eq!(
            table[9], 3,
            "saturated luminance resolves to pure bright green, not white/gray"
        );
    }

    #[test]
    fn sensor_copy_is_centered_fixed_point_top_five_eighths_copy() {
        let source: Vec<u8> = (0..16).collect();
        let mut remap = [0u8; 256];
        for (index, entry) in remap.iter_mut().enumerate() {
            *entry = index as u8;
        }
        remap[2] = 42;
        let mut frame = Frame::new(2, 2);
        draw_sensor_copy(
            &mut frame,
            &source,
            4,
            4,
            Rect {
                x: 0,
                y: 0,
                w: 2,
                h: 2,
            },
            &remap,
        );
        // The sampled vertical extent is 4 - floor(3*4/8) = 3 rows. The
        // oracle's centered fractional stepping samples columns 0/2 and rows
        // 0/1 in this tiny synthetic case; the quotient left in the low dword
        // of the second divide is part of the byte-exact fraction.
        assert_eq!(frame.pixels, vec![0, 42, 4, 6]);
    }

    #[test]
    fn tads_camera_adds_oracle_rotated_pullback_vector() {
        // Target at origin, player north (+z), flat geometry. The oracle
        // rotation helper returns z=+3r for this input and the page adds it
        // directly to the camera z global.
        let cam = tads_camera(0, 0, 0, 0, 10 << 19, 0, 100 << 19, 0);
        assert_eq!(cam.pullback, 30 << 19);
        assert!(cam.z > 0);
        assert_eq!(cam.x, 0);
        assert_eq!(cam.yaw, 0);
    }

    #[test]
    fn oracle_los_samples_interior_adaptive_ridge_points() {
        let size = 32usize;
        let mut heights = vec![1u8; size * size];
        heights[size + 10] = 255; // row z=1, column x=10
        let colors = vec![0u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let z = 1i64 << 19;
        let low = terrain.probe_world(0, z as i32).direct_height as i64;
        let high = terrain.probe_world(10 << 19, z as i32).direct_height as i64;
        assert!(!oracle_line_of_sight_clear(
            &terrain,
            0,
            low + 10,
            z,
            20 << 19,
            low + 10,
            z,
        ));
        assert!(oracle_line_of_sight_clear(
            &terrain,
            0,
            high + 10,
            z,
            20 << 19,
            high + 10,
            z,
        ));
    }

    #[test]
    fn oracle_angle_helper_matches_cardinals_distance_and_table_vectors() {
        let north = oracle_angle_distance(100, 0);
        assert_eq!(north.angle, 0);
        assert_eq!(north.distance, 100);
        let east = oracle_angle_distance(0, 100);
        assert_eq!(east.angle, 0x3fff_ffff);
        assert_eq!(east.distance, 100);
        let west = oracle_angle_distance(0, -100);
        assert_eq!(west.angle, 0xc000_0000);
        // Ratio-table byte vectors extracted at indexes 1, 512, and 1024.
        assert_eq!(oracle_atan_table_entry(1), 0x000a_2f97);
        assert_eq!(oracle_atan_table_entry(512), 0x12e4_04fc);
        assert_eq!(oracle_atan_table_entry(1024), 0x1fff_ffc8);
        let northeast = oracle_angle_distance(100, 100);
        assert_eq!(northeast.angle, 0x1fff_ffc8);
    }

    #[test]
    fn tads_caption_uses_fixed_class_strings_and_oracle_range_scale() {
        assert_eq!(tads_class_string(0), "XXX");
        assert_eq!(tads_class_string(1), "TRK");
        assert_eq!(tads_class_string(2), "WNG");
        assert_eq!(tads_class_string(3), "AIR");
        assert_eq!(tads_class_string(4), "GUN");
        assert_eq!(tads_class_string(5), "MSL");
        assert_eq!(tads_class_string(6), "PAD");
        assert_eq!(format_tads_caption(0, 699), "XXX - 0699 ft");
        assert_eq!(tads_range_units(0x15555), 2);
    }

    #[test]
    fn tads_camera_positive_pitch_pullback_lowers_camera() {
        // Target center far enough above the player to clear the oracle
        // ratio table's truncation floor. The byte-exact pitch rotation gives
        // altitude displacement `-3r·sin(pitch)`.
        let radius = 10 << 19;
        let cam = tads_camera(0, 0, 0, 100_000, radius, 0, 10 << 19, 0);
        assert!(
            cam.pitch > 0,
            "target center above player gives positive helper pitch"
        );
        assert!(
            cam.alt < 100_000,
            "positive pitch lowers pullback endpoint: {}",
            cam.alt
        );
    }

    #[test]
    fn tads_camera_anchors_at_type_vertical_center_before_pullback() {
        // Flat target/player geometry has zero pitch, so pullback is purely
        // horizontal and the final camera height exposes the anchor directly.
        // 0xd74ecf is the byte-derived guard/oil tower type+0x94 midpoint.
        let cam = tads_camera(0, 0, 0, 0xd74ecf, 10 << 19, 0, 100 << 19, 0xd74ecf);
        assert_eq!(cam.alt, 0xd74ecf);
        assert_eq!(cam.pitch, 0);
    }

    #[test]
    fn moving_map_memory_ticks_use_font_square_and_two_pixel_vertical_corners() {
        assert_eq!(
            map_font_metric_square(None, 60, 50),
            (57, 46, 63, 52),
            "HUD8 fallback square"
        );
        assert!(
            map_marker_components_in_range(100, 100, 100),
            "memory cull is independent x/z pseudoabs, not octagonal"
        );
        assert!(!map_marker_components_in_range(101, 100, 100));

        let mut frame = Frame::new(120, 100);
        let rect = Rect {
            x: 10,
            y: 10,
            w: 100,
            h: 80,
        };
        let memory_positions = [Some((0, 0)), None, None, None, None, None];
        draw_map_memory_markers(
            &mut frame,
            rect,
            0,
            0,
            0,
            0x1000,
            1_000_000,
            &memory_positions,
            None,
            21,
        );
        for x in [57, 58, 63, 64] {
            for y in [46, 47, 51, 52] {
                assert_eq!(
                    frame.pixels[y * 120 + x],
                    21,
                    "two-pixel-wide corner tick at {x},{y}"
                );
            }
        }
        assert_eq!(
            frame.pixels[49 * 120 + 57],
            0,
            "ticks are only two rows at each end"
        );
        assert_eq!(
            frame.pixels[46 * 120 + 60],
            0,
            "no horizontal edge through the marker center"
        );
    }

    #[test]
    fn moving_map_active_lock_bracket_is_corner_segments_not_full_rectangle() {
        let mut frame = Frame::new(120, 100);
        let rect = Rect {
            x: 10,
            y: 10,
            w: 100,
            h: 80,
        };
        draw_map_active_target_bracket(
            &mut frame,
            rect,
            0,
            0,
            0,
            0x1000,
            1_000_000,
            Some((0, 0)),
            None,
            22,
        );
        // HUD8 fallback square x=57..=63,y=46..=52; 7x7 quarter arms are one
        // pixel long after the inclusive endpoint shift in the oracle helper.
        for (x, y) in [
            (57, 46),
            (58, 46),
            (62, 46),
            (63, 46),
            (57, 47),
            (63, 47),
            (57, 51),
            (63, 51),
            (57, 52),
            (58, 52),
            (62, 52),
            (63, 52),
        ] {
            assert_eq!(
                frame.pixels[y * 120 + x],
                22,
                "corner-bracket arm at {x},{y}"
            );
        }
        for (x, y) in [(60, 46), (60, 52), (57, 49), (63, 49)] {
            assert_eq!(
                frame.pixels[y * 120 + x],
                0,
                "middle of each edge remains open at {x},{y}"
            );
        }
    }

    fn map_object(mission_tracked: bool) -> MapObject {
        MapObject {
            slot: 20,
            x: 0,
            z: 0,
            vx: 0,
            vz: 0,
            flags: 0x20,
            target: false,
            object_class: 0,
            mission_or_player: false,
            is_self: false,
            mission_tracked,
        }
    }

    fn map_object_pens() -> MapObjectPens {
        MapObjectPens {
            normal: 11,
            scan_valid: 12,
            scan_hostile: 13,
            mission_or_player: 14,
            self_pen: 15,
            velocity: 16,
            objective_backing: 31,
            threat: 17,
        }
    }

    #[test]
    fn moving_map_objective_marker_is_filled_font_square_behind_glyph() {
        let mut frame = Frame::new(120, 100);
        let rect = Rect {
            x: 10,
            y: 10,
            w: 100,
            h: 80,
        };
        let objects = [map_object(true)];
        draw_map_objects(
            &mut frame,
            rect,
            0,
            0,
            0,
            0x1000,
            1_000_000,
            &objects,
            None,
            map_object_pens(),
            false,
            None,
        );
        for y in 46..=52 {
            for x in 57..=63 {
                let expected = if x == 60 && y == 50 { 12 } else { 31 };
                assert_eq!(
                    frame.pixels[y * 120 + x],
                    expected,
                    "objective backing/glyph at {x},{y}"
                );
            }
        }
        assert_eq!(
            frame.pixels[45 * 120 + 60],
            0,
            "no stroke above the filled square"
        );
        assert_eq!(
            frame.pixels[53 * 120 + 60],
            0,
            "no stroke below the filled square"
        );
    }

    #[test]
    fn moving_map_untracked_object_has_no_objective_backing() {
        let mut frame = Frame::new(120, 100);
        let rect = Rect {
            x: 10,
            y: 10,
            w: 100,
            h: 80,
        };
        let objects = [map_object(false)];
        draw_map_objects(
            &mut frame,
            rect,
            0,
            0,
            0,
            0x1000,
            1_000_000,
            &objects,
            None,
            map_object_pens(),
            false,
            None,
        );
        assert_eq!(
            frame.pixels[50 * 120 + 60],
            12,
            "glyph center remains visible"
        );
        assert_eq!(frame.pixels[46 * 120 + 57], 0, "no filled backing corner");
        assert_eq!(frame.pixels[50 * 120 + 57], 0, "no filled backing edge");
    }

    #[test]
    fn moving_map_terrain_probe_can_hide_object() {
        let mut frame = Frame::new(120, 100);
        let rect = Rect {
            x: 10,
            y: 10,
            w: 100,
            h: 80,
        };
        let objects = [map_object(true)];
        let hidden = |_: &MapObject| false;
        draw_map_objects(
            &mut frame,
            rect,
            0,
            0,
            0,
            0x1000,
            1_000_000,
            &objects,
            None,
            map_object_pens(),
            true,
            Some(&hidden),
        );
        assert!(
            frame.pixels.iter().all(|&pixel| pixel == 0),
            "terrain-masked object is fully suppressed"
        );
    }

    #[test]
    fn moving_map_object_cull_uses_oracle_pseudoabs_boundary() {
        assert!(map_cull_components_in_range(100, 0, 100));
        assert!(!map_cull_components_in_range(101, 0, 100));
        assert!(
            map_cull_components_in_range(-101, 0, 100),
            "negative pseudoabs is abs(v)-1"
        );
        assert!(!map_cull_components_in_range(-102, 0, 100));
    }
}
