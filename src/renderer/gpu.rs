use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::storage::{Slice2D, SpatialDomain};
use crate::vim_state::{ColormapId, ViewerState};

use super::RendererError;
use super::colormap::{LUT_WIDTH, build_lut_rgba8};
use super::hud::HudSnapshot;
use super::layout::{Rect, WindowLayout};
use super::points::PointCloudRenderer;
use super::ui::UiOverlayRenderer;

// Layout must match 16-byte aligned `struct Uniforms` in shader.wgsl.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShaderUniforms {
    pub scale_and_dims: [f32; 4],
    pub viewport: [f32; 4],
    pub cursor_and_flags: [f32; 4],
    pub selection: [f32; 4],
    pub surface_info: [f32; 4],
    pub nan_color: [f32; 4],
}

impl ShaderUniforms {
    pub fn from_state(state: &ViewerState, surface_w: u32, surface_h: u32) -> Self {
        let (sel_mode, selection) = if let Some(b) = state.selection_box() {
            (
                1.0,
                [
                    b.i_min as f32,
                    b.j_min as f32,
                    b.i_max as f32,
                    b.j_max as f32,
                ],
            )
        } else if state.selection.is_some() {
            (2.0, [0.0; 4])
        } else {
            (0.0, [0.0; 4])
        };

        Self {
            scale_and_dims: [
                state.scale.vmin,
                state.scale.vmax,
                state.grid_width.max(1) as f32,
                state.grid_height.max(1) as f32,
            ],
            viewport: [
                state.viewport.i_min as f32,
                state.viewport.j_min as f32,
                state.viewport.i_max as f32,
                state.viewport.j_max as f32,
            ],
            cursor_and_flags: [
                state.cursor.i as f32,
                state.cursor.j as f32,
                1.0,
                sel_mode,
            ],
            selection,
            surface_info: [
                surface_w as f32,
                surface_h as f32,
                if state.y_descending { 1.0 } else { 0.0 },
                1.0,
            ],
            nan_color: [0.22, 0.18, 0.25, 1.0],
        }
    }

    pub fn with_scale_factor(mut self, scale_factor: f32) -> Self {
        self.surface_info[3] = scale_factor.clamp(1.0, 4.0);
        self
    }
}

pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,

    data_texture: wgpu::Texture,
    sel_mask_texture: wgpu::Texture,
    data_dims: (u32, u32),
    uploaded_sel_rev: u64,
    xsec_texture: wgpu::Texture,
    xsec_mask_texture: wgpu::Texture,
    xsec_uniform_buffer: wgpu::Buffer,
    xsec_bind_group: wgpu::BindGroup,
    xsec_dims: (u32, u32),
    uploaded_xsec_rev: u64,
    cmap_texture: wgpu::Texture,
    cmap_view: wgpu::TextureView,
    cmap_sampler: wgpu::Sampler,
    active_cmap: ColormapId,
    uniform_buffer: wgpu::Buffer,
    scale_factor: f32,
    points: PointCloudRenderer,
    ui: UiOverlayRenderer,
}

impl WgpuRenderer {
    pub fn new(
        window: Arc<Window>,
        display_handle: OwnedDisplayHandle,
    ) -> Result<Self, RendererError> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale_factor = window.scale_factor() as f32;

