use cg_render::Terrain;
use cg_shell::wgpu;
use cg_shell::GpuWorldViewport;

use super::object::push_object_vertices;
use super::projection::camera_basis;
use super::renderer::GpuWorldRenderer;
use super::uniforms::uniform_bytes;
use super::{GpuScene, INITIAL_VERTEX_CAPACITY};

impl GpuWorldRenderer {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: GpuWorldViewport,
        aperture_center_offset_ndc: f32,
        terrain: &Terrain,
        scene: &GpuScene,
        clouds: Option<&cg_render::CloudLayer>,
        palette: &[[u8; 3]; 256],
    ) -> Result<(), String> {
        self.render_scene_pass(
            device,
            queue,
            encoder,
            target,
            viewport,
            aperture_center_offset_ndc,
            terrain,
            scene,
            clouds,
            palette,
            true,
            false,
        )
    }

    /// Render the small target-camera inset over already-presented world
    /// pixels. Color is preserved; only the inset scissor receives new imagery.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_tads(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: GpuWorldViewport,
        terrain: &Terrain,
        scene: &GpuScene,
        clouds: Option<&cg_render::CloudLayer>,
        palette: &[[u8; 3]; 256],
    ) -> Result<(), String> {
        self.render_scene_pass(
            device, queue, encoder, target, viewport, 0.0, terrain, scene, clouds, palette,
            false, true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene_pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: GpuWorldViewport,
        aperture_center_offset_ndc: f32,
        terrain: &Terrain,
        scene: &GpuScene,
        clouds: Option<&cg_render::CloudLayer>,
        palette: &[[u8; 3]; 256],
        clear_color: bool,
        tads_slot: bool,
    ) -> Result<(), String> {
        if viewport.width == 0 || viewport.height == 0 {
            return Err("GPU world viewport is empty".to_string());
        }
        let max_texture_dimension = device.limits().max_texture_dimension_2d;
        if viewport.surface_width > max_texture_dimension
            || viewport.surface_height > max_texture_dimension
        {
            return Err(format!(
                "GPU depth target {}x{} exceeds the device 2D texture limit {max_texture_dimension}",
                viewport.surface_width, viewport.surface_height,
            ));
        }
        self.ensure_world_texture(device, viewport.surface_width, viewport.surface_height);
        self.ensure_msaa(device, viewport.surface_width, viewport.surface_height);
        self.ensure_depth(device, viewport.surface_width, viewport.surface_height);
        self.ensure_clouds(device, queue, clouds);
        self.ensure_terrain(device, queue, terrain);
        self.write_palette(queue, palette);
        self.write_shade_table(queue, scene);
        let (right, up, forward) = camera_basis(scene.yaw, scene.pitch, scene.roll);
        let fog = palette[scene.fog_color_index as usize].map(|channel| channel as f32 / 255.0);
        let sky = palette[scene.sky_color_index as usize].map(|channel| channel as f32 / 255.0);
        let uniform_buffer = if tads_slot {
            &self.tads_uniform_buffer
        } else {
            &self.uniform_buffer
        };
        queue.write_buffer(
            uniform_buffer,
            0,
            &uniform_bytes(
                scene,
                viewport,
                right,
                up,
                forward,
                fog,
                sky,
                self.srgb_target,
                self.terrain_coarse_shift,
                self.terrain_detail_enabled,
                self.terrain_max_height,
                clouds,
                if self.test_disable_intermediate_rejection {
                    None
                } else {
                    self.terrain_intermediate_shift
                },
                aperture_center_offset_ndc,
            ),
        );

        push_object_vertices(
            scene,
            palette,
            right,
            up,
            forward,
            viewport.source_width as f32,
            viewport.source_height as f32,
            &mut self.object_atlas,
            queue,
            &mut self.object_scratch,
            &mut self.object_opaque_bytes,
            &mut self.object_translucent_bytes,
            &mut self.object_post_opaque_bytes,
            &mut self.object_post_translucent_bytes,
        );
        let opaque_count = (self.object_opaque_bytes.len() / 60) as u32;
        let translucent_count = (self.object_translucent_bytes.len() / 60) as u32;
        let post_opaque_count = (self.object_post_opaque_bytes.len() / 60) as u32;
        let post_translucent_count = (self.object_post_translucent_bytes.len() / 60) as u32;
        let required_capacity = (self.object_opaque_bytes.len()
            + self.object_translucent_bytes.len()
            + self.object_post_opaque_bytes.len()
            + self.object_post_translucent_bytes.len())
        .max(INITIAL_VERTEX_CAPACITY);
        let vertex_slot = if tads_slot {
            &mut self.tads_vertex_buffer
        } else {
            &mut self.vertex_buffer
        };
        let recreate = vertex_slot
            .as_ref()
            .map_or(true, |(_, capacity)| *capacity < required_capacity);
        if recreate {
            let capacity = required_capacity.next_power_of_two();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("comanche_gpu_object_vertices"),
                size: capacity as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *vertex_slot = Some((buffer, capacity));
        }
        let Some((vertex_buffer, _)) = vertex_slot.as_ref() else {
            return Err("GPU object vertex buffer was not created".to_string());
        };
        let translucent_offset = self.object_opaque_bytes.len();
        let post_opaque_offset = translucent_offset + self.object_translucent_bytes.len();
        let post_translucent_offset = post_opaque_offset + self.object_post_opaque_bytes.len();
        if !self.object_opaque_bytes.is_empty() {
            queue.write_buffer(vertex_buffer, 0, &self.object_opaque_bytes);
        }
        if !self.object_translucent_bytes.is_empty() {
            queue.write_buffer(
                vertex_buffer,
                translucent_offset as u64,
                &self.object_translucent_bytes,
            );
        }
        if !self.object_post_opaque_bytes.is_empty() {
            queue.write_buffer(
                vertex_buffer,
                post_opaque_offset as u64,
                &self.object_post_opaque_bytes,
            );
        }
        if !self.object_post_translucent_bytes.is_empty() {
            queue.write_buffer(
                vertex_buffer,
                post_translucent_offset as u64,
                &self.object_post_translucent_bytes,
            );
        }
        let bind_group_slot = if tads_slot {
            &self.tads_bind_group
        } else {
            &self.bind_group
        };
        let Some(bind_group) = bind_group_slot.as_ref() else {
            return Err("GPU terrain bind group was not created".to_string());
        };
        let Some((_, depth_view, _, _)) = self.depth_texture.as_ref() else {
            return Err("GPU depth target was not created".to_string());
        };
        let scene_target = if self.fxaa_enabled {
            let Some((_, world_view, _, _, _)) = self.world_texture.as_ref() else {
                return Err("GPU postprocess world target was not created".to_string());
            };
            world_view
        } else {
            target
        };
        let color_view = self
            .msaa_texture
            .as_ref()
            .map(|(_, view, _, _)| view)
            .unwrap_or(scene_target);
        let resolve_target = (self.sample_count != 1).then_some(scene_target);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("comanche_gpu_world_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target,
                ops: wgpu::Operations {
                    load: if clear_color {
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(
            viewport.x as f32,
            viewport.y as f32,
            viewport.width as f32,
            viewport.height as f32,
            0.0,
            1.0,
        );
        pass.set_scissor_rect(viewport.x, viewport.y, viewport.width, viewport.height);
        pass.set_bind_group(0, bind_group, &[]);
        pass.set_pipeline(&self.terrain_pipeline);
        pass.draw(0..3, 0..1);
        let any_objects = opaque_count != 0
            || translucent_count != 0
            || post_opaque_count != 0
            || post_translucent_count != 0;
        if any_objects {
            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        }
        if opaque_count != 0 {
            pass.set_pipeline(&self.object_opaque_pipeline);
            pass.draw(0..opaque_count, 0..1);
        }
        if translucent_count != 0 {
            pass.set_pipeline(&self.object_transparent_pipeline);
            pass.draw(opaque_count..opaque_count + translucent_count, 0..1);
        }
        if clouds.is_some_and(|clouds| clouds.altitude != 0 && !clouds.mips.is_empty()) {
            pass.set_pipeline(&self.cloud_pipeline);
            pass.draw(0..3, 0..1);
        }
        let first_post_opaque = opaque_count + translucent_count;
        if post_opaque_count != 0 {
            pass.set_pipeline(&self.object_opaque_pipeline);
            pass.draw(first_post_opaque..first_post_opaque + post_opaque_count, 0..1);
        }
        if post_translucent_count != 0 {
            let first_post_translucent = first_post_opaque + post_opaque_count;
            pass.set_pipeline(&self.object_transparent_pipeline);
            pass.draw(
                first_post_translucent..first_post_translucent + post_translucent_count,
                0..1,
            );
        }
        if !tads_slot && scene.sun_glare_level > 0 {
            pass.set_pipeline(&self.glare_pipeline);
            pass.draw(0..3, 0..1);
        }
        Ok(())
    }
}
