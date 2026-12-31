//! Oracle-derived procedural HUD symbology.
//!
//! The original cockpit HUD is not a bitmap icon sheet: it is vector drawing
//! plus FNT1 bitmap text. Positions below follow the decoded instrument
//! routines where their register arithmetic is known; unresolved oracle
//! projection coefficients are represented as resolution-scaled geometry and
//! are marked in comments. The byte-exact geometry reference is
//! `docs/specs/hud-geometry-spec.md`; section numbers below refer to it.

use cg_asset::{parse_fnt, AssetSource, FntFont};
use cg_core::Object;
use cg_render::draw2d::{
    clip_line, draw_ellipse_oracle_aspect_indexed, draw_ellipse_oracle_indexed, draw_hline_indexed,
    draw_line_dotted_indexed, draw_line_indexed, draw_rect_corner_brackets_indexed, draw_rect_outline_dotted_indexed,
    draw_rect_outline_indexed, draw_vline_indexed, draw_vline_thick_indexed, plot_indexed,
};
use cg_render::text::{draw_text, draw_text_baseline, measure_text};
use cg_render::Frame;

mod attitude;
mod compass;
mod engine;
mod radar;
mod systems;
mod targeting;
mod weapons;
#[cfg(test)]
mod tests;

use attitude::draw_pitch_ladder;
use compass::{draw_compass, draw_standalone_waypoint_arrows, draw_waypoint_stake};
use engine::{draw_groundspeed, draw_torque_gauge, draw_velocity_vector, draw_vertical_scale};
use systems::{draw_mission_status_line, draw_small_text_gauge};
use targeting::draw_target_symbol;
use weapons::{draw_projected_boresight_reference, draw_weapon_sight};

pub use radar::{
    draw_oracle_dda_line_indexed, draw_radar_scope, radar_coarse_in_range,
    radar_object_eligible, radar_project_delta, radar_transform,
};
#[cfg(test)]
pub use radar::radar_blip_colors;
pub use systems::{
    draw_mission_message, draw_rocket_burst_status, draw_targets_remaining_status,
    octant_speed_magnitude, StatusLineInput,
};
pub use weapons::{
    cannon_in_envelope, draw_weapon_status_block, hellfires_in_envelope, rockets_in_envelope,
    stingers_in_envelope, TeamLinkState, WeaponStatusInput,
};

/// Oracle standard-colour table (hud-geometry-spec §6.1): eighteen RGB
/// triples resolved through the active mission palette at runtime. Indices
/// into this table are the oracle's `DAT_004181b4..004181c5` slots.
pub const STANDARD_COLOR_RGB: [[u8; 3]; 18] = [
    [255, 255, 255], // 0  white - mode-0 primary
    [161, 161, 161], // 1  light gray - mode-0 secondary
    [255, 103, 103], // 2  salmon/red - radar/emphasis
    [146, 49, 49], // 3  dark red - radar/emphasis
    [51, 255, 51], // 4  green - mode-1 primary
    [29, 146, 29], // 5  dark green - mode-1 secondary
    [51, 203, 255], // 6  cyan
    [29, 117, 146], // 7  dark cyan - forced dim/inactive flash
    [250, 240, 63], // 8  yellow/amber - mode-2 primary
    [230, 215, 20], // 9  dark yellow/olive - mode-2 secondary
    [255, 151, 79], // 10 orange
    [146, 86, 45], // 11 brown/dark orange
    [223, 223, 223], // 12 gray
    [193, 193, 193], // 13 gray
    [161, 161, 161], // 14 gray
    [125, 125, 125], // 15 gray
    [84, 84, 84], // 16 dark gray - TD-box one-pixel inset pass
    [0, 0, 0], // 17 black - waypoint/off-scale arrow shadow
];

/// H-key (scan code 0x23) colour-mode cycle state, hud-geometry-spec §6.2.
/// The byte-proven default mode 0 is white/light-gray; green is mode 1 and
/// amber is mode 2. Mode 3 is a distinct state whose oracle primary/secondary
/// bytes are zero-initialized; it is not a mode-0 white/light-gray alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudColorMode {
    pub mode: u8,
}