        let backends = if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY)
        };

        let mut instance_desc =
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display_handle));
        instance_desc.backends = backends;
        let instance = wgpu::Instance::new(instance_desc);

        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|e| RendererError::SurfaceCreate(e.to_string()))?;

        let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        })) {
            Ok(adapter) => adapter,
            Err(primary_err) => {
                tracing::warn!(
                    "Primary GPU adapter unavailable ({primary_err}); retrying with software fallback adapter"
                );
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    force_fallback_adapter: true,
                    compatible_surface: Some(&surface),
                    apply_limit_buckets: false,
                }))
                .map_err(|fallback_err| {
                    RendererError::AdapterNotFound(format!(
                        "{primary_err}; fallback failed: {fallback_err}"
                    ))
                })?
            }
        };

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("ncvi-gpu-device"),
            ..Default::default()
        }))
        .map_err(|e| RendererError::DeviceCreate(e.to_string()))?;

        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or(RendererError::SurfaceUnsupported)?;
        let caps = surface.get_capabilities(&adapter);
        if let Some(srgb_fmt) = caps.formats.iter().copied().find(|f| f.is_srgb()) {
            config.format = srgb_fmt;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let adapter_info = adapter.get_info();
        tracing::info!(
            "Initialized wgpu renderer: adapter='{}' backend={:?} device_type={:?} surface_format={:?}",
            adapter_info.name,
            adapter_info.backend,
            adapter_info.device_type,
            config.format
        );

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ncvi-grid-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ncvi-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ncvi-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ncvi-grid-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let data_texture = create_data_texture(&device, 1, 1);
        let data_view = data_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sel_mask_texture = create_sel_mask_texture(&device, 1, 1);
        let sel_mask_view = sel_mask_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let active_cmap = ColormapId::Viridis;
        let cmap_texture = create_cmap_texture(&device);
        upload_cmap_lut(&queue, &cmap_texture, active_cmap);
        let cmap_view = cmap_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let cmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ncvi-cmap-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ncvi-uniform-buffer"),
            size: std::mem::size_of::<ShaderUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = build_bind_group(
            &device,
            &bind_group_layout,
            &data_view,
            &cmap_view,
            &cmap_sampler,
            &uniform_buffer,
            &sel_mask_view,
        );

        let xsec_texture = create_data_texture(&device, 1, 1);
        let xsec_view = xsec_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let xsec_mask_texture = create_sel_mask_texture(&device, 1, 1);
        let xsec_mask_view = xsec_mask_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let xsec_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ncvi-xsec-uniform-buffer"),
            size: std::mem::size_of::<ShaderUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let xsec_bind_group = build_bind_group(
            &device,
            &bind_group_layout,
            &xsec_view,
            &cmap_view,
            &cmap_sampler,
            &xsec_uniform_buffer,
            &xsec_mask_view,
        );

        let points = PointCloudRenderer::new(&device, config.format, &cmap_view, &cmap_sampler);
        let ui = UiOverlayRenderer::new(
            &device,
            config.format,
            &cmap_view,
            &cmap_sampler,
            scale_factor,
        );

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group_layout,
            bind_group,
            data_texture,
            sel_mask_texture,
            data_dims: (1, 1),
            uploaded_sel_rev: u64::MAX,
            xsec_texture,
            xsec_mask_texture,
            xsec_uniform_buffer,
            xsec_bind_group,
            xsec_dims: (1, 1),
            uploaded_xsec_rev: u64::MAX,
            cmap_texture,
            cmap_view,
            cmap_sampler,
            active_cmap,
            uniform_buffer,
            scale_factor,
            points,
            ui,
        })
    }

    pub fn set_scale_factor(&mut self, scale_factor: f64) {
        self.scale_factor = (scale_factor as f32).clamp(0.75, 4.0);
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn upload_slice(&mut self, slice: &Slice2D, domain: &SpatialDomain) {
        self.ui.set_spatial_domain(domain);
        if domain.is_unstructured() {
            self.points.set_slice(slice, domain);
            return;
        }
        let w = slice.width.max(1) as u32;
        let h = slice.height.max(1) as u32;
        if (w, h) != self.data_dims {
            self.data_texture = create_data_texture(&self.device, w, h);
            self.sel_mask_texture = create_sel_mask_texture(&self.device, w, h);
            let data_view = self
                .data_texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let sel_mask_view = self
                .sel_mask_texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            self.bind_group = build_bind_group(
                &self.device,
                &self.bind_group_layout,
                &data_view,
                &self.cmap_view,
                &self.cmap_sampler,
                &self.uniform_buffer,
                &sel_mask_view,
            );
            self.data_dims = (w, h);
            self.uploaded_sel_rev = u64::MAX;
        }

        let bytes: &[u8] = bytemuck::cast_slice(&slice.data);
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.data_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn render(&mut self, state: &ViewerState, hud: &HudSnapshot) -> Result<(), RendererError> {
        if state.scale.colormap != self.active_cmap {
            upload_cmap_lut(&self.queue, &self.cmap_texture, state.scale.colormap);
            self.active_cmap = state.scale.colormap;
        }

        let (vp_w, vp_h) = if state.is_unstructured {
            let ratio = state
                .geo_viewport
                .or(state.full_geo_bounds)
                .map_or(1.5, |b| b.aspect_ratio());
            (((ratio * 1000.0).round() as usize).max(1), 1000)
        } else {
            (
                state.viewport.i_max.saturating_sub(state.viewport.i_min) + 1,
                state.viewport.j_max.saturating_sub(state.viewport.j_min) + 1,
            )
        };
        let layout = WindowLayout::compute_with_split(
            self.config.width,
            self.config.height,
            self.scale_factor,
            vp_w,
            vp_h,
            state.aspect_mode,
            hud.has_split,
            hud.split_ratio,
        );

        if state.is_unstructured {
            self.points.prepare(
                &self.device,
                &self.queue,
                state,
                layout.map_rect.w,
                layout.map_rect.h,
                self.scale_factor,
            );
        } else {
            if state.selection_revision != self.uploaded_sel_rev {
                let (w, h) = self.data_dims;
                if let Some(ref sel) = state.selection
                    && let Some(mask) = sel.build_mask_u8(w as usize, h as usize)
                {
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.sel_mask_texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &mask,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(w),
                            rows_per_image: Some(h),
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                self.uploaded_sel_rev = state.selection_revision;
            }

            let map_vp = clamp_viewport_px(layout.map_rect, self.config.width, self.config.height);
            let (mw, mh) = map_vp.map_or((1, 1), |(_, _, w, h)| (w, h));
            let uniforms = ShaderUniforms::from_state(state, mw, mh)
                .with_scale_factor(self.scale_factor);
            self.queue
                .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        }

        if let (Some(xsec), Some(plot_rect)) = (state.xsec.as_ref(), layout.secondary_plot_rect) {
            let xw = xsec.slice.width.max(1) as u32;
            let xh = xsec.slice.height.max(1) as u32;
            if state.xsec_revision != self.uploaded_xsec_rev || (xw, xh) != self.xsec_dims {
                if (xw, xh) != self.xsec_dims {
                    self.xsec_texture = create_data_texture(&self.device, xw, xh);
                    let xsec_view = self
                        .xsec_texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    let xsec_mask_view = self
                        .xsec_mask_texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    self.xsec_bind_group = build_bind_group(
                        &self.device,
                        &self.bind_group_layout,
                        &xsec_view,
                        &self.cmap_view,
                        &self.cmap_sampler,
                        &self.xsec_uniform_buffer,
                        &xsec_mask_view,
                    );
                    self.xsec_dims = (xw, xh);
                }
                let bytes: &[u8] = bytemuck::cast_slice(&xsec.slice.data);
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.xsec_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(xw * 4),
                        rows_per_image: Some(xh),
                    },
                    wgpu::Extent3d {
                        width: xw,
                        height: xh,
                        depth_or_array_layers: 1,
                    },
                );
                self.uploaded_xsec_rev = state.xsec_revision;
            }

            let (xv_min, xv_max) = if let Some(ref info) = hud.xsec_info {
                (info.vmin, info.vmax)
            } else {
                (state.scale.vmin, state.scale.vmax)
            };
            let cur_x = xsec.active_x_index.map_or(-10.0, |i| i as f32);
            let cur_y = match xsec.vertical_axis {
                crate::descriptor::LogicalAxis::T => {
                    state.t_index.min(xsec.slice.height.saturating_sub(1)) as f32
                }
                crate::descriptor::LogicalAxis::E => {
                    state.e_index.min(xsec.slice.height.saturating_sub(1)) as f32
                }
                _ => state.z_index.min(xsec.slice.height.saturating_sub(1)) as f32,
            };
            let xsec_vp = clamp_viewport_px(plot_rect, self.config.width, self.config.height);
            let (xvp_w, xvp_h) = xsec_vp.map_or((1, 1), |(_, _, w, h)| (w, h));
            let xsec_uniforms = ShaderUniforms {
                scale_and_dims: [xv_min, xv_max, xw as f32, xh as f32],
                viewport: [0.0, 0.0, (xw - 1) as f32, (xh - 1) as f32],
                cursor_and_flags: [cur_x, cur_y, 1.0, 0.0],
                selection: [0.0; 4],
                surface_info: [
                    xvp_w as f32,
                    xvp_h as f32,
                    if xsec.flip_z { 1.0 } else { 0.0 },
                    self.scale_factor.clamp(1.0, 4.0),
                ],
                nan_color: [0.22, 0.18, 0.25, 1.0],
            };
            self.queue.write_buffer(
                &self.xsec_uniform_buffer,
                0,
                bytemuck::bytes_of(&xsec_uniforms),
            );
        }

        self.ui
            .prepare(&self.device, &self.queue, &layout, hud);

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RendererError::SurfaceAcquire("validation error".to_string()));
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ncvi-frame-encoder"),
            });

        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ncvi-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0048,
                            g: 0.0060,
                            b: 0.0091,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some((sx, sy, mw, mh)) =
                clamp_viewport_px(layout.map_rect, self.config.width, self.config.height)
            {
                rpass.set_viewport(sx as f32, sy as f32, mw as f32, mh as f32, 0.0, 1.0);
                rpass.set_scissor_rect(sx, sy, mw, mh);
                if state.is_unstructured {
                    self.points.draw(&mut rpass);
                } else {
                    rpass.set_pipeline(&self.pipeline);
                    rpass.set_bind_group(0, &self.bind_group, &[]);
                    rpass.draw(0..3, 0..1);
                }
            }

            if state.xsec.is_some()
                && let Some(plot_rect) = layout.secondary_plot_rect
                && let Some((sx, sy, mw, mh)) =
                    clamp_viewport_px(plot_rect, self.config.width, self.config.height)
            {
                rpass.set_viewport(sx as f32, sy as f32, mw as f32, mh as f32, 0.0, 1.0);
                rpass.set_scissor_rect(sx, sy, mw, mh);
                rpass.set_pipeline(&self.pipeline);
                rpass.set_bind_group(0, &self.xsec_bind_group, &[]);
                rpass.draw(0..3, 0..1);
            }

            rpass.set_viewport(
                0.0,
                0.0,
                self.config.width as f32,
                self.config.height as f32,
                0.0,
                1.0,
            );
            rpass.set_scissor_rect(0, 0, self.config.width, self.config.height);
            self.ui.draw(&mut rpass);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }
}

