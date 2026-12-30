use super::cache::oracle_negative_mip_sample;
use super::cloud::{oracle_cloud_shear_error, render_cloud_plane_oracle};
use super::march::{
    add_march32, march_count, oracle_active_ray_mip_limit, oracle_march_height_seed,
    oracle_march_seed, oracle_ray_mip_threshold, sar_march32, shl_march32, wrap_march32,
    ROLL_DIRTY_LANE_TOTAL,
};
use super::parallel::{
    parallel_fill_u32, parallel_fill_u8, parallel_independent, parallel_independent_chunked,
};
use super::sky::{
    inverse_roll_screen_uv, lateral_from_screen_u_q16, oracle_roll_planar_basis,
    oracle_roll_raster, oracle_sky_row_step_precision,
    oracle_sky_scanline_geometry, oracle_sky_seed,
    planar_column_ray, planar_ray_from_lateral_trig, voxel_sky_depth_clear,
};
use super::{cos32, sin32, Camera, Frame, POS_FRAC, RenderParams, VoxelRenderTiming};
use crate::sky::{cloud_mip_from_scanline_quotient, CloudLayer, SkyGradient, CLOUD_TRANSPARENT};
use crate::terrain::Terrain;

/// Render one frame of terrain into `frame` - no atmosphere.
pub fn render(frame: &mut Frame, terrain: &Terrain, camera: &Camera, params: &RenderParams) {
    render_full(frame, terrain, camera, params, None, None)
}

/// Render terrain plus optional sky gradient and cloud layer.
/// Pass order mirrors the oracle's compositor: sky clears the frame,
/// terrain fills over it, clouds blend over everything.
pub fn render_full(
    frame: &mut Frame,
    terrain: &Terrain,
    camera: &Camera,
    params: &RenderParams,
    sky: Option<&SkyGradient>,
    clouds: Option<&CloudLayer>,
) {
    render_full_profiled(frame, terrain, camera, params, sky, clouds);
}

/// `render_full` plus a pass-level timing breakdown for benchmark harnesses.
pub fn render_full_profiled(
    frame: &mut Frame,
    terrain: &Terrain,
    camera: &Camera,
    params: &RenderParams,
    sky: Option<&SkyGradient>,
    clouds: Option<&CloudLayer>,
) -> VoxelRenderTiming {
    render_full_impl(frame, terrain, camera, params, sky, clouds, true, None)
}

/// Profiled renderer with a caller pass inserted immediately after the
/// oracle sky clear and before terrain/cloud compositing. Celestial rendering
/// uses this slot: terrain later occludes stars and the moon naturally even
/// though the celestial painters themselves perform no depth tests.
pub fn render_full_profiled_with_pre_terrain(
    frame: &mut Frame,
    terrain: &Terrain,
    camera: &Camera,
    params: &RenderParams,
    sky: Option<&SkyGradient>,
    clouds: Option<&CloudLayer>,
    pre_terrain: &mut dyn FnMut(&mut Frame),
) -> VoxelRenderTiming {
    render_full_impl(frame, terrain, camera, params, sky, clouds, true, Some(pre_terrain))
}

/// Serial counterpart of `render_full_profiled` for single-threaded
/// benchmark harnesses. Executes the identical serial pass order as
/// `render_full_serial` and returns the same pass-level timing breakdown.
pub fn render_full_serial_profiled(
    frame: &mut Frame,
    terrain: &Terrain,
    camera: &Camera,
    params: &RenderParams,
    sky: Option<&SkyGradient>,
    clouds: Option<&CloudLayer>,
) -> VoxelRenderTiming {
    render_full_impl(frame, terrain, camera, params, sky, clouds, false, None)
}

/// Serial-reference renderer retained for determinism validation and for
/// diagnosing thread-scheduling artifacts. Production rendering uses the
/// parallel implementation; both execute identical per-column/per-row math.
pub fn render_full_serial(
    frame: &mut Frame,
    terrain: &Terrain,
    camera: &Camera,
    params: &RenderParams,
    sky: Option<&SkyGradient>,
    clouds: Option<&CloudLayer>,
) {
    render_full_impl(frame, terrain, camera, params, sky, clouds, false, None);
}