impl Default for HudColorMode {
    fn default() -> Self {
        HudColorMode { mode: 0 }
    }
}

impl HudColorMode {
    /// Scan-code-0x23 semantics: increment, wrapping only when the new value
    /// is greater than 3.
    pub fn cycle(&mut self) {
        self.mode += 1;
        if self.mode > 3 {
            self.mode = 0;
        }
    }

    /// Standard-colour-table indices for (primary, secondary) in modes 0–2.
    /// Mode 3 is deliberately excluded: its oracle bytes are raw zero entries,
    /// not entries in this RGB table.
    pub fn table_indices(self) -> Option<(usize, usize)> {
        match self.mode {
            0 => Some((0, 1)), // white / light gray
            1 => Some((4, 5)), // green / dark green
            2 => Some((8, 9)), // amber / dark amber
            _ => None,
        }
    }

    /// RGB triples for (primary, secondary) in modes 0–2, for resolution
    /// through the active mission palette. Mode 3 returns black solely as a
    /// palette lookup approximation; callers that can write raw palette
    /// indices should use oracle byte zero instead.
    pub fn rgb(self) -> ([u8; 3], [u8; 3]) {
        match self.table_indices() {
            Some((primary_index, secondary_index)) => (
                STANDARD_COLOR_RGB[primary_index],
                STANDARD_COLOR_RGB[secondary_index],
            ),
            None => ([0, 0, 0], [0, 0, 0]),
        }
    }
}

/// Palette-indexed HUD pen colours. `primary`/`secondary` are the cyclic
/// H-mode pair - byte-proven default mode 0 is white `ff ff ff` primary with
/// light-gray `a1 a1 a1` secondary, NOT the green mode-1 pair. `warning` is
/// the salmon/red emphasis colour used by flash paths, `warning_dim` the dark
/// red inactive emphasis colour, and `inset` the dark gray `54 54 54` of the
/// TD-box one-pixel inner pass.
#[derive(Debug, Clone, Copy)]
pub struct HudColors {
    /// Cyclic primary line/text colour (default mode: white).
    pub primary: u8,
    /// Cyclic secondary/dim colour (default mode: light gray).
    pub secondary: u8,
    /// Emphasis flash: standard RGB 0xff6767.
    pub warning: u8,
    /// Inactive emphasis: standard RGB 0x923131.
    pub warning_dim: u8,
    /// TD-box inner pass: standard RGB 0x545454.
    pub inset: u8,
}

/// Resolution-tiered HUD fonts. Oracle cockpit font tier is
/// `(width>399)+(width>639)+(width>799)`; the observed HUD font family then
/// supplies the resolution-appropriate bitmap size.
pub struct HudFonts {
    pub hud8: Option<FntFont>,
    pub hud12: Option<FntFont>,
    pub hud16: Option<FntFont>,
    pub hud24: Option<FntFont>,
    pub hud32: Option<FntFont>,
}

impl HudFonts {
    pub fn load(assets: &mut dyn AssetSource) -> Self {
        fn load_font(assets: &mut dyn AssetSource, name: &str) -> Option<FntFont> {
            let bytes = assets.extract(name).ok()??;
            match parse_fnt(&bytes) {
                Ok(font) => Some(font),
                Err(e) => {
                    eprintln!("warning: {name} did not parse as FNT1: {e}");
                    None
                }
            }
        }
        HudFonts {
            hud8: load_font(assets, "HUD8.FNT"),
            hud12: load_font(assets, "HUD12.FNT"),
            hud16: load_font(assets, "HUD16.FNT"),
            hud24: load_font(assets, "HUD24.FNT"),
            hud32: load_font(assets, "HUD32.FNT"),
        }
    }

    /// Font bank `4+resolution_class` (HUD8/HUD12/HUD16/HUD24 for classes
    /// 0/1/2/3): the weapon-status and following-waypoint font.
    pub fn for_width(&self, width: usize) -> Option<&FntFont> {
        match font_tier_for_width(width) {
            0 => self
                .hud8
                .as_ref()
                .or(self.hud12.as_ref())
                .or(self.hud16.as_ref())
                .or(self.hud24.as_ref()),
            1 => self
                .hud12
                .as_ref()
                .or(self.hud8.as_ref())
                .or(self.hud16.as_ref())
                .or(self.hud24.as_ref()),
            2 => self
                .hud16
                .as_ref()
                .or(self.hud12.as_ref())
                .or(self.hud24.as_ref())
                .or(self.hud8.as_ref()),
            _ => self
                .hud24
                .as_ref()
                .or(self.hud16.as_ref())
                .or(self.hud12.as_ref())
                .or(self.hud8.as_ref()),
        }
    }

