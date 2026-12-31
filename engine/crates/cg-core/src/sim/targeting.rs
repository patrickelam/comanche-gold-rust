use super::*;
use crate::object::object_flags;
use cg_mission::position_units_for_feet as feet;

/// Byte-verified targeting scan constants in object-position units
/// (targeting-spec §3, visibility-targeting-spec §10). Positions in this
/// sim are the oracle's own units - POS dwords verbatim, script waypoints
/// <<19, 2^19 per terrain cell - so scan geometry compares raw deltas
/// against these constants with no scaling (position-units-spec).
pub const DETECTION_RADIUS_BASE: i64 = feet(100);
pub const DETECTION_RADIUS_MIN: i64 = feet(1_075);
pub const DETECTION_RADIUS_MAX: i64 = feet(3_525);
pub const DETECTION_RADIUS_PRIORITY_BONUS: i64 = feet(325);
/// Insertion-sort range penalty for non-high-priority targets in the
/// initial target-memory scan.
pub const MEMORY_SCAN_PRIORITY_PENALTY: i64 = feet(2_000);
/// LOS ray-march horizontal step threshold, oracle units. The ray delta is
/// halved until both horizontal step components fall below this value.
pub const LOS_STEP_THRESHOLD: i32 = 6_488_460;
/// Hard unsigned horizontal cutoff in the oracle LOS range precheck.
pub const LOS_RANGE_CUTOFF: u32 = feet(4_999) as u32;
/// Fixed oracle object-table slot count. Scan ordering is defined over all
/// these slots even when most are empty.
pub const OBJECT_TABLE_SLOTS: u32 = 2_048;
/// Target memory is exactly six slots per memory-capable object.
pub const TARGET_MEMORY_SLOTS: usize = 6;

/// One target-memory slot - the independent-Rust analogue of the oracle's
/// six interleaved memory entries per memory-capable object
/// (targeting-spec §8). A memorized target retains its object id and stale
/// position even while line of sight is blocked; there is no age decay.
#[derive(Debug, Clone, Copy)]
pub struct TargetMemorySlot {
    /// Memorized target object handle, None = empty slot.
    pub id: Option<ObjectId>,
    /// Insertion-sort weighted distance from the initial memory scan. This
    /// is the oracle's unsigned dword sort key; empty slots compare as
    /// `0xffffffff`.
    pub weight: u32,
    /// Memorized position triple in sim world units, refreshed only while
    /// terrain line of sight is clear.
    pub position: (i64, i64, i64),
    /// Per-slot visibility byte: 1 while the last LOS refresh passed.
    pub valid: bool,
}

/// Player target memory: exactly six slots, round-robin cursor, active
/// slot index, and the valid-memory count exposed to the HUD.
#[derive(Debug, Clone)]
pub struct TargetMemory {
    pub slots: [TargetMemorySlot; TARGET_MEMORY_SLOTS],
    pub valid_count: i32,
    pub(super) cursor: usize,
    /// Active memory-table slot index selected by the last memory cycle.
    pub active: usize,
    /// DAT_004adb40 analogue: memory reset/scan writes 6 and each
    /// 16-tick maintenance call decrements it saturating at zero. It is
    /// presentation staging only, not retention or LOS validity state.
    pub presentation_countdown: i32,
}

impl TargetMemory {
    /// Empty six-slot table. Public so host presentation replicas can hold
    /// the same typed lane shape without reaching into cursor internals;
    /// construction itself performs no simulation mutation.
    pub fn new() -> Self {
        TargetMemory {
            slots: [TargetMemorySlot {
                id: None,
                weight: u32::MAX,
                position: (0, 0, 0),
                valid: false,
            }; TARGET_MEMORY_SLOTS],
            valid_count: 0,
            cursor: 0,
            active: 0,
            presentation_countdown: 6,
        }
    }
}

/// Owner-scoped target-tracking cache, the independent analogue of the
/// oracle's ten low-slot DAT_004aa6e0/004aa708/004aa730 triple plus the
/// DAT_004aa7bc byte. The position fields use the oracle array order
/// x/z/y; they are intentionally stale after lock loss.
#[derive(Debug, Clone, Copy, Default)]
pub struct OwnerTargetTracking {
    pub x: i64,
    pub z: i64,
    pub y: i64,
    pub valid: u8,
}

/// Unsigned oracle octagonal horizontal range over signed dword deltas.
#[inline]
fn octagonal_horizontal_range32(dx: i32, dz: i32) -> u32 {
    let ax = pseudoabs32(dx);
    let az = pseudoabs32(dz);
    let major = ax.max(az);
    let minor = ax.min(az);
    major.wrapping_add((minor >> 4).wrapping_mul(5))
}

/// Candidate-radius horizontal range gate shared by every scanner. All
/// comparisons are unsigned and strict in the oracle byte code.
#[inline]
fn scan_horizontal_range_in_radius(dx: i32, zback: i32, radius: u32) -> Option<u32> {
    let ax = pseudoabs32(dx);
    let az = pseudoabs32(zback);
    if ax >= radius || az >= radius {
        return None;
    }
    let range = octagonal_horizontal_range32(dx, zback);
    (range < radius).then_some(range)
}

/// Byte-exact forward/lateral projection used by target scans. `dx` is
/// target.x - observer.x and `zback` is observer.z - target.z, matching the
/// oracle operand order. The oracle doubles each signed dword delta with
/// wrapping, performs independent signed 32×32 multiplies, and subtracts/adds
/// the high dwords. It does not use the arctan table for these aperture tests.
#[inline]
fn scan_projection(dx: i32, zback: i32, yaw: u32) -> (i32, i32) {
    let sin = crate::flight::oracle_sin(yaw);
    let cos = crate::flight::oracle_cos(yaw);
    let forward = cg_mission::rotation_product(zback, cos).wrapping_sub(cg_mission::rotation_product(dx, sin));
    let lateral = cg_mission::rotation_product(dx, cos).wrapping_add(cg_mission::rotation_product(zback, sin));
    (forward, lateral)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanAperture {
    /// Circular TM heading scan: lateral doubled, approximately ±26.565°,
    /// with the quarter-forward vertical tolerance.
    Circular,
    /// Nearest/priority kernel: undoubled lateral, approximately ±45°, with
    /// the quarter-forward vertical tolerance.
    Nearest,
    /// Target-memory population scan: same ±45° horizontal aperture as the
    /// nearest kernel but no vertical-tolerance test.
    Memory,
}

/// Debug/diagnostic scan mode for classifying one candidate against the
/// player scanners. This is observation-only API surface: production scan
/// behavior does not allocate or record diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanDiagnosticMode {
    /// TM heading circular scan, mask 0xe0 and doubled-lateral aperture.
    Circular,
    /// First priority pass: enemy-team mask plus the 0x2000 priority-only
    /// modifier and current/previous-target skip list.
    PriorityHighOnly,
    /// Second priority pass: enemy-team mask without the priority modifier,
    /// retaining the same skip list.
    PriorityAny,
    /// Initial target-memory population scan, hard-coded mask bit 0x40 and
    /// no vertical-tolerance aperture test.
    Memory,
}

/// First oracle-order rejection in a player scan candidate evaluation.
/// Ordering follows the relevant scan body: mask/skip gates first, then
/// unsigned component and octagonal radius checks, then signed aperture
/// checks, and finally terrain LOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanRejectReason {
    MissingObserver,
    MissingObject,
    SelfTarget,
    CurrentOrPreviousTarget,
    ClassificationMask,
    HorizontalXComponent,
    HorizontalZComponent,
    DetectionRadiusOctagonal,
    BehindObserver,
    HorizontalAperture,
    VerticalTolerance,
    LineOfSightRangeCutoff,
    LineOfSight,
}

/// Non-invasive diagnosis of one scan candidate. Geometry fields preserve
/// the oracle signed dword lanes; `horizontal_range` is present only after
/// the two component gates pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanCandidateDiagnosis {
    pub accepted: bool,
    pub first_rejection: Option<ScanRejectReason>,
    pub detection_radius: u32,
    pub dx: i32,
    pub zback: i32,
    pub dy: i32,
    pub horizontal_range: Option<u32>,
    pub forward: i32,
    pub lateral: i32,
}

