use cg_render::Terrain;
use cg_shell::wgpu;
use cg_shell::GpuWorldViewport;

use super::renderer::GpuWorldRenderer;
use super::GpuScene;

fn noop_raw_waker() -> std::task::RawWaker {
    unsafe fn clone(_: *const ()) -> std::task::RawWaker {
        noop_raw_waker()
    }
    unsafe fn noop(_: *const ()) {}
    std::task::RawWaker::new(
        std::ptr::null(),
        &std::task::RawWakerVTable::new(clone, noop, noop, noop),
    )
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let waker = unsafe { std::task::Waker::from_raw(noop_raw_waker()) };
    let mut context = std::task::Context::from_waker(&waker);
    let mut future: std::pin::Pin<Box<F>> = Box::pin(future);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::yield_now();
    }
}

/// Render one extracted mission world offscreen and return tightly packed
/// RGBA bytes. This validation path uses the same pipelines as interactive
/// presentation without requiring a window surface.
pub(crate) fn render_scene_offscreen(
    width: u32,
    height: u32,
    terrain: &Terrain,
    scene: &GpuScene,
    clouds: Option<&cg_render::CloudLayer>,
    palette: &[[u8; 3]; 256],
) -> Result<Vec<u8>, String> {
    render_scene_offscreen_viewport(
        width,
        height,
        terrain,
        scene,
        clouds,
        palette,
        GpuWorldViewport {
            x: 0,
            y: 0,
            width,
            height,
            surface_width: width,
            surface_height: height,
            source_x: 0,
            source_y: 0,
            source_width: width as i32,
            source_height: height as i32,
        },
        0.0,
    )
}

/// Render one extracted mission world through an explicit source aperture.
/// This mirrors interactive cockpit presentation, where the world viewport is
/// often shorter than the indexed framebuffer rather than the full target.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_scene_offscreen_viewport(
    width: u32,
    height: u32,
    terrain: &Terrain,
    scene: &GpuScene,
    clouds: Option<&cg_render::CloudLayer>,
    palette: &[[u8; 3]; 256],
    viewport: GpuWorldViewport,
    aperture_center_offset_ndc: f32,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("offscreen GPU frame dimensions must be nonzero".to_string());
    }
    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .or_else(|_| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
    })
    .map_err(|_| "no wgpu adapter is available for the GPU renderer".to_string())?;
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .map_err(|error| format!("wgpu device creation failed: {error}"))?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = GpuWorldRenderer::new(&device, format);
    let target_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("comanche_gpu_offscreen_target"),
        size: wgpu::Extent3d {
            width,
            height,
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
    let unpadded_row_bytes = width as usize * 4;
    let padded_row_bytes = (unpadded_row_bytes + 255) & !255;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("comanche_gpu_offscreen_readback"),
        size: (padded_row_bytes * height as usize) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("comanche_gpu_offscreen_encoder"),
    });
    renderer.render(
        &device,
        &queue,
        &mut encoder,
        &target,
        viewport,
        aperture_center_offset_ndc,
        terrain,
        scene,
        clouds,
        palette,
    )?;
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
                bytes_per_row: Some(padded_row_bytes as u32),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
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
        .map_err(|error| format!("GPU readback callback failed: {error}"))?
        .map_err(|error| format!("GPU readback mapping failed: {error}"))?;
    let mapped = slice.get_mapped_range();
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for row in 0..height as usize {
        let start = row * padded_row_bytes;
        rgba.extend_from_slice(&mapped[start..start + unpadded_row_bytes]);
    }
    drop(mapped);
    readback.unmap();
    Ok(rgba)
}