    /// Font bank `5+resolution_class` (HUD12/HUD16/HUD24/HUD32 for classes
    /// 0/1/2/3): the active-waypoint font.
    pub fn for_width_next_size(&self, width: usize) -> Option<&FntFont> {
        match font_tier_for_width(width) {
            0 => self
                .hud12
                .as_ref()
                .or(self.hud8.as_ref())
                .or(self.hud16.as_ref())
                .or(self.hud24.as_ref())
                .or(self.hud32.as_ref()),
            1 => self
                .hud16
                .as_ref()
                .or(self.hud12.as_ref())
                .or(self.hud24.as_ref())
                .or(self.hud8.as_ref())
                .or(self.hud32.as_ref()),
            2 => self
                .hud24
                .as_ref()
                .or(self.hud16.as_ref())
                .or(self.hud12.as_ref())
                .or(self.hud8.as_ref())
                .or(self.hud32.as_ref()),
            _ => self
                .hud32
                .as_ref()
                .or(self.hud24.as_ref())
                .or(self.hud16.as_ref())
                .or(self.hud12.as_ref())
                .or(self.hud8.as_ref()),
        }
    }
}

/// Exact tier arithmetic from the cockpit dispatcher setup. Widths 320–399
/// are tier zero, 400–639 tier one, 640–799 tier two, and 800+ tier three.
pub fn font_tier_for_width(width: usize) -> usize {
    usize::from(width > 399) + usize::from(width > 639) + usize::from(width > 799)
}

/// Signed high 32 bits of a 32×32 product, matching the one-operand x86
/// `IMUL`/`EDX` extraction used by the oracle HUD transform and roll shears.
#[inline]
fn imul_high32(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}

/// Byte-exact shear term shared by oracle projection `00425aa0`: the 8.8
/// screen coordinate is wrapped to 32 bits, multiplied by eight in the same
/// wrapping width, then high-multiplied by the roll coefficient.
#[inline]
fn hud_projection_shear_term(coefficient: i32, value8: i32) -> i32 {
    let operand = value8.wrapping_mul(8);
    imul_high32(coefficient, operand)
}

/// Oracle HUD world-projection chain (`0042ca84` + `00425aa0`) used by the
/// TD box, waypoint stakes, and weapon steering symbols. It is deliberately
/// not the looser integer-pixel ordnance helper: horizontal deltas are
/// halved before the high-multiply yaw rotation and then multiplied by four,
/// the focal coefficients remain in 8.8 through the perspective divide, the
/// pitch displacement is an additive screen-row term, and roll enters as the
/// paired shear terms in oracle order.
#[derive(Debug, Clone, Copy)]
pub struct OracleHudProjection {
    pub camera_x: i64,
    pub camera_y: i64,
    pub camera_z: i64,
    pub yaw: u32,
    /// Target framebuffer width in pixels. The ordinary forward-viewport
    /// oracle center is `w<<7` in 8.8, preserving a half-pixel for odd widths.
    pub frame_width: i32,
    /// Zero-pitch level reference in oracle 8.8 rows. This is normally the
    /// cockpit world viewport center `(y0<<8)+(h<<7)` rather than the physical
    /// framebuffer center; retaining the 8.8 half-row is significant for odd
    /// viewport heights because the oracle only truncates after adding the
    /// point terms.
    pub level_center_y8: i32,
    /// Horizontal/vertical 8.8 projection coefficients (oracle KX/KY).
    pub kx: i64,
    pub ky: i64,
    /// Oracle DAT_00429936 pitch displacement in 8.8 rows, already including
    /// the roll-cosine factor computed by camera setup.
    pub pitch_displacement8: i32,
    /// Oracle DAT_0042993a/DAT_00429946 roll shear coefficients.
    pub roll_shear_a: i32,
    pub roll_shear_b: i32,
}