fn create_data_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ncvi-slice-r32f"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_sel_mask_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ncvi-sel-mask-r8"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_cmap_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ncvi-colormap-lut"),
        size: wgpu::Extent3d {
            width: LUT_WIDTH,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn upload_cmap_lut(queue: &wgpu::Queue, texture: &wgpu::Texture, cmap: ColormapId) {
    let rgba = build_lut_rgba8(cmap);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(LUT_WIDTH * 4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: LUT_WIDTH,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
}

fn build_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    data_view: &wgpu::TextureView,
    cmap_view: &wgpu::TextureView,
    cmap_sampler: &wgpu::Sampler,
    uniform_buffer: &wgpu::Buffer,
    sel_mask_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ncvi-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(data_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(cmap_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(cmap_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(sel_mask_view),
            },
        ],
    })
}

fn clamp_viewport_px(rect: Rect, sw: u32, sh: u32) -> Option<(u32, u32, u32, u32)> {
    if !rect.is_valid() || sw == 0 || sh == 0 {
        return None;
    }
    let sx = (rect.x.max(0.0).round() as u32).min(sw.saturating_sub(1));
    let sy = (rect.y.max(0.0).round() as u32).min(sh.saturating_sub(1));
    let mw = (rect.w.max(1.0).round() as u32).min(sw.saturating_sub(sx));
    let mh = (rect.h.max(1.0).round() as u32).min(sh.saturating_sub(sy));
    (mw > 0 && mh > 0).then_some((sx, sy, mw, mh))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_res_2377x2260_cursor_guide_lines_never_disappear_on_gpu() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        })) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("logical GPU device");

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("test-grid-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let gw = 2377u32;
        let gh = 2260u32;
        let data_tex = create_data_texture(&device, gw, gh);
        let nan_slice = vec![f32::NAN; (gw * gh) as usize];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &data_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&nan_slice),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(gw * 4),
                rows_per_image: Some(gh),
            },
            wgpu::Extent3d {
                width: gw,
                height: gh,
                depth_or_array_layers: 1,
            },
        );
        let mask_tex = create_sel_mask_texture(&device, 1, 1);
        let cmap_tex = create_cmap_texture(&device);
        upload_cmap_lut(&queue, &cmap_tex, ColormapId::Viridis);
        let cmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: std::mem::size_of::<ShaderUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = build_bind_group(
            &device,
            &bgl,
            &data_tex.create_view(&Default::default()),
            &cmap_tex.create_view(&Default::default()),
            &cmap_sampler,
            &ubuf,
            &mask_tex.create_view(&Default::default()),
        );

        for (sw, sh, scale) in [(704u32, 665u32, 1.0f32), (1408u32, 1330u32, 2.0f32)] {
            let out_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: sw,
                    height: sh,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let out_view = out_tex.create_view(&Default::default());
            let bpr = (sw * 4).div_ceil(256) * 256;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (bpr * sh) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });

            for step in 0..16u32 {
                let ci = 1180 + step;
                let cj = 1122 + step;
                let uniforms = ShaderUniforms {
                    scale_and_dims: [-12.87, 10.42, gw as f32, gh as f32],
                    viewport: [0.0, 0.0, (gw - 1) as f32, (gh - 1) as f32],
                    cursor_and_flags: [ci as f32, cj as f32, 1.0, 0.0],
                    selection: [0.0; 4],
                    surface_info: [sw as f32, sh as f32, 0.0, scale],
                    nan_color: [0.22, 0.18, 0.25, 1.0],
                };
                queue.write_buffer(&ubuf, 0, bytemuck::bytes_of(&uniforms));

                let mut enc = device.create_command_encoder(&Default::default());
                {
                    let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &out_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rp.set_pipeline(&pipeline);
                    rp.set_bind_group(0, &bg, &[]);
                    rp.draw(0..3, 0..1);
                }
                enc.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &out_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(bpr),
                            rows_per_image: Some(sh),
                        },
                    },
                    wgpu::Extent3d {
                        width: sw,
                        height: sh,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit(std::iter::once(enc.finish()));
                let slice = readback.slice(..);
                let (tx, rx) = std::sync::mpsc::channel();
                slice.map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                rx.recv().unwrap().unwrap();
                let mapped = slice.get_mapped_range().unwrap();

                // Check a horizontal scanline near the top (y=40) for the vertical guide line
                // and a vertical scanline near the left (x=40) for the horizontal guide line.
                let mut max_top_row_r = 0u8;
                let row40 = &mapped[(40 * bpr) as usize..(40 * bpr + sw * 4) as usize];
                for px in row40.as_chunks::<4>().0 {
                    max_top_row_r = max_top_row_r.max(px[0]);
                }
                let mut max_left_col_r = 0u8;
                for y in 0..sh {
                    let off = (y * bpr + 40 * 4) as usize;
                    max_left_col_r = max_left_col_r.max(mapped[off]);
                }
                drop(mapped);
                readback.unmap();

                assert!(
                    max_top_row_r > 200,
                    "vertical guide line vanished at cursor_i={ci} (scale={scale}, max_r={max_top_row_r})"
                );
                assert!(
                    max_left_col_r > 200,
                    "horizontal guide line vanished at cursor_j={cj} (scale={scale}, max_r={max_left_col_r})"
                );
            }
        }
    }

    #[test]
    fn coastline_and_graticule_overlay_renders_only_for_valid_geography_on_gpu() {
        use crate::storage::{CachedStorage, InMemoryBackend};
        use crate::vim_state::CoastlineMode;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        })) else {
            return;
        };
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        else {
            return;
        };

        let sw = 800u32;
        let sh = 600u32;
        let fmt = wgpu::TextureFormat::Rgba8UnormSrgb;
        let out_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-geo-overlay-out"),
            size: wgpu::Extent3d {
                width: sw,
                height: sh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: fmt,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let out_view = out_tex.create_view(&Default::default());

        let cmap_tex = create_cmap_texture(&device);
        upload_cmap_lut(&queue, &cmap_tex, ColormapId::Viridis);
        let cmap_view = cmap_tex.create_view(&Default::default());
        let cmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let mut ui = UiOverlayRenderer::new(&device, fmt, &cmap_view, &cmap_sampler, 1.0);
        let bpr = (sw * 4).div_ceil(256) * 256;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-geo-readback"),
            size: (bpr * sh) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let storage = CachedStorage::new(Box::new(InMemoryBackend::new(57, 53, 2, 1)), 4);
        let meta = storage.metadata().clone();
        let mut state = ViewerState::from_metadata(&meta, None);
        let slice = storage
            .get_slice_2d(&crate::storage::SliceRequest::new("t2m", 0, 0, 0))
            .unwrap();
        state.sync_scale_from_slice(&slice);
        let layout = WindowLayout::compute(sw, sh, 1.0, 57, 53, state.aspect_mode);

        let count_lit_interior_pixels = |ui: &mut UiOverlayRenderer, hud: &HudSnapshot| -> usize {
            ui.prepare(&device, &queue, &layout, hud);
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &out_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                ui.draw(&mut rp);
            }
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &out_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bpr),
                        rows_per_image: Some(sh),
                    },
                },
                wgpu::Extent3d {
                    width: sw,
                    height: sh,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(std::iter::once(enc.finish()));
            let buf_slice = readback.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            buf_slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            rx.recv().unwrap().unwrap();
            let mapped = buf_slice.get_mapped_range().unwrap();

            let x0 = (layout.map_rect.x as u32 + 28).min(sw - 1);
            let x1 = (layout.map_rect.right() as u32).saturating_sub(28);
            let y0 = (layout.map_rect.y as u32 + 28).min(sh - 1);
            let y1 = (layout.map_rect.bottom() as u32).saturating_sub(28);
            let mut lit = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    let off = (y * bpr + x * 4) as usize;
                    if mapped[off] > 20 || mapped[off + 1] > 20 || mapped[off + 2] > 20 {
                        lit += 1;
                    }
                }
            }
            drop(mapped);
            readback.unmap();
            lit
        };

        // 1. IndexOnly2D domain must render ZERO interior coastline/graticule pixels.
        ui.set_spatial_domain(&SpatialDomain::IndexOnly2D {
            width: 57,
            height: 53,
        });
        let hud_on = HudSnapshot::capture(&state, &meta, &slice, state.probe(&slice, &meta));
        assert_eq!(count_lit_interior_pixels(&mut ui, &hud_on), 0);

        // 2. Valid East Asia Regular2D domain renders coastlines + graticules inside map_rect.
        ui.set_spatial_domain(&meta.grid);
        let lit_with_geo = count_lit_interior_pixels(&mut ui, &hud_on);
        assert!(
            lit_with_geo > 400,
            "expected >400 lit coastline/graticule interior pixels on GPU, got {lit_with_geo}"
        );

        // 3. Turning off both coast and grid returns interior overlay pixels to 0.
        state.coastline_mode = CoastlineMode::Off;
        state.show_graticule = false;
        let hud_off = HudSnapshot::capture(&state, &meta, &slice, state.probe(&slice, &meta));
        assert_eq!(count_lit_interior_pixels(&mut ui, &hud_off), 0);
    }
}
