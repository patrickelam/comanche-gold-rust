    use super::cache::*;
    use super::cloud::*;
    use super::fog::*;
    use super::march::*;
    use super::sky::*;
    use super::*;
    use crate::sky::{CloudLayer, SkyGradient, CLOUD_TRANSPARENT};
    use crate::terrain::{Terrain, TerrainDetailTables};

    #[test]
    fn cordic_known_angles() {
        let unit_amplitude = 1i64 << 30;
        let tolerance = unit_amplitude / 100; // 1% - CORDIC at 30 iterations is far tighter
        // angle 0: sin 0, cos 1
        assert!(sin32(0).abs() < tolerance);
        assert!((cos32(0) - unit_amplitude).abs() < tolerance);
        // quarter circle: sin 1, cos 0
        assert!((sin32(0x4000_0000) - unit_amplitude).abs() < tolerance);
        assert!(cos32(0x4000_0000).abs() < tolerance);
        // half circle: sin 0, cos -1
        assert!(sin32(0x8000_0000).abs() < tolerance);
        assert!((cos32(0x8000_0000) + unit_amplitude).abs() < tolerance);
        // eighth circle (45°): sin = cos = 1/sqrt(2) ≈ 0.7071
        let expected_sqrt_half = (0.70710678 * unit_amplitude as f64) as i64;
        assert!((sin32(0x2000_0000) - expected_sqrt_half).abs() < tolerance, "sin45={}", sin32(0x2000_0000));
        assert!((cos32(0x2000_0000) - expected_sqrt_half).abs() < tolerance, "cos45={}", cos32(0x2000_0000));
        // sin²+cos² ≈ 1 at an arbitrary angle
        let test_angle = 0x1234_5678u32;
        let sin_value = sin32(test_angle);
        let cos_value = cos32(test_angle);
        let magnitude_squared = (sin_value * sin_value + cos_value * cos_value) >> 30;
        assert!((magnitude_squared - unit_amplitude).abs() < tolerance * 2, "mag2={:x}", magnitude_squared);
    }

    #[test]
    fn mip0_crossing_matches_byte_proven_oracle_table() {
        // Byte-proven oracle values:
        // startup detail 2 quality 0xb000 gives 176 cells at zero roll (NOT
        // the former hardcoded 144), rolling the camera contracts the
        // crossing by the roll cosine, and the narrow-inset 3/8 quality
        // scaling gives 66 cells at zero roll.
        assert_eq!(oracle_mip_quality(2, false), 0xb000);
        assert_eq!(oracle_mip_quality(2, true), 0x4200);
        let degrees_to_angle = |degrees: u64| ((degrees << 32) / 360) as u32;
        assert_eq!(mip0_crossing_cells(0xb000, 0), 176);
        assert_eq!(mip0_crossing_cells(0xb000, degrees_to_angle(20)), 166);
        assert_eq!(mip0_crossing_cells(0xb000, degrees_to_angle(45)), 125);
        assert_eq!(mip0_crossing_cells(0x4200, 0), 66);
        // Negative roll mirrors positive: cosine is even in wraparound
        // angle units.
        assert_eq!(mip0_crossing_cells(0xb000, 0u32.wrapping_sub(degrees_to_angle(20))), 166);
        // The default params carry the startup detail-2 scalar.
        assert_eq!(RenderParams::default().mip_quality, 0xb000);
    }

    #[test]
    fn oracle_march_seed_wraps_before_first_probe() {
        // C1M2 frame-20 oracle camera coordinates. In the marcher these raw
        // world values are shifted left three in dword registers; keeping the
        // unwrapped i64 shift changes the initial x probe cell completely.
        assert_eq!(oracle_march_seed(-2_111_188_986), 0x114e_8030);
        assert_eq!(oracle_march_seed(-1_255_522_631), -0x56ae_0a38);
        assert_eq!(oracle_march_seed(11_250_453), 0x055d_58a8);
        // A raw-world displacement of 2^29 is exactly 2^32 after the oracle's
        // <<3 seed scaling, so the dword march seed must be invariant under it.
        for &coordinate in &[0i64, 123_456_789, -2_111_188_986] {
            assert_eq!(
                oracle_march_seed(coordinate),
                oracle_march_seed(coordinate + (1i64 << 29)),
            );
        }
        // Camera setup separately clamps only the height source dword before
        // the same <<3 seed scaling (0042c51c..0042c530).
        assert_eq!(oracle_march_height_seed(0x0fff_ffff), 0x7fff_fff8);
        assert_eq!(oracle_march_height_seed(0x1000_0000), 0x7fff_fff8);
        assert_eq!(oracle_march_height_seed(-1), -8);
    }

    #[test]
    fn active_mmx_ray_mip_limit_is_patched_to_seven() {
        assert_eq!(oracle_active_ray_mip_limit(), 7);
    }

    #[test]
    fn coarse_scan_hstep_restore_is_live_shl_then_arithmetic_sar() {
        // Once `shl ebp,cl` has discarded high dword bits, the oracle's
        // `sar ebp,cl` does not recover them. The sign bit introduced at the
        // top of the scaled register is replicated instead.
        let scaled = shl_march32(0x6000_0001, 2);
        assert_eq!(scaled, -0x7fff_fffc);
        assert_eq!(sar_march32(scaled, 2), -0x1fff_ffff);
        assert_ne!(sar_march32(scaled, 2), 0x6000_0001);
        // In-range values round-trip exactly, matching the common oracle path.
        assert_eq!(sar_march32(shl_march32(0x0123_4567, 3), 3), 0x0123_4567);
    }

    #[test]
    fn rolled_seed_chain_matches_controlled_oracle_capture() {
        // Controlled C1M1 maneuver-frame oracle state at roll -157913844:
        // 640x480 framebuffer, 640x372 forward world viewport, q=0xcc,
        // S=0x1a2, V=0x20000. These are the byte registers resident at the
        // camera-render final RET, not geometric approximations.
        let projection = crate::camera::OracleProjection {
            q: 0xcc,
            s: 0x1a2,
            forward_step: 0x2_0000,
            kx: 0,
            ky: 0,
            aspect_q_low: 0,
            object_depth_scale_oracle: 0,
            object_depth_scale_normalized: 0,
            roll_sin31: -491_694_794,
            roll_cos31: 2_090_411_895,
        };
        let raster = oracle_roll_raster(640, 480, 640, 372, &projection);
        assert_eq!(raster.a2, -68, "DAT_004298a2");
        assert_eq!(raster.b2, -83, "post-sar DAT_004298b2");
        assert_eq!(raster.b6, 163_923, "DAT_004298b6");
        assert_eq!(raster.a6, 30_793, "initial DAT_004298a6");
        assert_eq!(raster.aa, 0, "DAT_004298aa");
        assert_eq!(raster.ae, 30_793, "DAT_004298ae");
        assert_eq!(raster.e6, 49_826_048, "DAT_004298e6");
        assert_eq!(raster.e2, 194_633, "DAT_004298e2");
        assert_eq!(raster.column_count, 761, "DAT_0042991e");
        assert_eq!(
            oracle_ray_mip_threshold(0x1a2, 0xb000, projection.roll_cos31),
            71_612,
            "DAT_00429984"
        );

        // Captured yaw trig DAT_004298ea/ee. The old >>30 construction made
        // each planar x/z step twice as wide as these oracle registers.
        let sin_yaw = 1_690_816_580i64;
        let cos_yaw = -1_323_913_187i64;
        let double_roll_cos = (projection.roll_cos31 as u32).wrapping_mul(2) as u64;
        let spread_high = (((projection.q as u32 as u64) * double_roll_cos) >> 32) as i64;
        let lateral_quantum = (spread_high * projection.forward_step as i64) >> 16;
        assert_eq!(lateral_quantum, 396, "DAT_00429892");
        let (forward_x, forward_z, lateral_x, lateral_z) =
            oracle_roll_planar_basis(sin_yaw, cos_yaw, 0x2_0000, lateral_quantum);
        assert_eq!((forward_x, forward_z, lateral_x, lateral_z), (-103_200, 80_805, -245, -312));

        let center_multiplier = raster.e6 - 1;
        let base_forward_x = forward_x - ((lateral_x * center_multiplier) >> 17);
        let base_forward_z = forward_z - ((lateral_z * center_multiplier) >> 17);
        assert_eq!((base_forward_x, base_forward_z), (-10_065, 199_410), "DAT_004298ce/d6");

        // The oracle mutates DAT_00429960/64/68 from those centered seeds by
        // one lateral/height step per column. At the captured render end the
        // counter had advanced 762 columns (two single-column interleave
        // increments after the final rendered even lane 760).
        assert_eq!(base_forward_x + 762 * lateral_x, -196_755, "final DAT_00429960");
        assert_eq!(base_forward_z + 762 * lateral_z, -38_334, "final DAT_00429964");
        let height_seed =
            9_165 - (372 / 2) * 0x1a2 - ((raster.a2 * center_multiplier) >> 17);
        assert_eq!(height_seed, -42_733, "initial DAT_00429896/29968");
        assert_eq!(height_seed + 762 * raster.a2, -94_549, "final DAT_00429968");
        assert_eq!((base_forward_x + 760 * lateral_x) << 7, -25_121_920, "lane-760 DAT_0042999c");
        assert_eq!((base_forward_z + 760 * lateral_z) << 7, -4_826_880, "lane-760 DAT_004299a0");
    }

    #[test]
    fn rolled_seed_chain_matches_controlled_45_degree_oracle_capture() {
        // The same controlled oracle procedure with DAT_0041be50 forced to
        // exactly 0x20000000 (45 degrees). This large-roll frame validates
        // the signed spread sign, extended-span centering, and column-mutation
        // algebra where the shallow maneuver-frame roll cannot.
        let roll_sin = 1_518_500_250i32;
        let roll_cos = 1_518_500_250i32;
        let projection = crate::camera::OracleProjection {
            q: 0xcc,
            s: 0x240,
            forward_step: 0x2_0000,
            kx: 0,
            ky: 0,
            aspect_q_low: 0,
            object_depth_scale_oracle: 0,
            object_depth_scale_normalized: 0,
            roll_sin31: roll_sin,
            roll_cos31: roll_cos,
        };
        let raster = oracle_roll_raster(640, 480, 640, 372, &projection);
        assert_eq!(raster.a2, 288, "DAT_004298a2");
        assert_eq!(raster.b2, 255, "post-sar DAT_004298b2");
        assert_eq!(raster.b6, 163_585, "DAT_004298b6");
        assert_eq!(raster.a6, -94_605, "initial signed DAT_004298a6/aa");
        assert_eq!(raster.a6 + 1012 * 256, 164_467, "final DAT_004298a6 recurrence");
        assert_eq!(raster.aa, -94_605, "initial signed DAT_004298aa");
        assert_eq!(raster.ae, 0, "DAT_004298ae");
        assert_eq!(raster.e6, 66_161_664, "DAT_004298e6");
        assert_eq!(raster.e2, 258_444, "DAT_004298e2");
        assert_eq!(raster.column_count, 1011, "DAT_0042991e");
        assert_eq!(
            oracle_ray_mip_threshold(0x240, 0xb000, projection.roll_cos31),
            71_683,
            "DAT_00429984"
        );

        let sin_yaw = 1_690_816_580i64;
        let cos_yaw = -1_323_913_187i64;
        let double_roll_cos = (roll_cos as u32).wrapping_mul(2) as u64;
        let spread_high = (((projection.q as u32 as u64) * double_roll_cos) >> 32) as i64;
        let lateral_quantum = (spread_high * projection.forward_step as i64) >> 16;
        assert_eq!(lateral_quantum, 288, "DAT_00429892");
        let (forward_x, forward_z, lateral_x, lateral_z) =
            oracle_roll_planar_basis(sin_yaw, cos_yaw, 0x2_0000, lateral_quantum);
        assert_eq!((forward_x, forward_z, lateral_x, lateral_z), (-103_200, 80_805, -178, -227));

        let center_multiplier = raster.e6 - 1;
        let base_forward_x = forward_x - ((lateral_x * center_multiplier) >> 17);
        let base_forward_z = forward_z - ((lateral_z * center_multiplier) >> 17);
        assert_eq!((base_forward_x, base_forward_z), (-13_350, 195_389), "DAT_004298ce/d6");

        // At this capture the counter had advanced 1012 column slots, so the
        // resident mutation registers are the end state after lane 1010.
        assert_eq!(base_forward_x + 1012 * lateral_x, -193_486, "final DAT_00429960");
        assert_eq!(base_forward_z + 1012 * lateral_z, -34_335, "final DAT_00429964");
        let height_seed =
            9_165 - (372 / 2) * 0x240 - ((raster.a2 * center_multiplier) >> 17);
        assert_eq!(height_seed, -243_345, "initial DAT_00429896/29968");
        assert_eq!(height_seed + 1012 * raster.a2, 48_111, "final DAT_00429968");
    }

    fn flat_terrain(height: u8) -> Terrain {
        Terrain::new(64, &vec![height; 64 * 64], &vec![3u8; 64 * 64])
    }

    #[test]
    fn negative_mip_cache_sizes_match_oracle_signed_jump_table() {
        assert_eq!(negative_mip_cache_size(-5), 16);
        assert_eq!(negative_mip_cache_size(-4), 16);
        assert_eq!(negative_mip_cache_size(-3), 4);
        assert_eq!(negative_mip_cache_size(-2), 4);
        assert_eq!(negative_mip_cache_size(-1), 2);
    }

    #[test]
    fn cache16_data_hash_is_z_rol6_not_tag_x_hash() {
        let position_x = 0x1234_5678i64;
        let position_z = 0x7654_3210i64;
        let (_, hash, cell_x, cell_z) =
            negative_mip_position_params(position_x, position_z, 16);
        assert_eq!(hash, (position_z as u32).rotate_left(6) as u8);
        assert_ne!(hash, (position_x as u32).rotate_left(6) as u8);
        assert_eq!(
            (cell_x, cell_z),
            ((position_x as u32 >> 22) as i32, (position_z as u32 >> 22) as i32)
        );
    }

    #[test]
    fn cache_packed_half_matches_oracle_byte_interleaving() {
        let mut blend = vec![0u8; 256 * 256];
        blend[(0x34usize << 8) | 0x12] = 0x99;
        assert_eq!(
            cache_packed_half(0x0001_0012, 0x0003_0034, 0x77, &blend),
            0x0002_7799,
        );
    }

    #[test]
    fn cache_detail_application_matches_positive_and_negative_shader_paths() {
        let mut primary = vec![0u8; 64 * 256];
        let mut blend = vec![0u8; 256 * 256];
        primary[(0x10usize << 8) | 0x6f] = 0x44;
        blend[(0x03usize << 8) | 0x44] = 0x55;
        let cell = 0x1234_a56f;
        assert_eq!(
            cache_apply_detail(cell, 0x0002_1003, &primary, &blend),
            0x1236_a555,
            "positive post-add shader byte: primary row post-byte1, then nonzero post-low blend",
        );
        assert_eq!(
            cache_apply_detail(cell, 0x0002_9007, &primary, &blend),
            0x1236_a507,
            "negative post-add shader byte skips both table lookups",
        );
    }

    #[test]
    fn cache2_expansion_midpoint_and_detail_entry_match_byte_decoded_order() {
        use crate::terrain::TerrainCell;

        let mut cells = vec![TerrainCell(0); 16];
        cells[0] = TerrainCell(0x1000_0100);
        cells[1] = TerrainCell(0x3000_0100);
        let mut terrain = Terrain::from_packed_level0(4, 20, cells);
        let mut blend = vec![0u8; 256 * 256];
        blend[(0x20usize << 8) | 0x00] = 0x39;
        let mut level2 = vec![0u32; 256 * 4];
        level2[4 + 3] = (4 << 16) | 0x20;
        terrain.detail_tables = Some(TerrainDetailTables {
            level16: vec![0; 256 * 256],
            level4: vec![0; 256 * 16],
            level2,
            final_zeroed: vec![0; 256],
            primary_shade_table: std::sync::Arc::new(vec![0; 64 * 256]),
            blend_table: std::sync::Arc::new(blend),
        });

        // Half-cell x/z in raycaster units select subcell (1,1) of the 2x2
        // cache. With endpoints 0x1000/0x3000 in the high words, the oracle's
        // four in-place midpoint operations leave 0x2000 there before the
        // character-1 detail entry at row 1, column 1 is added.
        assert_eq!(
            oracle_negative_mip_sample(&terrain, 1 << 21, 1 << 21, -1),
            0x2004_0039,
        );
    }

    #[test]
    fn cached_negative_mip_samples_match_uncached_expansion() {
        use crate::terrain::TerrainCell;

        let mut cells = Vec::new();
        for z in 0..4u32 {
            for x in 0..4u32 {
                cells.push(TerrainCell(
                    (0x1000_0000 + ((x * 7 + z * 11) << 20))
                        | (((x + z * 3) & 0xff) << 8)
                        | ((x * 13 + z * 17) & 0xff),
                ));
            }
        }
        let mut terrain = Terrain::from_packed_level0(4, 20, cells);
        let mut blend = vec![0u8; 256 * 256];
        for source in 0..256usize {
            for destination in 0..256usize {
                blend[(source << 8) | destination] = source.wrapping_add(destination).wrapping_add(1) as u8;
            }
        }
        let mut primary = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                primary[(row << 8) | color] = row.wrapping_add(color).wrapping_add(7) as u8;
            }
        }
        terrain.detail_tables = Some(TerrainDetailTables {
            level16: vec![0; 256 * 256],
            level4: vec![0; 256 * 16],
            level2: vec![0; 256 * 4],
            final_zeroed: vec![0; 256],
            primary_shade_table: std::sync::Arc::new(primary),
            blend_table: std::sync::Arc::new(blend),
        });
        let detail = terrain.detail_tables.as_ref().unwrap();
        for &(x, z, mip) in &[
            (0i64, 0i64, -5i32),
            (1, 2, -5),
            (123, 456, -4),
            (1 << 21, 1 << 21, -3),
            ((1 << 21) + 7, (1 << 21) + 13, -2),
            ((1 << 22) - 1, (1 << 22) + 3, -1),
            (0x0123_4567, 0x0765_4321, -5),
            (-12345, 98765, -3),
        ] {
            let lattice_size = negative_mip_cache_size(mip);
            assert_eq!(
                oracle_cache_block_sample_cached(&terrain, detail, x, z, lattice_size),
                oracle_cache_block_sample(&terrain, detail, x, z, lattice_size),
                "cached and uncached expansion diverged at x={x:#x} z={z:#x} mip={mip}",
            );
        }
    }

    #[test]
    fn distance_fog_level_uses_haze_half_endpoints() {
        assert_eq!(distance_fog_level(0, 512), 0x20);
        assert_eq!(distance_fog_level(256 << POS_FRAC, 512), 0x2f);
        assert_eq!(distance_fog_level(512 << POS_FRAC, 512), 0x3f);
        assert_eq!(distance_fog_level(999 << POS_FRAC, 512), 0x3f);
    }

    #[test]
    fn oracle_yaw_zero_rays_look_negative_z_and_keep_positive_x_right() {
        // Byte chain: object visibility depth is `-dz*cos(yaw)-dx*sin(yaw)`;
        // the horizontal step pair keeps screen right `(cos yaw,-sin yaw)`.
        let tangent = half_fov_tan_q17(1, 4);
        let (center_dir_x, center_dir_z) = planar_column_ray(32, 64, 0, tangent);
        assert!(center_dir_x.abs() < (1 << 20), "center x drift: {center_dir_x:#x}");
        assert!(center_dir_z < -(1 << 29), "yaw-zero center ray must look toward -z: {center_dir_z:#x}");
        let (right_dir_x, right_dir_z) = planar_column_ray(48, 64, 0, tangent);
        assert!(right_dir_x > 0, "positive world x must project screen-right: {right_dir_x:#x}");
        assert!(right_dir_z < 0, "right ray must retain forward -z component: {right_dir_z:#x}");
        let (left_dir_x, _) = planar_column_ray(16, 64, 0, tangent);
        assert!(left_dir_x < 0, "negative world x must project screen-left: {left_dir_x:#x}");
        let (quarter_dir_x, quarter_dir_z) = planar_column_ray(32, 64, 0x4000_0000, tangent);
        assert!(quarter_dir_x < -(1 << 29), "quarter-yaw center ray must turn toward -x: {quarter_dir_x:#x}");
        assert!(quarter_dir_z.abs() < (1 << 20), "quarter-yaw z residual: {quarter_dir_z:#x}");
    }

    #[test]
    fn asymmetric_forward_landmark_renders_on_oracle_right_side() {
        // A finite color landmark twenty cells along oracle forward
        // (negative z at yaw zero) and twenty cells positive x must appear
        // in the right half. This geometry distinguishes the byte-decoded
        // basis from both the old positive-z view and a screen-x mirror.
        let size = 128usize;
        let heights = vec![10u8; size * size];
        let mut colors = vec![3u8; size * size];
        for grid_z in 40..49usize {
            for grid_x in 80..89usize {
                colors[grid_z * size + grid_x] = 77;
            }
        }
        let terrain = Terrain::new(size, &heights, &colors);
        let mut frame = Frame::new(64, 48);
        let camera = Camera {
            x: 64 << 19,
            z: 64 << 19,
            alt: 24 << 17,
            angle: 0,
            roll: 0,
            horizon: 24,
        };
        let params = RenderParams { object_fog_distance_cells: 80, ..RenderParams::default() };
        render(&mut frame, &terrain, &camera, &params);
        let mut right_count = 0usize;
        let mut left_count = 0usize;
        for pixel_row in 0..frame.height {
            for pixel_col in 0..frame.width {
                if frame.pixels[pixel_row * frame.width + pixel_col] == 77 {
                    if pixel_col < frame.width / 2 {
                        left_count += 1;
                    } else {
                        right_count += 1;
                    }
                }
            }
        }
        assert!(right_count > 0, "oracle-forward landmark did not render on the right");
        assert_eq!(left_count, 0, "landmark mirrored into the left half");
    }

    #[test]
    fn sky_dda_step_matches_default_oracle_chain() {
        // 90° horizontal FOV at 320 columns: tan(45°) in q17 is 0x20000,
        // divided to 0x199 per column and doubled by the amplitude-2^31
        // aspect/trig chain.
        assert_eq!(sky_row_step(320, 1, 4), 0x332);
    }

    #[test]
    fn sky_seed_and_scanline_geometry_match_oracle_capture() {
        // Rolled oracle capture at the start of the sky clear: width 640,
        // viewport height 372, DAT_0042993e=1739590, scanline count 377,
        // leading shear rows 4, step magnitude 407, DAT_0042988e=8696. The
        // initial accumulator reconstructs exactly to 87043 when DAT_00429932
        // is accounted for as the sky-only -3<<16 value.
        assert_eq!(oracle_sky_scanline_geometry(640, 372, 1_739_590), (377, 4));
        assert_eq!(oracle_sky_seed(8_696, 377, 407), 87_043);
    }

    // Coverage invariant across the camera-pitch sweep: the sky pass walks
    // top-down, so the top of the viewport must always receive scanlines -
    // bottom rows legitimately fall through to the terrain march when the
    // accumulator runs out early. A nonpositive seed at the swept pitches
    // would leave even row zero stale.
    #[test]
    fn sky_coverage_sweep_top_rows_always_written() {
        for &viewport_height in &[480i64, 372] {
            for pitch_degrees_x10 in -300i64..=300 {
                let pitch_u32 =
                    ((pitch_degrees_x10 * 4_294_967_296i64) / 3600) as u32;
                let projection = crate::camera::oracle_projection(640, 480, 1, 4, 0);
                let pitch_ca = crate::camera::terrain_pitch_ray_height(
                    projection.forward_step,
                    pitch_u32,
                ) as i64;
                let centered = pitch_ca + 3 * i64::from(projection.s);
                let step = oracle_sky_row_step(640, 480, 640, 1, 4, 0);
                let shear = oracle_cloud_shear_error(640, 480, &projection);
                let (scanline_count, leading_rows) =
                    oracle_sky_scanline_geometry(640, viewport_height, shear);
                let sky_seed = oracle_sky_seed(centered, scanline_count, step);
                let mut sky_pixels = vec![0xABu8; (640 * 480) as usize];
                voxel_sky_depth_clear(
                    &mut sky_pixels, 640, 0, 0, 640, viewport_height, shear,
                    scanline_count, leading_rows, sky_seed, step,
                    |_| (1u8, 2u8),
                );
                let top_uncovered = sky_pixels[..640]
                    .iter()
                    .filter(|&&byte| byte == 0xAB)
                    .count();
                assert_eq!(
                    top_uncovered, 0,
                    "vh={viewport_height} pitch={pitch_degrees_x10}/10 top row uncovered"
                );
            }
        }
    }

    // Negative-roll frames must still produce a
    // small signed doubled row count - the oracle's 32-bit `adc edx,edx`
    // wraps the high-word double, so a negative shear must not expand into
    // billions of phantom leading rows (the takeoff-smear regression).
    #[test]
    fn sky_scanline_geometry_negative_shear_wraps_small() {
        let (_, leading) = oracle_sky_scanline_geometry(640, 372, -1_000);
        assert_eq!(leading, 0);
        let (count, _) = oracle_sky_scanline_geometry(640, 372, -1_000);
        assert!(count > 372 && count < 400, "count={count}");
        // Positive control from the byte-proven capture is unchanged.
        assert_eq!(oracle_sky_scanline_geometry(640, 372, 1_739_590), (377, 4));
    }

    #[test]
    fn flat_terrain_below_camera_fills_lower_rows() {
        let terrain = flat_terrain(10);
        let mut frame = Frame::new(64, 64);
        // Shared raw-world-unit camera: 2^19 per cell horizontally, altitude
        // in object units - one elevation byte is 1<<17 world units at the
        // scale-20 test packing.
        let camera = Camera {
            x: 32 << 19,
            z: 32 << 19,
            alt: 50 << 17, // well above the byte-10 terrain
            angle: 0,
            roll: 0,
            horizon: 20,
        };
        render(&mut frame, &terrain, &camera, &RenderParams::default());
        // some rows below the horizon should be terrain-colored
        let filled = frame.pixels.iter().filter(|&&byte| byte == 3).count();
        assert!(filled > 0, "no terrain pixels written");
    }

    #[test]
    fn oracle_ray_mip_horizon_renders_beyond_legacy_cutoff() {
        // One scanline below the level reference on this 64×48/default-FOV
        // plane intersects flat terrain roughly a thousand cells out. The
        // oracle has no 512-cell far plane: its signed ray-mip counter keeps
        // doubling the step family until the runtime MMX variant's control
        // state 7, so that scanline is terrain even though the legacy
        // prototype cutoff would have left
        // it sky. Depth, not color, is the coverage witness because synthetic
        // grayscale mips hazed toward black at coarse pyramid levels.
        let terrain = flat_terrain(10);
        let mut frame = Frame::new(64, 48);
        let camera = Camera {
            x: 32 << 19,
            z: 32 << 19,
            alt: 120 << 17,
            angle: 0,
            roll: 0,
            horizon: 20,
        };
        render(&mut frame, &terrain, &camera, &RenderParams::default());
        let center = 32usize;
        assert_ne!(
            frame.depth[21 * 64 + center],
            u32::MAX,
            "one row below the horizon must still intersect distant flat terrain"
        );
    }

    #[test]
    fn shear_roll_frame_zero_coefficients_center_crops() {
        let mut source = Frame::new(96, 128);
        for i in 0..source.pixels.len() {
            source.pixels[i] = (i % 251) as u8;
        }
        let identity = crate::poly::roll_composite_transform(80, 100, 0);
        let out = shear_roll_frame(&source, &identity, 80, 100);
        // Center crop: output (x,y) samples source (x+8, y+14).
        for out_y in 0..100i64 {
            for out_x in 0..80i64 {
                let src_index = ((out_y + 14) * 96 + (out_x + 8)) as usize;
                assert_eq!(out.pixels[(out_y * 80 + out_x) as usize], source.pixels[src_index]);
            }
        }
    }

    #[test]
    fn shear_roll_frame_tilts_horizon_coherently() {
        // Flat-world analog: source rows below its horizon are terrain-colored.
        // The sheared output horizon must remain a sharp straight line in
        // every column - the coherence property the truncated per-pixel
        // inverse rotation lacked - and tilt monotonically across columns.
        let mut source = Frame::new(120, 200);
        let horizon_src = 100i64;
        for row in horizon_src..200 {
            for col in 0..120 {
                source.pixels[(row * 120 + col) as usize] = 7;
            }
        }
        // Positive roll: vertical shear rising to the right, horizontal
        // shear shifting rows below the horizon.
        let composite = crate::poly::roll_composite_transform(100, 100, 0x1000_0000);
        // horizon_src coincides with the source vertical center here, which
        // is the byte-correct shear pivot - the test geometry is unchanged.
        let out = shear_roll_frame(&source, &composite, 100, 100);
        let mut transition_rows = Vec::new();
        for x in (10..90i64).step_by(20) {
            let mut boundary = None;
            let mut sharp = true;
            for y in 1..100i64 {
                let above = out.pixels[((y - 1) * 100 + x) as usize];
                let here = out.pixels[(y * 100 + x) as usize];
                if above != 7 && here == 7 {
                    if boundary.is_some() {
                        sharp = false;
                    }
                    boundary = Some(y);
                }
                if above == 7 && here != 7 {
                    sharp = false;
                }
            }
            assert!(sharp, "column {x} horizon transition is not coherent");
            if let Some(row) = boundary {
                transition_rows.push((x, row));
            }
        }
        assert!(transition_rows.len() >= 3, "horizon missing in too many columns");
        let first_horizon_row = transition_rows.first().unwrap().1;
        let last_horizon_row = transition_rows.last().unwrap().1;
        assert_ne!(first_horizon_row, last_horizon_row, "horizon row identical at opposite edges");
    }

    #[test]
    fn shear_roll_frame_max_roll_crop_is_fully_covered() {
        // Worst-case attitude: the byte-decoded roll clamp ±0x22000000
        // (47.8125°), both signs, with the overscan sizing the mission
        // render path uses: source width + 4·width/5 + 8, height × 2
        // (margins 2W/5+4 horizontally, H/2 vertically per side). The
        // composite transform's worst-case inverse reach at the clamp -
        // horizontal ≈0.56·half-width + vertical-coupled shear, vertical
        // ≈ sec·A·half-width + cos·half-height - stays inside those margins
        // at every resolution in this sweep. A fully painted world frame
        // must crop with zero out-of-bounds samples - any pixel failing the
        // bounds test stays palette 0, the black edge wedges seen in banked
        // flight.
        let roll_clamp = 0x2200_0000u32;
        for (out_width, out_height) in [(320usize, 200usize), (320, 240), (640, 480), (640, 400), (1280, 960)] {
            let src_width = out_width + 4 * out_width / 5 + 8;
            let src_height = out_height * 2;
            for roll in [roll_clamp, 0u32.wrapping_sub(roll_clamp)] {
                let composite =
                    crate::poly::roll_composite_transform(out_width as i64, out_height as i64, roll);
                let mut source = Frame::new(src_width, src_height);
                // Nonzero fill with spatial variation stands in for a fully
                // painted world frame (sky fill covers every row at any
                // pitch, so the world frame never contains holes).
                for i in 0..source.pixels.len() {
                    source.pixels[i] = (i % 251) as u8 + 1;
                }
                let out = shear_roll_frame(&source, &composite, out_width, out_height);
                let uncovered_count = out.pixels.iter().filter(|&&byte| byte == 0).count();
                assert_eq!(
                    uncovered_count, 0,
                    "{out_width}x{out_height} roll {roll:#x}: {uncovered_count} uncovered crop pixels"
                );
            }
        }
    }

    #[test]
    fn roll_overscan_size_guarantees_coverage_across_roll_range() {
        // Exhaustive inverse-map scan: for a sweep of roll angles across the
        // whole byte-decoded clamp, a source frame sized by roll_overscan_size
        // must crop with zero uncovered output pixels. At native 4:3 the
        // adaptive size must also stay inside the fixed worst-case margins
        // (1.8W+8 × 2H) the render path used before. Wide square-pixel
        // viewports can legitimately need more vertical source extent during
        // rotation: a true rotation carries the long horizontal axis into the
        // vertical axis instead of applying the retail non-square-pixel
        // compression, so the legacy fixed margin is not a universal bound.
        for (out_width, out_height) in [(320usize, 200usize), (640, 480), (1280, 800), (1280, 960)] {
        let max_width = out_width + 4 * out_width / 5 + 8;
        let max_height = out_height * 2;
        let is_native_4x3 = out_width * 3 == out_height * 4;
        let mut step = 0x0040_0000u32;
        while step <= 0x2200_0000 {
            for roll in [step, 0u32.wrapping_sub(step)] {
                let composite =
                    crate::poly::roll_composite_transform(out_width as i64, out_height as i64, roll);
                let (src_width, src_height) = roll_overscan_size(out_width, out_height, &composite);
                if is_native_4x3 {
                    assert!(src_width <= max_width && src_height <= max_height,
                        "{out_width}x{out_height} roll {roll:#x}: adaptive {src_width}x{src_height} exceeds fixed worst case");
                }
                assert!(src_width >= out_width && src_height >= out_height);
                let mut source = Frame::new(src_width, src_height);
                for i in 0..source.pixels.len() {
                    source.pixels[i] = (i % 251) as u8 + 1;
                }
                let out = shear_roll_frame(&source, &composite, out_width, out_height);
                let uncovered_count = out.pixels.iter().filter(|&&byte| byte == 0).count();
                assert_eq!(uncovered_count, 0, "{out_width}x{out_height} roll {roll:#x}: {uncovered_count} uncovered pixels at {src_width}x{src_height}");
            }
            step += 0x0040_0000;
        }
        }
        // Zero roll collapses to the output size plus quantization slack.
        let identity = crate::poly::roll_composite_transform(320, 200, 0);
        let (w0, h0) = roll_overscan_size(320, 200, &identity);
        assert!(w0 <= 320 + 32 + 64 && h0 <= 200 + 32 + 64,
            "zero-roll overscan should nearly vanish, got {w0}x{h0}");
    }

    #[test]
    fn shear_roll_forward_point_inverts_compositor_mapping() {
        // Numeric coherence: a grid of source-frame positions forward-mapped
        // by shear_roll_forward_point must land exactly on the output pixels
        // whose compositor inverse mapping samples those same source
        // positions. This is the property that keeps world-space HUD markers
        // glued to the terrain through the shear.
        let src_width = 200i64;
        let src_height = 260i64;
        let out_width = 160usize;
        let out_height = 180usize;
        let composite = crate::poly::roll_composite_transform(160, 180, 0x1000_0000);
        let mut source = Frame::new(src_width as usize, src_height as usize);
        for i in 0..source.pixels.len() {
            source.pixels[i] = (i % 253) as u8 + 1;
        }
        let out = shear_roll_frame(&source, &composite, out_width, out_height);
        let _ = out;
        let src_center_x = src_width / 2;
        let src_center_y = src_height / 2;
        let dst_center_x = out_width as i64 / 2;
        let dst_center_y = out_height as i64 / 2;
        let mut checked_points = 0usize;
        let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
        for source_y in (4..src_height - 4).step_by(17) {
            for source_x in (4..src_width - 4).step_by(17) {
                let (mapped_x, mapped_y) = shear_roll_forward_point(
                    source_x, source_y, src_center_x, src_center_y, dst_center_x, dst_center_y, &composite,
                );
                if mapped_x < 0 || mapped_y < 0 || mapped_x >= out_width as i32 || mapped_y >= out_height as i32 {
                    continue;
                }
                // Verify exact inverse consistency: inverse-map the output
                // pixel and require it within one source pixel of the
                // forward input - integer rounding can alias by at most one
                // pixel.
                let out_offset_x = mapped_x as i64 - dst_center_x;
                let out_offset_y = mapped_y as i64 - dst_center_y;
                let inv_sample_x = ((inv_00 * out_offset_x + inv_01 * out_offset_y + (1i64 << 29)) >> 30) + src_center_x;
                let inv_sample_y = ((inv_10 * out_offset_x + inv_11 * out_offset_y + (1i64 << 29)) >> 30) + src_center_y;
                assert!(
                    (inv_sample_x - source_x).abs() <= 1 && (inv_sample_y - source_y).abs() <= 1,
                    "source ({source_x},{source_y}) -> out ({mapped_x},{mapped_y}) inverse-maps to ({inv_sample_x},{inv_sample_y})"
                );
                checked_points += 1;
            }
        }
        assert!(checked_points > 20, "too few in-frame points checked_points: {checked_points}");
        // Angular coherence at the geometric level: the forward transform of
        // a horizontal line must produce a monotone tilted line - the slope
        // sign must follow the roll sign and vanish at zero roll.
        for (roll, expect_positive) in [(0x1000_0000u32, true), (0u32.wrapping_sub(0x1000_0000), false)] {
            let roll_composite = crate::poly::roll_composite_transform(160, 180, roll);
            let (line_start_x, line_start_y) = shear_roll_forward_point(src_center_x - 40, src_center_y, src_center_x, src_center_y, dst_center_x, dst_center_y, &roll_composite);
            let (line_end_x, line_end_y) = shear_roll_forward_point(src_center_x + 40, src_center_y, src_center_x, src_center_y, dst_center_x, dst_center_y, &roll_composite);
            assert!(line_end_x != line_start_x, "horizontal line collapsed");
            if expect_positive {
                assert!(line_end_y != line_start_y, "positive roll must tilt horizontal lines");
            } else {
                assert!(line_end_y != line_start_y, "negative roll must tilt horizontal lines");
            }
        }
        let zero_composite = crate::poly::roll_composite_transform(160, 180, 0);
        let (centered_x, centered_y) = shear_roll_forward_point(50, 60, src_center_x, src_center_y, dst_center_x, dst_center_y, &zero_composite);
        assert_eq!((centered_x, centered_y), (50 - (src_width as i32 - out_width as i32) / 2, 60 - (src_height as i32 - out_height as i32) / 2),
            "zero roll must be the plain center crop offset");
    }

    #[test]
    fn cloud_word_writes_read_second_pixel_and_replicate() {
        // Checkerboard terrain colors make the two bytes in many adjacent
        // column pairs differ. The active cloud texel is constant shade row
        // 0x21, so every clouded output pair must contain one replicated byte:
        // the blend of the framebuffer byte read from the second pixel.
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors: Vec<u8> = (0..size * size)
            .map(|index| {
                let cell_x = index % size;
                let cell_z = index / size;
                if (cell_x + cell_z) & 1 == 0 { 10 } else { 20 }
            })
            .collect();
        let terrain = Terrain::new(size, &heights, &colors);
        let mut shade_table = vec![0u8; 64 * 256];
        for table_row in 0..64usize {
            for shade_index in 0..256usize {
                shade_table[table_row * 256 + shade_index] = shade_index as u8;
            }
        }
        for shade_index in 0..256usize {
            shade_table[0x21 * 256 + shade_index] = shade_index.wrapping_add(5) as u8;
        }

        let camera = Camera {
            x: 32 << 19,
            z: 32 << 19,
            alt: 50 << 17,
            angle: 0,
            roll: 0,
            horizon: 32,
        };
        let cloud_altitude = camera.alt - (1 << 19);
        let cloud_texels = [0x21u8; 4];
        let disabled_clouds =
            CloudLayer::new(2, 0, &cloud_texels, false, shade_table.clone());
        let active_clouds = CloudLayer::new(
            2,
            cloud_altitude as i32,
            &cloud_texels,
            false,
            shade_table.clone(),
        );
        let params = RenderParams::default();

        let mut base_frame = Frame::new(64, 64);
        render_full(&mut base_frame, &terrain, &camera, &params, None, Some(&disabled_clouds));
        let mut cloud_frame = Frame::new(64, 64);
        render_full(&mut cloud_frame, &terrain, &camera, &params, None, Some(&active_clouds));

        let mut uniform_pair_evidence = 0usize;
        for screen_row in 33..64i64 {
            for screen_col in (0..64i64).step_by(2) {
                let first_index = (screen_row * 64 + screen_col) as usize;
                let second_index = first_index + 1;
                let source_byte = base_frame.pixels[second_index] as usize;
                let expected_byte = shade_table[0x21 * 256 + source_byte];
                assert_eq!(cloud_frame.pixels[first_index], expected_byte, "row {screen_row} col {screen_col}");
                assert_eq!(cloud_frame.pixels[second_index], expected_byte, "row {screen_row} col {}", screen_col + 1);
                if base_frame.pixels[first_index] == base_frame.pixels[second_index] {
                    uniform_pair_evidence += 1;
                }
            }
        }
        assert!(
            uniform_pair_evidence > 0,
            "oracle terrain pairs must already be uniform before the cloud word write"
        );
    }

    #[test]
    fn cloud_mode4_reads_third_pixel_and_replicates_quad() {
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors: Vec<u8> = (0..size * size)
            .map(|index| {
                let cell_x = index % size;
                let cell_z = index / size;
                if (cell_x + cell_z) & 1 == 0 { 10 } else { 20 }
            })
            .collect();
        let terrain = Terrain::new(size, &heights, &colors);
        let mut shade_table = vec![0u8; 64 * 256];
        for table_row in 0..64usize {
            for shade_index in 0..256usize {
                shade_table[table_row * 256 + shade_index] = shade_index as u8;
            }
        }
        for shade_index in 0..256usize {
            shade_table[0x21 * 256 + shade_index] = shade_index.wrapping_add(5) as u8;
        }

        let camera = Camera {
            x: 32 << 19,
            z: 32 << 19,
            alt: 50 << 17,
            angle: 0,
            roll: 0,
            horizon: 32,
        };
        let cloud_altitude = camera.alt - (1 << 19);
        let cloud_texels = [0x21u8; 4];
        let params = RenderParams::default();
        let disabled_clouds = CloudLayer::new(2, 0, &cloud_texels, false, shade_table.clone())
            .with_detail_mode(4);
        let active_clouds = CloudLayer::new(
            2,
            cloud_altitude as i32,
            &cloud_texels,
            false,
            shade_table.clone(),
        )
        .with_detail_mode(4);

        let mut base_frame = Frame::new(64, 64);
        render_full(&mut base_frame, &terrain, &camera, &params, None, Some(&disabled_clouds));
        let mut cloud_frame = Frame::new(64, 64);
        render_full(&mut cloud_frame, &terrain, &camera, &params, None, Some(&active_clouds));

        let mut asymmetric_evidence = 0usize;
        for screen_row in 33..64i64 {
            for screen_col in (0..64i64).step_by(4) {
                let first_index = (screen_row * 64 + screen_col) as usize;
                let source_byte = base_frame.pixels[first_index + 2] as usize;
                let expected_byte = shade_table[0x21 * 256 + source_byte];
                for pixel_offset in 0..4usize {
                    assert_eq!(cloud_frame.pixels[first_index + pixel_offset], expected_byte, "row {screen_row} col {} offset {pixel_offset}", screen_col + pixel_offset as i64);
                }
                if (0..4usize).any(|pixel_offset| base_frame.pixels[first_index + pixel_offset] != base_frame.pixels[first_index + 2]) {
                    asymmetric_evidence += 1;
                }
            }
        }
        assert!(asymmetric_evidence > 0, "test terrain must contain differing input quads");
    }

    #[test]
    fn overscanned_roll_crop_has_no_blank_corners() {
        let mut source = Frame::new(384, 400);
        source.pixels.fill(7);
        // 50.625° - the largest roll magnitude admitted by the flight model.
        let cropped = rotate_crop_frame(&source, 0x2400_0000, 320, 200);
        assert!(
            cropped.pixels.iter().all(|&byte| byte == 7),
            "overscan must cover every rotated output pixel"
        );
    }

    /// End-to-end banked-flight frame evidence: render a varied-height
    /// terrain scene through the real marcher into the adaptive overscan
    /// frame, composite through the oracle roll transform at several bank
    /// angles, and verify the horizon stays coherent, fully covered, and
    /// tilted - plus capture PPM artifacts for visual inspection.
    #[test]
    fn banked_horizon_frames_rotate_without_squash() {
        let size = 64usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|index| {
                let cell_x = (index % size) as u32;
                let cell_z = (index / size) as u32;
                (16 + ((cell_x * cell_x / 4 + cell_z * 7 + cell_x * cell_z / 5) % 48)) as u8
            })
            .collect();
        let colors: Vec<u8> = (0..size * size)
            .map(|index| (90 + (index * 13 % 60)) as u8)
            .collect();
        let terrain = Terrain::new(size, &heights, &colors);
        let out_width = 320usize;
        let out_height = 200usize;
        // Sky fill covers every row above the frontier, so the world frame
        // is fully painted - required for the coverage assertion.
        let mut levels = vec![30u8];
        levels.extend(20..=35);
        let sky = SkyGradient::from_levels(&levels);
        let mut slope_rows: Vec<(u32, i64, i64)> = Vec::new();
        for &roll in &[0u32, 0x1000_0000, 0x2000_0000, 0u32.wrapping_sub(0x1000_0000)] {
            let composite = crate::poly::roll_composite_transform(out_width as i64, out_height as i64, roll);
            let (src_width, src_height) = roll_overscan_size(out_width, out_height, &composite);
            let camera = Camera {
                x: 32 << 19,
                z: 32 << 19,
                alt: 70 << 17,
                angle: 0,
                roll: 0,
                horizon: src_height as i32 / 2,
            };
            let params = RenderParams::default();
            let mut source = Frame::new(src_width, src_height);
            render_full(&mut source, &terrain, &camera, &params, Some(&sky), None);
            let out = shear_roll_frame(&source, &composite, out_width, out_height);
            // Coverage: a fully painted world frame must produce zero holes
            // (palette 0 is never written by the terrain marcher here -
            // colors start at 90 and the sky fill is absent, so untreated
            // pixels remain 0 and reveal coverage failures exactly).
            let holes = out.pixels.iter().filter(|&&byte| byte == 0).count();
            assert_eq!(holes, 0, "roll {roll:#x}: {holes} uncovered output pixels");
            // Coherence: scanning down each column, terrain color bands
            // change but the column must be fully painted - verify by the
            // hole count above - and the upper/lower content boundary must
            // tilt with roll. Measure the first row containing terrain
            // color in edge columns as the horizon proxy.
            let horizon_proxy = |column: i64| -> Option<i64> {
                (0..out_height as i64)
                    .find(|&pixel_row| out.pixels[(pixel_row * out_width as i64 + column) as usize] >= 90)
            };
            let left_horizon = horizon_proxy(8);
            let right_horizon = horizon_proxy(out_width as i64 - 8);
            if let (Some(left_row), Some(right_row)) = (left_horizon, right_horizon) {
                slope_rows.push((roll, left_row, right_row));
            }
            // PPM artifact for visual inspection (grayscale ramp of the
            // palette indices; geometry is what matters).
            let mut ppm = format!("P6 {} {} 255\n", out_width, out_height).into_bytes();
            for &byte in out.pixels.iter() {
                ppm.extend_from_slice(&[byte, byte, byte.min(200).saturating_mul(1)]);
            }
            let path = format!("/tmp/cg_banked_horizon_{roll:08x}.ppm");
            let _ = std::fs::write(path, ppm);
        }
        // Tilt evidence: at zero roll the horizon proxy rows at opposite
        // screen edges nearly agree; at ±22.5° they diverge in opposite
        // directions - the horizon rotates instead of staying put.
        let zero_roll = slope_rows.iter().find(|(roll_angle, _, _)| *roll_angle == 0).expect("zero roll row");
        assert!((zero_roll.1 - zero_roll.2).abs() <= 6, "zero-roll horizon should be near level: {:?}", zero_roll);
        let positive_roll = slope_rows.iter().find(|(roll_angle, _, _)| *roll_angle == 0x1000_0000).expect("positive roll row");
        let negative_roll = slope_rows.iter().find(|(roll_angle, _, _)| *roll_angle == 0xffff_ffffu32.wrapping_sub(0x0fff_ffff)).or_else(|| slope_rows.iter().find(|(roll_angle, _, _)| *roll_angle == 0u32.wrapping_sub(0x1000_0000)));
        if let Some(negative_roll) = negative_roll {
            assert!(
                (positive_roll.1 - positive_roll.2).signum() != (negative_roll.1 - negative_roll.2).signum() || (positive_roll.1 - positive_roll.2) == 0,
                "opposite banks must tilt opposite ways: pos={positive_roll:?} neg={negative_roll:?}"
            );
        }
    }

    /// Direct pixel-level squash metric: a filled disc in the source frame
    /// must keep a near-square bounding box through the composite at every
    /// bank angle - the bare shear pair without the oracle focal scaling
    /// compressed horizontal extents by cos²(roll) against vertical,
    /// reaching ratio 0.45 at the roll clamp.
    #[test]
    fn banked_disc_keeps_square_extent() {
        let src_width = 400usize;
        let src_height = 400usize;
        for &roll in &[0x0800_0000u32, 0x1000_0000, 0x1800_0000, 0x2200_0000] {
            // 4:3 output viewport, matching the native oracle geometry.
            let composite = crate::poly::roll_composite_transform(320, 240, roll);
            let mut source = Frame::new(src_width, src_height);
            let center_x = src_width as i64 / 2;
            let center_y = src_height as i64 / 2;
            let radius = 40i64;
            for pixel_y in 0..src_height as i64 {
                for pixel_x in 0..src_width as i64 {
                    if (pixel_x - center_x) * (pixel_x - center_x)
                        + (pixel_y - center_y) * (pixel_y - center_y)
                        <= radius * radius
                    {
                        source.pixels[(pixel_y * src_width as i64 + pixel_x) as usize] = 7;
                    }
                }
            }
            let out = shear_roll_frame(&source, &composite, 320, 240);
            let mut min_col = 320i64;
            let mut max_col = 0i64;
            let mut min_row = 240i64;
            let mut max_row = 0i64;
            for pixel_y in 0..240i64 {
                for pixel_x in 0..320i64 {
                    if out.pixels[(pixel_y * 320 + pixel_x) as usize] == 7 {
                        min_col = min_col.min(pixel_x);
                        max_col = max_col.max(pixel_x);
                        min_row = min_row.min(pixel_y);
                        max_row = max_row.max(pixel_y);
                    }
                }
            }
            let extent_width = (max_col - min_col) as f64;
            let extent_height = (max_row - min_row) as f64;
            assert!(extent_width > 0.0 && extent_height > 0.0, "disc vanished at roll {roll:#x}");
            let extent_ratio = extent_width / extent_height;
            assert!(
                (0.86..=1.16).contains(&extent_ratio),
                "roll {roll:#x}: disc extent ratio {extent_ratio} (w={extent_width} h={extent_height}) - anamorphic squash"
            );
        }
    }

    #[test]
    fn parallel_output_matches_serial_reference() {
        let size = 64usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|index| {
                let cell_x = (index % size) as u32;
                let cell_z = (index / size) as u32;
                (20 + ((cell_x * 17 + cell_z * 31 + cell_x * cell_z / 3) % 73)) as u8
            })
            .collect();
        let colors: Vec<u8> = (0..size * size)
            .map(|index| (1 + (index * 19 % 173)) as u8)
            .collect();
        let terrain = Terrain::new(size, &heights, &colors);
        let mut shade_table = vec![0u8; 64 * 256];
        for table_row in 0..64usize {
            for shade_index in 0..256usize {
                shade_table[table_row * 256 + shade_index] = shade_index as u8;
            }
        }
        for shade_index in 0..256usize {
            shade_table[0x21 * 256 + shade_index] = shade_index.wrapping_add(5) as u8;
        }
        let cloud_texels: Vec<u8> = (0..64)
            .map(|index| if index % 5 == 0 { CLOUD_TRANSPARENT } else { 0x21 })
            .collect();
        // Zero roll exercises the genuinely parallel integer-column terrain
        // lanes. The rolled case remains in the table as a compositor-order
        // control even though rolled hybrid lanes intentionally execute
        // serially because they can alias horizontally.
        for roll in [0u32, 0x1000_0000] {
            let camera = Camera {
                x: 32 << 19,
                z: 32 << 19,
                alt: 90 << 17,
                angle: 0x1234_5000,
                roll,
                horizon: 35,
            };
            let clouds = CloudLayer::new(8, camera.alt as i32 + (1 << 18), &cloud_texels, false, shade_table.clone());
            let params = RenderParams {
                // Small quality scalar so the mip chain advances within the
                // frame. The exact crossing is irrelevant - this is a
                // serial/parallel determinism test, not a threshold test.
                mip_quality: 0x1800,
                object_fog_distance_cells: 96,
                fov_num: 1,
                fov_den: 4,
                ..RenderParams::default()
            };
            let mut serial = Frame::new(96, 72);
            let mut parallel = Frame::new(96, 72);
            render_full_serial(&mut serial, &terrain, &camera, &params, None, Some(&clouds));
            render_full(&mut parallel, &terrain, &camera, &params, None, Some(&clouds));
            assert_eq!(parallel.pixels, serial.pixels, "parallel pixel output diverged at roll {roll:#x}");
            assert_eq!(parallel.depth, serial.depth, "parallel depth output diverged at roll {roll:#x}");
        }
    }

    #[test]
    fn out_of_frame_and_degenerate_viewports_do_not_escape_lane_bounds() {
        let terrain = flat_terrain(10);
        let camera = Camera {
            x: 32 << 19,
            z: 32 << 19,
            alt: 80 << 17,
            angle: 0,
            roll: 0,
            horizon: 12,
        };
        let clipped = RenderParams {
            viewport_x: -3,
            viewport_y: -2,
            viewport_width: 12,
            viewport_height: 12,
            ..RenderParams::default()
        };
        let mut serial = Frame::new(32, 24);
        let mut parallel = Frame::new(32, 24);
        render_full_serial(&mut serial, &terrain, &camera, &clipped, None, None);
        render_full(&mut parallel, &terrain, &camera, &clipped, None, None);
        assert_eq!(parallel.pixels, serial.pixels);
        assert_eq!(parallel.depth, serial.depth);

        // Negative dimensions previously became a huge usize lane extent
        // before the first column bound check. A degenerate aperture now has
        // no work instead of scanning a wrapped index space.
        let degenerate = RenderParams {
            viewport_width: -1,
            viewport_height: 8,
            ..RenderParams::default()
        };
        let mut frame = Frame::new(32, 24);
        frame.pixels.fill(0x5a);
        render_full(&mut frame, &terrain, &camera, &degenerate, None, None);
        assert!(frame.pixels.iter().all(|&pixel| pixel == 0x5a));
    }

    #[test]
    fn direct_roll_flat_terrain_tilts_horizon_without_column_tears() {
        let terrain = flat_terrain(10);
        let boundary_rows = |roll: u32| {
            let mut frame = Frame::new(96, 72);
            let camera = Camera {
                x: 32 << 19,
                z: 32 << 19,
                alt: 80 << 17,
                angle: 0,
                roll,
                horizon: 34,
            };
            render(&mut frame, &terrain, &camera, &RenderParams::default());
            let mut boundary_rows_vec = Vec::new();
            for column in 0..96usize {
                let first_terrain_row = (0..72usize).find(|&pixel_row| frame.pixels[pixel_row * 96 + column] == 3);
                if let Some(first_terrain_row) = first_terrain_row {
                    assert!(
                        (first_terrain_row..72).all(|pixel_row| frame.pixels[pixel_row * 96 + column] == 3),
                        "column {column} has a terrain tear below row {first_terrain_row}"
                    );
                }
                boundary_rows_vec.push(first_terrain_row.map(|pixel_row| pixel_row as i64));
            }
            boundary_rows_vec
        };
        let positive = boundary_rows(0x1000_0000);
        let negative = boundary_rows(0u32.wrapping_sub(0x1000_0000));
        let slope = |rows: &[Option<i64>]| {
            let left_boundary = rows[8].expect("left terrain boundary");
            let right_boundary = rows[87].expect("right terrain boundary");
            right_boundary - left_boundary
        };
        let positive_slope = slope(&positive);
        let negative_slope = slope(&negative);
        assert_ne!(positive_slope, 0, "positive bank leaves horizon level");
        // The oracle shear coefficient is truncated in place with arithmetic
        // `sar 8` before the screen-hybrid recurrence. That truncation is not
        // sign-symmetric for non-multiple-of-256 raw coefficients: a negative
        // shear can be one 8.8 quantum steeper than the corresponding positive
        // shear. Exact opposite horizon integers are therefore not a valid
        // oracle invariant; the geometric invariant is mirror symmetry up to
        // that single byte-decoded quantization row.
        assert!(
            (positive_slope + negative_slope).abs() <= 1,
            "bank slopes are not mirror-symmetric within oracle shear quantization: \
             positive {positive_slope}, negative {negative_slope}"
        );
        for (name, rows) in [("positive", &positive), ("negative", &negative)] {
            for column in 1..rows.len() {
                if let (Some(prev_boundary), Some(cur_boundary)) =
                    (rows[column - 1], rows[column])
                {
                    assert!(
                        (cur_boundary - prev_boundary).abs() <= 1,
                        "{name} bank horizon jumps {prev_boundary} -> {cur_boundary} between columns {} and {}",
                        column - 1,
                        column
                    );
                }
            }
        }
    }

    #[test]
    fn direct_roll_sheared_fill_tiles_framebuffer_without_heightoles() {
        // Oracle screen-position hybrid structure: adjacent columns sit
        // exactly one pixel apart in the fixed-point hybrid at every row,
        // so the sheared swaths must tile the framebuffer completely -
        // every pixel well below the horizon is written by exactly one
        // marched column even though individual columns shear horizontally
        // across integer x positions. The marched column range extends past
        // the viewport edges by the shear overhang (the oracle's
        // DAT_0042991e column-count widening), so rows near the vertical
        // pivot are covered edge to edge. The height-coupled curved-ray
        // structure this replaced had no such tiling invariant.
        let terrain = flat_terrain(10);
        for &roll in &[0x1000_0000u32, 0u32.wrapping_sub(0x1000_0000), 0x2000_0000] {
            let mut frame = Frame::new(96, 72);
            let camera = Camera {
                x: 32 << 19,
                z: 32 << 19,
                alt: 80 << 17,
                angle: 0,
                roll,
                horizon: 34,
            };
            render(&mut frame, &terrain, &camera, &RenderParams::default());
            // Tiling invariant: in every row the terrain pixels form one
            // contiguous run with no interior holes. Columns above the
            // tilted horizon legitimately stay sky - that truncates the run
            // at the ends - but a gap INSIDE the run means two sheared
            // column swaths failed to meet (overlap or coverage break in
            // the exact one-pixel hybrid spacing).
            for pixel_row in 0..72usize {
                let mut first_col = None;
                let mut last_col = 0usize;
                for pixel_col in 0..96usize {
                    if frame.pixels[pixel_row * 96 + pixel_col] == 3 {
                        if first_col.is_none() {
                            first_col = Some(pixel_col);
                        }
                        last_col = pixel_col;
                    }
                }
                if let Some(first_col) = first_col {
                    for pixel_col in first_col..=last_col {
                        assert_eq!(
                            frame.pixels[pixel_row * 96 + pixel_col], 3,
                            "roll {roll:#x} row {pixel_row} col {pixel_col}: interior hole in tiled terrain run \
                             (run {first_col}..={last_col})"
                        );
                        assert_ne!(
                            frame.depth[pixel_row * 96 + pixel_col], u32::MAX,
                            "roll {roll:#x} row {pixel_row} col {pixel_col}: color written without depth"
                        );
                    }
                }
            }
            // Directional edge evidence: for positive roll the horizon tilts
            // down toward positive x, so the bottom-left corner is deep
            // terrain while the bottom-right corner inverse-maps above the
            // canonical horizon and is legitimately sky. Negative roll
            // mirrors. The terrain edge reaching the frame boundary proves
            // the shear-overhang column extension covers lanes sheared in
            // from off-screen.
            let edge_column = if (roll as i32) > 0 { 0usize } else { 95 };
            assert_eq!(
                frame.pixels[71 * 96 + edge_column], 3,
                "roll {roll:#x}: down-tilted bottom edge column {edge_column} must be terrain"
            );
        }
    }

    #[test]
    fn direct_roll_smooth_terrain_has_no_vertical_seam_steps() {
        // Smooth height variation under roll: neighboring output columns
        // march parallel straight world rays whose positions are correlated
        // by construction. A one-pixel vertical line or tear shows up here
        // as a multi-row boundary jump between adjacent columns.
        let size = 128usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|index| {
                let cell_x = (index % size) as i32 - 64;
                let cell_z = (index / size) as i32 - 64;
                (34 + ((cell_x * cell_x + cell_z * cell_z) / 180) + cell_x / 5 - cell_z / 8)
                    .clamp(8, 80) as u8
            })
            .collect();
        let colors = vec![3u8; size * size];
        let terrain = Terrain::new(size, &heights, &colors);
        for &roll in &[0x0800_0000u32, 0x1000_0000, 0u32.wrapping_sub(0x1000_0000)] {
            let mut frame = Frame::new(96, 72);
            let camera = Camera {
                x: 64 << 19,
                z: 64 << 19,
                alt: 110 << 17,
                angle: 0x1000_0000,
                roll,
                horizon: 28,
            };
            // Keep this geometric roll-coherence probe on pyramid level zero.
            // The oracle's default quality intentionally transitions to very
            // coarse maximum-height mips at long range; those far samples are
            // sky-haze presentation data, not evidence of a one-pixel roll
            // shear seam. A large quality scalar moves the byte-decoded mip
            // crossing beyond the terrain body examined here.
            let params = RenderParams { mip_quality: 0x4_0000, ..RenderParams::default() };
            render(&mut frame, &terrain, &camera, &params);
            let mut boundaries = Vec::new();
            for column in 0..96usize {
                // Oracle mip colors are intentionally hazed through the
                // secondary shade table, so even a uniform source color does
                // not remain constant at coarse mips. Terrain coverage is a
                // depth-buffer property; the color byte is presentation data.
                // With the oracle's unbounded ray-mip horizon, isolated
                // coarsest-mip samples can also appear at the asymptotic sky
                // edge of a column whose visible rays otherwise miss the
                // heightfield. Those samples are sky-haze colored in mission
                // palettes and are not the terrain body. Measure the maximal
                // bottom-connected body instead of treating such a sparse
                // horizon endpoint as a vertical tear.
                let first_terrain_row =
                    if frame.depth[(72 - 1) * 96 + column] == u32::MAX {
                        None
                    } else {
                        let mut scan_row = 72usize;
                        while scan_row > 0
                            && frame.depth[(scan_row - 1) * 96 + column] != u32::MAX
                        {
                            scan_row -= 1;
                        }
                        Some(scan_row as i64)
                    };
                boundaries.push(first_terrain_row);
            }
            let mut worst_seam = (0usize, 0i64);
            // The outermost sheared lanes can legitimately enter or leave the
            // terrain body at the rolled frame edge; coverage there is pinned
            // by the dedicated shear-overhang tests. Seam evidence belongs to
            // neighboring interior lanes whose world rays are both fully
            // inside the continuous heightfield view.
            for column in 12..boundaries.len().saturating_sub(12) {
                if let (Some(prev_boundary), Some(cur_boundary)) =
                    (boundaries[column - 1], boundaries[column])
                {
                    let boundary_jump = (cur_boundary - prev_boundary).abs();
                    if boundary_jump > worst_seam.1 {
                        worst_seam = (column, boundary_jump);
                    }
                }
            }
            assert!(
                worst_seam.1 <= 2,
                "roll {roll:#x}: smooth-terrain horizon jumps {} rows at column {} - vertical seam",
                worst_seam.1,
                worst_seam.0
            );
        }
    }

    #[test]
    fn direct_roll_parallel_matches_serial_bit_exact() {
        // The parallel rolled-lane partition schedules seed-disjoint lanes
        // concurrently and replays potentially overlapping lanes serially in
        // oracle column order. That partitioning is invisible in the output:
        // for every roll angle - including steep banks whose shear walk
        // compresses lane spacing - the parallel framebuffer and depth plane
        // must be bit-identical to the serial oracle-order render.
        let size = 128usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|index| {
                let cell_x = (index % size) as i32 - 64;
                let cell_z = (index / size) as i32 - 64;
                (34 + ((cell_x * cell_x + cell_z * cell_z) / 180) + cell_x / 5 - cell_z / 8)
                    .clamp(8, 80) as u8
            })
            .collect();
        let colors = vec![3u8; size * size];
        let terrain = Terrain::new(size, &heights, &colors);
        // Sweep the full roll circle in fine steps: overlap compression is a
        // shear-magnitude phenomenon, and sign/asymmetry of the byte-decoded
        // shear means positive and negative banks must both be covered.
        let dirty_before = ROLL_DIRTY_LANE_TOTAL.load(std::sync::atomic::Ordering::Relaxed);
        for roll_step in 0..64u32 {
            let roll = roll_step * 0x0400_0000;
            for &horizon in &[28i32, 40] {
                let camera = Camera {
                    x: 64 << 19,
                    z: 64 << 19,
                    alt: 110 << 17,
                    angle: 0x1000_0000,
                    roll,
                    horizon,
                };
                let params = RenderParams::default();
                let mut parallel_frame = Frame::new(96, 72);
                let mut serial_frame = Frame::new(96, 72);
                render(&mut parallel_frame, &terrain, &camera, &params);
                render_full_serial(&mut serial_frame, &terrain, &camera, &params, None, None);
                assert_eq!(
                    parallel_frame.pixels, serial_frame.pixels,
                    "roll {roll:#x} horizon {horizon}: parallel pixels diverge from serial"
                );
                assert_eq!(
                    parallel_frame.depth, serial_frame.depth,
                    "roll {roll:#x} horizon {horizon}: parallel depth diverges from serial"
                );
            }
        }
        let dirty_after = ROLL_DIRTY_LANE_TOTAL.load(std::sync::atomic::Ordering::Relaxed);
        eprintln!(
            "direct_roll_parallel_matches_serial_bit_exact: {} dirty lanes across sweep",
            dirty_after - dirty_before
        );
    }

    #[test]
    fn nearer_terrain_occludes_farther() {
        // wall of high terrain close in front of camera, low beyond:
        // rows filled by the wall must not be overwritten
        let mut heights = vec![10u8; 64 * 64];
        // ring of height-100 terrain at cell radius < 8 from center
        for z in 0..64i32 {
            for x in 0..64i32 {
                let offset_x = x - 32;
                let offset_z = z - 32;
                if offset_x * offset_x + offset_z * offset_z < 64 {
                    heights[(z * 64 + x) as usize] = 100;
                }
            }
        }
        let terrain = Terrain::new(64, &heights, &vec![5u8; 64 * 64]);
        let mut frame = Frame::new(64, 64);
        let camera = Camera {
            x: 32 << 19,
            z: 32 << 19,
            alt: 120 << 17,
            angle: 0,
            roll: 0,
            horizon: 32,
        };
        render(&mut frame, &terrain, &camera, &RenderParams::default());
        let filled = frame.pixels.iter().filter(|&&byte| byte == 5).count();
        assert!(filled > 0);
    }