impl OracleHudProjection {
    /// Project one world point. The return value is integer pixel x/y plus
    /// camera depth; depth values below oracle DAT_0041e778 (`0x44000`) are
    /// rejected exactly as in `00425aa0`.
    pub fn project(&self, x: i64, y: i64, z: i64) -> Option<(i32, i32, i64)> {
        // `0042ca84` subtracts target x/z from the camera with dword wrap,
        // arithmetic-shifts both deltas right by one, performs four signed
        // high-multiply trig terms, and scales the rotated results by four.
        // Since the trig table amplitude is essentially 2^31 and a plain
        // high32 extraction contributes another factor of one half, the net
        // scale is the original world-unit scale; the intermediate rounding
        // is nevertheless observable and is part of the byte behaviour.
        let delta_x = cg_render::object_delta32(self.camera_x - x) as i32;
        let delta_z = cg_render::object_delta32(self.camera_z - z) as i32;
        let delta_x_half = delta_x >> 1;
        let delta_z_half = delta_z >> 1;
        let (yaw_cos, yaw_sin) = cg_mission::trig_pair(self.yaw);
        let lateral = imul_high32(yaw_sin, delta_z_half)
            .wrapping_sub(imul_high32(yaw_cos, delta_x_half))
            .wrapping_mul(4);
        let depth32 = imul_high32(yaw_cos, delta_z_half)
            .wrapping_add(imul_high32(yaw_sin, delta_x_half))
            .wrapping_mul(4);
        let depth = i64::from(depth32);
        if depth < 278_528 {
            return None;
        }
        let vertical = cg_render::object_delta32(y - self.camera_y);

        // `00425aa0` keeps the full 64-bit IMUL product as the IDIV dividend.
        // Rust's truncating i64 division is the same signed quotient for the
        // in-range values that survive the oracle near-plane test.
        let screen_x_raw = ((self.kx * i64::from(lateral)) / depth) as i32;
        let screen_y_raw = ((self.ky * vertical) / depth) as i32;
        // Post-division arithmetic is stored in oracle dwords. Preserve those
        // wrapping 32-bit additions/subtractions before the consumer's final
        // arithmetic shift rather than carrying unbounded i64 intermediates.
        let screen_y_base = screen_y_raw
            .wrapping_add(self.pitch_displacement8)
            .wrapping_add(hud_projection_shear_term(self.roll_shear_a, screen_x_raw));
        let screen_x8 = self
            .frame_width
            .wrapping_mul(128)
            .wrapping_add(screen_x_raw)
            .wrapping_sub(hud_projection_shear_term(self.roll_shear_b, screen_y_base));
        let screen_y8 = self.level_center_y8.wrapping_add(screen_y_base);
        Some((screen_x8 >> 8, screen_y8 >> 8, depth))
    }

