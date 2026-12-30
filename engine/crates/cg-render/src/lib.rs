//! Canonical software voxel renderer: heightfield raycaster, cloud-plane
//! layer, lighting tables, scanline painters. Pure CPU framebuffer output.
//!
//! Consumes scene data (heightfield, colormap, objects, camera) rather than
//! a pre-composited image, so alternative backends remain possible - but
//! this renderer is the definition of behavioral equivalence.
//!
//! Oracle anchors: voxel_heightfield_render 00429a39, cloud plane 0042cde1,
//! compositor painter-order flip, lighting builders 00419b2d/0041a5a9.
//! Implementation spec: `docs/specs/voxel-renderer-spec.md`.

pub mod camera;
pub mod draw2d;
pub mod effects;
pub mod palette;
pub mod parallel;
pub mod poly;
pub mod sky;
pub mod text;
pub mod terrain;
pub mod voxel;
pub mod weather;
pub mod world_load;

pub use camera::{normalized_terrain_depth, object_depth_scale_normalized, object_depth_scale_normalized_enhanced, oracle_projection, OracleProjection, ORACLE_FORWARD_STEP};
pub use palette::{
    adapt_color, adapt_palette, build_palette_adaptation_tables, build_palette_blend_table,
    build_primary_shade_table, build_secondary_shade_table, insert_protected_sky_ramp,
    PaletteMatcher, GAMMA_INVERSE, GAMMA_LINEAR, PALETTE_ADAPTATION_CURVE,
};
pub use terrain::{apply_oracle_character_detail_preprocessing, Terrain, TerrainCell, TerrainDetailTables, TerrainMipTables};
pub use sky::{
    cloud_inversion_byte, cloud_mip_from_scanline_quotient, cloud_plane_altitude,
    count_sun_flare_visible, project_celestial_billboard, project_sun_flare_billboard,
    render_celestial_object, render_starfield, render_sun_lens_flare, skygrad_dark_atmosphere,
    sun_flare_ghost_chain, sun_flare_glare_level, sun_flare_small_frame,
    sun_flare_visibility_samples, whiteout_level, CelestialBillboard, CloudLayer, SkyGradient,
    SunFlareGhost, SunLensFlareReport, CELESTIAL_DEPTH_KEY, CELESTIAL_ORACLE_DEPTH,
    STARFIELD_SEED_INIT, SUN_FLARE_ORACLE_DEPTH, SUN_FLARE_VISIBILITY_KEY,
};
pub use text::{
    draw_glyph_indexed, draw_text, draw_text_baseline, draw_text_baseline_indexed,
    draw_text_indexed, measure_text, TextCursor, TextError,
};
pub use voxel::{object_delta32, object_position32, render, render_full, render_full_profiled, render_full_profiled_with_pre_terrain, render_full_serial, render_full_serial_profiled, rotate_crop_frame, rotate_frame, roll_overscan_size, roll_overscan_viewport_geometry, shear_roll_forward_point, shear_roll_frame, shear_roll_viewport_into, sin32 as voxel_sin, cos32 as voxel_cos, Camera, Frame, RenderParams, VoxelRenderTiming, POS_FRAC, OBJECT_WORLD_WRAP};
pub use weather::{
    particle_count as weather_particle_count, rain_tier, snow_tier, RainTier, SnowTier,
    VisualRng as WeatherVisualRng, WeatherColors, WeatherSystem, WeatherViewport,
    RAIN_FALL_STEP, RAIN_RGB, SNOW_FALL_STEP, SNOW_RGB, VISUAL_RNG_SEED, WEATHER_NEAR_DEPTH,
    WEATHER_PARTICLE_CAPACITY, WEATHER_PARTICLE_COUNT_SMALL,
};
pub use world_load::{
    build_character_detail_entries, build_character_detail_entry_levels, load_atmosphere,
    load_terrain, load_terrain_request, palette_remap_table, remap_pixels, AtmosphereAssets,
    CharacterDetailEntries, TerrainAssetRequest,
};