fn render_full_impl(
    frame: &mut Frame,
    terrain: &Terrain,
    camera: &Camera,
    params: &RenderParams,
    sky: Option<&SkyGradient>,
    clouds: Option<&CloudLayer>,
    parallel: bool,
    mut pre_terrain: Option<&mut dyn FnMut(&mut Frame)>,
) -> VoxelRenderTiming {
    let mut timing = VoxelRenderTiming::default();
    let setup_start = std::time::Instant::now();
    let width = frame.width as i64;
    let height = frame.height as i64;
    let projection_width = if params.projection_width > 0 {
        params.projection_width
    } else {
        width
    };
    let projection_height = if params.projection_height > 0 {
        params.projection_height
    } else {
        height
    };
    let viewport_x = if params.viewport_width == 0 { 0 } else { params.viewport_x };
    let viewport_y = if params.viewport_height == 0 { 0 } else { params.viewport_y };
    let viewport_width = if params.viewport_width == 0 { width } else { params.viewport_width };
    let viewport_height = if params.viewport_height == 0 { height } else { params.viewport_height };
    let optical_viewport_height = if params.optical_viewport_height > 0 {
        params.optical_viewport_height
    } else {
        viewport_height
    };
    // A degenerate cockpit aperture has no oracle work to reproduce. The
    // guard is also a memory-safety invariant for the lane partition below:
    // signed lane counts are converted to usize, so a negative width would
    // otherwise become an enormous parallel extent.
    if width <= 0 || height <= 0 || viewport_width <= 0 || viewport_height <= 0 {
        return timing;
    }
    let viewport_bottom = viewport_y + viewport_height;
    let viewport_top_clip = viewport_y.max(0);
    let viewport_bottom_clip = viewport_bottom.min(height);
    // AX/AY are display-mode aspect corrections, so this projection chain
    // consumes the full framebuffer dimensions even when the cockpit world
    // viewport is vertically clipped. Viewport height enters the centered
    // ray seeds below, not the aspect ratio.
    let projection = if params.enhanced_projection_precision {
        crate::camera::presentation_projection_enhanced(
            projection_width,
            projection_height,
            params.fov_num,
            params.fov_den,
            camera.roll,
        )
    } else {
        crate::camera::presentation_projection(
            projection_width,
            projection_height,
            params.fov_num,
            params.fov_den,
            camera.roll,
        )
    };
    let terrain_pitch_ca = crate::camera::terrain_pitch_ray_height(
        projection.forward_step,
        params.camera_pitch,
    ) as i64;

    // Sky/depth clear. The oracle computes one packed byte pair per scanline
    // from the same vertical-ray DDA domain used by the raycasters. Lower
    // half-step transition spans write two adjacent ramp bytes in repeating
    // four-pixel groups (`H,H,L,L` in little-endian memory), with the byte
    // order swapped on alternate scanlines - a 2×2 ordered-dither pattern.
    // At 4:3 the fixed-point row step reduces to twice the horizontal FOV
    // tangent divided into screen columns - in the default 90°/320-pixel case
    // exactly 2*floor(0x20000/320)=0x332 per row.
    // The oracle never clears the indexed framebuffer between frames:
    // FUN_004560b0 only resets a flag, and voxel_sky_depth_clear itself
    // early-returns when its scanline accumulator goes negative and leaves
    // Bresenham-carry gaps in the sheared walk. Pixels it does not write
    // therefore retain the previous frame's bytes - the persistence is what
    // keeps sky rows stable while banked or at extreme pitch. Only the
    // degenerate no-atmosphere fallback still wants a defined black field.
    if sky.is_none() {
        parallel_fill_u8(&mut frame.pixels, 0, parallel);
    }
    if let Some(sky) = sky {
        let sky_row_step = oracle_sky_row_step_precision(
            projection_width,
            projection_height,
            projection_width,
            params.fov_num,
            params.fov_den,
            camera.roll,
            params.enhanced_projection_precision,
        );
        // Byte decode of voxel_sky_depth_clear (0042de7d): the oracle writes
        // one sheared scanline per accumulator iteration. The group walk's
        // Bresenham carry (DAT_0042cba4 into the shared error word) drops the
        // write cursor one pitch row AND consumes an extra group slot, so the
        // right tail of each scanline is left unwritten and band boundaries -
        // including the alternating byte parity - shear with roll instead of
        // staying screen-horizontal. Pixel (x,y) is written by iteration
        // y + leading + 1 - d(x), where d(x) is the carry staircase.
        let sky_shear_error =
            oracle_cloud_shear_error(projection_width, projection_height, &projection);
        // DAT_0042988e for this pass is DAT_004298ca + 3*DAT_0042989a:
        // camera_ray_setup runs with DAT_00429932 == 0, and the skyprobe
        // oracle capture verifies 2988e = 8696 = 7472 + 3*408. The earlier
        // reading that 29932 is -3<<16 for the sky clear is wrong; the
        // captured value folds the three-quanta correction in.
        let camera_centered_ray = terrain_pitch_ca + 3 * i64::from(projection.s);
        let (sky_scanline_count, leading_sky_rows) =
            oracle_sky_scanline_geometry(viewport_width, viewport_height, sky_shear_error);
        let sky_seed = oracle_sky_seed(
            camera_centered_ray,
            sky_scanline_count,
            sky_row_step,
        );
        voxel_sky_depth_clear(
            &mut frame.pixels,
            width,
            viewport_x,
            viewport_y,
            viewport_width,
            viewport_height,
            sky_shear_error,
            sky_scanline_count,
            leading_sky_rows,
            sky_seed,
            sky_row_step,
            |accumulator| sky.ordered_pair_at_dda(accumulator),
        );
    }
    parallel_fill_u32(&mut frame.depth, u32::MAX, parallel);
    if let Some(pass) = pre_terrain.as_deref_mut() {
        pass(frame);
    }
    timing.setup_sky = setup_start.elapsed();

    let render_terrain_pass = |frame: &mut Frame, parallel: bool| {
        let tangent_quantum = projection.q as i64;
        let row_quantum = projection.s as i64;
        let sin_yaw = sin32(camera.angle);
        let cos_yaw = cos32(camera.angle);
        // Terrain columns are independent by construction: each column owns
        // its x/z march state and writes only byte indices ending at that
        // column. No frontier or depth value crosses a column boundary, so a
        // strided thread partition is deterministic. Raw pointers stay
        // confined to this disjoint-write implementation; safe mutable slices
        // cannot express a columnar partition of row-major storage.
        let pixels_base = frame.pixels.as_mut_ptr() as usize;
        let depth_base = frame.depth.as_mut_ptr() as usize;
        // Byte evidence B3: the oracle terrain filler writes the low byte of
        // the packed terrain cell dword directly. Distance/haze grading is
        // already baked into the terrain mip colors; there is no per-pixel
        // shade-table lookup in the voxel fill loop.
        // Oracle roll architecture: the composite focal/shear transform is
        // consumed while constructing ray seeds. No finished-frame warp is
        // involved. The terrain x/z rays are STRAIGHT per-column rays: the
        // byte-decoded per-column advance at 0042a407..0042a421 is three
        // memory-add instructions patched with frame constants DAT_004298d2/
        // da/a2, which derive only from the horizontal projection seed, the
        // roll cosine, and yaw trig (0042c7e2..0042c7fa). No terrain height,
        // vertical screen coordinate, or iterative feedback enters the x/z
        // step vectors. Roll's vertical coupling is carried by the
        // ray-height/screen hybrid below, not by the x/z ray.
        let signed_roll = camera.roll as i32;
        let clamped_roll = signed_roll.clamp(-570425344, 570425344);
        let direct_roll = clamped_roll != 0;
        let center_x = viewport_x + (viewport_width >> 1);
        let center_y = viewport_y + (viewport_height >> 1);
        // Oracle rolled-column screen/ray hybrid. Unlike the earlier
        // inverse-projection approximation, the byte-decoded renderer
        // centers its rays across the shear-extended column span and walks a
        // packed 8.8 framebuffer offset upward by `DAT_004298b6`.
        let roll_raster = oracle_roll_raster(
            projection_width,
            projection_height,
            viewport_width,
            viewport_height,
            &projection,
        );
        let optical_roll_raster = oracle_roll_raster(
            projection_width,
            projection_height,
            viewport_width,
            optical_viewport_height,
            &projection,
        );
        // Byte-decoded planar ray family at 0042c7e2..0042c7fa and its
        // shear-centering at 0042c8a0..0042c8c2. The oracle does not
        // normalize each pinhole direction: forward x/z carry the unscaled
        // V trig terms, while each column adds the unscaled A92 lateral
        // trig terms. Normalizing directions shortens the forward advance
        // at off-center columns and corrupts the distance/vertical-fill
        // ratio under roll.
        let double_roll_cos = (projection.roll_cos31 as u32).wrapping_mul(2) as u64;
        let q_spread_high = (((projection.q as u32 as u64) * double_roll_cos) >> 32) as i64;
        let lateral_quantum = (q_spread_high * projection.forward_step as i64) >> 16;
        let forward_step = projection.forward_step as i64;
        // The oracle camera registers carry amplitude-2^31 trig, while this
        // renderer's shared CORDIC helper carries amplitude 2^30. The byte
        // basis helper intentionally uses oracle units (its controlled-capture
        // regression passes captured registers directly), so double the helper
        // outputs here rather than weakening the byte-exact helper contract.
        // Without this conversion every rolled ray advanced at half planar
        // speed while the S distance accumulator kept full speed, making the
        // depth buffer report roughly twice the actual forward depth.
        let (oracle_forward_x, oracle_forward_z, oracle_lateral_x, oracle_lateral_z) =
            oracle_roll_planar_basis(sin_yaw * 2, cos_yaw * 2, forward_step, lateral_quantum);
        // The oracle centers rolled rays across the clipping aperture because
        // its clipping aperture is also the optical aperture. Chin-window
        // presentation deliberately separates those rectangles. Coverage and
        // clipping therefore consume `roll_raster` (the extended aperture),
        // while the ray-center coordinate comes from the same byte-decoded
        // center chain evaluated at the unextended optical aperture. The
        // vertical correction keeps the extended bottom seed exactly
        // `optical_extra_rows` scanline quanta below the unextended bottom
        // seed; after those extra upward fill steps, overlap rows consume the
        // same ray slope independent of roll cosine and row-count parity.
        let optical_center_half_delta_rows =
            (viewport_height >> 1) - (optical_viewport_height >> 1);
        let optical_extra_rows = viewport_height - optical_viewport_height;
        let optical_center_delta_ray = optical_center_half_delta_rows * row_quantum;
        let optical_bottom_rows = optical_extra_rows - optical_center_half_delta_rows;
        let optical_vertical_seed_correction =
            ((optical_center_delta_ray * projection.roll_cos31 as i64) >> 31)
                - optical_bottom_rows * row_quantum;
        let center_multiplier = optical_roll_raster.e6 - 1; // DAT_0042992e is zero here.
        let ray_horizontal_center_q16 = optical_roll_raster.horizontal_center_q16;
        let oracle_base_x = oracle_forward_x - ((oracle_lateral_x * center_multiplier) >> 17);
        let oracle_base_z = oracle_forward_z - ((oracle_lateral_z * center_multiplier) >> 17);
        let (col_start, col_count) = if direct_roll {
            (0, roll_raster.column_count)
        } else {
            (viewport_x, viewport_width)
        };
        // The runtime MMX column epilogue advances DAT_00429960/64/68 and
        // increments DAT_0042991a once, then tests bit zero of that counter.
        // Odd counts jump straight back to the mutation block, so only even
        // mutation slots dispatch a ray. Each dispatched lane owns a horizontal
        // pixel pair; this is the oracle's half-horizontal-rate terrain
        // interleave, not an optional performance detail.
        // The even-slot pair interleave is part of the active MMX marcher
        // itself, not a rolled-frame special case. Zero roll uses the same
        // counter epilogue and word-sized hit writes; only the shear seed
        // clipping is absent.
        let render_lane_count = (col_count + 1) / 2;
        // Per-frame initial ray-mip threshold DAT_00429984 in oracle signed
        // distance-accumulator units. Frame-invariant - no per-column or
        // per-sample term - so it is hoisted out of the column partition.
        let initial_ray_mip_threshold = oracle_ray_mip_threshold(
            row_quantum,
            params.mip_quality,
            projection.roll_cos31,
        );
        // Enhanced-only screen-space LOD: distance (in the ray-mip
        // threshold's signed accumulator units) beyond which sub-cell
        // negative-mip refinement is truncated and the ray fast-forwards to
        // mip 0. Zero disables the mechanism; the oracle ladder is then
        // bit-exact. The cap distance mirrors the cap quality's natural
        // mip -1 -> 0 crossing, so sub-cell detail survives exactly as far
        // as it would at that quality and no farther - nearby terrain is
        // untouched because the test is purely distance-driven.
        let negative_mip_cap_dist = if params.negative_mip_cap_quality != 0
            && params.negative_mip_cap_quality < params.mip_quality
        {
            let cap_initial_threshold = oracle_ray_mip_threshold(
                row_quantum,
                params.negative_mip_cap_quality,
                projection.roll_cos31,
            );
            wrap_march32(cap_initial_threshold << 4)
        } else {
            0
        };

        // Rolled-lane seed extraction. The seed/clip computation below is a
        // pure function of the frame constants and the lane column - no
        // terrain data enters it - so it is hoisted out of the render lanes
        // and computed up front. Besides removing duplicated work, the seed
        // positions determine exactly which lanes can write adjacent linear
        // framebuffer offsets: both lanes drift by the identical `-b6` per
        // fill scanline, so their linear-position difference is constant for
        // the whole column. Writes cover floor(P/256) and floor(P/256)+1;
        // two lanes therefore share a pixel only when their seed difference
        // is strictly inside ±2 pixels (±512 in 8.8). Exactly-2-pixel
        // spacing tiles without overlap because the floor positions shift by
        // exactly 2 for any fractional part.
        struct RollLaneSeed {
            hstep: i64,
            screen_hybrid: i64,
            screen_end: i64,
            frontier: i64,
        }
        let horizon_center_term_roll =
            ((camera.horizon as i64 - center_y) * row_quantum * projection.roll_cos31 as i64) >> 31;
        // Positive shear normalizes the expanded column span at its bottom-row
        // end, so bottom-only extension telescopes away in the upward fill
        // walk. Negative shear instead normalizes at the opposite end: the
        // same lane index would otherwise move in the original aperture by
        // the shear accumulated over the added bottom rows. Reanchor both
        // coupled accumulators; the ray-center coordinate stays optical.
        let negative_shear_origin_correction = if roll_raster.b2 < 0 {
            -optical_extra_rows * roll_raster.b2
        } else {
            0
        };
        let compute_roll_seed = |column: i64| -> Option<RollLaneSeed> {
            let mut height_step = terrain_pitch_ca
                + horizon_center_term_roll
                + optical_vertical_seed_correction
                - (viewport_height >> 1) * row_quantum
                - ((roll_raster.a2 * center_multiplier) >> 17)
                + column * roll_raster.a2;
            let bottom_row = viewport_y + viewport_height - 1;
            let mut screen_hybrid_pos = (((bottom_row * width) + viewport_x) << 8)
                + roll_raster.aa
                + negative_shear_origin_correction
                + (column << 8);
            let top_hybrid = (viewport_y * width) << 8;
            // The final clip limit is DAT_004299c0 << 8 - viewport WIDTH,
            // not height. The accumulator being clipped is the horizontal
            // shear phase; using the height here incorrectly discards the
            // right-hand half of banked frames.
            let horizontal_phase_limit = viewport_width << 8;
            let mut shear_phase =
                roll_raster.a6 + negative_shear_origin_correction + (column << 8);
            if shear_phase < 0 {
                if roll_raster.b2 <= 0 {
                    return None;
                }
                loop {
                    height_step = wrap_march32(height_step.wrapping_add(row_quantum));
                    screen_hybrid_pos -= roll_raster.b6;
                    if screen_hybrid_pos < top_hybrid {
                        return None;
                    }
                    shear_phase += roll_raster.b2;
                    if shear_phase >= 0 {
                        break;
                    }
                }
            }
            if shear_phase >= roll_raster.e2 {
                if roll_raster.b2 >= 0 {
                    return None;
                }
                loop {
                    height_step = wrap_march32(height_step.wrapping_add(row_quantum));
                    screen_hybrid_pos -= roll_raster.b6;
                    if screen_hybrid_pos < top_hybrid {
                        return None;
                    }
                    shear_phase += roll_raster.b2;
                    if shear_phase < roll_raster.e2 {
                        break;
                    }
                }
            }
            shear_phase -= roll_raster.ae;
            // The end clipping recurrence uses the oracle's unsigned `jb`
            // comparison in a wrapping 32-bit accumulator. For negative shear
            // the terminal event is therefore the downward zero wrap (which
            // becomes a huge unsigned value), not signed progression toward
            // the positive width limit. Missing that wrap lets columns fill
            // all the way to the top of the sky as vertical streaks.
            let phase_unsigned = (shear_phase as i32) as u32;
            let limit_unsigned = (horizontal_phase_limit as i32) as u32;
            if phase_unsigned >= limit_unsigned {
                return None;
            }
            let mut phase_unsigned = phase_unsigned;
            let shear_step_unsigned = (roll_raster.b2 as i32) as u32;
            let mut screen_end_pos = screen_hybrid_pos;
            loop {
                screen_end_pos -= roll_raster.b6;
                // Oracle 00429466..0042946e uses signed `jle`: equality with
                // the top hybrid terminates the walk immediately. A strict
                // less-than would burn one extra B6 step and leave
                // screen_end a full row-quantum too low.
                if screen_end_pos <= top_hybrid {
                    break;
                }
                phase_unsigned = phase_unsigned.wrapping_add(shear_step_unsigned);
                if phase_unsigned >= limit_unsigned {
                    break;
                }
            }
            let screen_end = screen_end_pos;
            let seed_pixel = screen_hybrid_pos >> 8;
            let frontier = seed_pixel.div_euclid(width) + 1;
            Some(RollLaneSeed { hstep: height_step, screen_hybrid: screen_hybrid_pos, screen_end, frontier })
        };
        // Pre-pass: lane seeds plus the exact static overlap analysis.
        // `lane_clean[i]` is true when no other lane's seed sits within the
        // ±2-pixel shared-write window. Clean lanes are write-disjoint from
        // every lane in the frame - including other clean lanes - so their
        // scheduling order cannot affect a byte. Dirty lanes re-run serially
        // in oracle column order after the parallel pass, which reproduces
        // the oracle's column-order alias resolution exactly: dirty lanes
        // can only overlap other dirty lanes.
        let lane_seed_data: Vec<Option<RollLaneSeed>> = if direct_roll {
            let mut seeds: Vec<Option<RollLaneSeed>> = Vec::with_capacity(render_lane_count as usize);
            for index in 0..render_lane_count {
                seeds.push(compute_roll_seed(col_start + index * 2));
            }
            seeds
        } else {
            Vec::new()
        };
        let lane_clean: Vec<bool> = if direct_roll {
            // Overlap search in sorted seed order: a lane can only share
            // writes with lanes whose seeds sit within ±512 (2 pixels in
            // 8.8), so after sorting, only a short forward scan per lane is
            // needed. Overlap is symmetric, so dirty marks propagate to
            // both lanes of every close pair.
            let mut sorted: Vec<(i64, usize)> = lane_seed_data
                .iter()
                .enumerate()
                .filter_map(|(index, seed)| seed.as_ref().map(|lane| (lane.screen_hybrid, index)))
                .collect();
            sorted.sort_unstable();
            let mut clean = vec![true; lane_seed_data.len()];
            for start in 0..sorted.len() {
                let (pi, i) = sorted[start];
                let mut scan = start + 1;
                while scan < sorted.len() && sorted[scan].0 - pi < 512 {
                    let (_, j) = sorted[scan];
                    clean[i] = false;
                    clean[j] = false;
                    scan += 1;
                }
            }
            clean
        } else {
            Vec::new()
        };
        let render_column = |col_index: usize| {
        // Variant A starts DAT_0042991a at zero and dispatches that first
        // mutation slot immediately; the interleave epilogue then skips odd
        // counters. Oracle lanes are therefore EVEN columns 0,2,4,..., each
        // writing that byte and its right neighbor. There is no pair-center
        // +1 in either the planar ray seed or the screen-hybrid cursor.
        let column = col_start + (col_index as i64) * 2;
        let offset_x_q16 = (column - center_x) << 16;

        // Oracle horizontal ray seed. In the oracle the shear-expanded clipping
        // span is also the optical aperture; `ray_horizontal_center_q16` above
        // carries that byte-decoded center from the selected optical aperture
        // when a chin window separates the two rectangles. The horizontal
        // tangent coefficient is then contracted by
        // roll cosine, the DAT_00429892 chain. Zero roll retains the legacy
        // exact integer-column path.
        let hybrid_u_q16 = if direct_roll {
            (column << 16) - ray_horizontal_center_q16
        } else {
            offset_x_q16
        };
        let canonical_u_q16 = if direct_roll {
            (hybrid_u_q16 * projection.roll_cos31 as i64) >> 31
        } else {
            offset_x_q16
        };
        let (step_x, step_z) = if direct_roll {
            (
                oracle_base_x + column * oracle_lateral_x,
                oracle_base_z + column * oracle_lateral_z,
            )
        } else {
            let lateral_q16 = lateral_from_screen_u_q16(canonical_u_q16, viewport_width, tangent_quantum);
            let (dir_x, dir_z) = planar_ray_from_lateral_trig(sin_yaw, cos_yaw, lateral_q16);
            ((dir_x * forward_step) >> 30, (dir_z * forward_step) >> 30)
        };

        // Byte-decoded bottom ray-height slope seed: `camera_ray_setup`
        // computes DAT_00429896 = DAT_004298ca + (DAT_00429932*S)>>16, then
        // 0042c9c2..0042c9e0 subtracts (DAT_004299c4>>1)*S - the half viewport
        // height in scanline quanta - and (iVar5*A2)>>17 with
        // iVar5 = 2*DAT_0042992e + e6 - 1 (DAT_0042992e is zero for this
        // viewport). The per-frame marcher call runs with DAT_00429932 == 0.
        // The horizon term preserves the reimplementation's external
        // zero-pitch reference-row interface; in the oracle forward viewport
        // it is the viewport center and nets to zero here.
        // The rolled half of this seed chain - including the vertical-FOV/
        // shear seed clipping at 00429bb4..00429bfe - is a pure function of
        // the frame constants and now runs in the pre-pass above; the lane
        // consumes the identical values from `lane_seed_data`.
        let (mut height_step, mut screen_hybrid_pos, screen_end, mut frontier) = if direct_roll {
            let Some(seed) = lane_seed_data[col_index].as_ref() else {
                return;
            };
            (seed.hstep, seed.screen_hybrid, seed.screen_end, seed.frontier)
        } else {
            let horizon_center_term =
                ((camera.horizon as i64 - center_y) * row_quantum * projection.roll_cos31 as i64) >> 31;
            let bottom_term = (viewport_bottom - center_y) * row_quantum;
            (
                terrain_pitch_ca + horizon_center_term - bottom_term,
                0i64,
                0i64,
                viewport_bottom_clip,
            )
        };

        // Native oracle march units: x/z positions and ray height are raw
        // world units <<3. One terrain cell is therefore 2^22 horizontal
        // units, one unscaled fine forward step is ORACLE_FORWARD_STEP
        // (exactly 1/32 cell of planar forward depth), and one distance unit
        // is one S quantum per unscaled fine step.
        // DAT_0041be40/44/48 are dword registers in the oracle. Canonicalize
        // the shifted seeds before the first probe, not only after the first
        // advance: mission camera coordinates near the signed 32-bit edge
        // otherwise leak bit-32+ residue into the initial cell indices.
        let mut march_x = oracle_march_seed(camera.x);
        let mut march_z = oracle_march_seed(camera.z);
        let mut ray_height = oracle_march_height_seed(camera.alt);
        let mut distance_accumulator = 0i64;
        let mut ray_mip_threshold = initial_ray_mip_threshold;
        let mut ray_mip: i32 = -5;
        // The oracle patches the static `cmp al,0fH` immediate in every march
        // variant with the dword at 004291ac. The patcher instructions are
        // byte-explicit: 00429318/0042931d write it to 004296bb in the active
        // MMX variant, with equivalent stores at 00429ac0/00429ac5,
        // 00429fbd/00429fc2, and 0042a4cf/0042a4d4 in the other templates.
        // That dword's initialized value is 7 and has no write xrefs. The
        // DAT_0041be24 patcher writes only the terrain-index shift counts,
        // not this control-state immediate. Positive states therefore run 0
        // through 6; reaching signed state 7 is the oracle horizon.
        let oracle_ray_mip_limit = oracle_active_ray_mip_limit();
        let coarsest_mip_level = terrain.mips.len() - 1;

        // Detailed sampler for the current signed ray-mip state. Negative
        // states use the oracle cache-block refinement of level zero; zero and
        // positive states sample the terrain pyramid directly. Positive pyramid
        // indices stop at the last generated plane when the oracle pointer
        // repatch chain has no replacement entry.
        let sample_at = |sample_x: i64, sample_z: i64, mip_level: i32| -> u32 {
            if mip_level < 0 {
                march_count(2);
                oracle_negative_mip_sample(terrain, sample_x, sample_z, mip_level)
            } else {
                march_count(3);
                let level = (mip_level as usize).min(coarsest_mip_level);
                let cell_x = ((sample_x >> 22) as i32) >> level;
                let cell_z = ((sample_z >> 22) as i32) >> level;
                terrain.sample(cell_x, cell_z, level)
            }
        };
        // Conservative fast-forward sampler at 004295ab/0042965a. Its shift
        // bytes are two pyramid levels coarser than the detailed sampler. At
        // nonpositive control states the bytes remain their mip-2 column-setup
        // values; positive state m therefore probes mip m+2. This maximum-height
        // probe is intentionally approximate in time as well as space: the
        // oracle consumes its skip/backtrack outcome, rather than treating it
        // as a transparent performance optimization.
        let sample_fast_forward = |sample_x: i64, sample_z: i64, mip_level: i32| -> u32 {
            march_count(4);
            let level = if mip_level <= 0 {
                2usize
            } else {
                (mip_level as usize) + 2
            }
            .min(coarsest_mip_level);
            let cell_x = ((sample_x >> 22) as i32) >> level;
            let cell_z = ((sample_z >> 22) as i32) >> level;
            terrain.sample(cell_x, cell_z, level)
        };
        // Note: 004295ab's `add eax,ebx` after the psrlq index makes the
        // phase-0 probe's flat table index literally z*256+2*x, but feeding
        // that doubled-x index into a plain row-major mip-2 plane REGRESSED
        // the loop eval (19352 -> 20891): the oracle's probe table must be
        // laid out so the doubled index still resolves to the same logical
        // cell. Keep the plain per-axis sample here.
        let mut distance_step = row_quantum;
        let mut hit_cell = None;
        // Per-mip fine planar advance. The oracle multiplies the patched
        // step constants by the mip scale at every advance; the scale is a
        // power of two that changes only at signed ray-mip transitions, so
        // one wrapping shift per transition tracks the identical low 32 bits
        // the march additions consume. `ray_mip` starts at -5, where the
        // scale is exactly one.
        let mut fine_adv_x = step_x;
        let mut fine_adv_z = step_z;
        // Control-flow phases of the active MMX marcher:
        // 0 = conservative fast test at the current position (004295ab);
        // 1 = detailed dispatch sample at the current position;
        // 2 = one detailed advance after a detailed miss, then fast test;
        // 3 = one detailed advance after a fill, then detailed dispatch.
        let mut march_phase = 0u8;
        while frontier > viewport_top_clip {
            if hit_cell.is_none() {
                let mut terminate_column = false;
                let mut detailed_cell = None;
                'march_control: loop {
                    if march_phase == 2 || march_phase == 3 {
                        // Oracle detailed-step order is distance, ray height,
                        // overflow test, threshold test/planar advance. Both
                        // height_step and distance_step are live scaled registers.
                        march_count(1);
                        distance_accumulator = wrap_march32(distance_accumulator.wrapping_add(distance_step));
                        let (next_ray_height, ray_height_overflow) = add_march32(ray_height, height_step);
                        ray_height = next_ray_height;
                        if ray_height_overflow {
                            terminate_column = true;
                            break 'march_control;
                        }
                        march_x = wrap_march32(march_x.wrapping_add(fine_adv_x));
                        march_z = wrap_march32(march_z.wrapping_add(fine_adv_z));
                        if negative_mip_cap_dist != 0
                            && ray_mip < 0
                            && (distance_accumulator as i32 as u32) > (negative_mip_cap_dist as i32 as u32)
                        {
                            // Enhanced-only LOD fast-forward: the remaining
                            // negative octaves are batched into one wrapping
                            // shift chain. Wrapping shifts lose the same high
                            // bits whether applied singly or batched, so this
                            // matches what the ladder would have computed at
                            // mip 0 had every intermediate transition fired.
                            let negative_mip_shift = (-ray_mip) as u32;
                            ray_mip = 0;
                            ray_mip_threshold = wrap_march32(initial_ray_mip_threshold << 5);
                            height_step = wrap_march32(height_step << negative_mip_shift);
                            distance_step = wrap_march32(distance_step << negative_mip_shift);
                            fine_adv_x = fine_adv_x.wrapping_shl(negative_mip_shift);
                            fine_adv_z = fine_adv_z.wrapping_shl(negative_mip_shift);
                            march_phase = 0;
                        } else if (distance_accumulator as i32 as u32) > (ray_mip_threshold as i32 as u32) {
                            ray_mip += 1;
                            if ray_mip >= oracle_ray_mip_limit {
                                terminate_column = true;
                                break 'march_control;
                            }
                            ray_mip_threshold = wrap_march32(ray_mip_threshold << 1);
                            height_step = wrap_march32(height_step << 1);
                            distance_step = wrap_march32(distance_step << 1);
                            fine_adv_x = fine_adv_x.wrapping_shl(1);
                            fine_adv_z = fine_adv_z.wrapping_shl(1);
                            march_phase = 0;
                        } else {
                            march_phase = if march_phase == 2 { 0 } else { 1 };
                        }
                        continue 'march_control;
                    }

                    if march_phase == 0 {
                        let fast_sample = sample_fast_forward(march_x, march_z, ray_mip);
                        if (fast_sample as i32) >= ray_height as i32 {
                            march_phase = 1;
                            continue 'march_control;
                        }

                        // Coarse scan at 004295ab/004295ce. The `shl/sar ebp`
                        // immediate bytes in the oracle template are patched
                        // with the same mip-dependent ratio as the horizontal
                        // and distance probes (00429b3e..00429b60 and
                        // 00429edc..00429eea); the static byte 4 in the binary
                        // is not the runtime shift. Nonpositive states keep
                        // the initial 128-fine-step probe, whose ratio halves
                        // at each negative transition; positive states keep it
                        // at four current fine steps. Only completed misses
                        // charge coarse distance; a potential hit is
                        // backtracked one probe and exactly one detailed step is
                        // then dispatched without a threshold test.
                        let coarse_ratio_shift = if ray_mip <= 0 { 2 - ray_mip } else { 2 } as u32;
                        let fine_step_scale = 1i64 << (ray_mip + 5);
                        let coarse_step_scale = fine_step_scale << coarse_ratio_shift;
                        // The oracle mutates ebp itself with `shl ebp,cl` for
                        // the coarse scan and restores that same live register
                        // with `sar ebp,cl` on hit/backtrack or mip transition.
                        // Keeping the two shifts on the live value preserves
                        // the oracle's 32-bit high-bit loss; an algebraically
                        // scaled local would incorrectly retain those bits.
                        height_step = shl_march32(height_step, coarse_ratio_shift);
                        let coarse_height_step = height_step;
                        let coarse_distance_step = wrap_march32((distance_step as i32).wrapping_shl(coarse_ratio_shift) as i64);
                        loop {
                            march_count(0);
                            march_x = wrap_march32(march_x.wrapping_add(step_x * coarse_step_scale));
                            march_z = wrap_march32(march_z.wrapping_add(step_z * coarse_step_scale));
                            ray_height = wrap_march32(ray_height.wrapping_add(coarse_height_step));
                            let coarse_sample = sample_fast_forward(march_x, march_z, ray_mip);
                            if (coarse_sample as i32) >= ray_height as i32 {
                                march_x = wrap_march32(march_x.wrapping_sub(step_x * coarse_step_scale));
                                march_z = wrap_march32(march_z.wrapping_sub(step_z * coarse_step_scale));
                                ray_height = wrap_march32(ray_height.wrapping_sub(coarse_height_step));
                                height_step = sar_march32(height_step, coarse_ratio_shift);

                                distance_accumulator = wrap_march32(distance_accumulator.wrapping_add(distance_step));
                                let (next_ray_height, ray_height_overflow) = add_march32(ray_height, height_step);
                                ray_height = next_ray_height;
                                if ray_height_overflow {
                                    terminate_column = true;
                                    break 'march_control;
                                }
                                march_x = wrap_march32(march_x.wrapping_add(fine_adv_x));
                                march_z = wrap_march32(march_z.wrapping_add(fine_adv_z));
                                march_phase = 1;
                                continue 'march_control;
                            }
                            distance_accumulator = wrap_march32(distance_accumulator.wrapping_add(coarse_distance_step));
                            if negative_mip_cap_dist != 0
                                && ray_mip < 0
                                && (distance_accumulator as i32 as u32) > (negative_mip_cap_dist as i32 as u32)
                            {
                                // Enhanced-only LOD fast-forward. The live
                                // ebp register is coarse-scaled here, so the
                                // oracle's sar restoration runs before the
                                // batched mip shift exactly as it does before
                                // the natural doubling below.
                                height_step = sar_march32(height_step, coarse_ratio_shift);
                                let negative_mip_shift = (-ray_mip) as u32;
                                ray_mip = 0;
                                ray_mip_threshold = wrap_march32(initial_ray_mip_threshold << 5);
                                height_step = wrap_march32(height_step << negative_mip_shift);
                                distance_step = wrap_march32(distance_step << negative_mip_shift);
                                fine_adv_x = fine_adv_x.wrapping_shl(negative_mip_shift);
                                fine_adv_z = fine_adv_z.wrapping_shl(negative_mip_shift);
                                march_phase = 0;
                                continue 'march_control;
                            }
                            if (distance_accumulator as i32 as u32) > (ray_mip_threshold as i32 as u32) {
                                height_step = sar_march32(height_step, coarse_ratio_shift);
                                ray_mip += 1;
                                if ray_mip >= oracle_ray_mip_limit {
                                    terminate_column = true;
                                    break 'march_control;
                                }
                                ray_mip_threshold = wrap_march32(ray_mip_threshold << 1);
                                height_step = wrap_march32(height_step << 1);
                                distance_step = wrap_march32(distance_step << 1);
                                fine_adv_x = fine_adv_x.wrapping_shl(1);
                                fine_adv_z = fine_adv_z.wrapping_shl(1);
                                march_phase = 0;
                                continue 'march_control;
                            }
                        }
                    }

                    // Phase 1: the indirect dispatch target samples the detailed
                    // representation at the current position.
                    let detailed_sample = sample_at(march_x, march_z, ray_mip);
                    if (detailed_sample as i32) >= ray_height as i32 {
                        detailed_cell = Some(detailed_sample);
                    } else {
                        march_phase = 2;
                    }
                    break 'march_control;
                }
                if terminate_column {
                    break;
                }
                if detailed_cell.is_none() {
                    continue;
                }
                hit_cell = detailed_cell;
            }
            let Some(hit_sample) = hit_cell.take() else {
                continue;
            };
            // The packed terrain dword's low byte is the framebuffer byte.
            // Oracle fill-loop byte evidence has no shade-table indirection
            // here; atmospheric grading belongs to the baked mip colors.
            let fill_color = hit_sample as u8;
            // The MMX hit target executes `mov ah,al` before entering the
            // vertical fill loop (004295f2..00429631). That instruction is not
            // merely pixel-pair packing setup: it also mutates the live terrain
            // register used by every subsequent `cmp eax,esi` span-continuation
            // test. Byte one of the comparison value is therefore the color
            // byte, not the sampled character/hash byte. Preserve that oracle
            // register corruption exactly for the fill tests; the already-made
            // hit decision and the next forward-march sample are unaffected.
            let fill_compare_cell = (hit_sample & !(u16::MAX as u32))
                | ((fill_color as u32) << 8)
                | fill_color as u32;
            let depth_value =
                crate::camera::normalized_terrain_depth(distance_accumulator, projection.s);
            

            // Oracle hit/fill recurrence. Write the hit scanline, then for
            // each higher scanline advance the per-forward-step slope by one
            // unscaled distance quantum and advance ray height by the TOTAL
            // distance accumulator. (`height_step` is stored unscaled here; positive
            // mips scale it again at the multiply in the advance. In the
            // oracle's pre-scaled register form this same step is
            // `ebp += fine_distance_step`.) `ray_height += distance_accumulator`
            // is the core byte-proven row-projection invariant: one scanline
            // at this hit distance is numerically the accumulated S-per-step
            // distance.
            let mut fill_row = frontier - 1;
            // Zero-roll lanes keep a constant column through the fill, so the
            // byte-lane clip and the paired-write horizontal test are fill
            // invariants and the linear index walks upward by one row pitch
            // per scanline. The written values are identical bytes/words at
            // idx and idx+1, so both horizontal-pair writes collapse into one
            // unaligned pair store each - same bytes in memory regardless of
            // endianness because the two halves are equal.
            let lane_in_frame = column >= 0 && column < width;
            let pair_in_frame = lane_in_frame && column + 1 < width;
            let pixel_pair = (fill_color as u16) * 257;
            let depth_pair = (depth_value as u64) * ((1 << 32) + 1);
            let mut zero_roll_index =
                if !direct_roll && lane_in_frame { fill_row * width + column } else { -1 };
            loop {
                march_count(5);
                if fill_row < viewport_top_clip {
                    frontier = viewport_top_clip;
                    break;
                }
                let write_index = if direct_roll {
                    // The oracle filler writes the packed linear framebuffer
                    // offset directly. It has no independent row/x splitting
                    // or horizontal bounds test in the hit loop; the seed/end
                    // shear clipping above is the only horizontal clip. Keep
                    // only the memory-safety frame extent test here.
                    let linear_index = screen_hybrid_pos >> 8;
                    if linear_index < 0 || linear_index >= width * height { -1 } else { linear_index }
                } else {
                    // Zero-roll lanes normally stay inside their viewport,
                    // but a caller can supply a cockpit aperture whose origin
                    // is negative or whose edge extends past the indexed
                    // frame. Clip the byte lane itself before converting the
                    // signed 2-D coordinate to a raw pointer offset; relying
                    // only on the row bounds is not a memory-safety invariant.
                    zero_roll_index
                };
                if write_index >= 0 {
                    // SAFETY: the oracle hybrid clip partitions the shear-
                    // extended columns into disjoint visible byte lanes.
                    // `fill_row` is clamped to the framebuffer by the
                    // loop/frontier invariant.
                    let write_pair = if direct_roll {
                        (write_index as i64) + 1 < width * height
                            && (write_index as i64) % width + 1 < width
                    } else {
                        // row zero is the deepest this fill can reach, so the
                        // frame-extent half of the oracle pair test is the
                        // loop-invariant bottom-row comparison; every higher
                        // row satisfies it whenever the first does.
                        pair_in_frame && write_index + 1 < width * height
                    };
                    unsafe {
                        let pixel_ptr = (pixels_base as *mut u8).add(write_index as usize);
                        let depth_ptr = (depth_base as *mut u32).add(write_index as usize);
                        if write_pair {
                            // The MMX hit dispatcher writes AX after `mov
                            // ah,al`, so both bytes of the interleaved horizontal
                            // pair receive the same packed terrain byte. The
                            // paired depth writes mirror that layout. This is
                            // universal active-marcher behavior, not a roll-only
                            // compositor artifact.
                            (pixel_ptr as *mut u16).write_unaligned(pixel_pair);
                            (depth_ptr as *mut u64).write_unaligned(depth_pair);
                        } else {
                            *pixel_ptr = fill_color;
                            *depth_ptr = depth_value;
                        }
                    }
                }
                if direct_roll {
                    screen_hybrid_pos -= roll_raster.b6;
                    if screen_hybrid_pos <= screen_end {
                        frontier = viewport_top_clip;
                        break;
                    }
                }
                if fill_row == viewport_top_clip {
                    frontier = viewport_top_clip;
                    break;
                }

                height_step = wrap_march32(height_step.wrapping_add(distance_step));
                ray_height = wrap_march32(ray_height.wrapping_add(distance_accumulator));
                if (fill_compare_cell as i32) >= ray_height as i32 {
                    fill_row -= 1;
                    zero_roll_index -= width;
                } else {
                    // `fill_row` is the highest filled scanline; rows below it are
                    // now owned by this nearer terrain span. The accumulators
                    // already describe the first non-occluded scanline above
                    // it, which is the ray that resumes forward marching.
                    frontier = fill_row;
                    break;
                }
            }
            // Fill epilogue 00429635 takes exactly one detailed forward step
            // and then jumps directly back to the detailed dispatch target,
            // bypassing the conservative fast probe for that first sample.
            march_phase = 3;
        }
        };
        // Rolled hybrid lanes can alias after the oracle's fractional row-
        // seed clipping. The oracle resolves those aliases in column order.
        // The seed pre-pass above determines exactly which lanes can share a
        // framebuffer byte: lanes whose seeds are spaced at least two linear
        // pixels apart are write-disjoint from every lane in the frame and
        // run in parallel; the remaining lanes re-run serially in oracle
        // column order, which reproduces the oracle's alias resolution
        // exactly because overlapping lanes are always both in the serial
        // set. Zero-roll lanes are exact integer columns and remain fully
        // independent/parallel.
        if direct_roll && parallel {
            let clean_indices: Vec<usize> = (0..render_lane_count as usize)
                .filter(|&index| lane_clean[index])
                .collect();
            ROLL_DIRTY_LANE_TOTAL.fetch_add(
                render_lane_count as usize - clean_indices.len(),
                std::sync::atomic::Ordering::Relaxed,
            );
            parallel_independent_chunked(clean_indices.len(), true, 16, |slice| {
                render_column(clean_indices[slice]);
            });
            for index in 0..render_lane_count as usize {
                if !lane_clean[index] {
                    render_column(index);
                }
            }
        } else {
            parallel_independent_chunked(render_lane_count as usize, parallel, 16, render_column);
        }

        // Oracle `viewport_edge_fixup` (0x00457eee), interleave mode 1. The
        // pair-writing filler can leave the outermost byte uncovered when the
        // first in-window pair begins at x=1 (or symmetrically at the right);
        // the compositor then copies the inward neighbor into that edge byte
        // on every viewport scanline. The oracle fixup touches only the
        // indexed color plane, not the depth plane.
        if viewport_width >= 2 {
            let left = viewport_x.max(0).min(width - 1);
            let right = (viewport_x + viewport_width - 1).max(0).min(width - 1);
            for viewport_row in viewport_y.max(0)..viewport_bottom.min(height) {
                let row_base = viewport_row * width;
                frame.pixels[(row_base + left) as usize] =
                    frame.pixels[(row_base + left + 1) as usize];
                frame.pixels[(row_base + right) as usize] =
                    frame.pixels[(row_base + right - 1) as usize];
                // The oracle's cosmetic byte fixup predates the shared
                // normalized-depth consumer and did not touch its original
                // depth plane. In this reimplementation depth is the coverage
                // witness for terrain/object coherence, so the duplicated edge
                // byte must carry the same coverage as the byte it replaces;
                // otherwise the fixup manufactures colored sky-depth pixels.
                frame.depth[(row_base + left) as usize] =
                    frame.depth[(row_base + left + 1) as usize];
                frame.depth[(row_base + right) as usize] =
                    frame.depth[(row_base + right - 1) as usize];
            }
        }
    };

    // Cloud plane pass - analytic per-row intersection per spec §7. The
    // oracle walks scanlines in two-pixel groups in mode 2 or four-pixel
    // groups in mode 4: one cloud sample is blended with the framebuffer byte
    // at the second/third pixel and the resulting byte is replicated over the
    // whole group. That asymmetric read is observable in the indexed
    // framebuffer and is part of the format, not a performance detail. The
    // above-plane loop has no explicit transparency-key branch; with the
    // oracle's identity shade row 0x20 the write is still a visual no-op for
    // key texels.
    // Retained as a byte-for-byte fallback transcription while the live
    // scanline-seeded implementation above is validated. It is intentionally
    // not wired into the compositor; do not use it as a second cloud model.
    let _render_cloud_pass = |frame: &mut Frame, clouds: &CloudLayer, parallel: bool| {
        let plane_delta_z = clouds.altitude as i64 - camera.alt;
        if plane_delta_z == 0 {
            return;
        }
        let below_plane = camera.alt < clouds.altitude as i64;
        let group_width = if clouds.detail_mode == 4 { 4i64 } else { 2i64 };
        // Mode 2 reads the second pixel of each pair; mode 4 reads the third
        // pixel of each quad. Both are exactly group_width/2 in zero-based
        // group coordinates.
        let read_offset = group_width / 2;
        let tangent_quantum = if params.enhanced_projection_precision {
            crate::camera::presentation_projection_enhanced(
                projection_width,
                projection_height,
                params.fov_num,
                params.fov_den,
                camera.roll,
            )
        } else {
            crate::camera::presentation_projection(
                projection_width,
                projection_height,
                params.fov_num,
                params.fov_den,
                camera.roll,
            )
        }
        .q as i64;
        let sin_yaw = sin32(camera.angle);
        let cos_yaw = cos32(camera.angle);
        let signed_roll = camera.roll as i32;
        let clamped_roll = signed_roll.clamp(-570425344, 570425344);
        let direct_roll = clamped_roll != 0;
        let roll_composite =
            crate::poly::roll_composite_transform(projection_width, projection_height, camera.roll);
        let center_x = width / 2;
        let center_y = height / 2;
        let base_v_offset_q16 = (camera.horizon as i64 - center_y) << 16;
        // The oracle cloud mip quotient uses the same per-scanline vertical
        // accumulator as the sky clear (`DAT_00429968`), not the terrain
        // mip-quality chain or a continuous focal-length distance. Rebuild
        // that accumulator with the byte-decoded sky seed/step so far cloud
        // rows retain fine texture detail instead of collapsing to the
        // coarsest mip.
        let cloud_sky_step = oracle_sky_row_step_precision(
            projection_width,
            projection_height,
            projection_width,
            params.fov_num,
            params.fov_den,
            camera.roll,
            params.enhanced_projection_precision,
        );
        let cloud_centered_ray = terrain_pitch_ca;
        let cloud_sky_shear =
            oracle_cloud_shear_error(projection_width, projection_height, &projection);
        let (cloud_sky_scanline_count, _) =
            oracle_sky_scanline_geometry(viewport_width, viewport_height, cloud_sky_shear);
        let cloud_sky_seed = oracle_sky_seed(
            cloud_centered_ray,
            cloud_sky_scanline_count,
            cloud_sky_step,
        );
        // Cloud-ray directions depend only on the screen column, not the
        // scanline, and use the same planar pinhole inverse as terrain and
        // polygon objects. Hoisting them remains algebraically exact.
        let column_rays: Vec<(i64, i64)> = (0..width)
            .step_by(group_width as usize)
            .map(|column| planar_column_ray(column, width, camera.angle, tangent_quantum))
            .collect();
        // Cloud rows are disjoint: a row reads and writes only pixel bytes
        // on that same scanline, never depth and never a neighbor row. The
        // two-pixel group overlap is internal to one iteration, so strided
        // scanline partitioning cannot alter output.
        let pixels_base = frame.pixels.as_mut_ptr() as usize;
        let render_row = |row_index: usize| {
        let row = row_index as i64;
            // Invert the shared projection: rise = dh*focal/dist_planar,
            // so the plane intersection in planar depth is
            // dist = dz*focal/rise with all quantities in world units. At
            // zero roll rise/distance/mip are scanline constants. Under roll
            // the inverse seed depends on both output coordinates, so those
            // values are reconstructed per two-pixel group below.
            let row_mip_constants = if direct_roll {
                None
            } else {
                let rise = camera.horizon as i64 - row;
                if rise.signum() != plane_delta_z.signum() || rise == 0 {
                    return;
                }
                // Exact terrain-chain inverse: rise/S = planar_steps/V, so
                // planar raw-world depth is dz·V/(rise·S). This intentionally
                // does not use the legacy unified `height_scale` focal.
                let dist_world = (plane_delta_z.abs() as i128
                    * projection.forward_step as i128
                    / (rise.abs().max(1) as i128 * projection.s as i128)) as i64;
                // planar world units → integer cell distance for the range/mip tests
                let dist_cells = dist_world >> 3 >> POS_FRAC;
                if dist_cells < 1 {
                    return;
                }
                // Planar advance and mip level are scanline properties: neither
                // depends on the column. Keeping the same shift/division order
                // preserves the exact sampled positions.
                let planar_adv = dist_world >> 3;
                // Oracle mip reduction consumes
                // `(cloud_altitude<<3 - camera_altitude<<3) / DAT_00429968`
                // and shifts that quotient by trailing_zero_count(width)+4.
                // DAT_00429968 is the sky vertical accumulator at this
                // scanline. Keep the geometric planar advance for sample
                // placement (the cloud ray-position seed chain remains an
                // interface item), but use the byte-decoded quotient for mip
                // selection; this prevents distant sparse clouds from being
                // forced through the coarsest averaged mip.
                let scanline_accumulator = (cloud_sky_seed - row * cloud_sky_step).max(1);
                let vertical_ray_units = (clouds.altitude as i64 - camera.alt) << 3;
                let scanline_quotient = if below_plane {
                    (vertical_ray_units / scanline_accumulator).max(0) as u64
                } else {
                    planar_adv.max(0) as u64
                };
                let mip = cloud_mip_from_scanline_quotient(scanline_quotient, clouds.size)
                    .min(clouds.mips.len() - 1);
                Some((planar_adv, mip))
            };
            let mut column = 0i64;
            while column < width {
                let (dir_x, dir_z, ray_adv, mip) = if direct_roll {
                    // Exact inverse seed for this output pixel group: both
                    // canonical screen coordinates come from the composite
                    // inverse. The vertical coordinate determines plane
                    // intersection distance; the horizontal coordinate
                    // determines the world-space lateral ray at that distance.
                    // This is the cloud-plane analogue of the oracle
                    // DAT_0042993e/42 scanline skew chains.
                    let (screen_u_q16, screen_v_q16) = inverse_roll_screen_uv(
                        &roll_composite,
                        (column - center_x) << 16,
                        (row - center_y) << 16,
                    );
                    let rise_q16 = base_v_offset_q16 - screen_v_q16;
                    if rise_q16.signum() != plane_delta_z.signum() || rise_q16 == 0 {
                        column += group_width;
                        continue;
                    }
                    let dist_world = (plane_delta_z.abs() as i128
                        * projection.forward_step as i128
                        * (1i128 << 16)
                        / (rise_q16.abs().max(1) as i128 * projection.s as i128)) as i64;
                    let dist_cells = dist_world >> 3 >> POS_FRAC;
                    if dist_cells < 1 {
                        column += group_width;
                        continue;
                    }
                    let scanline_quotient = (dist_world >> 3).max(0) as u64;
                    let mip = cloud_mip_from_scanline_quotient(scanline_quotient, clouds.size)
                        .min(clouds.mips.len() - 1);
                    let lateral_q16 =
                        lateral_from_screen_u_q16(screen_u_q16, width, tangent_quantum);
                    let (dir_x, dir_z) =
                        planar_ray_from_lateral_trig(sin_yaw, cos_yaw, lateral_q16);
                    (dir_x, dir_z, dist_world >> 3, mip)
                } else {
                    let (planar_adv, mip) =
                        row_mip_constants.expect("zero-roll cloud row constants");
                    let (dir_x, dir_z) = column_rays[(column / group_width) as usize];
                    (dir_x, dir_z, planar_adv, mip)
                };
                // Position along the planar pinhole ray at that planar depth
                // (cells, 16.16). The direction vector already carries the
                // lateral tangent term, so no cosine division is needed.
                // Grazing rows can have enormous analytic plane distances.
                // The oracle's fixed-point accumulators wrap machine words;
                // preserving the low product bits is sufficient because the
                // cloud texture lattice itself wraps in low integer bits.
                let world_x = (camera.x >> 3) + (dir_x.wrapping_mul(ray_adv) >> 30);
                let world_z = (camera.z >> 3) + (dir_z.wrapping_mul(ray_adv) >> 30);
                let cloud_x = (world_x >> POS_FRAC) as i32 >> mip;
                let cloud_z = (world_z >> POS_FRAC) as i32 >> mip;
                let texel = clouds.sample(cloud_x, cloud_z, mip);
                if below_plane && texel == CLOUD_TRANSPARENT {
                    column += group_width;
                    continue;
                }

                // Mode-2 word writes read the existing byte at fb+1 and
                // replicate over both pixels; mode 4 reads fb+2 and replicates
                // over four. Clip only at the framebuffer edge; normal oracle
                // viewports are exact multiples of the mode group width.
                let read_column = (column + read_offset).min(width - 1);
                let read_index = (row * width + read_column) as usize;
                // SAFETY: `row` belongs uniquely to this worker and all
                // indices are clipped to the framebuffer width. Other workers
                // touch different scanlines, so these byte-accurate accesses
                // are disjoint despite sharing one row-major allocation.
                let existing = unsafe { *(pixels_base as *const u8).add(read_index) };
                let blended = clouds
                    .shade_table
                    .get((texel as usize) << 8 | existing as usize)
                    .copied()
                    .unwrap_or(existing);
                let end = (column + group_width).min(width);
                for write_column in column..end {
                    let write_index = (row * width + write_column) as usize;
                    unsafe { *(pixels_base as *mut u8).add(write_index) = blended };
                }
                column += group_width;
            }
        };
        parallel_independent(height as usize, parallel, render_row);
    };

    // Oracle compositor crossover: below the plane the cloud layer is painted
    // before terrain (terrain occludes it); above the plane terrain is painted
    // first and the nearer translucent cloud layer blends over it. Object
    // high/low splitting remains the caller's compositor responsibility.
    if let Some(clouds) = clouds.filter(|layer| layer.altitude != 0) {
        if camera.alt < clouds.altitude as i64 {
            let cloud_start = std::time::Instant::now();
            render_cloud_plane_oracle(frame, clouds, camera, params, &projection, terrain_pitch_ca, parallel);
            timing.cloud_plane += cloud_start.elapsed();
            let terrain_start = std::time::Instant::now();
            render_terrain_pass(frame, parallel);
            timing.terrain_march += terrain_start.elapsed();
        } else {
            let terrain_start = std::time::Instant::now();
            render_terrain_pass(frame, parallel);
            timing.terrain_march += terrain_start.elapsed();
            let cloud_start = std::time::Instant::now();
            render_cloud_plane_oracle(frame, clouds, camera, params, &projection, terrain_pitch_ca, parallel);
            timing.cloud_plane += cloud_start.elapsed();
        }
    } else {
        let terrain_start = std::time::Instant::now();
        render_terrain_pass(frame, parallel);
        timing.terrain_march += terrain_start.elapsed();
    }
    timing
}