    /// Raw `00425aa0` record evaluation: the caller supplies the
    /// already-rotated `(lateral, depth, vertical)` record fields at
    /// `+0xc/+0x10/+0x14` rather than a world point. This is the form the
    /// pitch ladder (`004afb10`) uses, sweeping a lateral parameter with a
    /// fixed depth. Depth values below oracle `DAT_0041e778` (`0x44000`)
    /// are rejected exactly as in `00425aa0`.
    pub fn project_rotated(&self, lateral: i32, depth: i32, vertical: i32) -> Option<(i32, i32)> {
        if depth < 278_528 {
            return None;
        }
        let screen_x_raw = ((self.kx * i64::from(lateral)) / i64::from(depth)) as i32;
        let screen_y_raw = ((self.ky * i64::from(vertical)) / i64::from(depth)) as i32;
        let screen_y_base = screen_y_raw
            .wrapping_add(self.pitch_displacement8)
            .wrapping_add(hud_projection_shear_term(self.roll_shear_a, screen_x_raw));
        let screen_x8 = self
            .frame_width
            .wrapping_mul(128)
            .wrapping_add(screen_x_raw)
            .wrapping_sub(hud_projection_shear_term(self.roll_shear_b, screen_y_base));
        let screen_y8 = self.level_center_y8.wrapping_add(screen_y_base);
        Some((screen_x8 >> 8, screen_y8 >> 8))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WaypointSymbol {
    pub index: usize,
    pub x: i64,
    pub z: i64,
    /// Terrain/object-height world coordinate at the stake base.
    pub alt: i64,
}

/// World-space locked target marker. The label and range are presented on
/// the TGT MFD by the caller; the world HUD layer needs only the position.
#[derive(Debug, Clone, Copy)]
pub struct TargetSymbol {
    pub x: i64,
    pub z: i64,
    pub alt: i64,
}

/// Memory-slot world marker with the oracle's staged presentation metadata.
/// `revealed` is `DAT_004adb40 < slot+1`; unrevealed memories draw in the
/// secondary pen and suppress their label, but the marker itself remains.
#[derive(Debug, Clone, Copy)]
pub struct MemoryTargetSymbol<'a> {
    pub symbol: TargetSymbol,
    pub revealed: bool,
    pub label: Option<&'a str>,
}

/// One object scanned by the round radar scope. Positions are the oracle's
/// signed-dword object-position lanes; `mission_remaining_count` is the
/// nonzero-tested DAT_00460b34 analogue, not a boolean and not clamped at zero.
#[derive(Debug, Clone, Copy)]
pub struct RadarObject {
    pub slot: usize,
    pub x: i32,
    pub z: i32,
    pub flags: u32,
    /// Type-record byte +0xac. None models a null type pointer.
    pub type_class: Option<u8>,
    pub mission_remaining_count: i32,
    /// Reverse target link DAT_0048ad80[slot], or negative when empty.
    pub target_link: i32,
    /// Result of the terrain-only LOS probe when terrain masking is active.
    pub terrain_visible: bool,
    /// Oracle DAT_0042e1cc most-recent-wingman comparison.
    pub is_wingman: bool,
}

/// Palette-resolved standard pens used by the byte-exact blip color chain.
#[derive(Debug, Clone, Copy)]
pub struct RadarPens {
    pub white: u8,
    pub salmon: u8,
    pub green: u8,
    pub cyan: u8,
    pub yellow: u8,
    pub orange: u8,
    pub black: u8,
}

/// Round radar scope inputs. The object slice is scanned in ascending oracle
/// object-slot order by the caller's construction.
pub struct RadarScopeInput<'a> {
    pub objects: &'a [RadarObject],
    pub player_slot: usize,
    pub player_x: i32,
    pub player_z: i32,
    pub camera_yaw: u32,
    /// DAT_0043621e terrain-mask byte analogue.
    pub terrain_mask: bool,
    /// Player-slot DAT_004aa7a8 paint timer.
    pub paint_timer: u8,
    pub pens: RadarPens,
}

/// Ballistic gun-sight data for the selected ground-vehicle weapon. The
/// class selects the sight family; the muzzle velocity shapes its drop and
/// lead geometry. `None` preserves the stock cannon sight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundGunSightInput {
    pub class: cg_core::GroundCannonClass,
    pub muzzle_velocity: i32,
}

