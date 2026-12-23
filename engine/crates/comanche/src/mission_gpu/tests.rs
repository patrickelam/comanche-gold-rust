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

    fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::default());
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))?;
        let pair = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).ok()?;
        pair.0.on_uncaptured_error(Box::new(|error| {
            eprintln!("wgpu test validation error: {error}");
        }));
        Some(pair)
    }

    fn render_test_frame(
        terrain: &Terrain,
        scene: &GpuScene,
        palette: &[[u8; 3]; 256],
        with_tads: bool,
    ) -> Option<Vec<u8>> {
        let _gpu_lock = gpu_test_lock();
        let (device, queue) = test_device()?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = GpuWorldRenderer::new_with_sample_count(&device, format, 4);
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
        renderer
            .render(
                &device,
                &queue,
                &mut encoder,
                &target,
                full_viewport,
                terrain,
                scene,
                None,
                palette,
            )
            .expect("test GPU render");
        if with_tads {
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
                    terrain,
                    scene,
                    None,
                    palette,
                )
                .expect("test GPU TADS inset render");
        }
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &target_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &readback,
                layout: wgpu::ImageDataLayout {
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
        device.poll(wgpu::Maintain::Wait);
        receiver
            .recv()
            .expect("readback callback")
            .expect("readback map");
        let pixels = slice.get_mapped_range().to_vec();
        readback.unmap();
        Some(pixels)
    }

    #[test]
    fn gpu_pipelines_validate_when_adapter_is_available() {
        let _gpu_lock = gpu_test_lock();
        let Some((device, _queue)) = test_device() else {
            return;
        };
        let _renderer = GpuWorldRenderer::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb);
        let msaa_renderer = GpuWorldRenderer::new_with_sample_count(
            &device,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            4,
        );
        assert_eq!(msaa_renderer.sample_count(), 4);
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
        let Some((device, queue)) = test_device() else {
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

    #[test]
    fn gpu_terrain_depth_occludes_objects_and_near_objects_remain_visible() {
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
            objects: vec![billboard_part(1, 11), billboard_part(2, 6)],
        };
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
