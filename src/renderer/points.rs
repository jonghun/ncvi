use bytemuck::{Pod, Zeroable};

use crate::storage::{Slice2D, SpatialDomain};
use crate::vim_state::{PointSelection, ViewerState, VimMode};

// Layout must match 16-byte aligned `struct PointUniforms` in point_shader.wgsl.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PointUniforms {
    scale_and_size: [f32; 4],
    geo_bounds: [f32; 4],
    viewport_size: [f32; 4],
    nan_color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PointInstance {
    pub lon_lat_val_flags: [f32; 4],
}

impl PointInstance {
    const ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x4];

    fn buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRS,
        }
    }
}

pub struct PointCloudRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    instance_count: u32,
    cpu_instances: Vec<PointInstance>,
    last_cursor: usize,
    last_anchor: Option<usize>,
    last_sel_rev: u64,
    instances_dirty: bool,
}

impl PointCloudRenderer {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        cmap_view: &wgpu::TextureView,
        cmap_sampler: &wgpu::Sampler,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ncvi-point-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("point_shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ncvi-point-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ncvi-point-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ncvi-point-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(PointInstance::buffer_layout())],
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
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ncvi-point-uniforms"),
            size: std::mem::size_of::<PointUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ncvi-point-bind-group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(cmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(cmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        });

        let initial_cap = 1024;
        let instance_buffer = create_instance_buffer(device, initial_cap);

        Self {
            pipeline,
            bind_group,
            uniform_buffer,
            instance_buffer,
            instance_capacity: initial_cap,
            instance_count: 0,
            cpu_instances: Vec::new(),
            last_cursor: usize::MAX,
            last_anchor: None,
            last_sel_rev: u64::MAX,
            instances_dirty: false,
        }
    }

    pub fn set_slice(&mut self, slice: &Slice2D, domain: &SpatialDomain) {
        let SpatialDomain::Unstructured1D { lon, lat, .. } = domain else {
            self.cpu_instances.clear();
            self.instance_count = 0;
            return;
        };
        let n = slice.data.len().min(lon.len()).min(lat.len());
        self.cpu_instances.clear();
        self.cpu_instances.reserve(n + 1);
        for idx in 0..n {
            self.cpu_instances.push(PointInstance {
                lon_lat_val_flags: [lon[idx] as f32, lat[idx] as f32, slice.data[idx], 0.0],
            });
        }
        self.instances_dirty = true;
        self.last_cursor = usize::MAX;
        self.last_anchor = None;
        self.last_sel_rev = u64::MAX;
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        state: &ViewerState,
        map_w: f32,
        map_h: f32,
        scale_factor: f32,
    ) {
        let bounds = state
            .geo_viewport
            .or(state.full_geo_bounds)
            .unwrap_or(crate::vim_state::GeoBox {
                lon_min: -180.0,
                lon_max: 180.0,
                lat_min: -90.0,
                lat_max: 90.0,
            });

        let uniforms = PointUniforms {
            scale_and_size: [
                state.scale.vmin,
                state.scale.vmax,
                (state.point_size * scale_factor * 0.5).max(1.5),
                0.0,
            ],
            geo_bounds: [
                bounds.lon_min as f32,
                bounds.lat_min as f32,
                bounds.lon_max as f32,
                bounds.lat_max as f32,
            ],
            viewport_size: [map_w.max(1.0), map_h.max(1.0), 0.0, 0.0],
            nan_color: [0.22, 0.18, 0.25, 1.0],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        if self.cpu_instances.is_empty() {
            self.instance_count = 0;
            return;
        }

        let cur_anchor = if state.mode == VimMode::VisualBox {
            state.visual_anchor.map(|a| a.i)
        } else {
            None
        };

        if self.instances_dirty
            || state.cursor.i != self.last_cursor
            || cur_anchor != self.last_anchor
            || state.selection_revision != self.last_sel_rev
        {
            for inst in &mut self.cpu_instances {
                inst.lon_lat_val_flags[3] = 0.0;
            }
            if let Some(sel) = state.active_selection() {
                match sel {
                    PointSelection::Points { indices, .. } => {
                        for &idx in indices {
                            if let Some(inst) = self.cpu_instances.get_mut(idx) {
                                inst.lon_lat_val_flags[3] = 1.0;
                            }
                        }
                    }
                    PointSelection::GridBox { region, .. } => {
                        for idx in region.i_min..=region.i_max {
                            if let Some(inst) = self.cpu_instances.get_mut(idx) {
                                inst.lon_lat_val_flags[3] = 1.0;
                            }
                        }
                    }
                }
            }

            let mut upload = self.cpu_instances.clone();
            if let Some(anchor_idx) = cur_anchor
                && anchor_idx != state.cursor.i
                && let Some(anc) = self.cpu_instances.get(anchor_idx)
            {
                let mut top_anchor = *anc;
                top_anchor.lon_lat_val_flags[3] = 3.0;
                upload.push(top_anchor);
            }
            if let Some(cur) = self.cpu_instances.get(state.cursor.i) {
                let mut top = *cur;
                top.lon_lat_val_flags[3] = 2.0;
                upload.push(top);
            }

            if upload.len() > self.instance_capacity {
                let new_cap = (upload.len() * 2).max(1024);
                self.instance_buffer = create_instance_buffer(device, new_cap);
                self.instance_capacity = new_cap;
            }
            queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(&upload));
            self.instance_count = upload.len() as u32;
            self.last_cursor = state.cursor.i;
            self.last_anchor = cur_anchor;
            self.last_sel_rev = state.selection_revision;
            self.instances_dirty = false;
        }
    }

    pub fn draw<'a>(&'a self, rpass: &mut wgpu::RenderPass<'a>) {
        if self.instance_count == 0 {
            return;
        }
        rpass.set_pipeline(&self.pipeline);
        rpass.set_bind_group(0, &self.bind_group, &[]);
        rpass.set_vertex_buffer(0, self.instance_buffer.slice(..));
        rpass.draw(0..6, 0..self.instance_count);
    }
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ncvi-point-instances"),
        size: ((capacity.max(64)) * std::mem::size_of::<PointInstance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