pub struct HudInput<'a> {
    pub player: &'a Object,
    pub tick: i64,
    pub next_waypoint: Option<WaypointSymbol>,
    /// Oracle 004b1205 also projects the following waypoint in the secondary
    /// pen before drawing the active waypoint in the primary pen.
    pub next_next_waypoint: Option<WaypointSymbol>,
    /// Current circular-scan target, if one is locked.
    pub target: Option<TargetSymbol>,
    /// Target-depth enhanced rocket solution point in `(x,z,alt)` world
    /// ordering. `None` preserves the oracle fixed-distance direction cue.
    pub enhanced_rocket_solution_point: Option<(i64, i64, i64)>,
    /// Active waypoint display name drawn by the small text gauge's trailing
    /// call; None when the route is empty or the cursor is out of range.
    pub waypoint_name: Option<&'a str>,
    /// Type/display name used by the TD-box label once the oracle
    /// persistence timer has elapsed.
    pub target_label: Option<&'a str>,
    /// Six target-memory slots, in oracle slot order. Empty slots are None;
    /// stale slots retain their memorized position. The valid byte is not a
    /// marker-existence gate.
    pub memory_targets: [Option<MemoryTargetSymbol<'a>>; 6],
    /// Oracle target-persistence timer elapsed (`DAT_004aedc4 == 0`).
    pub target_persistence_elapsed: bool,
    /// Low-slot current-target visibility/memory byte analogue.
    pub target_visible: bool,
    /// Current weapon-envelope byte `DAT_004aee18` analogue.
    pub target_in_envelope: bool,
    /// High-priority enemy target after the faction/high-priority bit tests.
    /// The persistence gate is applied inside the renderer.
    pub target_high_priority_enemy: bool,
    /// Mission-tracked-unit emphasis byte analogue.
    pub target_mission_tracked: bool,
    /// HMD detail byte `DAT_00412633`: 0 suppresses the cascade, 1 minimal,
    /// 2 primary instruments, 3 attitude/compass instruments.
    pub detail: u8,
    /// Hellfire range-bar ratio `(current_slant_range-1,
    /// 2*half_initial_launch_range)` when launcher/missile ownership gates
    /// pass.
    pub hellfire_range_bar: Option<(i64, i64)>,
    /// Oracle byte6 bit 0x10 altitude-lock/external-target state. The altitude
    /// tape draws its target caret in bright red while this level is active and
    /// dark red while inactive.
    pub altitude_lock_active: bool,
    /// Oracle byte6 bit 0x40 hover-hold assist state after input-layer
    /// processing. Landing symbology is suppressed when this feature is off.
    pub hover_hold_active: bool,
    /// Above-deck landing-support facts from the object scan. The circle
    /// radius is derived from horizontal_distance / effective_radius and
    /// shrinks toward deck centre; seating clears the oracle cue byte.
    pub landing_cue: Option<cg_core::sim::LandingCue>,
    /// Selected oracle weapon slot, numerically identical to the oracle
    /// weapon-status control state: cannon 0, rockets 1, Stingers 2,
    /// Hellfires 3, artillery 4, team handoff 5, GPS/Sidewinders 6.
    pub selected_weapon: cg_core::WeaponSlot,
    /// Cannon mounts whose reticles are visible. Mount zero is the oracle
    /// primary; independent twin guns may enable both, while slaved or
    /// side-exclusive batteries enable only the reference/active mount.
    pub cannon_reticle_mounts: [bool; 2],
    /// Ground-platform turret servo angles `(yaw, pitch)`, hull-relative in
    /// oracle units. Ground vehicles aim the cannon with the turret servos,
    /// not the helicopter gun-servo lane, so the cannon sight projector
    /// consumes these instead of `dynamics.cannon_servos` when present.
    pub ground_turret_servos: Option<(u32, u32)>,
    /// Selected ground direct-fire gun sight data. This affects only the
    /// presentation of Cannon/Coax sights on ground platforms.
    pub ground_gun_sight: Option<GroundGunSightInput>,
    /// True when the player platform is a ground vehicle. Ground hulls
    /// inherit terrain attitude, so HUD elements that roll with the
    /// airframe on a helicopter - the compass tape's roll shear - must pin
    /// flat instead of tilting with every slope the hull crosses.
    pub ground_platform: bool,
    /// Oracle optical zoom/projection scalar `DAT_00429882`. Hellfire
    /// engagement-rectangle geometry consumes this value directly; it is
    /// independent of target range or lock state.
    pub optical_zoom_scalar: u32,
    /// Camera world position `(x,z,alt)`. The oracle weapon-sight projector
    /// adds the oriented reference vector to the camera position
    /// (`DAT_0041be34/38/3c`), not to the aircraft object origin.
    pub camera_position: (i64, i64, i64),
    /// Camera projection for world-space HUD objects, returning output-frame
    /// coordinates. This is supplied by the mission renderer because the
    /// prototype camera constants live there.
    pub project_world: &'a dyn Fn(i64, i64, i64) -> Option<(i32, i32)>,
    /// Optional renderer-specific projection used only by target designation
    /// and target-memory symbology. None preserves the software HUD's shared
    /// oracle projector; weapon sights, waypoint stakes, and other HUD
    /// elements always use `project_world`.
    pub target_project_world: Option<&'a dyn Fn(i64, i64, i64) -> Option<(i32, i32)>>,
    /// Oracle `00425aa0` rotated-record projector
    /// `(lateral, depth, vertical) -> screen`, consumed by the pitch
    /// ladder (`004afb10`). None preserves test callers without a live
    /// camera projection.
    pub project_rotated: Option<&'a dyn Fn(i32, i32, i32) -> Option<(i32, i32)>>,
    /// Oracle `DAT_004b3b9c` - the `004b3bd0` housekeeping EMA-rate of radar
    /// AGL (`DAT_004aa640` = alt − terrain), eight times the per-update step
    /// of the `DAT_004b3b98` 1/16-EMA. Drives the `004b069f` `<` marker
    /// deflection on the ALT readout box.
    pub alt_rate_marker: i32,
    /// Round radar scope scan inputs. None preserves non-oracle/test callers
    /// that do not have an object-table scan context.
    pub radar: Option<RadarScopeInput<'a>>,
    /// Display-speed overspeed flash threshold. The oracle hardcodes 166
    /// for its only airframe; the per-aircraft value derives from the
    /// vehicle profile's flapback onset (the top-speed knob), so faster
    /// aircraft warn later and slower ones earlier.
    pub overspeed_threshold: i32,
}

