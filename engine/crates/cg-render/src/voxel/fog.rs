use super::POS_FRAC;

/// Per-scanline sky DDA step in the oracle's ramp accumulator units.
/// At the reference 4:3 geometry the oracle's aspect/trig chain reduces to
/// twice the horizontal angular tangent quantum, with the same integer
/// floor-before-doubling ordering.
/// Distance-fog row in the primary 64-level shade table. Rows 0x20..0x3f
/// are the oracle's haze half, with 0x20 identity and 0x3f maximum haze.
/// The exact oracle distance-to-level curve lives in the still-undecoded
/// column filler templates; this linear full-view-distance mapping preserves
/// the endpoints and table semantics without inventing a second color model.
pub(crate) fn distance_fog_level(dist_fp: i64, max_dist_cells: i32) -> u8 {
    let max_cells = (max_dist_cells.max(1)) as i64;
    let dist_cells = (dist_fp >> POS_FRAC).clamp(0, max_cells);
    (32 + dist_cells * 31 / max_cells) as u8
}

/// World-unit variant of the terrain marcher's distance-fog row selection,
/// shared by the object renderer so objects fade toward the haze in the
/// same grade as the ground they stand on. `dist_world` is planar camera
/// depth in raw world units (2^19 per cell); the march accumulator is in
/// 16.16 cell units of planar depth, so the conversion is a uniform >>3.
pub fn distance_fog_level_world(dist_world: i64, max_dist_cells: i32) -> u8 {
    distance_fog_level(dist_world >> 3, max_dist_cells)
}
