use super::*;
use cg_render::Terrain;
use cg_shell::wgpu;
use cg_shell::GpuWorldViewport;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard};
use std::task::{Context, RawWaker, RawWakerVTable, Waker};

    static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn gpu_test_lock() -> MutexGuard<'static, ()> {
        GPU_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn noop_raw_waker() -> RawWaker {
        unsafe fn clone(_: *const ()) -> RawWaker {
            noop_raw_waker()
        }
        unsafe fn noop(_: *const ()) {}
        RawWaker::new(
            std::ptr::null(),
            &RawWakerVTable::new(clone, noop, noop, noop),
        )
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = unsafe { Waker::from_raw(noop_raw_waker()) };
        let mut context = Context::from_waker(&waker);
        let mut future: Pin<Box<F>> = Box::pin(future);
        loop {
            if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return output;
            }
            std::thread::yield_now();
        }
    }

    fn test_device() -> Option<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::default();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .ok()?;
        // Mirror the interactive shell: adapter-specific format validation is
        // required for native-only sample counts such as 2x MSAA.
        let required_features =
            adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let pair = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features,
            ..wgpu::DeviceDescriptor::default()
        }))
        .ok()?;
        pair.0.on_uncaptured_error(std::sync::Arc::new(|error| {
            eprintln!("wgpu test validation error: {error}");
        }));
        Some((adapter, pair.0, pair.1))
    }

    fn render_test_frame(
        terrain: &Terrain,
        scene: &GpuScene,
        palette: &[[u8; 3]; 256],
        with_tads: bool,
    ) -> Option<Vec<u8>> {
        render_test_frame_config(terrain, scene, palette, with_tads, 4, false)
    }

    fn render_test_frame_config(
        terrain: &Terrain,
        scene: &GpuScene,
        palette: &[[u8; 3]; 256],
        with_tads: bool,
        sample_count: u32,
        fxaa: bool,
    ) -> Option<Vec<u8>> {
        let passes = [(terrain, scene)];
        render_test_frame_sequence_config(&passes, palette, with_tads, sample_count, fxaa)
    }

    fn render_test_frame_with_center_offset(
        terrain: &Terrain,
        scene: &GpuScene,
        palette: &[[u8; 3]; 256],
        center_offset_ndc: f32,
    ) -> Option<Vec<u8>> {
        let passes = [(terrain, scene)];
        render_test_frame_sequence_full(
            &passes,
            palette,
            false,
            4,
            false,
            center_offset_ndc,
            false,
            None,
        )
    }

    fn render_test_frame_sequence_config(
        passes: &[(&Terrain, &GpuScene)],
        palette: &[[u8; 3]; 256],
        with_tads: bool,
        sample_count: u32,
        fxaa: bool,
    ) -> Option<Vec<u8>> {
        render_test_frame_sequence_full(
            passes, palette, with_tads, sample_count, fxaa, 0.0, false, None,
        )
    }

    fn render_test_frame_sequence_full(
        passes: &[(&Terrain, &GpuScene)],
        palette: &[[u8; 3]; 256],
        with_tads: bool,
        sample_count: u32,
        fxaa: bool,
        center_offset_ndc: f32,
        disable_intermediate_rejection: bool,
        clouds: Option<&cg_render::CloudLayer>,
    ) -> Option<Vec<u8>> {
        let _gpu_lock = gpu_test_lock();
        let (_adapter, device, queue) = test_device()?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = GpuWorldRenderer::new_with_config(&device, format, sample_count, fxaa);
        renderer.test_disable_intermediate_rejection = disable_intermediate_rejection;
        let target_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gpu_test_target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target = target_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu_test_readback"),
            size: 64 * 64 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gpu_test_encoder"),
        });
        let full_viewport = GpuWorldViewport {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
            surface_width: 64,
            surface_height: 64,
            source_x: 0,
            source_y: 0,
            source_width: 64,
            source_height: 64,
        };
        for &(pass_terrain, pass_scene) in passes {
            renderer
                .render(
                    &device,
                    &queue,
                    &mut encoder,
                    &target,
                    full_viewport,
                    center_offset_ndc,
                    pass_terrain,
                    pass_scene,
                    clouds,
                    palette,
                )
                .expect("test GPU render");
        }
        if with_tads {
            let (inset_terrain, inset_scene) = passes.last().copied().expect("nonempty test passes");
            renderer
                .render_tads(
                    &device,
                    &queue,
                    &mut encoder,
                    &target,
                    GpuWorldViewport {
                        x: 8,
                        y: 8,
                        width: 16,
                        height: 16,
                        surface_width: 64,
                        surface_height: 64,
                        source_x: 0,
                        source_y: 0,
                        source_width: 16,
                        source_height: 16,
                    },
                    inset_terrain,
                    inset_scene,
                    clouds,
                    palette,
                )
                .expect("test GPU TADS inset render");
        }
        renderer
            .present_world(&mut encoder, &target)
            .expect("test GPU world present");
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(64 * 4),
                    rows_per_image: Some(64),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        receiver
            .recv()
            .expect("readback callback")
            .expect("readback map");
        let pixels = slice.get_mapped_range().to_vec();
        readback.unmap();
        Some(pixels)
    }

    #[test]
    fn gpu_target_projection_matches_object_camera_under_combined_pitch_and_bank() {
        let projection = super::projection::GpuObjectProjection {
            camera_x: 0,
            camera_z: 0,
            camera_alt: 0,
            yaw: 0x1234_5678,
            pitch: 0x0800_0000,
            roll: 0x0800_0000,
            zoom_focal_scale: 1.37,
            viewport_x: 23,
            viewport_y: 31,
            viewport_width: 301,
            viewport_height: 181,
            optical_viewport_height: 181,
        };
        let quarter_cell = WORLD_UNITS_PER_CELL as i64 / 4;
        let target = (
            -9 * quarter_cell,
            5 * quarter_cell,
            -34 * quarter_cell,
        );
        let continuous = projection
            .project_continuous(target.0, target.1, target.2)
            .expect("off-center target is in front of the object near plane");
        assert!(
            continuous.2 > 0.25,
            "fixture must exercise a perspective divide beyond the near plane: {continuous:?}"
        );
        assert_eq!(
            projection.project(target.0, target.1, target.2),
            Some((210, 140)),
            "combined pitch/bank projection must match the GPU object viewport transform"
        );
        let viewport_center = (
            23.0 + 301.0 * 0.5,
            31.0 + 181.0 * 0.5,
        );
        assert!(
            (continuous.0 - viewport_center.0).abs() > 1.0
                && (continuous.1 - viewport_center.1).abs() > 1.0,
            "fixture must be off-center in both axes: {continuous:?}"
        );
    }

    #[test]
    fn gpu_target_projection_uses_object_near_plane_and_rejects_behind_camera() {
        let cell = WORLD_UNITS_PER_CELL as i64;
        let projection = super::projection::GpuObjectProjection {
            camera_x: 0,
            camera_z: 8 * cell,
            camera_alt: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            zoom_focal_scale: 1.0,
            viewport_x: 0,
            viewport_y: 0,
            viewport_width: 64,
            viewport_height: 64,
            optical_viewport_height: 64,
        };
        let at_near_plane = (0, 0, 8 * cell - cell / 4);
        assert!(
            projection
                .project(at_near_plane.0, at_near_plane.1, at_near_plane.2)
                .is_some(),
            "a point exactly on the object near plane remains projectable"
        );
        let inside_near_plane = (0, 0, 8 * cell - (cell / 4 - 1));
        assert_eq!(
            projection.project(inside_near_plane.0, inside_near_plane.1, inside_near_plane.2),
            None,
            "a point inside the object near plane is suppressed rather than projected through the clip singularity"
        );
        let behind_camera = (0, 0, 9 * cell);
        assert_eq!(
            projection.project(behind_camera.0, behind_camera.1, behind_camera.2),
            None,
            "a point behind the camera is suppressed"
        );
    }

    #[test]
    fn gpu_target_projection_uses_unextended_aperture_center() {
        let cell = WORLD_UNITS_PER_CELL as i64;
        let projection = super::projection::GpuObjectProjection {
            camera_x: 0,
            camera_z: 8 * cell,
            camera_alt: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            zoom_focal_scale: 1.0,
            viewport_x: 0,
            viewport_y: 0,
            viewport_width: 64,
            viewport_height: 64,
            optical_viewport_height: 48,
        };
        let continuous = projection
            .project_continuous(0, 0, 0)
            .expect("straight-ahead target is in front of the camera");
        assert!(
            (continuous.0 - 32.0).abs() <= 0.001 && (continuous.1 - 24.0).abs() <= 0.001,
            "straight-ahead projection must use the unextended aperture center row 24 rather than the extended viewport center row 32: {continuous:?}"
        );
        assert_eq!(projection.project(0, 0, 0), Some((32, 24)));
    }

    #[test]
    fn gpu_target_projection_registers_with_rendered_model_when_adapter_is_available() {
        let cell = WORLD_UNITS_PER_CELL as i64;
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        palette[1] = [255, 0, 0];
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        let target = (8 * cell + cell / 2, 6 * cell, 10 * cell);
        let scene = GpuScene {
            camera_x: 8 * cell,
            camera_z: 14 * cell,
            camera_alt: 4 * cell,
            yaw: 0x1234_5678,
            pitch: 0x0800_0000,
            roll: 0x0800_0000,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: vec![GpuSceneObjectPart {
                model: Rc::new(centered_billboard_model(1)),
                x: target.0,
                z: target.2,
                y: target.1,
                entries: Vec::new(),
                anim_regs: [0; 8],
                scale: OBJECT_SCALE,
                face_offset: 0,
                world_vertices: None,
                camera_vertices: None,
                alpha_override: None,
                post_cloud: false,
            }],
        };
        let center_offset_ndc = super::projection::aperture_center_offset_ndc(64, 48);
        let Some(pixels) =
            render_test_frame_with_center_offset(&terrain, &scene, &palette, center_offset_ndc)
        else {
            return;
        };
        let projection = super::projection::GpuObjectProjection {
            camera_x: scene.camera_x,
            camera_z: scene.camera_z,
            camera_alt: scene.camera_alt,
            yaw: scene.yaw,
            pitch: scene.pitch,
            roll: scene.roll,
            zoom_focal_scale: scene.zoom_focal_scale,
            viewport_x: 0,
            viewport_y: 0,
            viewport_width: 64,
            viewport_height: 64,
            optical_viewport_height: 48,
        };
        let (projected_x, projected_y, _) = projection
            .project_continuous(target.0, target.1, target.2)
            .expect("target control model is in front of the camera");
        let local_positions = positions_rgb(&pixels, [255, 0, 0])
            .into_iter()
            .filter(|position| {
                (position.0 as f32 + 0.5 - projected_x).abs() <= 3.0
                    && (position.1 as f32 + 0.5 - projected_y).abs() <= 3.0
            })
            .collect::<Vec<_>>();
        assert!(
            !local_positions.is_empty(),
            "centered target marker control model must render near ({projected_x},{projected_y})"
        );
        let rendered_x = local_positions
            .iter()
            .map(|position| position.0 as f32 + 0.5)
            .sum::<f32>()
            / local_positions.len() as f32;
        let rendered_y = local_positions
            .iter()
            .map(|position| position.1 as f32 + 0.5)
            .sum::<f32>()
            / local_positions.len() as f32;
        assert!(
            (rendered_x - projected_x).abs() <= 1.5
                && (rendered_y - projected_y).abs() <= 1.5,
            "rendered model centroid ({rendered_x},{rendered_y}) must register with target projection ({projected_x},{projected_y}); local positions {local_positions:?}"
        );
        assert!(
            projected_x > 32.0 && projected_y < 32.0,
            "fixture must be off-center right/up under the combined pitch and bank pose"
        );
    }

    #[test]
    fn gpu_pipelines_validate_when_adapter_is_available() {
        let _gpu_lock = gpu_test_lock();
        let Some((_adapter, device, _queue)) = test_device() else {
            return;
        };
        let _renderer = GpuWorldRenderer::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb);
        let msaa_renderer = GpuWorldRenderer::new_with_sample_count(
            &device,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            4,
        );
        assert_eq!(msaa_renderer.sample_count(), 4);
        let fxaa_renderer = GpuWorldRenderer::new_with_config(
            &device,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1,
            true,
        );
        assert!(fxaa_renderer.fxaa_enabled());
    }

    #[test]
    fn gpu_msaa2_pipeline_validates_when_the_effective_format_caps_allow_it() {
        let _gpu_lock = gpu_test_lock();
        let Some((adapter, device, _queue)) = test_device() else {
            return;
        };
        let adapter_specific_formats = adapter
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
            || !adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT);
        let supported = adapter_specific_formats
            && adapter
                .get_texture_format_features(wgpu::TextureFormat::Bgra8UnormSrgb)
                .flags
                .sample_count_supported(2)
            && adapter
                .get_texture_format_features(wgpu::TextureFormat::Depth32Float)
                .flags
                .sample_count_supported(2);
        if !supported {
            return;
        }
        let error_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let renderer = GpuWorldRenderer::new_with_config(
            &device,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            2,
            false,
        );
        let error = block_on(error_scope.pop());
        assert!(
            error.is_none(),
            "2x MSAA pipeline creation must not produce a validation error: {error:?}"
        );
        assert_eq!(renderer.sample_count(), 2);
    }

    #[test]
    fn gpu_terrain_pass_writes_terrain_color_and_depth() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        for index in 1..=16usize {
            palette[index] = [(16 * index) as u8, 8 * index as u8, 128 + index as u8];
        }
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0xf000_0000,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let Some(pixels) = render_test_frame(&terrain, &scene, &palette, false) else {
            return;
        };
        let offset = (32 * 64 + 32) * 4;
        let center = [
            pixels[offset],
            pixels[offset + 1],
            pixels[offset + 2],
            pixels[offset + 3],
        ];
        assert_eq!(center[3], 255);
        assert!(
            center[1] > 96,
            "center pixel should contain the green terrain surface, got {center:?}"
        );
        let top_offset = (2 * 64 + 32) * 4;
        let top = [
            pixels[top_offset],
            pixels[top_offset + 1],
            pixels[top_offset + 2],
            pixels[top_offset + 3],
        ];
        assert!(
            top[..3].iter().any(|&channel| channel != 0),
            "sky pixel should not remain at the black clear color, got {top:?}"
        );
    }

    #[test]
    fn gpu_aperture_center_offset_shifts_level_terrain_horizon_by_half_aperture_extension() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [0, 0, 255];
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let Some(centered) = render_test_frame(&terrain, &scene, &palette, false) else {
            return;
        };
        let center_offset_ndc = super::projection::aperture_center_offset_ndc(64, 48);
        let Some(unextended) =
            render_test_frame_with_center_offset(&terrain, &scene, &palette, center_offset_ndc)
        else {
            return;
        };
        let first_terrain_row = |pixels: &[u8]| {
            (0..64)
                .find(|row| {
                    let offset = (row * 64 + 32) * 4;
                    let red = pixels[offset];
                    let green = pixels[offset + 1];
                    let blue = pixels[offset + 2];
                    green > 32 && green > red.saturating_add(16) && green > blue.saturating_add(16)
                })
                .expect("flat terrain must be visible below the horizon")
        };
        let centered_row = first_terrain_row(&centered);
        let unextended_row = first_terrain_row(&unextended);
        assert!(
            (28..=34).contains(&centered_row),
            "zero pitch should put the flat-terrain horizon near the extended viewport center, got row {centered_row}"
        );
        assert!(
            unextended_row < centered_row,
            "the unextended aperture must move the horizon upward, not downward: centered row {centered_row}, unextended row {unextended_row}"
        );
        assert_eq!(
            centered_row as i32 - unextended_row as i32,
            8,
            "the horizon shift must equal half the 16-row aperture extension"
        );
    }

    #[test]
    fn gpu_camera_space_billboard_renders_in_sky_and_is_terrain_depth_occluded() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        palette[250] = [255, 0, 255];
        let model = Rc::new(centered_billboard_model(250));
        let camera_card = |center_y: f32| GpuSceneObjectPart {
            model: model.clone(),
            x: 8 * WORLD_UNITS_PER_CELL as i64,
            z: 12 * WORLD_UNITS_PER_CELL as i64,
            y: 2 * WORLD_UNITS_PER_CELL as i64,
            entries: Vec::new(),
            anim_regs: [0; 8],
            scale: OBJECT_SCALE,
            face_offset: 0,
            world_vertices: None,
            camera_vertices: Some(vec![
                [-4.0, center_y - 4.0, 50.0],
                [4.0, center_y - 4.0, 50.0],
                [4.0, center_y + 4.0, 50.0],
                [-4.0, center_y + 4.0, 50.0],
            ]),
            alpha_override: None,
            post_cloud: false,
        };
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: vec![camera_card(16.0), camera_card(-8.0)],
        };
        let Some(pixels) = render_test_frame(&terrain, &scene, &palette, false) else {
            return;
        };
        let red_positions = positions_rgb(&pixels, [255, 0, 255]);
        assert!(
            red_positions.iter().any(|&(_, row)| row < 30),
            "the far camera-space card must compare equal against untouched sky depth and render: {red_positions:?}"
        );
        assert!(
            red_positions.iter().all(|&(_, row)| row < 30),
            "the second far card lies behind terrain and must be depth-occluded below the horizon: {red_positions:?}"
        );
    }

    #[test]
    fn gpu_post_cloud_object_is_composited_after_cloud_plane() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![1u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        palette[1] = [255, 0, 0];
        palette[3] = [0, 255, 0];
        palette[4] = [240, 240, 240];
        palette[5] = [78, 116, 174];
        let cloud_texels = vec![63u8; 8 * 8];
        let clouds = cg_render::CloudLayer::new(
            8,
            5 * WORLD_UNITS_PER_CELL as i32,
            &cloud_texels,
            false,
            vec![0; 64 * 256],
        );
        let model = Rc::new(centered_billboard_model(1));
        let scene_for_layer = |post_cloud| GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0x2000_0000,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: vec![GpuSceneObjectPart {
                model: model.clone(),
                x: 8 * WORLD_UNITS_PER_CELL as i64,
                z: 12 * WORLD_UNITS_PER_CELL as i64,
                y: 2 * WORLD_UNITS_PER_CELL as i64,
                entries: Vec::new(),
                anim_regs: [0; 8],
                scale: OBJECT_SCALE,
                face_offset: 0,
                world_vertices: None,
                camera_vertices: Some(vec![
                    [-0.8, -0.8, 6.0],
                    [0.8, -0.8, 6.0],
                    [0.8, 0.8, 6.0],
                    [-0.8, 0.8, 6.0],
                ]),
                alpha_override: None,
                post_cloud,
            }],
        };
        let pre_scene = scene_for_layer(false);
        let post_scene = scene_for_layer(true);
        let mut cloud_only_scene = scene_for_layer(false);
        cloud_only_scene.objects.clear();
        let cloud_only_passes = [(&terrain, &cloud_only_scene)];
        let pre_passes = [(&terrain, &pre_scene)];
        let post_passes = [(&terrain, &post_scene)];
        let Some(cloud_only_pixels) = render_test_frame_sequence_full(
            &cloud_only_passes,
            &palette,
            false,
            1,
            false,
            0.0,
            false,
            Some(&clouds),
        ) else {
            return;
        };
        let Some(pre_pixels) = render_test_frame_sequence_full(
            &pre_passes,
            &palette,
            false,
            1,
            false,
            0.0,
            false,
            Some(&clouds),
        ) else {
            return;
        };
        let Some(post_pixels) = render_test_frame_sequence_full(
            &post_passes,
            &palette,
            false,
            1,
            false,
            0.0,
            false,
            Some(&clouds),
        ) else {
            return;
        };
        let center = 4 * (32 * 64 + 32);
        let cloud_only = &cloud_only_pixels[center..center + 4];
        let pre = &pre_pixels[center..center + 4];
        let post = &post_pixels[center..center + 4];
        assert!(
            cloud_only[0] > 100 && cloud_only[1] > 100 && cloud_only[2] > 100,
            "cloud-only control must show fog-colored cloud coverage at the probe pixel: {cloud_only:?}"
        );
        assert_eq!(
            post,
            &[255, 0, 0, 255],
            "post-cloud ordnance/effect imagery must replace the already-composited cloud layer"
        );
        assert_ne!(
            pre, post,
            "the pre-cloud control must show the cloud plane blended over the same object"
        );
        assert!(
            pre[1] > 80 && pre[2] > 80,
            "pre-cloud control should contain strong fog-colored cloud coverage: pre={pre:?} post={post:?}"
        );
    }

    #[test]
    fn gpu_sun_glare_level_applies_world_whiteout_postprocess() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        palette[3] = [0, 255, 0];
        palette[4] = [224, 224, 224];
        palette[5] = [78, 116, 174];
        let mut scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let Some(baseline) = render_test_frame(&terrain, &scene, &palette, false) else {
            return;
        };
        scene.sun_glare_level = 56;
        let Some(glared) = render_test_frame(&terrain, &scene, &palette, false) else {
            return;
        };
        let rgb_at = |pixels: &[u8], x: usize, y: usize| {
            let offset = (y * 64 + x) * 4;
            [pixels[offset], pixels[offset + 1], pixels[offset + 2]]
        };
        let distance_to_fog = |rgb: [u8; 3]| {
            rgb.iter()
                .zip([224u8; 3])
                .map(|(&channel, fog)| channel.abs_diff(fog) as u32)
                .sum::<u32>()
        };
        for (x, y, label) in [(32, 32, "terrain"), (32, 2, "sky")] {
            let before = rgb_at(&baseline, x, y);
            let after = rgb_at(&glared, x, y);
            assert!(
                distance_to_fog(after) < distance_to_fog(before),
                "{label} pixel must move toward the fog/whiteout color: before {before:?}, after {after:?}"
            );
        }
    }

    #[test]
    fn gpu_fxaa_present_pass_validates_and_preserves_world_coverage() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        for index in 1..=16usize {
            palette[index] = [(16 * index) as u8, 8 * index as u8, 128 + index as u8];
        }
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0xf000_0000,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let Some(pixels) = render_test_frame_config(&terrain, &scene, &palette, false, 4, true)
        else {
            return;
        };
        let center_offset = (32 * 64 + 32) * 4;
        assert!(
            pixels[center_offset..center_offset + 3]
                .iter()
                .any(|&channel| channel != 0),
            "FXAA presentation should contain the rendered world at the frame center"
        );
        let top_offset = (2 * 64 + 32) * 4;
        assert!(
            pixels[top_offset..top_offset + 3]
                .iter()
                .any(|&channel| channel != 0),
            "FXAA presentation should contain the sky near the frame top"
        );
    }

    #[test]
    fn gpu_tads_inset_pass_validates_after_main_world_pass() {
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        for index in 1..=16usize {
            palette[index] = [(16 * index) as u8, 8 * index as u8, 128 + index as u8];
        }
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 12 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 2 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0xf000_0000,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let Some(pixels) = render_test_frame(&terrain, &scene, &palette, true) else {
            return;
        };
        let inset_offset = (16 * 64 + 16) * 4;
        assert!(
            pixels[inset_offset..inset_offset + 3]
                .iter()
                .any(|&channel| channel != 0),
            "the scissored TADS pass must leave rendered world imagery in its inset"
        );
    }

    #[test]
    fn gpu_renderer_reports_oversized_depth_target_for_cpu_fallback() {
        let _gpu_lock = gpu_test_lock();
        let Some((_adapter, device, queue)) = test_device() else {
            return;
        };
        let size = 16usize;
        let terrain = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        );
        let palette = [[0u8; 3]; 256];
        let scene = GpuScene {
            camera_x: 0,
            camera_z: 0,
            camera_alt: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 0,
            sky_color_index: 0,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = GpuWorldRenderer::new(&device, format);
        let target_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gpu_test_target_small"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let target = target_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gpu_test_encoder"),
        });
        let Some(oversized) = device.limits().max_texture_dimension_2d.checked_add(1) else {
            return;
        };
        let error = renderer
            .render(
                &device,
                &queue,
                &mut encoder,
                &target,
                GpuWorldViewport {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                    surface_width: oversized,
                    surface_height: 1,
                    source_x: 0,
                    source_y: 0,
                    source_width: 1,
                    source_height: 1,
                },
                0.0,
                &terrain,
                &scene,
                None,
                &palette,
            )
            .expect_err("oversized depth target must be reported rather than panicking");
        assert!(
            error.contains("exceeds the device 2D texture limit"),
            "unexpected fallback error: {error}"
        );
    }

    fn billboard_model(color: u8) -> Model {
        let foot16 = 1i32 << 16;
        cg_asset::three_do::Model {
            name: "test".to_string(),
            header_dwords: [0; 7],
            faces: vec![cg_asset::three_do::Face {
                texture: String::new(),
                tex_wlog2: 0,
                tex_hlog2: 0,
                transparency_key: 0,
                rgb: [0, 0, 0],
                specular_enable: 0,
                specular_cache_index: 0,
                flags: 0,
                flat_color: color,
                texture_pixels: None,
                texture_width: 0,
                texture_height: 0,
                anim_frames: 0,
                anim_register: 0,
            }],
            vertices: vec![
                cg_asset::three_do::Vertex { x: -6 * foot16, y: 0, z: 0, u: 0, v: 0 },
                cg_asset::three_do::Vertex { x: 6 * foot16, y: 0, z: 0, u: 0, v: 0 },
                cg_asset::three_do::Vertex { x: 6 * foot16, y: 0, z: 12 * foot16, u: 0, v: 0 },
                cg_asset::three_do::Vertex { x: -6 * foot16, y: 0, z: 12 * foot16, u: 0, v: 0 },
            ],
            triangles: vec![
                cg_asset::three_do::Triangle {
                    flags: 0,
                    face: 0,
                    verts: [0, 1, 2],
                    normals: [0, 0, 0],
                },
                cg_asset::three_do::Triangle {
                    flags: 0,
                    face: 0,
                    verts: [0, 2, 3],
                    normals: [0, 0, 0],
                },
            ],
            normals: Vec::new(),
            attachments: Vec::new(),
        }
    }

    fn centered_billboard_model(color: u8) -> Model {
        let half_extent16 = 2i32 << 16;
        cg_asset::three_do::Model {
            name: "centered-test".to_string(),
            header_dwords: [0; 7],
            faces: vec![cg_asset::three_do::Face {
                texture: String::new(),
                tex_wlog2: 0,
                tex_hlog2: 0,
                transparency_key: 0,
                rgb: [0, 0, 0],
                specular_enable: 0,
                specular_cache_index: 0,
                flags: 0,
                flat_color: color,
                texture_pixels: None,
                texture_width: 0,
                texture_height: 0,
                anim_frames: 0,
                anim_register: 0,
            }],
            vertices: vec![
                cg_asset::three_do::Vertex { x: -half_extent16, y: 0, z: -half_extent16, u: 0, v: 0 },
                cg_asset::three_do::Vertex { x: half_extent16, y: 0, z: -half_extent16, u: 0, v: 0 },
                cg_asset::three_do::Vertex { x: half_extent16, y: 0, z: half_extent16, u: 0, v: 0 },
                cg_asset::three_do::Vertex { x: -half_extent16, y: 0, z: half_extent16, u: 0, v: 0 },
            ],
            triangles: vec![
                cg_asset::three_do::Triangle {
                    flags: 0,
                    face: 0,
                    verts: [0, 1, 2],
                    normals: [0, 0, 0],
                },
                cg_asset::three_do::Triangle {
                    flags: 0,
                    face: 0,
                    verts: [0, 2, 3],
                    normals: [0, 0, 0],
                },
            ],
            normals: Vec::new(),
            attachments: Vec::new(),
        }
    }

    fn billboard_part(color: u8, z_cells: i64) -> GpuSceneObjectPart {
        GpuSceneObjectPart {
            model: Rc::new(billboard_model(color)),
            x: 8 * WORLD_UNITS_PER_CELL as i64,
            z: z_cells * WORLD_UNITS_PER_CELL as i64,
            y: WORLD_UNITS_PER_CELL as i64,
            entries: Vec::new(),
            anim_regs: [0; 8],
            scale: OBJECT_SCALE,
            face_offset: 0,
            world_vertices: None,
            camera_vertices: None,
            alpha_override: None,
            post_cloud: false,
        }
    }

    fn count_rgb(pixels: &[u8], rgb: [u8; 3]) -> usize {
        pixels
            .chunks_exact(4)
            .filter(|pixel| pixel[0] == rgb[0] && pixel[1] == rgb[1] && pixel[2] == rgb[2])
            .count()
    }

    fn positions_rgb(pixels: &[u8], rgb: [u8; 3]) -> Vec<(usize, usize)> {
        pixels
            .chunks_exact(4)
            .enumerate()
            .filter_map(|(index, pixel)| {
                (pixel[0] == rgb[0] && pixel[1] == rgb[1] && pixel[2] == rgb[2])
                    .then_some((index % 64, index / 64))
            })
            .collect()
    }

    fn depth_occlusion_fixture() -> (Terrain, Terrain, [[u8; 3]; 256], GpuScene) {
        let size = 16usize;
        let mut elevations = vec![8u8; size * size];
        for row in 8..10 {
            for col in 0..size {
                elevations[row * size + col] = 40;
            }
        }
        let characters = vec![0u8; size * size];
        let colors = vec![3u8; size * size];
        let hilly = Terrain::from_oracle_maps(size, &elevations, &colors, &characters, 19);
        let flat = Terrain::from_oracle_maps(
            size,
            &vec![8u8; size * size],
            &colors,
            &characters,
            19,
        );
        let mut palette = [[0u8; 3]; 256];
        palette[1] = [255, 0, 0];
        palette[2] = [0, 0, 255];
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 14 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 4 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0xf000_0000,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: vec![billboard_part(1, 11), billboard_part(2, 6)],
        };
        (hilly, flat, palette, scene)
    }

    #[test]
    fn gpu_terrain_depth_occludes_objects_and_near_objects_remain_visible() {
        let (hilly, flat, palette, scene) = depth_occlusion_fixture();
        let Some(flat_pixels) = render_test_frame(&flat, &scene, &palette, false) else {
            return;
        };
        let Some(hilly_pixels) = render_test_frame(&hilly, &scene, &palette, false) else {
            return;
        };
        let flat_red = count_rgb(&flat_pixels, [255, 0, 0]);
        let flat_blue = count_rgb(&flat_pixels, [0, 0, 255]);
        let hilly_red = count_rgb(&hilly_pixels, [255, 0, 0]);
        let hilly_blue = count_rgb(&hilly_pixels, [0, 0, 255]);
        assert!(flat_red > 0, "near object should render on flat terrain");
        assert!(flat_blue > 0, "far object control should render on flat terrain");
        assert!(
            hilly_red > 0,
            "object in front of the hill should remain visible (flat r={flat_red} b={flat_blue}, hilly r={hilly_red} b={hilly_blue})"
        );
        assert_eq!(
            hilly_blue, 0,
            "raised terrain should occlude the farther object (flat counts r={flat_red} b={flat_blue}, hilly red={hilly_red}, blue positions {:?})",
            positions_rgb(&hilly_pixels, [0, 0, 255])
        );
    }

    #[test]
    fn gpu_terrain_depth_reinitializes_persistent_depth_without_clear() {
        let (hilly, flat, palette, scene) = depth_occlusion_fixture();
        let passes = [(&hilly, &scene), (&flat, &scene)];
        let Some(pixels) = render_test_frame_sequence_config(&passes, &palette, false, 4, false)
        else {
            return;
        };
        assert!(
            count_rgb(&pixels, [255, 0, 0]) > 0,
            "near object should remain visible after the flat terrain rewrite"
        );
        assert!(
            count_rgb(&pixels, [0, 0, 255]) > 0,
            "stale depth from the earlier hilly pass must not occlude the far object"
        );
    }

    fn rough_terrain(size: usize) -> Terrain {
        // Deterministic pseudo-random ridged heightfield: much rougher than
        // the occlusion fixture so the raymarcher exercises both rejection
        // and hit paths across every coarse cell.
        let mut elevations = vec![0u8; size * size];
        for z in 0..size {
            for x in 0..size {
                let hash = (x as u32)
                    .wrapping_mul(1664525)
                    .wrapping_add((z as u32).wrapping_mul(1013904223))
                    ^ 0x5bf0_3635;
                let ridge = ((x as u32).wrapping_mul(7) + (z as u32).wrapping_mul(3)) % 11;
                elevations[z * size + x] = 8 + ((hash >> 13) as u8 % 24) + ridge as u8;
            }
        }
        Terrain::from_oracle_maps(
            size,
            &elevations,
            &vec![3u8; size * size],
            &vec![0u8; size * size],
            19,
        )
    }

    #[test]
    fn padded_intermediate_mip_bounds_every_bilinear_corner_in_its_footprint() {
        let size = 16usize;
        let terrain = rough_terrain(size);
        let level0 = &terrain.mips[0];
        let shift = 1u32;
        let padded = padded_intermediate_mip(level0, size, shift);
        let int_size = size >> shift;
        let height_at = |x: usize, z: usize| level0[(z & (size - 1)) * size + (x & (size - 1))].raw() >> 8;
        for mz in 0..int_size {
            for mx in 0..int_size {
                let bound = padded[mz * int_size + mx] >> 8;
                assert!(bound > 0, "rough terrain must produce nonzero bounds");
                let footprint = 1usize << shift;
                for cz in (mz << shift)..(mz << shift) + footprint {
                    for cx in (mx << shift)..(mx << shift) + footprint {
                        for (corner_x, corner_z) in
                            [(cx, cz), (cx + 1, cz), (cx, cz + 1), (cx + 1, cz + 1)]
                        {
                            assert!(
                                height_at(corner_x, corner_z) <= bound,
                                "corner height {} at ({corner_x},{corner_z}) exceeds padded bound {bound} of mip cell ({mx},{mz})",
                                height_at(corner_x, corner_z)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn gpu_intermediate_mip_rejection_is_pixel_identical() {
        let size = 16usize;
        let terrain = rough_terrain(size);
        let mut palette = [[0u8; 3]; 256];
        for index in 1..=16usize {
            palette[index] = [(16 * index) as u8, 8 * index as u8, 128 + index as u8];
        }
        palette[1] = [255, 0, 0];
        palette[2] = [0, 0, 255];
        palette[3] = [0, 255, 0];
        palette[4] = [112, 142, 158];
        palette[5] = [78, 116, 174];
        // A low grazing camera just above the ridges: rays skim across many
        // coarse cells, so the refinement loop runs constantly and the
        // intermediate mip rejects large fractions of the sample lattice.
        let scene = GpuScene {
            camera_x: 8 * WORLD_UNITS_PER_CELL as i64,
            camera_z: 14 * WORLD_UNITS_PER_CELL as i64,
            camera_alt: 4 * WORLD_UNITS_PER_CELL as i64,
            yaw: 0,
            pitch: 0xf800_0000,
            roll: 0,
            zoom_focal_scale: 1.0,
            max_distance_cells: 50.0,
            terrain_detail_mip0_cells: 176.0,
            terrain_detail_cutoff_cells: 176.0,
            fog_color_index: 4,
            sky_color_index: 5,
            sun_light: [0.0, 0.0, 1.0],
            shade_table: None,
            blend_table: None,
            object_lighting: None,
            sun_glare_level: 0,
            objects: vec![billboard_part(1, 11), billboard_part(2, 6)],
        };
        let passes = [(&terrain, &scene)];
        let Some(rejected) =
            render_test_frame_sequence_full(&passes, &palette, false, 4, false, 0.0, false, None)
        else {
            return;
        };
        let Some(reference) =
            render_test_frame_sequence_full(&passes, &palette, false, 4, false, 0.0, true, None)
        else {
            return;
        };
        let distinct = reference
            .chunks_exact(4)
            .map(|pixel| (pixel[0], pixel[1], pixel[2]))
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        assert!(
            distinct > 2,
            "control frame must contain meaningful terrain and sky content, not a vacuous clear"
        );
        assert_eq!(
            rejected, reference,
            "intermediate-mip rejection must be pixel-identical to the unevaluated reference"
        );
    }