/// Torque metric from flight-model spec §9.2:
/// `cg_mission::signed_high_product((collective+0x33)*(rotor>>16), 0x1919100)`, rounded by +0x7f and
/// shifted to byte-ish gauge units. Neutral collective at full rotor is 70.
pub fn oracle_torque_metric(collective_eff: i32, rotor_rail: i32) -> i32 {
    let product = collective_eff
        .wrapping_add(51)
        .wrapping_mul(rotor_rail >> 16);
    (cg_mission::signed_high_product(product, 26_317_056) + 127) >> 8
}

/// Octant horizontal-speed magnitude and oracle display scaling from the
/// groundspeed readout: max(|vx|,|vz|) + 5/16 min, then a high multiply by
/// 0x3557df. The result is the oracle's cockpit speed number.
pub fn oracle_groundspeed(vx: i64, vz: i64) -> i32 {
    let abs_x = vx.unsigned_abs();
    let abs_z = vz.unsigned_abs();
    let (minor_axis, major_axis) = if abs_x < abs_z {
        (abs_x, abs_z)
    } else {
        (abs_z, abs_x)
    };
    let magnitude = major_axis + ((minor_axis * 5) >> 4);
    ((magnitude as i128 * 3_495_903i128) >> 32) as i32
}

/// Rate of climb in feet/minute from object-units/tick. Object units use the
/// oracle universal scale 0x15555 per foot and the sim runs at 60 Hz.
pub fn rate_of_climb_fpm(vertical_velocity: i64) -> i32 {
    (vertical_velocity * 3600 / cg_mission::fixed_math::POSITION_UNITS_PER_FOOT) as i32
}

fn draw_centered_baseline(
    frame: &mut Frame,
    font: &FntFont,
    center_x: i32,
    baseline: i32,
    text: &str,
    pen: u8,
) -> i32 {
    let measured = measure_text(font, 0, baseline, text);
    let text_width = measured.max_x;
    // FONTMGR mode-1 layout width drops the trailing horizontal-spacing
    // count, so centering subtracts half of `advance - spacing`, not half
    // the raw cursor advance - same rule as `centered_start_x`.
    let layout_width = if text_width == 0 {
        0
    } else {
        text_width - i32::from(font.horizontal_spacing)
    };
    let start_x = center_x - (layout_width >> 1);
    let _ = draw_text_baseline(frame, font, start_x, baseline, text, pen);
    text_width
}

/// Text start x under the oracle FONTMGR centered mode: the measuring pass
/// subtracts the trailing horizontal-spacing count once before justifying a
/// nonempty line, so the layout width is `cursor_advance - spacing`. This is
/// the same rule `targets_remaining_origin` documents for the status line.
fn centered_start_x(font: &FntFont, center_x: i32, text: &str) -> i32 {
    let measured = measure_text(font, 0, 0, text).max_x;
    let layout_width = if measured == 0 {
        0
    } else {
        measured - i32::from(font.horizontal_spacing)
    };
    center_x - (layout_width >> 1)
}