impl ScanCandidateDiagnosis {
    fn rejected(
        reason: ScanRejectReason,
        detection_radius: u32,
        dx: i32,
        zback: i32,
        dy: i32,
        horizontal_range: Option<u32>,
        forward: i32,
        lateral: i32,
    ) -> Self {
        ScanCandidateDiagnosis {
            accepted: false,
            first_rejection: Some(reason),
            detection_radius,
            dx,
            zback,
            dy,
            horizontal_range,
            forward,
            lateral,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ScanVector {
    forward: i32,
    lateral: i32,
    dy: i32,
    horizontal_range: u32,
}

/// Gather the exact range and projection facts for one scan candidate. The
/// aperture itself is deliberately separate because the oracle's scan modes
/// do not share one cone.
fn scan_vector(
    px: i64,
    py: i64,
    pz: i64,
    yaw: u32,
    cx: i64,
    cy: i64,
    cz: i64,
    radius: u32,
) -> Option<ScanVector> {
    let dx = position_delta32(cx, px);
    // The oracle scan forms z as observer.z - target.z. Because its
    // pseudoabs is abs(v)-1 for negative inputs, this operand order is
    // externally visible at exact range boundaries.
    let zback = position_delta32(pz, cz);
    let dy = position_delta32(cy, py);
    let horizontal_range = scan_horizontal_range_in_radius(dx, zback, radius)?;
    let (forward, lateral) = scan_projection(dx, zback, yaw);
    Some(ScanVector {
        forward,
        lateral,
        dy,
        horizontal_range,
    })
}

/// Oracle-stock aperture rejection after range gating. Forward zero passes
/// the strict behind-plane rejection; lateral equality also passes. Vertical
/// tolerance, when present, is the unsigned `pseudoabs32(dy) >> 2 <= forward`
/// test. Horizontal comparisons are signed dword comparisons.
fn stock_scan_aperture_rejection(
    vector: ScanVector,
    aperture: ScanAperture,
) -> Option<ScanRejectReason> {
    if vector.forward < 0 {
        return Some(ScanRejectReason::BehindObserver);
    }
    let (width, vertical) = match aperture {
        ScanAperture::Circular => (vector.lateral.wrapping_mul(2), true),
        ScanAperture::Nearest => (vector.lateral, true),
        ScanAperture::Memory => (vector.lateral, false),
    };
    if width > vector.forward || width.wrapping_neg() > vector.forward {
        return Some(ScanRejectReason::HorizontalAperture);
    }
    if vertical && (pseudoabs32(vector.dy) >> 2) > vector.forward as u32 {
        return Some(ScanRejectReason::VerticalTolerance);
    }
    None
}

/// Fixed-point tangent slope for a custom scan half-angle, using the
/// oracle's interpolated trig pair. Angles are clamped to the meaningful
/// 0..90-degree domain; 90 degrees has an unbounded slope and therefore
/// accepts nearly the whole half-plane in front of the observer.
fn half_angle_slope(angle: i32) -> i64 {
    let max_angle = cg_mission::oracle_angle_degrees_signed(90);
    let angle = angle.clamp(0, max_angle) as u32;
    let (cos, sin) = cg_mission::trig_pair(angle);
    let cos = i64::from(cos);
    let sin = i64::from(sin);
    if cos <= 0 {
        i64::MAX
    } else {
        (sin << 16) / cos
    }
}

/// Wide per-aircraft acquisition envelope. Horizontal eligibility is the
/// complement of a rear blind cone: the forward half-plane is always
/// eligible, while behind-plane bearings must be outside the cone whose
/// half-angle is measured from directly aft. Vertical tolerance deliberately
/// keeps the oracle's quarter-distance magnitude but measures it against
/// horizontal range rather than forward projection; otherwise a target
/// abeam a side-scanning aircraft would fail merely because its forward
/// projection is small.
fn wide_scan_aperture_rejection(
    vector: ScanVector,
    aperture: ScanAperture,
    rear_blind_half_angle: i32,
) -> Option<ScanRejectReason> {
    if vector.forward < 0 {
        let rear = -i64::from(vector.forward);
        let lateral = i64::from(vector.lateral).abs();
        let slope = half_angle_slope(rear_blind_half_angle);
        if ((lateral as i128) << 16) < (rear as i128) * (slope as i128) {
            return Some(ScanRejectReason::BehindObserver);
        }
    }
    let vertical = !matches!(aperture, ScanAperture::Memory);
    if vertical && (pseudoabs32(vector.dy) >> 2) > vector.horizontal_range {
        return Some(ScanRejectReason::VerticalTolerance);
    }
    None
}

/// Per-ground scan aperture. The standard profile intentionally delegates
/// to the oracle-stock inequalities so existing proof-vehicle behavior and
/// exact boundary semantics are unchanged. A customized half-angle switches
/// that axis to a fixed-point tangent cone test.
fn ground_scan_aperture_rejection(
    vector: ScanVector,
    aperture: ScanAperture,
    scan: crate::vehicle::GroundScanProfile,
) -> Option<ScanRejectReason> {
    let standard = crate::vehicle::GroundScanProfile::STANDARD;
    let standard_geometry = scan.circular_half_angle == standard.circular_half_angle
        && scan.acquisition_half_angle == standard.acquisition_half_angle
        && scan.vertical_half_angle == standard.vertical_half_angle;
    if standard_geometry {
        return stock_scan_aperture_rejection(vector, aperture);
    }
    if vector.forward < 0 {
        return Some(ScanRejectReason::BehindObserver);
    }
    let horizontal_angle = match aperture {
        ScanAperture::Circular => scan.circular_half_angle,
        ScanAperture::Nearest | ScanAperture::Memory => scan.acquisition_half_angle,
    };
    let horizontal_slope = half_angle_slope(horizontal_angle);
    let forward = i64::from(vector.forward);
    let lateral = i64::from(vector.lateral).abs();
    if (lateral as i128) << 16 > (forward as i128) * (horizontal_slope as i128) {
        return Some(ScanRejectReason::HorizontalAperture);
    }
    let vertical_slope = half_angle_slope(scan.vertical_half_angle);
    let vertical = i64::from(pseudoabs32(vector.dy));
    if (vertical as i128) << 16 > (forward as i128) * (vertical_slope as i128) {
        return Some(ScanRejectReason::VerticalTolerance);
    }
    None
}

/// Resolve stock, per-aircraft, or per-ground scan geometry. The circular
/// scan is a pilot-directed narrow heading scan rather than a sensor
/// acquisition envelope, so the aircraft wide override applies only to the
/// priority/nearest and target-memory scan kernels. Ground profiles own all
/// three scan apertures because their sweep direction is already the turret
/// sightline rather than the hull nose.
fn scan_aperture_rejection(
    vector: ScanVector,
    aperture: ScanAperture,
    platform: crate::vehicle::PlayerPlatform,
) -> Option<ScanRejectReason> {
    match platform {
        crate::vehicle::PlayerPlatform::Aircraft(vehicle) => {
            match (vehicle.target_scan_rear_blind_half_angle, aperture) {
                (Some(angle), ScanAperture::Nearest | ScanAperture::Memory) => {
                    wide_scan_aperture_rejection(vector, aperture, angle)
                }
                _ => stock_scan_aperture_rejection(vector, aperture),
            }
        }
        crate::vehicle::PlayerPlatform::Ground(vehicle) => {
            ground_scan_aperture_rejection(vector, aperture, vehicle.scan)
        }
    }
}

fn scan_aperture_passes_for_platform(
    vector: ScanVector,
    aperture: ScanAperture,
    platform: crate::vehicle::PlayerPlatform,
) -> bool {
    scan_aperture_rejection(vector, aperture, platform).is_none()
}

/// True when the active acquisition envelope ranks candidates by horizontal
/// range rather than forward projection. Stock scans keep the oracle's
/// forward keys bit-exactly; wide rear-quarter candidates can have a zero or
/// negative forward projection, which is not a usable nearness key.
fn wide_scan_envelope_active(
    aperture: ScanAperture,
    platform: crate::vehicle::PlayerPlatform,
) -> bool {
    match platform {
        crate::vehicle::PlayerPlatform::Aircraft(vehicle) => {
            vehicle.target_scan_rear_blind_half_angle.is_some()
                && !matches!(aperture, ScanAperture::Circular)
        }
        crate::vehicle::PlayerPlatform::Ground(_) => false,
    }
}

/// Byte-decoded dynamic PLYR/caseD detection-signature formula at
/// 004abed9..004abf2e (decompile lines 1027..1056 of the combined dump).
/// The caseD body rewrites DAT_00469580 every tick; it does not reuse the
/// spawn-time clamp, priority bonus, or ×0x50 construction. `object_radius`
/// is the per-object DAT_00445ae0 visibility/collision extent (spawn-copied
/// type+0xa8), `height_above_terrain` is DAT_004aa640, and the two rails are
/// DAT_00490d80 stores and DAT_00492d80 landing gear. All arithmetic is the
/// oracle's wrapping dword lane; comparisons annotated unsigned in the
/// decompile are unsigned here as well.
pub(super) fn case_d_detection_radius(
    object_radius: u32,
    height_above_terrain: i32,
    stores_rail: u32,
    gear_rail: u32,
    efams: bool,
    cannon_signature_active: bool,
    signature_suppressed: bool,
) -> u32 {
    if signature_suppressed {
        return 0;
    }
    let height = height_above_terrain as u32;
    let low_altitude = cg_mission::position_units_for_feet(25) as u32;
    let altitude_cap = cg_mission::position_units_for_feet(1600) as u32;
    let altitude_excess = if height < low_altitude { 0 } else { height.wrapping_sub(low_altitude) };
    let altitude_term = altitude_excess.wrapping_mul(8);
    let mut radius = object_radius.wrapping_mul(64);
    if altitude_term < altitude_cap {
        radius = radius
            .wrapping_add(altitude_term)
            .wrapping_sub(altitude_cap);
    }
    let mut rail_term = stores_rail.wrapping_mul(2).wrapping_add(gear_rail);
    if efams {
        rail_term = (rail_term >> 2).wrapping_add(5 << 29);
    }
    radius = radius.wrapping_add(rail_term >> 6);
    if cannon_signature_active {
        radius = radius.wrapping_add(cg_mission::position_units_for_feet(300) as u32);
    }
    radius
}

impl Sim {
    /// Per-candidate detection radius in oracle object-position units
    /// (visibility-targeting-spec §1). The oracle computes the radius at
    /// spawn from the type-record visibility radius (`type+0xa8`) and stores
    /// it in the per-object detection array. Mission spawn registration binds
    /// that same value as `CollisionProfile::coarse_radius`; unregistered
    /// dynamic/test objects have no mission type record and therefore use the
    /// zero-input lower clamp.
    pub(super) fn detection_radius(&self, index: u32, obj: &crate::object::Object) -> i64 {
        // Registered mission objects use the current cached DAT_00469580
        // dword. Most objects retain the spawn constructor value for life;
        // the player PLYR/caseD entry is rewritten dynamically by
        // update_player_case_d_detection_radius. In particular, dead-type
        // retemplating must not recompute it from the replacement hull or
        // replacement flags. Unregistered dynamic/test objects have no
        // type-record input and therefore use the zero-input clamped base
        // with their current priority bit.
        let radius = self
            .destruction
            .get(&object_key(index, obj.generation))
            .map(|state| state.detection_radius)
            .unwrap_or_else(|| spawn_detection_radius(0, obj.flags));
        i64::from(radius)
    }

    /// Rewrite the player entry of the oracle detection-radius array with
    /// the dynamic caseD signature formula. This is intentionally separate
    /// from spawn registration: the spawn value is only the array's initial
    /// state, while every live caseD tick replaces it from altitude above
    /// terrain, the stores/gear rails, EFAMS, cannon-fire noise, and the
    /// special-command suppression countdown.
    pub(super) fn update_player_case_d_detection_radius(&mut self) {
        let Some(player_id) = self.player else { return };
        let Some(player) = self.objects.get(player_id) else { return };
        if player.behavior != crate::object::Behavior::Helicopter {
            return;
        }
        let key = object_key(player_id.index, player_id.generation);
        let Some((object_radius, height_above_terrain, gear_rail)) = self
            .destruction
            .get(&key)
            .map(|state| {
                (
                    state.registration.collision.coarse_radius as u32,
                    player.dynamics.agl,
                    player.dynamics.gear_channel as u32,
                )
            })
        else {
            return;
        };
        // Equipment effects on the signature inputs. Aircraft without an
        // internal bay carry ordnance externally, so the stores rail is
        // permanently fully exposed; aircraft incapable of EFAMS never
        // carry the external rails regardless of the loadout boundary.
        let effective_stores_rail = if self.player_vehicle.internal_bay {
            self.stores_rail
        } else {
            super::ordnance::BAY_RAIL_LIMIT
        };
        let effective_efams = self.efams && self.player_vehicle.efams_capable;
        let radius = case_d_detection_radius(
            object_radius,
            height_above_terrain,
            effective_stores_rail,
            gear_rail,
            effective_efams,
            self.cannon_signature_timer != 0,
            self.signature_suppression_countdown != 0,
        );
        // Per-aircraft stealth scaling: fixed-point multiply, exact identity
        // for the Comanche's 1.0. Other airframes are louder; nothing in the
        // oracle is stealthier than the Comanche baseline geometry.
        let radius = ((radius as u64 * self.player_vehicle.detection_scale as u32 as u64) >> 16) as u32;
        // Large unshaped airframes carry a detection floor: nap-of-earth
        // flight compresses their signature but can never hide a flying
        // barn completely. Stock zero leaves the oracle lane untouched;
        // special-command suppression still hides the aircraft fully.
        let radius = if self.signature_suppression_countdown != 0 {
            radius
        } else {
            radius.max(self.player_vehicle.stealth_floor as u32)
        };
        if let Some(state) = self.destruction.get_mut(&key) {
            state.detection_radius = radius;
        }
    }

    /// Collect the oracle DAT_0048ad80 analogue - per-owner-slot current
    /// target links. Non-sidewinder HELL re-reads the owner's CURRENT link
    /// every even tick for all owner types (004a92eb): post-launch
    /// retargeting, plus guidance suspend/resume as the launcher drops and
    /// reacquires its lock. Owner types without a represented current-target
    /// lane (non-player aircraft) fall back to the spawn-inherited copy.
    pub(super) fn collect_owner_target_links(
        &self,
        player_index: Option<u32>,
        player_target_index: Option<u32>,
    ) -> std::collections::HashMap<u32, i64> {
        let mut owner_target_links = std::collections::HashMap::new();
        if let Some(pi) = player_index {
            owner_target_links.insert(pi, player_target_index.map(|t| t as i64).unwrap_or(-1));
        }
        for (&key, gstate) in self.ground_ai.iter() {
            owner_target_links.insert(
                (key >> 32) as u32,
                gstate.target.map(|t| t.index as i64).unwrap_or(-1),
            );
        }
        for (&key, astate) in self.helicopter_ai.iter() {
            owner_target_links.insert(
                (key >> 32) as u32,
                astate.target.map(|t| t.index as i64).unwrap_or(-1),
            );
        }
        owner_target_links
    }

    /// Active scan-geometry source. Aircraft behavior remains keyed to the
    /// legacy `player_vehicle` compatibility lane because tests and older
    /// construction paths mutate that lane directly; ground behavior reads
    /// the full platform profile, whose scan data has no aircraft-lane
    /// representation.
    fn player_scan_platform(&self) -> crate::vehicle::PlayerPlatform {
        match self.player_platform {
            crate::vehicle::PlayerPlatform::Aircraft(_) => {
                crate::vehicle::PlayerPlatform::Aircraft(self.player_vehicle)
            }
            crate::vehicle::PlayerPlatform::Ground(_) => self.player_platform,
        }
    }

    /// Full scan-envelope evaluation for one candidate. Positions are oracle
    /// object-position dwords end to end. Returns the byte-exact range and
    /// forward projection when range and the selected aperture pass; line of
    /// sight remains a separate terrain service.
    fn scan_test_vector(
        observer: (ObjectId, i64, i64, i64, u32),
        obj: &crate::object::Object,
        radius: u32,
        aperture: ScanAperture,
        platform: crate::vehicle::PlayerPlatform,
    ) -> Option<ScanVector> {
        let (_, px, py, pz, yaw) = observer;
        let vector = scan_vector(px, py, pz, yaw, obj.x, obj.alt, obj.z, radius)?;
        scan_aperture_passes_for_platform(vector, aperture, platform).then_some(vector)
    }

    /// Terrain-only line of sight (collision-spec §5, visibility-targeting-spec
    /// §5). Horizontal endpoint differences are signed wrapping dword deltas on
    /// the object-position torus. The oracle then applies its exact bisection:
    /// every delta is rounded halved at least once, halving stops only when both
    /// horizontal step components are inside ±0x63018c, and `2^n - 1` interior
    /// points are sampled after advancing. Object occlusion is not tested.
    ///
    /// The oracle scales endpoints and steps left by three and compares the
    /// scaled ray height against the expanded terrain dword with byte 0 cleared.
    /// The host terrain closure returns the oracle direct-reader height in
    /// object units; multiplying that height by eight is exactly the masked
    /// expanded-cell dword because `((raw >> 8) * 0x20) * 8 == (raw & 0xffffff00)`.
    /// The closure also owns the oracle direct-reader half-cell rounding, so the
    /// lattice-center offset added in scaled space is removed again only for the
    /// probe coordinate conversion.
    pub fn line_of_sight_clear(
        &self,
        ox: i64,
        oy: i64,
        oz: i64,
        tx: i64,
        ty: i64,
        tz: i64,
    ) -> bool {
        let Some(flight) = self.flight.as_ref() else {
            return true;
        };
        let ox = ox as i32;
        let oy = oy as i32;
        let oz = oz as i32;
        let tx = tx as i32;
        let ty = ty as i32;
        let tz = tz as i32;
        let mut dx = tx.wrapping_sub(ox);
        let mut dz = tz.wrapping_sub(oz);
        let mut dy = ty.wrapping_sub(oy);
        let mut count = 1i32;
        loop {
            // x86 `(delta + 1) sar 1`, including dword overflow and
            // negative-input rounding.
            dx = dx.wrapping_add(1) >> 1;
            dz = dz.wrapping_add(1) >> 1;
            dy = dy.wrapping_add(1) >> 1;
            count = count.wrapping_mul(2);
            if (-LOS_STEP_THRESHOLD..=LOS_STEP_THRESHOLD).contains(&dx)
                && (-LOS_STEP_THRESHOLD..=LOS_STEP_THRESHOLD).contains(&dz)
            {
                break;
            }
        }
        count -= 1;
        if count <= 0 {
            return true;
        }

        let step_x = dx.wrapping_shl(3);
        let step_z = dz.wrapping_shl(3);
        let step_y = dy.wrapping_shl(3);
        let mut x = ox.wrapping_shl(3).wrapping_add(1 << 21);
        let mut z = oz.wrapping_shl(3).wrapping_add(1 << 21);
        let mut y = oy.wrapping_shl(3);
        // Keep the corresponding unscaled object-position lane as well. The
        // oracle's scaled lattice is exactly eight times this lane plus the
        // half-cell offset; tracking it directly avoids losing the high
        // position bits that the wrapping ×8 scaled representation discards.
        let mut probe_x = ox;
        let mut probe_z = oz;
        for _ in 0..count {
            x = x.wrapping_add(step_x);
            z = z.wrapping_add(step_z);
            y = y.wrapping_add(step_y);
            probe_x = probe_x.wrapping_add(dx);
            probe_z = probe_z.wrapping_add(dz);
            let ground_scaled = (flight.terrain_height)(probe_x, probe_z).wrapping_mul(8);
            if ground_scaled > y {
                return false;
            }
        }
        true
    }

    /// Public terrain-LOS probe for presentation layers that must reproduce
    /// oracle consumers of 004506e7, including its paint-timer side effect.
    pub fn terrain_object_line_of_sight_clear(
        &self,
        observer_index: u32,
        target_index: u32,
    ) -> bool {
        self.object_line_of_sight_clear(observer_index, target_index)
    }

    /// Object-endpoint LOS wrapper implementing the type+0x9c endpoint raise
    /// from collision-spec §5.2. Unregistered dynamic/test objects contribute
    /// their behavior fallback profile, matching the rest of the sim's
    /// type-record compatibility path.
    pub(super) fn object_line_of_sight_clear(
        &self,
        observer_index: u32,
        target_index: u32,
    ) -> bool {
        let radius = self
            .objects
            .get_index(target_index)
            .map(|target| self.detection_radius(target_index, target) as u32)
            .unwrap_or(0);
        self.object_line_of_sight_clear_with_radius(observer_index, target_index, radius)
    }

    /// `object_line_of_sight_clear` with an explicit candidate-radius gate.
    /// Acquisition scans pass the OBSERVER-scaled radius so a tuned range
    /// profile extends or shrinks reach consistently through the range
    /// precheck; every other consumer keeps the stock target radius.
    pub(super) fn object_line_of_sight_clear_with_radius(
        &self,
        observer_index: u32,
        target_index: u32,
        radius: u32,
    ) -> bool {
        let Some(observer) = self.objects.get_index(observer_index) else {
            return false;
        };
        let Some(target) = self.objects.get_index(target_index) else {
            return false;
        };

        // `range_check_helper` precedes the oracle ray march: unsigned
        // pseudoabs component checks, the octagonal candidate-radius test,
        // and the hard horizontal cutoff all use signed dword position deltas.
        let dx = position_delta32(target.x, observer.x);
        // range_check_helper forms z as observer.z - target.z even though the
        // ray itself marches target-minus-observer deltas. Preserve that
        // operand order exactly: pseudoabs differs by one on negative inputs.
        let zback = position_delta32(observer.z, target.z);
        if scan_horizontal_range_in_radius(dx, zback, radius).is_none() {
            return false;
        }
        if octagonal_horizontal_range32(dx, zback) >= LOS_RANGE_CUTOFF {
            return false;
        }

        let observer_upper = self
            .collision_profile_at(observer_index, observer)
            .upper_extent;
        let target_upper = self.collision_profile_at(target_index, target).upper_extent;
        let clear = self.line_of_sight_clear(
            observer.x,
            observer.alt + observer_upper,
            observer.z,
            target.x,
            target.alt + target_upper,
            target.z,
        );
        if clear && target_index < 10 {
            // Successful oracle LOS evaluation paints a low-slot target only
            // when that target is the observer's reverse target link. This is
            // a side effect of every LOS consumer, including scans and radar
            // terrain masking, not a separate radar-only test.
            let observer_link = if self.player.map(|id| id.index) == Some(observer_index) {
                self.current_target.map(|id| id.index)
            } else {
                self.ground_ai
                    .get(&object_key(observer_index, observer.generation))
                    .and_then(|state| state.target)
                    .map(|id| id.index)
                    .or_else(|| {
                        self.helicopter_ai
                            .get(&object_key(observer_index, observer.generation))
                            .and_then(|state| state.target)
                            .map(|id| id.index)
                    })
            };
            if observer_link == Some(target_index) {
                self.paint_timers.paint(target_index);
            }
        }
        clear
    }

    /// Oracle mask test: the mask low byte is an intersection test against
    /// candidate classification flags; bit 0x2000 is the high-priority-only
    /// modifier of the priority scan's first pass. There is deliberately no
    /// hp/alive/behavior prefilter - object death and inactivity are encoded
    /// by mutation of the same classification byte in the oracle.
    fn scan_mask_passes(flags: u32, mask: u32) -> bool {
        if mask & (1 << 13) != 0 && flags & object_flags::HIGH_PRIORITY_TARGET == 0 {
            return false;
        }
        flags & (mask & object_flags::FLAGS_BYTE) != 0
    }

    /// Gather the observer facts needed by every scan mode.
    fn observer_frame(&self) -> Option<(ObjectId, i64, i64, i64, u32)> {
        let player_id = self.player?;
        let player = self.objects.get(player_id)?;
        // Ground platforms scan through the gunner sight, not the hull
        // nose: the aperture centres on the composed turret direction so
        // the driver can lock whatever the gun is looking at, including
        // targets behind the chassis when the turret is traversed aft.
        // Helicopters keep the oracle airframe-centered cone.
        let yaw = if self.player_platform.is_ground() {
            let turret_yaw = self
                .ground_ai
                .get(&object_key(player_id.index, player_id.generation))
                .map(|state| state.actual_turret_yaw)
                .unwrap_or(0);
            player.yaw.wrapping_add(turret_yaw)
        } else {
            player.yaw
        };
        Some((player_id, player.x, player.alt, player.z, yaw))
    }

    /// Classify one object against a player scan mode without mutating any
    /// scan state. This exists for focused tests and host debug output when
    /// a candidate is expected to lock but does not: the returned reason is
    /// the first oracle-order rejection rather than a guessed geometric
    /// explanation. The nearest kernel's scan-position-dependent best-key
    /// prune is inherently not representable for one isolated candidate and
    /// is therefore outside this diagnostic.
    pub fn diagnose_player_scan_candidate(
        &self,
        index: u32,
        mode: ScanDiagnosticMode,
    ) -> ScanCandidateDiagnosis {
        let empty = ScanCandidateDiagnosis {
            accepted: false,
            first_rejection: Some(ScanRejectReason::MissingObserver),
            detection_radius: 0,
            dx: 0,
            zback: 0,
            dy: 0,
            horizontal_range: None,
            forward: 0,
            lateral: 0,
        };
        let Some((player_id, px, py, pz, yaw)) = self.observer_frame() else {
            return empty;
        };
        let Some(obj) = self.objects.get_index(index) else {
            return ScanCandidateDiagnosis {
                first_rejection: Some(ScanRejectReason::MissingObject),
                ..empty
            };
        };
        let observer_flags = self.objects.get(player_id).map(|o| o.flags).unwrap_or(0);
        let radius = self.observer_scan_radius(player_id.index, observer_flags, index, obj);
        let dx = position_delta32(obj.x, px);
        let zback = position_delta32(pz, obj.z);
        let dy = position_delta32(obj.alt, py);
        let (forward, lateral) = scan_projection(dx, zback, yaw);
        let reject = |reason, horizontal_range| {
            ScanCandidateDiagnosis::rejected(
                reason,
                radius,
                dx,
                zback,
                dy,
                horizontal_range,
                forward,
                lateral,
            )
        };

        if index == player_id.index {
            return reject(ScanRejectReason::SelfTarget, None);
        }
        let observer_flags = self.objects.get(player_id).map(|o| o.flags).unwrap_or(0);
        let enemy_mask = if observer_flags & object_flags::BAD_TEAM_GOOD_TARGET != 0 {
            object_flags::GOOD_TEAM_BAD_TARGET
        } else {
            object_flags::BAD_TEAM_GOOD_TARGET
        };
        let (mask, aperture, uses_skip_list) = match mode {
            ScanDiagnosticMode::Circular => (224, ScanAperture::Circular, false),
            ScanDiagnosticMode::PriorityHighOnly => {
                (enemy_mask | (1 << 13), ScanAperture::Nearest, true)
            }
            ScanDiagnosticMode::PriorityAny => (enemy_mask, ScanAperture::Nearest, true),
            ScanDiagnosticMode::Memory => (64, ScanAperture::Memory, false),
        };
        if uses_skip_list
            && (Some(index) == self.current_target.map(|id| id.index)
                || Some(index) == self.previous_target.map(|id| id.index))
        {
            return reject(ScanRejectReason::CurrentOrPreviousTarget, None);
        }
        if !Self::scan_mask_passes(obj.flags, mask) {
            return reject(ScanRejectReason::ClassificationMask, None);
        }

        let ax = pseudoabs32(dx);
        let az = pseudoabs32(zback);
        if ax >= radius {
            return reject(ScanRejectReason::HorizontalXComponent, None);
        }
        if az >= radius {
            return reject(ScanRejectReason::HorizontalZComponent, None);
        }
        let horizontal_range = octagonal_horizontal_range32(dx, zback);
        if horizontal_range >= radius {
            return reject(
                ScanRejectReason::DetectionRadiusOctagonal,
                Some(horizontal_range),
            );
        }
        let vector = ScanVector {
            forward,
            lateral,
            dy,
            horizontal_range,
        };
        if let Some(reason) = scan_aperture_rejection(vector, aperture, self.player_scan_platform()) {
            return reject(reason, Some(horizontal_range));
        }
        if horizontal_range >= LOS_RANGE_CUTOFF {
            return reject(
                ScanRejectReason::LineOfSightRangeCutoff,
                Some(horizontal_range),
            );
        }
        if !self.object_line_of_sight_clear_with_radius(player_id.index, index, radius) {
            return reject(ScanRejectReason::LineOfSight, Some(horizontal_range));
        }
        ScanCandidateDiagnosis {
            accepted: true,
            first_rejection: None,
            detection_radius: radius,
            dx,
            zback,
            dy,
            horizontal_range: Some(horizontal_range),
            forward,
            lateral,
        }
    }

    /// Full envelope + LOS test for one candidate in scan modes that do not
    /// need the nearest kernel's pre-projection pruning hook.
    fn scan_test_candidate(
        &self,
        observer: (ObjectId, i64, i64, i64, u32),
        index: u32,
        obj: &crate::object::Object,
        aperture: ScanAperture,
    ) -> Option<ScanVector> {
        let (observer_id, _, _, _, _) = observer;
        let observer_flags = self.objects.get(observer_id).map(|o| o.flags).unwrap_or(0);
        let radius = self.observer_scan_radius(observer_id.index, observer_flags, index, obj);
        let vector = Self::scan_test_vector(observer, obj, radius, aperture, self.player_scan_platform())?;
        if !self.object_line_of_sight_clear_with_radius(observer_id.index, index, radius) {
            return None;
        }
        Some(vector)
    }

    /// Oracle scan-lock awareness writes (targeting-spec §4): the scanning
    /// unit's state byte is set to 1 and the relational bit
    /// `observer_unit * 64 + target_unit` is latched. Both are sticky until
    /// mission reset. Targets without a mission unit code (dynamic spawns)
    /// set the observer state byte but no relational bit.
    pub(super) fn record_scan_lock_for(&mut self, observer: ObjectId, target: ObjectId) {
        let observer_unit = self.objects.get(observer).and_then(|o| o.unit);
        let target_unit = self.objects.get(target).and_then(|o| o.unit);
        if let Some(unit) = observer_unit {
            if unit.0 < 64 {
                self.unit_scan_state[unit.0 as usize] = 1;
                if let Some(target) = target_unit {
                    if target.0 < 64 {
                        self.relational_bits[unit.0 as usize] |= 1u64 << target.0;
                    }
                }
            }
        }
    }

    fn record_scan_lock(&mut self, target: ObjectId) {
        if let Some(player_id) = self.player {
            self.record_scan_lock_for(player_id, target);
        }
    }

    /// Awareness plus the adaptive-music write owned by the weighted
    /// threat-acquisition helper entries `004502d6`/`004502ec`/`00450302`.
    /// Oracle ordering writes `DAT_00460d34` immediately after selection and
    /// before the hold-fire branch can discard the fire-control target.
    pub(super) fn record_threat_helper_scan_lock_for(&mut self, observer: ObjectId, target: ObjectId) {
        self.record_scan_lock_for(observer, target);
        self.music_scan_timers.threat_acquisition_selected(target.index);
    }

    /// Ownship periodic alert scan at caseD `004aadb0..004aae10`. Once every
    /// 256 object-phase ticks the player object runs the raw weighted scanner
    /// with both class-bonus cells zeroed. The scan's temporary target-lane
    /// write is restored by the oracle and has no awareness side effects; only
    /// a successful high-priority selection writes `DAT_00460d38`.
    pub(super) fn player_periodic_music_alert_scan(&mut self, player_id: ObjectId) {
        if (self.tick + 1) & 255 != 0 {
            return;
        }
        let Some(observer) = self.objects.get(player_id).cloned() else {
            return;
        };
        let control = self
            .objects
            .route_control(player_id)
            .map(|(_, control)| control)
            .unwrap_or(0);
        let Some(selected) = self.scan_threat_candidates(player_id.index, &observer, control, 0, 0)[0] else {
            return;
        };
        if self
            .objects
            .get(selected)
            .is_some_and(|target| target.is_high_priority_target())
        {
            self.music_scan_timers
                .alert_scan_selected(object_flags::HIGH_PRIORITY_TARGET);
        }
    }

    /// Scan-mode dispatch for one consumed Enter scan quantum
    /// (targeting-spec §2): memory mode wins over priority, priority over
    /// the default circular heading scan.
    pub(super) fn dispatch_target_scan(&mut self) {
        if self.tm_memory_mode {
            if !self.memory_cycle() {
                self.memory_scan();
                self.memory_cycle();
            }
        } else if self.tm_priority_mode {
            self.scan_acquire();
        } else {
            self.scan_next_in_fov();
        }
    }

    /// TM heading scan - the oracle's `target_scan_next_in_fov`
    /// (targeting-spec §4). Object slots are scanned circularly beginning
    /// after the current target, wrapping at the table end and stopping
    /// before the original slot. There is no nearest-object or priority
    /// ordering: the first candidate passing mask, range, FOV, vertical
    /// tolerance, and LOS wins. Failure clears the current target to none.
    fn scan_next_in_fov(&mut self) {
        let Some(observer) = self.observer_frame() else {
            return;
        };
        let (player_id, _, _, _, _) = observer;
        // Oracle ordering is over the fixed 0..0x7ff object table, not the
        // dynamically-sized host arena. Begin at current_target + 1, wrap at
        // the table end, and stop before the original slot; with no valid
        // current slot the scan is the whole table upward from zero.
        let stop = self
            .current_target
            .map(|target| target.index)
            .filter(|index| *index < OBJECT_TABLE_SLOTS);
        let start = stop
            .map(|index| index.wrapping_add(1) & (OBJECT_TABLE_SLOTS - 1))
            .unwrap_or(0);
        let mut found = None;
        for probe in 0..OBJECT_TABLE_SLOTS {
            let index = start.wrapping_add(probe) & (OBJECT_TABLE_SLOTS - 1);
            if Some(index) == stop {
                break;
            }
            if index == player_id.index {
                continue;
            }
            let Some(obj) = self.objects.get_index(index) else {
                continue;
            };
            if !Self::scan_mask_passes(obj.flags, 224) {
                continue;
            }
            if self
                .scan_test_candidate(observer, index, obj, ScanAperture::Circular)
                .is_some()
            {
                found = Some(ObjectId {
                    index,
                    generation: obj.generation,
                });
                break;
            }
        }
        self.current_target = found;
        if let Some(id) = found {
            self.record_scan_lock(id);
        }
    }

    /// Nearest-in-FOV scan kernel (oracle `target_scan_nearest_in_fov`):
    /// iterate slots upward and keep the passing candidate with the
    /// smallest projected forward distance. A wide per-aircraft envelope
    /// instead keys nearness by horizontal range because rear-quarter
    /// candidates can have negative forward distance. Skips the observer,
    /// its current target, and its previous target.
    fn scan_nearest_in_fov(&self, mask: u32) -> Option<ObjectId> {
        let observer = self.observer_frame()?;
        let (player_id, px, py, pz, yaw) = observer;
        let observer_flags = self.objects.get(player_id).map(|o| o.flags).unwrap_or(0);
        let wide_envelope = wide_scan_envelope_active(ScanAperture::Nearest, self.player_scan_platform());
        let mut best_key = u32::MAX;
        let mut best = None;
        for index in 0..OBJECT_TABLE_SLOTS {
            let Some(obj) = self.objects.get_index(index) else {
                continue;
            };
            if index == player_id.index {
                continue;
            }
            // Oracle skip-list entries are object-table slots, not
            // generation-qualified host handles.
            if Some(index) == self.current_target.map(|id| id.index)
                || Some(index) == self.previous_target.map(|id| id.index)
            {
                continue;
            }
            if !Self::scan_mask_passes(obj.flags, mask) {
                continue;
            }

            let radius =
                self.observer_scan_radius(player_id.index, observer_flags, index, obj);
            let dx = position_delta32(obj.x, px);
            let zback = position_delta32(pz, obj.z);
            let Some(horizontal_range) = scan_horizontal_range_in_radius(dx, zback, radius) else {
                continue;
            };
            // Byte-decoded pruning order: before the projection, reject when
            // unsigned horizontal range is strictly above the current best
            // key. In stock geometry the key is forward projection, bounded
            // by horizontal range; in the wide envelope it is horizontal
            // range itself.
            if horizontal_range > best_key {
                continue;
            }
            let dy = position_delta32(obj.alt, py);
            let (forward, lateral) = scan_projection(dx, zback, yaw);
            let vector = ScanVector {
                forward,
                lateral,
                dy,
                horizontal_range,
            };
            if !scan_aperture_passes_for_platform(vector, ScanAperture::Nearest, self.player_scan_platform()) {
                continue;
            }
            if !self.object_line_of_sight_clear_with_radius(player_id.index, index, radius) {
                continue;
            }
            // There is no explicit post-LOS nearest comparison in the oracle
            // kernel; a candidate surviving the range prune overwrites best.
            // Stock uses the byte-exact forward key. A wide envelope instead
            // uses horizontal range because rear-quarter candidates can have
            // a zero or negative forward projection.
            best_key = if wide_envelope {
                horizontal_range
            } else {
                forward as u32
            };
            best = Some(ObjectId {
                index,
                generation: obj.generation,
            });
        }
        best
    }

    /// TM priority acquisition - the oracle's `target_scan_acquire`
    /// (targeting-spec §5). Two passes of the nearest-in-FOV scan: first
    /// high-priority enemy targets only, then all enemy targets. On success
    /// the old current target becomes the previous target; on total failure
    /// both are cleared.
    fn scan_acquire(&mut self) {
        let Some((player_id, _, _, _, _)) = self.observer_frame() else {
            return;
        };
        let observer_flags = self.objects.get(player_id).map(|o| o.flags).unwrap_or(0);
        let enemy_mask = if observer_flags & object_flags::BAD_TEAM_GOOD_TARGET != 0 {
            object_flags::GOOD_TEAM_BAD_TARGET
        } else {
            object_flags::BAD_TEAM_GOOD_TARGET
        };
        let old_current = self.current_target;
        let result = self
            .scan_nearest_in_fov(enemy_mask | (1 << 13))
            .or_else(|| self.scan_nearest_in_fov(enemy_mask));
        match result {
            Some(id) => {
                self.previous_target = old_current;
                self.current_target = Some(id);
                self.record_scan_lock(id);
            }
            None => {
                self.current_target = None;
                self.previous_target = None;
            }
        }
    }

    /// Threat-scan horizontal geometry. With control bit 0x01 clear this is
    /// only the oracle front hemisphere (`forward >= 0`); with the bit set
    /// the scan is omnidirectional. There is no vertical-tolerance term -
    /// altitude enters only through the later terrain LOS ray.
    ///
    /// The returned value is the candidate's unsigned weight base, not a
    /// plain range: the oracle seeds `ebp` with the octagonal horizontal
    /// range at `004501ed` and then, for front-hemisphere observers only,
    /// overwrites it with the forward projection at `00450208`/`0045020c`
    /// before the class bonus is added. Omnidirectional observers therefore
    /// rank by octagonal range while front-hemisphere observers rank by
    /// forward projected distance. Behind-plane candidates are rejected by
    /// the `js` on that subtract.
    fn ground_scan_test_candidate(
        &self,
        observer_index: u32,
        observer_flags: u32,
        observer: &crate::object::Object,
        candidate_index: u32,
        candidate: &crate::object::Object,
        omnidirectional: bool,
    ) -> Option<(u32, u32)> {
        let radius =
            self.observer_scan_radius(observer_index, observer_flags, candidate_index, candidate);
        let dx = position_delta32(candidate.x, observer.x);
        let zback = position_delta32(observer.z, candidate.z);
        let horizontal = scan_horizontal_range_in_radius(dx, zback, radius)?;
        if !omnidirectional {
            let (forward, _) = scan_projection(dx, zback, observer.yaw);
            if forward < 0 {
                return None;
            }
            return Some((forward as u32, radius));
        }
        Some((horizontal, radius))
    }

    /// Threat-weighted scanner used by ground weapon helpers. The oracle
    /// scanner sorts unsigned weighted ranges and retains the top three; only
    /// the first two are needed for the entry point's old-target handoff.
    /// Ground entries zero the air/ground class bonuses, leaving the large
    /// non-priority penalty as the sole weight modifier. Unlike the player
    /// circular scan, this scanner does not skip the current/previous target
    /// inside the candidate loop.
    pub(super) fn ground_scan_threat_weighted(
        &self,
        observer_index: u32,
        observer: &crate::object::Object,
        control: u8,
    ) -> Option<(ObjectId, Option<ObjectId>)> {
        // Ground weapon helpers enter through the zero-bonus entry point
        // 00450302: both class bias cells are zero.
        let ranked = self.scan_threat_candidates(observer_index, observer, control, 0, 0);
        let best = ranked[0]?;
        Some((best, ranked[1]))
    }

    /// Shared threat-weighted scanner body `FUN_00450127` with the entry-point
    /// bias cells explicit. The oracle has three scan entries that preload
    /// `DAT_00449b68`/`DAT_00449b6c` differently: `004502ec` (both-class
    /// bonus 0, bit20-only bonus `0x14d55020`), `004502d6` (inverse), and
    /// `00450302` (both zero). In the scanner the bonuses are added to the
    /// weight base of candidates whose flags have bit `0x20` set: candidates
    /// additionally flagged `0x10` receive the `DAT_00449b68` bonus, the rest
    /// the `DAT_00449b6c` bonus. The weight base is the octagonal horizontal
    /// range for omnidirectional observers and the forward projection for
    /// front-hemisphere observers (see `ground_scan_test_candidate`). Lowest
    /// weight ranks first.
    pub(super) fn scan_threat_candidates(
        &self,
        observer_index: u32,
        observer: &crate::object::Object,
        control: u8,
        air_bonus: u32,
        ground_bonus: u32,
    ) -> [Option<ObjectId>; 3] {
        let mut enemy_mask = (observer.flags & object_flags::TEAM_TAGS) ^ object_flags::TEAM_TAGS;
        if enemy_mask == 0 {
            enemy_mask = object_flags::TEAM_TAGS;
        }
        let omnidirectional = control & 1 != 0;
        let mut ranked = [(u32::MAX, None::<ObjectId>); 3];
        for index in 0..OBJECT_TABLE_SLOTS {
            let Some(candidate) = self.objects.get_index(index) else {
                continue;
            };
            if index == observer_index {
                continue;
            }
            if !Self::scan_mask_passes(candidate.flags, enemy_mask) {
                continue;
            }
            let Some((base, radius)) = self.ground_scan_test_candidate(
                observer_index,
                observer.flags,
                observer,
                index,
                candidate,
                omnidirectional,
            ) else {
                continue;
            };
            let weight = if !candidate.is_high_priority_target() {
                base.wrapping_add(GROUND_THREAT_NONPRIORITY_PENALTY as u32)
            } else if candidate.airborne() {
                base.wrapping_add(air_bonus)
            } else {
                base.wrapping_add(ground_bonus)
            };
            // LOS is evaluated only after the weighted key survives the
            // current third-place cutoff (`0xffffffff` initially).
            if weight > ranked[2].0 {
                continue;
            }
            if !self.object_line_of_sight_clear_with_radius(observer_index, index, radius) {
                continue;
            }
            let id = ObjectId {
                index,
                generation: candidate.generation,
            };
            let mut insert = None;
            for slot in 0..ranked.len() {
                // The byte cascade's unsigned JA fallthrough inserts ties
                // before the occupied slot (weight <= existing weight).
                if weight <= ranked[slot].0 {
                    insert = Some(slot);
                    break;
                }
            }
            if let Some(slot) = insert {
                for shift in (slot + 1..ranked.len()).rev() {
                    ranked[shift] = ranked[shift - 1];
                }
                ranked[slot] = (weight, Some(id));
            }
        }
        [ranked[0].1, ranked[1].1, ranked[2].1]
    }

    /// Apply the ground scanner entry point: choose the best threat, except
    /// that a rescan which returns the same old target hands off to the
    /// second threat when one exists. Success writes the awareness/relational
    /// bits; failure clears both current and previous target slots.
    pub(super) fn ground_apply_threat_scan(
        &mut self,
        observer_id: ObjectId,
        observer: &crate::object::Object,
        state: &mut GroundAiState,
    ) {
        let old_target = state.target;
        if let Some((best, second)) =
            self.ground_scan_threat_weighted(observer_id.index, observer, state.control)
        {
            let selected = if Some(best) == old_target {
                second.unwrap_or(best)
            } else {
                best
            };
            state.previous_target = old_target;
            state.target = Some(selected);
            self.record_threat_helper_scan_lock_for(observer_id, selected);
            // Control bit 0x08 is the oracle's hold-fire/passive scan bit:
            // the lock still writes SEES/ENCO awareness, but the scanner
            // exits through the clear-target branch instead of retaining a
            // fire-control target. C1M2 uses this on its initial T80/BMP
            // bytes and later clears the bit with SETA.
            if state.control & 8 != 0 {
                state.previous_target = None;
                state.target = None;
            }
        } else {
            state.previous_target = None;
            state.target = None;
        }
    }

    /// Current-target validity rule shared by the GUN helper aiming quanta:
    /// valid target bits plus terrain line of sight. The scan itself owns
    /// acquisition geometry; once locked the turret is not unlaid merely
    /// because the target leaves the original scan cone.
    pub(super) fn ground_target_currently_valid(
        &self,
        observer_index: u32,
        target: ObjectId,
    ) -> bool {
        let Some(observer) = self.objects.get_index(observer_index) else {
            return false;
        };
        let Some(target_obj) = self.objects.get(target) else {
            return false;
        };
        target_obj.has_scan_identity()
            && self.observer_line_of_sight_clear(observer_index, observer.flags, target.index, target_obj)
    }

    /// Initial target-memory population - the oracle's
    /// `ai_target_memory_scan` (targeting-spec §8). Clears all six slots,
    /// scans every object with flag bit 0x40 (hard-coded, not recomputed
    /// from the observer's team), and insertion-sorts at most six targets
    /// by ascending forward-projected distance with the non-priority
    /// penalty added to the sort key.
    pub(super) fn memory_scan(&mut self) {
        let Some(observer) = self.observer_frame() else {
            return;
        };
        let (player_id, _, _, _, _) = observer;
        // Scan/reset writes ids, weights, positions, cursor state, and the
        // presentation countdown. Byte-significantly it does not initialize
        // or rewrite the six per-slot LOS-valid bytes; those start zero and
        // later retain their prior values until memory maintenance rewrites
        // them at a 16-tick maintenance instant.
        let old_valid = self.target_memory.slots.map(|slot| slot.valid);
        self.target_memory = TargetMemory::new();
        for (slot, valid) in self.target_memory.slots.iter_mut().zip(old_valid) {
            slot.valid = valid;
        }
        let mut ranked: [(u32, Option<ObjectId>, (i64, i64, i64)); TARGET_MEMORY_SLOTS] =
            [(u32::MAX, None, (0, 0, 0)); TARGET_MEMORY_SLOTS];
        let wide_envelope = wide_scan_envelope_active(ScanAperture::Memory, self.player_scan_platform());
        // The oracle performs the SEES/ENCO writes at the insertion point,
        // before later better candidates can shift this entry out of the
        // six-slot table. Retain insertion-time targets separately from the
        // final memory contents.
        let mut scan_locked = Vec::new();
        for index in 0..OBJECT_TABLE_SLOTS {
            let Some(obj) = self.objects.get_index(index) else {
                continue;
            };
            if index == player_id.index {
                continue;
            }
            // The memory scan's bad-team/good-target bit is hard-coded in
            // the oracle; it is not mirrored from the observer's own team.
            if obj.flags & object_flags::BAD_TEAM_GOOD_TARGET == 0 {
                continue;
            }
            let Some(vector) = self.scan_test_candidate(observer, index, obj, ScanAperture::Memory)
            else {
                continue;
            };
            // Stock memory ordering is the byte-exact forward projection.
            // In a wide envelope a rear-quarter target can have negative
            // forward distance, so horizontal range is the meaningful key.
            let distance = if wide_envelope {
                vector.horizontal_range
            } else {
                vector.forward as u32
            };
            let weight = if obj.is_high_priority_target() {
                distance
            } else {
                distance.wrapping_add(MEMORY_SCAN_PRIORITY_PENALTY as u32)
            };
            let mut insert = None;
            for slot in 0..TARGET_MEMORY_SLOTS {
                if weight < ranked[slot].0 {
                    insert = Some(slot);
                    break;
                }
            }
            let Some(slot) = insert else { continue };
            for shift in (slot + 1..TARGET_MEMORY_SLOTS).rev() {
                ranked[shift] = ranked[shift - 1];
            }
            let inserted = ObjectId {
                index,
                generation: obj.generation,
            };
            ranked[slot] = (weight, Some(inserted), (obj.x, obj.alt, obj.z));
            scan_locked.push(inserted);
        }

        let mut memorized = Vec::new();
        for (weight, id, position) in ranked {
            let Some(id) = id else { continue };
            let slot = &mut self.target_memory.slots[memorized.len()];
            slot.id = Some(id);
            slot.weight = weight;
            slot.position = position;
            memorized.push(id);
        }
        self.target_memory.valid_count = memorized.len() as i32;
        // Awareness belongs to scan insertion, not final retention: a
        // candidate displaced from the six-slot memory by later nearer
        // candidates has still been seen and keeps its relational bit.
        for id in scan_locked {
            self.record_scan_lock(id);
        }
    }

    /// Memory maintenance - the oracle's `ai_target_memory_update`
    /// (targeting-spec §8). Runs on the every-16-tick cadence while memory
    /// mode is active. Dead or flag-invalid targets are dropped; targets
    /// with clear LOS refresh their memorized position and validity;
    /// targets with blocked LOS retain the stale position but are marked
    /// invalid. There is no age-based decay.
    pub(super) fn memory_update(&mut self) {
        if self.target_memory.presentation_countdown != 0 {
            self.target_memory.presentation_countdown -= 1;
        }
        let Some(observer) = self.observer_frame() else {
            return;
        };
        let (player_id, _, _, _, _) = observer;
        // Memory refresh reaches as far as acquisition did: the LOS probe
        // uses the observer's tuned radius so a memorized target inside the
        // extended profile keeps refreshing instead of freezing stale.
        let observer_flags = self.objects.get(player_id).map(|o| o.flags).unwrap_or(0);
        // Resolve every slot against live object state first: the LOS probe
        // borrows the terrain service, so slot mutation happens afterward.
        let resolutions: Vec<(usize, bool, Option<(i64, i64, i64)>)> = self
            .target_memory
            .slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let id = slot.id?;
                match self.objects.get(id) {
                    None => Some((index, true, None)), // despawned: hitpoints < 1 analogue
                    Some(obj) if obj.hull < 1 || !obj.has_scan_identity() => Some((index, true, None)),
                    Some(obj) => {
                        let los = self.observer_line_of_sight_clear(
                            player_id.index,
                            observer_flags,
                            id.index,
                            obj,
                        );
                        if los {
                            Some((index, false, Some((obj.x, obj.alt, obj.z))))
                        } else {
                            Some((index, false, None))
                        }
                    }
                }
            })
            .collect();
        for (index, drop, refreshed) in resolutions {
            let slot = &mut self.target_memory.slots[index];
            if drop {
                slot.id = None;
                slot.valid = false;
                self.target_memory.valid_count -= 1;
            } else if let Some(position) = refreshed {
                slot.position = position;
                slot.valid = true;
            } else {
                slot.valid = false;
            }
        }
    }

    /// Round-robin memory cycling - the oracle's `target_memory_cycle`
    /// (targeting-spec §8). Up to six probes from the cursor; empty slots
    /// are skipped; the first non-empty slot becomes active and its object
    /// the current target, stale memories included. Returns false when all
    /// slots are empty (current target becomes none).
    pub(super) fn memory_cycle(&mut self) -> bool {
        for probe in 0..TARGET_MEMORY_SLOTS {
            let index = (self.target_memory.cursor + probe) % TARGET_MEMORY_SLOTS;
            if let Some(id) = self.target_memory.slots[index].id {
                self.target_memory.active = index;
                self.target_memory.cursor = (index + 1) % TARGET_MEMORY_SLOTS;
                self.current_target = Some(id);
                return true;
            }
        }
        self.current_target = None;
        false
    }

    /// Break target lock - oracle Backspace semantics (targeting-spec §9).
    /// In memory mode with an occupied active slot, that slot is invalidated
    /// and the valid-memory count decremented. The target object's flags
    /// and the previous-target slot are deliberately not touched.
    pub(super) fn break_target_lock(&mut self) {
        if self.current_target.is_some() && self.tm_memory_mode {
            let active = self.target_memory.active;
            if self.target_memory.slots[active].id.is_some() {
                self.target_memory.slots[active].id = None;
                self.target_memory.slots[active].valid = false;
                self.target_memory.valid_count -= 1;
            }
        }
        self.current_target = None;
    }

    /// W waypoint cycling (targeting-spec §11): each consumed 0x20 quantum
    /// advances the player waypoint cursor by one. There is no backward
    /// direction; manual cycling can select a waypoint out of the route's
    /// linked order and capture progression continues from that index.
    fn advance_active_waypoint(&mut self) {
        let count = self.player_waypoints.len().min(10);
        if count == 0 {
            return;
        }
        self.active_waypoint += 1;
        if self.active_waypoint >= count {
            self.active_waypoint = 0;
        }
    }

    /// Apply weapon selection and the object-phase targeting bookkeeping that
    /// must complete before trigger evaluation and weapon-fire acceptance.
    /// `decay_paint_timers` gates the global every-8 object paint-timer
    /// sweep: multiplayer calls this once per player lane but the paint
    /// table is shared per-object state that must decay once per tick.
    pub(super) fn update_targeting_before_weapon_fire(
        &mut self,
        inputs: &SimInputs,
        oracle: Option<crate::replay::OracleControlFrame>,
        target_scan_events: u32,
        target_break: bool,
        decay_paint_timers: bool,
    ) {
        if let Some(frame) = oracle {
            if let Some(slot) = WeaponSlot::from_index(frame.weapon_class()) {
                self.selected_weapon = slot;
            }
            // Packed byte 7 carries absolute persistent targeting-mode bits;
            // bit 0x20 is the one-shot memory scan pulse and bit 0x10 the
            // target-break pulse for this frame.
            self.tm_memory_mode = frame.target_memory_mode();
            self.tm_priority_mode = frame.target_priority_mode();
            if frame.target_memory_scan() {
                self.tm_memory_scan_pending = true;
            }
        } else {
            // Airframe weapon restrictions bind at selection time too: a
            // disabled class cannot be directly selected, and cycling
            // skips past it. The stock Comanche mask is zero, which keeps
            // every input byte-identical to the unfiltered oracle cycle.
            // Ground composite loadouts derive the mask from the roster
            // weapon table instead: a slot with no weapon entry is
            // unselectable, so cycling only lands on systems the vehicle
            // actually carries (player-ground-vehicles spec §4.4).
            let disabled = match self.player_platform {
                crate::vehicle::PlayerPlatform::Ground(ground) => {
                    let mut mask = 0u8;
                    for slot in WeaponSlot::ALL {
                        if !ground.weapons.iter().any(|weapon| weapon.slot == slot) {
                            if let Some(bit) = weapon_toggle::for_weapon_slot(slot) {
                                mask |= bit;
                            }
                        }
                    }
                    mask
                }
                crate::vehicle::PlayerPlatform::Aircraft(_) => self.player_vehicle.disabled_weapons,
            };
            if let Some(slot) = inputs.weapon_select {
                if !slot.disabled_by(disabled) {
                    self.selected_weapon = slot;
                }
            }
            if inputs.weapon_cycle != 0 {
                self.selected_weapon = match self.player_platform {
                    // Ground cycling walks the roster weapon table itself:
                    // the wingman slot carries no toggle bit, so the mask
                    // path cannot keep the cycle inside the composite
                    // table the way it does for airframe restrictions.
                    crate::vehicle::PlayerPlatform::Ground(ground) if !ground.weapons.is_empty() => {
                        let position = ground
                            .weapons
                            .iter()
                            .position(|weapon| weapon.slot == self.selected_weapon)
                            .unwrap_or(0);
                        let count = ground.weapons.len() as i32;
                        let next = (position as i32 + inputs.weapon_cycle).rem_euclid(count);
                        ground.weapons[next as usize].slot
                    }
                    _ => self
                        .selected_weapon
                        .cycle_skipping_disabled(inputs.weapon_cycle, disabled),
                };
            }
        }
        // TM mode key logic (targeting-spec §6/§7). These are persistent
        // control-bit state transitions, not queued scan commands. Replay
        // frames already carry the resulting absolute byte-7 bits, so the
        // semantic key-transition path is live-input-only.
        if oracle.is_none() {
            if inputs.tm_heading {
                // O: clear both memory and priority bits.
                self.tm_memory_mode = false;
                self.tm_priority_mode = false;
            }
            if inputs.tm_priority {
                // P: set priority, clear memory.
                self.tm_priority_mode = true;
                self.tm_memory_mode = false;
            }
            if inputs.tm_toggle {
                // Q: if memory is clear, toggle priority; then clear memory.
                if !self.tm_memory_mode {
                    self.tm_priority_mode = !self.tm_priority_mode;
                }
                self.tm_memory_mode = false;
            }
            if inputs.tm_hold {
                // Plain Tab: set the persistent memory bit and the one-shot
                // immediate-rebuild bit.
                self.tm_memory_mode = true;
                self.tm_memory_scan_pending = true;
            }
            if inputs.tm_hold_modified {
                // Ctrl/Alt-Tab: memory bit only, no immediate rebuild.
                self.tm_memory_mode = true;
            }
        }
        // Oracle every-8 gate is DAT_00449b14 & 7 == 0 on the frame-top
        // mission tick = self.tick + 1 here (same compensation as the scan
        // drain below). The PLYR constructor's desired-lane seed
        // (00437d6a:33-37) survives records 0-7 and dies at the first
        // refresh - matching the captured 7cd80 transition at tick 8.
        if (self.tick + 1) & 7 == 0 {
            // Paint timers decrement in object behavior on the same every-8
            // cadence, independently of targeting mode. The guard makes zero
            // the natural saturation point.
            if decay_paint_timers {
                self.paint_timers.decay();
            }
            // Memory maintenance is the inner every-16 branch of that same
            // object-behavior cadence and precedes the cache refresh.
            if self.tm_memory_mode && (self.tick + 1) & 15 == 0 {
                self.memory_update();
            }
            self.refresh_owner_target_tracking();
        }
        if target_break {
            self.break_target_lock();
        }
        // Enter is a queued scan count in the oracle's packed control byte;
        // the object behavior consumes at most one scan every four ticks.
        // The oracle guard is DAT_00449b14 & 3 == 0 (caseD, 004aaaef) on the
        // frame-top mission tick - this sim increments at the tail of step,
        // so the object-phase tick here is self.tick + 1 (same compensation
        // as the cannon cadence).
        if target_scan_events != 0 {
            self.queued_target_scans = (self.queued_target_scans + target_scan_events).min(15);
        }
        // W waypoint-cycle counts (targeting-spec §11): semantic presses
        // queue here; packed replay/MP frames carry the same count in
        // record byte5's 0xe0 bits instead. The oracle byte holds at most
        // seven 0x20 quanta.
        if oracle.is_none() && inputs.waypoint_cycle_events != 0 {
            self.queued_waypoint_cycles = (self.queued_waypoint_cycles
                + inputs.waypoint_cycle_events.min(7) as u8)
                .min(7);
        }
        // caseD:611-619 / 004a7ec0:778 - the waypoint-cycle count parked
        // in record byte5's high bits drains one 0x20 step on this same
        // 4-tick cadence. The merge's `& 0xe0` keep retains the count
        // across generations; without the drain it latches forever.
        // Targeting-spec §11 decodes each drained quantum as a W
        // waypoint-cycle press advancing the player waypoint cursor.
        // Semantic presses drain through `queued_waypoint_cycles` when
        // no packed record is installed.
        if (self.tick + 1) & 3 == 0 {
            let mut consumed = false;
            if let Some(record) = self.oracle_control_record.as_mut() {
                if record.waypoint_cycle_bits() != 0 {
                    record.decrement_waypoint_cycle_bits();
                    consumed = true;
                }
            }
            if !consumed && self.queued_waypoint_cycles > 0 {
                self.queued_waypoint_cycles -= 1;
                consumed = true;
            }
            if consumed {
                self.advance_active_waypoint();
            }
        }
        if (self.tick + 1) & 3 == 0 && self.queued_target_scans > 0 {
            self.queued_target_scans -= 1;
            self.dispatch_target_scan();
            // Queued-scan post-dispatch copies the resulting live target
            // position and forces the tracking byte to 1 even in memory
            // mode. The next every-8 memory refresh may overwrite that byte
            // with the memory slot's LOS-valid value.
            if let Some(target) = self.current_target.and_then(|id| self.objects.get(id)) {
                self.owner_target_tracking.x = target.x;
                self.owner_target_tracking.z = target.z;
                self.owner_target_tracking.y = target.alt;
                self.owner_target_tracking.valid = 1;
            }
        }
        // The one-shot bit is consumed at the end of the targeting update:
        // rebuild memory, then cycle it once.
        if self.tm_memory_scan_pending {
            self.tm_memory_scan_pending = false;
            self.memory_scan();
            self.memory_cycle();
        }
        // Cannon target solution/servo chase run in the oracle object
        // behavior after target bookkeeping and before fire acceptance.
        // Stock desired-lane writes ride the every-8 visibility quantum
        // (frame-top tick = self.tick + 1, first landing at record 8); the
        // servo chase runs every tick regardless. Enhanced rockets refresh
        // their launch solution every 4 ticks instead: the tightly bounded
        // launch clamp makes a fresher solution useful without altering
        // stock timing.
        // Custom cannon profiles may also use a shorter refresh period;
        // non-cannon selections retain the oracle quantum so their shared
        // rocket reference solution is not retimed accidentally.
        let fire_control_write = if self.enhanced_rockets
            && self.selected_weapon == WeaponSlot::Rockets
        {
            (self.tick + 1) & 3 == 0
        } else if self.selected_weapon == WeaponSlot::Cannon {
            let period = i64::from(self.player_vehicle.cannon_fire_control_refresh_period.max(1));
            (self.tick + 1) % period == 0
        } else {
            (self.tick + 1) & 7 == 0
        };
        self.update_cannon_fire_control(fire_control_write);
    }

    /// Position the HUD/steering should track for the current target. This
    /// exposes the owner cache itself rather than reconstructing a live or
    /// active-memory position: oracle TD-box projection consumes the stale
    /// DAT_004aa6e0/004aa708/004aa730 triple, with existence controlled
    /// separately by the current-target link. The public tuple keeps the
    /// sim's `(x, altitude/y, z)` ordering.
    pub fn target_tracking_position(&self) -> Option<(i64, i64, i64)> {
        self.current_target?;
        Some((
            self.owner_target_tracking.x,
            self.owner_target_tracking.y,
            self.owner_target_tracking.z,
        ))
    }
}