/// Numeric readout in the oracle cockpit style, hud-geometry-spec §5.3:
/// centred text inside a one-pixel box that runs from
/// `(start_x - horizontal_spacing - 1, cell_top - 1)` to
/// `(cursor_x, cell_top + cell_height)`. `baseline` follows the FONTMGR
/// baseline coordinate used by the callers.
fn numeric_readout(
    frame: &mut Frame,
    font: &FntFont,
    center_x: i32,
    baseline: i32,
    text: &str,
    pen: u8,
) {
    let cell_top = font.cell_top_for_baseline(baseline);
    let start_x = centered_start_x(font, center_x, text);
    let cursor_x = draw_text(frame, font, start_x, cell_top, text, pen)
        .map(|cursor| cursor.x)
        .unwrap_or(start_x);
    draw_rect_outline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        start_x - i32::from(font.horizontal_spacing) - 1,
        cell_top - 1,
        cursor_x,
        cell_top + i32::from(font.cell_height),
        pen,
    );
}

fn font_glyph_string(code: u8, fallback: String) -> String {
    char::from_u32(u32::from(code))
        .map(String::from)
        .unwrap_or(fallback)
}

/// Fixed-width leading-space decimal conversion, hud-geometry-spec §5.3.
/// At most `width` digits are emitted; when the value has more digits the
/// least-significant digits are what fit in the field. Zero renders as a
/// zero digit padded to the width.
pub fn format_oracle_count(value: i64, width: usize) -> String {
    let digits = value.unsigned_abs().to_string();
    let fitted: String = if digits.len() > width {
        digits.chars().skip(digits.len() - width).collect()
    } else {
        digits
    };
    format!("{:>width$}", fitted, width = width)
}

/// Draw the cockpit oracle symbology in the dispatcher's broad ordering:
/// weapon steering sights and TD-box symbology first, then waypoint stakes,
/// flight readouts, torque, and compass last. The weapon-in-priority status
/// block (`draw_weapon_status_block`) is a separate public entry because its
/// ammunition/rail inputs live outside `HudInput`. MFD bitmap placeholders
/// are intentionally left to the caller.
pub fn render_oracle_hud(
    frame: &mut Frame,
    fonts: &HudFonts,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    // Oracle cascade gate: detail state zero suppresses the entire HUD, as
    // does nonpositive player hull/health.
    let detail = input.detail & 3;
    if detail == 0 || input.player.hull <= 0 {
        return;
    }
    let font = fonts.for_width(frame.width);
    // Detail-independent common pass: fixed boresight, weapon steering,
    // target/memory symbology, waypoint stakes. Weapon/status text is drawn
    // by the caller in this same detail-independent group.
    let boresight_center = draw_projected_boresight_reference(frame, colors, input);
    draw_mission_status_line(frame, font, colors, input);
    draw_weapon_sight(frame, colors, input, boresight_center);
    draw_target_symbol(frame, font, colors, input);
    draw_waypoint_stake(frame, fonts, colors, input);

    // Byte-exact branch shape from hud-geometry-spec §9:
    // detail<3 standalone arrows; detail!=1 flight instruments and the round
    // radar scope; detail!=2 full attitude/compass. Pitch ladder and the
    // 004b069f marker/box widget are not yet implemented widgets and have no
    // call sites.
    if detail < 3 {
        draw_standalone_waypoint_arrows(frame, font, colors, input);
    }
    if detail != 1 {
        if let Some(radar) = input.radar.as_ref() {
            draw_radar_scope(frame, colors, radar, input.tick);
        }
        draw_groundspeed(frame, font, colors, input);
        draw_velocity_vector(frame, colors, input);
        draw_vertical_scale(frame, font, colors, input);
        draw_torque_gauge(frame, font, colors, input);
        draw_small_text_gauge(frame, font, colors, input);
        if detail != 2 {
            // Oracle order `004b069f, 004afb10, 004af6b9`: the marker
            // widget lives inside the vertical-scale pass.
            draw_pitch_ladder(frame, colors, input);
            draw_compass(frame, font, colors, input);
        }
    }
}
