use bytemuck::{Pod, Zeroable};

use crate::descriptor::LogicalAxis;
use crate::storage::SpatialDomain;
use crate::vim_state::{AspectMode, FocusedPane, StatusLevel, VimMode, XSecXAxisKind};

use super::geo_overlay::{BorderSide, GeoOverlayCache};
use super::hud::{HudSnapshot, format_compact_value};
use super::layout::{Rect, WindowLayout};
use super::text::{ATLAS_HEIGHT, ATLAS_WIDTH, GlyphAtlas};

const MODE_SOLID: f32 = 0.0;
const MODE_TEXT: f32 = 1.0;
const MODE_COLORBAR: f32 = 2.0;
const MODE_NAN_HATCH: f32 = 3.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct UiUniforms {
    surface_size: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct UiVertex {
    pub pos_px: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub mode: f32,
}

impl UiVertex {
    const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x4,
        3 => Float32,
    ];

    fn buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRS,
        }
    }
}

fn rgba_srgb(r: u8, g: u8, b: u8, a: f32) -> [f32; 4] {
    fn to_lin(c: u8) -> f32 {
        let s = (c as f32) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    [to_lin(r), to_lin(g), to_lin(b), a]
}

#[derive(Default)]
struct UiBatch {
    vertices: Vec<UiVertex>,
    indices: Vec<u32>,
}

impl UiBatch {
    fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
    }

    fn push_quad(
        &mut self,
        [x0, y0, x1, y1]: [f32; 4],
        uv0: [f32; 2],
        uv1: [f32; 2],
        color: [f32; 4],
        mode: f32,
    ) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let base = self.vertices.len() as u32;
        self.vertices.push(UiVertex {
            pos_px: [x0, y0],
            uv: [uv0[0], uv0[1]],
            color,
            mode,
        });
        self.vertices.push(UiVertex {
            pos_px: [x1, y0],
            uv: [uv1[0], uv0[1]],
            color,
            mode,
        });
        self.vertices.push(UiVertex {
            pos_px: [x1, y1],
            uv: [uv1[0], uv1[1]],
            color,
            mode,
        });
        self.vertices.push(UiVertex {
            pos_px: [x0, y1],
            uv: [uv0[0], uv1[1]],
            color,
            mode,
        });
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn push_rect(&mut self, rect: Rect, color: [f32; 4]) {
        self.push_quad(
            [rect.x, rect.y, rect.right(), rect.bottom()],
            [0.0, 0.0],
            [1.0, 1.0],
            color,
            MODE_SOLID,
        );
    }

    fn push_rect_outline(&mut self, rect: Rect, thickness: f32, color: [f32; 4]) {
        let t = thickness.max(1.0);
        self.push_rect(Rect::new(rect.x - t, rect.y - t, rect.w + 2.0 * t, t), color);
        self.push_rect(
            Rect::new(rect.x - t, rect.bottom(), rect.w + 2.0 * t, t),
            color,
        );
        self.push_rect(Rect::new(rect.x - t, rect.y, t, rect.h), color);
        self.push_rect(Rect::new(rect.right(), rect.y, t, rect.h), color);
    }

    fn push_line_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: [f32; 4],
    ) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-4 {
            return;
        }
        let half = (thickness * 0.5).max(0.5);
        let nx = (-dy / len) * half;
        let ny = (dx / len) * half;
        let base = self.vertices.len() as u32;
        for pos in [
            [x0 + nx, y0 + ny],
            [x1 + nx, y1 + ny],
            [x1 - nx, y1 - ny],
            [x0 - nx, y0 - ny],
        ] {
            self.vertices.push(UiVertex {
                pos_px: pos,
                uv: [0.0, 0.0],
                color,
                mode: MODE_SOLID,
            });
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_trapezoid(
        &mut self,
        x0: f32,
        y0_top: f32,
        y0_bot: f32,
        x1: f32,
        y1_top: f32,
        y1_bot: f32,
        color: [f32; 4],
    ) {
        if x1 <= x0 {
            return;
        }
        let base = self.vertices.len() as u32;
        for pos in [[x0, y0_top], [x1, y1_top], [x1, y1_bot], [x0, y0_bot]] {
            self.vertices.push(UiVertex {
                pos_px: pos,
                uv: [0.0, 0.0],
                color,
                mode: MODE_SOLID,
            });
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn push_colorbar(&mut self, rect: Rect) {
        self.push_quad(
            [rect.x, rect.y, rect.right(), rect.bottom()],
            [0.0, 1.0],
            [1.0, 0.0],
            [1.0, 1.0, 1.0, 1.0],
            MODE_COLORBAR,
        );
    }

    fn push_nan_swatch(&mut self, rect: Rect, base_color: [f32; 4]) {
        self.push_quad(
            [rect.x, rect.y, rect.right(), rect.bottom()],
            [0.0, 0.0],
            [1.0, 1.0],
            base_color,
            MODE_NAN_HATCH,
        );
    }

    fn push_text(
        &mut self,
        atlas: &mut GlyphAtlas,
        start_x: f32,
        baseline_y: f32,
        text: &str,
        color: [f32; 4],
        max_x: f32,
    ) -> f32 {
        let mut pen_x = start_x;
        let ellipsis_w = atlas.glyph('…').advance_width;
        let chars: Vec<char> = text.chars().collect();

        for (idx, &ch) in chars.iter().enumerate() {
            let g = atlas.glyph(ch);
            let remaining = chars.len() - idx - 1;
            if remaining > 0 && pen_x + g.advance_width + ellipsis_w > max_x {
                if pen_x + ellipsis_w <= max_x {
                    let eg = atlas.glyph('…');
                    self.emit_glyph(pen_x, baseline_y, eg, color);
                    pen_x += eg.advance_width;
                }
                break;
            }
            if pen_x + g.advance_width > max_x + 1.0 {
                break;
            }
            self.emit_glyph(pen_x, baseline_y, g, color);
            pen_x += g.advance_width;
        }
        pen_x
    }

    fn emit_glyph(
        &mut self,
        pen_x: f32,
        baseline_y: f32,
        g: super::text::CachedGlyph,
        color: [f32; 4],
    ) {
        if g.width <= 0.0 || g.height <= 0.0 {
            return;
        }
        let x0 = (pen_x + g.xmin).round();
        let y0 = (baseline_y - (g.ymin + g.height)).round();
        let x1 = x0 + g.width;
        let y1 = y0 + g.height;
        self.push_quad([x0, y0, x1, y1], g.uv_min, g.uv_max, color, MODE_TEXT);
    }
}

pub struct UiOverlayRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    atlas_texture: wgpu::Texture,
    uniform_buffer: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
    index_buffer: wgpu::Buffer,
    index_capacity: usize,
    index_count: u32,
    atlas: GlyphAtlas,
    batch: UiBatch,
    geo_cache: GeoOverlayCache,
}

impl UiOverlayRenderer {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        cmap_view: &wgpu::TextureView,
        cmap_sampler: &wgpu::Sampler,
        scale_factor: f32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ncvi-ui-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ui_shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ncvi-ui-bgl"),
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
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX,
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
            label: Some("ncvi-ui-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ncvi-ui-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(UiVertex::buffer_layout())],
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

        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ncvi-glyph-atlas-r8"),
            size: wgpu::Extent3d {
                width: ATLAS_WIDTH,
                height: ATLAS_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ncvi-glyph-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ncvi-ui-uniforms"),
            size: std::mem::size_of::<UiUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ncvi-ui-bind-group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&atlas_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(cmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(cmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        });

        let initial_v_cap = 2048;
        let initial_i_cap = 3072;
        let vertex_buffer = create_dynamic_buffer(
            device,
            "ncvi-ui-vbuf",
            initial_v_cap * std::mem::size_of::<UiVertex>(),
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );
        let index_buffer = create_dynamic_buffer(
            device,
            "ncvi-ui-ibuf",
            initial_i_cap * std::mem::size_of::<u32>(),
            wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        );

        let font_px = (12.5 * scale_factor.clamp(0.75, 4.0)).round();
        let atlas = GlyphAtlas::new(font_px);

        Self {
            pipeline,
            bind_group,
            atlas_texture,
            uniform_buffer,
            vertex_buffer,
            vertex_capacity: initial_v_cap,
            index_buffer,
            index_capacity: initial_i_cap,
            index_count: 0,
            atlas,
            batch: UiBatch::default(),
            geo_cache: GeoOverlayCache::default(),
        }
    }

    pub fn set_spatial_domain(&mut self, domain: &SpatialDomain) {
        self.geo_cache.set_domain(domain);
    }

    pub fn geo_overlay_cache(&self) -> &GeoOverlayCache {
        &self.geo_cache
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &WindowLayout,
        hud: &HudSnapshot,
    ) {
        let s = layout.scale_factor;
        self.atlas.set_font_px((12.5 * s).round());
        self.batch.clear();

        let col_panel_bg = rgba_srgb(20, 24, 33, 1.0);
        let col_status_bg = rgba_srgb(26, 32, 44, 1.0);
        let col_cmd_bg = rgba_srgb(17, 21, 29, 1.0);
        let col_border = rgba_srgb(45, 55, 72, 1.0);
        let col_map_border = rgba_srgb(58, 69, 90, 1.0);
        let col_text = rgba_srgb(226, 232, 240, 1.0);
        let col_text_dim = rgba_srgb(148, 163, 184, 1.0);
        let col_text_dark = rgba_srgb(15, 20, 28, 1.0);
        let col_accent_amber = rgba_srgb(229, 192, 123, 1.0);
        let col_accent_cyan = rgba_srgb(125, 211, 252, 1.0);
        let col_accent_green = rgba_srgb(152, 195, 121, 1.0);
        let col_accent_purple = rgba_srgb(198, 120, 221, 1.0);
        let col_accent_red = rgba_srgb(248, 113, 113, 1.0);
        let col_nan_base = [0.22_f32, 0.18, 0.25, 1.0];

        if layout.map_rect.is_valid() {
            self.render_geo_lines(layout.map_rect, hud, s);

            let (frame_w, frame_col) =
                if hud.has_split && hud.focused_pane == FocusedPane::PrimaryMap {
                    ((2.0 * s).max(1.5).round(), col_accent_cyan)
                } else {
                    (s.max(1.0).round(), col_map_border)
                };
            self.batch
                .push_rect_outline(layout.map_rect, frame_w, frame_col);

            self.render_geo_ticks_and_labels(layout.map_rect, hud, s);

            if let Some((vbox, view)) = hud.visual_geo_overlay {
                let lon_span = (view.lon_max - view.lon_min).max(1e-6);
                let lat_span = (view.lat_max - view.lat_min).max(1e-6);
                let nx0 = ((vbox.lon_min - view.lon_min) / lon_span) as f32;
                let nx1 = ((vbox.lon_max - view.lon_min) / lon_span) as f32;
                let ny0 = ((vbox.lat_min - view.lat_min) / lat_span) as f32;
                let ny1 = ((vbox.lat_max - view.lat_min) / lat_span) as f32;

                let mr = layout.map_rect;
                let mut x0 = mr.x + nx0 * mr.w;
                let mut x1 = mr.x + nx1 * mr.w;
                let mut y0 = mr.y + (1.0 - ny1) * mr.h;
                let mut y1 = mr.y + (1.0 - ny0) * mr.h;

                let min_dim = (12.0 * s).round();
                if x1 - x0 < min_dim {
                    let cx = (x0 + x1) * 0.5;
                    x0 = cx - min_dim * 0.5;
                    x1 = cx + min_dim * 0.5;
                }
                if y1 - y0 < min_dim {
                    let cy = (y0 + y1) * 0.5;
                    y0 = cy - min_dim * 0.5;
                    y1 = cy + min_dim * 0.5;
                }

                let cx0 = x0.clamp(mr.x, mr.right());
                let cx1 = x1.clamp(mr.x, mr.right());
                let cy0 = y0.clamp(mr.y, mr.bottom());
                let cy1 = y1.clamp(mr.y, mr.bottom());
                if cx1 > cx0 && cy1 > cy0 {
                    let box_rect = Rect::new(cx0, cy0, cx1 - cx0, cy1 - cy0);
                    self.batch
                        .push_rect(box_rect, rgba_srgb(245, 198, 92, 0.14));
                    self.batch.push_rect_outline(
                        box_rect,
                        (1.8 * s).max(1.5).round(),
                        rgba_srgb(255, 219, 61, 0.95),
                    );
                }
            }

            if let Some(tr) = hud.map_transect {
                let mr = layout.map_rect;
                let ax = (mr.x + tr.a_uv.0 * mr.w).clamp(mr.x, mr.right());
                let ay = (mr.y + tr.a_uv.1 * mr.h).clamp(mr.y, mr.bottom());
                let bx = (mr.x + tr.b_uv.0 * mr.w).clamp(mr.x, mr.right());
                let by = (mr.y + tr.b_uv.1 * mr.h).clamp(mr.y, mr.bottom());
                let line_col = if tr.is_live_drag {
                    rgba_srgb(255, 219, 61, 0.96)
                } else {
                    rgba_srgb(125, 211, 252, 0.92)
                };
                self.batch.push_line_segment(
                    ax,
                    ay,
                    bx,
                    by,
                    (3.6 * s).max(3.0),
                    rgba_srgb(10, 14, 22, 0.72),
                );
                self.batch
                    .push_line_segment(ax, ay, bx, by, (2.0 * s).max(1.6), line_col);

                let er = (3.5 * s).round().max(2.5);
                self.batch
                    .push_rect(Rect::new(ax - er, ay - er, 2.0 * er, 2.0 * er), line_col);
                self.batch.push_rect(
                    Rect::new(bx - er, by - er, 2.0 * er, 2.0 * er),
                    rgba_srgb(248, 250, 252, 0.96),
                );

                if let Some((cu, cv)) = tr.active_uv
                    && !tr.is_live_drag
                {
                    let cx = (mr.x + cu * mr.w).clamp(mr.x, mr.right());
                    let cy = (mr.y + cv * mr.h).clamp(mr.y, mr.bottom());
                    let ro = (4.8 * s).round().max(3.5);
                    let ri = (2.8 * s).round().max(2.0);
                    self.batch.push_rect(
                        Rect::new(cx - ro, cy - ro, 2.0 * ro, 2.0 * ro),
                        rgba_srgb(248, 250, 252, 1.0),
                    );
                    self.batch.push_rect(
                        Rect::new(cx - ri, cy - ri, 2.0 * ri, 2.0 * ri),
                        rgba_srgb(245, 198, 92, 1.0),
                    );
                }
            }
        }

        if let (Some(div), Some(sec), Some(hdr), Some(plot)) = (
            layout.split_divider,
            layout.secondary_panel,
            layout.secondary_header,
            layout.secondary_plot_rect,
        ) {
            let sec_focused = hud.focused_pane == FocusedPane::Secondary;
            self.batch.push_rect(
                div,
                if sec_focused { col_accent_cyan } else { col_border },
            );
            if let Some(ref ts) = hud.time_series {
                self.render_time_series_pane(sec, hdr, plot, ts, hud, sec_focused, s);
            } else if let Some(ref xsec) = hud.xsec_info {
                self.render_xsec_pane(sec, hdr, plot, xsec, sec_focused, s);
            } else if let Some(ref panel) = hud.info_panel {
                self.render_text_pane(
                    sec,
                    hdr,
                    panel,
                    hud.text_scroll_row,
                    hud.text_scroll_col,
                    sec_focused,
                    s,
                );
            }
        }

        self.batch.push_rect(layout.colorbar_panel, col_panel_bg);
        self.batch.push_rect(
            Rect::new(
                layout.colorbar_panel.x,
                layout.colorbar_panel.y,
                s.max(1.0).round(),
                layout.colorbar_panel.h,
            ),
            col_border,
        );

        let cb_pad_x = layout.colorbar_panel.x + 10.0 * s;
        let cb_max_x = layout.colorbar_panel.right() - 6.0 * s;

        let header_line1 = match &hud.units {
            Some(u) if !u.is_empty() => format!("{} [{}]", hud.colormap_name, u),
            _ => hud.colormap_name.to_string(),
        };
        let header_y1 = (layout.colorbar_panel.y + 18.0 * s).round();
        self.batch.push_text(
            &mut self.atlas,
            cb_pad_x,
            header_y1,
            &header_line1,
            col_text_dim,
            cb_max_x,
        );

        if hud.scale_locked {
            let lock_text = "LOCKED";
            let tw = self.atlas.measure_text(lock_text);
            let pill_h = (15.0 * s).round();
            let pill_y = (layout.colorbar_panel.y + 23.0 * s).round();
            let pill = Rect::new(cb_pad_x, pill_y, tw + 8.0 * s, pill_h);
            self.batch.push_rect(pill, col_accent_amber);
            let by = self.atlas.centered_baseline_y(pill.y, pill.h);
            self.batch.push_text(
                &mut self.atlas,
                pill.x + 4.0 * s,
                by,
                lock_text,
                col_text_dark,
                cb_max_x,
            );
        }

        self.batch.push_colorbar(layout.colorbar_bar);
        self.batch
            .push_rect_outline(layout.colorbar_bar, s.max(1.0).round(), col_map_border);

        let tick_w = (4.0 * s).round().max(2.0);
        let tick_h = s.max(1.0).round();
        let label_x = layout.colorbar_bar.right() + tick_w + 4.0 * s;
        let num_ticks = 5_usize;
        for idx in 0..num_ticks {
            let frac = (idx as f32) / ((num_ticks - 1) as f32);
            let val = hud.vmax + (hud.vmin - hud.vmax) * frac;
            let ty = (layout.colorbar_bar.y + frac * layout.colorbar_bar.h).round();
            self.batch.push_rect(
                Rect::new(
                    layout.colorbar_bar.right(),
                    (ty - tick_h * 0.5).round(),
                    tick_w,
                    tick_h,
                ),
                col_text_dim,
            );
            let label = format_compact_value(val);
            let baseline = (ty + (self.atlas.ascent() + self.atlas.descent()) * 0.5)
                .clamp(
                    layout.colorbar_bar.y + self.atlas.ascent() * 0.75,
                    layout.colorbar_bar.bottom() + 2.0 * s,
                )
                .round();
            self.batch.push_text(
                &mut self.atlas,
                label_x,
                baseline,
                &label,
                col_text,
                cb_max_x,
            );
        }

        self.batch.push_nan_swatch(layout.nan_chip, col_nan_base);
        self.batch
            .push_rect_outline(layout.nan_chip, s.max(1.0).round(), col_map_border);
        let nan_label = if hud.stats.nan_count > 0 {
            format!("NaN {:.1}%", hud.stats.nan_percent())
        } else {
            "NaN".to_string()
        };
        let nan_baseline = self
            .atlas
            .centered_baseline_y(layout.nan_chip.y, layout.nan_chip.h);
        self.batch.push_text(
            &mut self.atlas,
            layout.nan_chip.right() + 6.0 * s,
            nan_baseline,
            &nan_label,
            col_text_dim,
            cb_max_x,
        );

        self.batch.push_rect(layout.status_bar, col_status_bg);
        self.batch.push_rect(
            Rect::new(
                layout.status_bar.x,
                layout.status_bar.y,
                layout.status_bar.w,
                s.max(1.0).round(),
            ),
            col_border,
        );

        let status_baseline = self
            .atlas
            .centered_baseline_y(layout.status_bar.y, layout.status_bar.h);
        let (badge_bg, badge_fg) = match hud.mode {
            VimMode::Normal => (rgba_srgb(97, 175, 239, 1.0), col_text_dark),
            VimMode::VisualBox | VimMode::VisualTime => (col_accent_amber, col_text_dark),
            VimMode::VisualLine => (rgba_srgb(209, 154, 102, 1.0), col_text_dark),
            VimMode::Command => (col_accent_green, col_text_dark),
            VimMode::Search => (col_accent_purple, col_text_dark),
        };

        let badge_text = hud.mode.badge();
        let badge_pad = (8.0 * s).round();
        let badge_w = (self.atlas.measure_text(badge_text) + 2.0 * badge_pad).round();
        let badge_rect = Rect::new(
            layout.status_bar.x,
            layout.status_bar.y,
            badge_w,
            layout.status_bar.h,
        );
        self.batch.push_rect(badge_rect, badge_bg);
        self.batch.push_text(
            &mut self.atlas,
            badge_rect.x + badge_pad,
            status_baseline,
            badge_text,
            badge_fg,
            badge_rect.right(),
        );

        let mut right_parts = Vec::new();
        if let Some(ref sel_str) = hud.selection_summary {
            right_parts.push(sel_str.clone());
        }
        right_parts.push(hud.format_probe_summary());
        right_parts.push(format!(
            "min {} max {} μ {}",
            format_compact_value(hud.stats.min),
            format_compact_value(hud.stats.max),
            format_compact_value(hud.stats.mean),
        ));
        if let Some(count) = hud.count_prefix {
            right_parts.push(format!("[{count}]"));
        } else if let Some(pending) = hud.pending_key {
            right_parts.push(format!("[{}..]", pending.label()));
        }
        let right_text = right_parts.join("  |  ");
        let right_margin = 10.0 * s;
        let right_w = self.atlas.measure_text(&right_text);
        let right_x = (layout.status_bar.right() - right_margin - right_w)
            .max(badge_rect.right() + 180.0 * s);

        let mut left_flags = String::new();
        if hud.has_split {
            let pane_tag = match hud.focused_pane {
                FocusedPane::PrimaryMap => " [MAP]",
                FocusedPane::Secondary => {
                    if hud.time_series.is_some() {
                        " [TS]"
                    } else if hud.xsec_info.is_some() {
                        " [XSEC]"
                    } else {
                        " [TEXT]"
                    }
                }
            };
            left_flags.push_str(pane_tag);
        }
        if hud.step_diff_mode {
            left_flags.push_str(" [DIFF]");
        }
        if hud.playing {
            left_flags.push_str(" [PLAY]");
        }
        if hud.aspect_mode == AspectMode::FillCanvas {
            left_flags.push_str(" [FILL]");
        }
        let e_str = hud
            .format_e_label()
            .map(|e| format!("  {e}"))
            .unwrap_or_default();
        let buf_str = hud
            .buffer_tag
            .as_deref()
            .map(|b| format!("  [{b}]"))
            .unwrap_or_default();
        let left_text = format!(
            "{}{}{}  |  {}  z={}{}",
            hud.field_label,
            buf_str,
            left_flags,
            hud.format_t_label(),
            hud.format_z_label(),
            e_str,
        );

        let left_start_x = badge_rect.right() + 10.0 * s;
        let left_max_x = (right_x - 14.0 * s).max(left_start_x + 40.0 * s);
        self.batch.push_text(
            &mut self.atlas,
            left_start_x,
            status_baseline,
            &left_text,
            col_text,
            left_max_x,
        );

        if right_x < layout.status_bar.right() - right_margin {
            self.batch.push_text(
                &mut self.atlas,
                right_x,
                status_baseline,
                &right_text,
                col_accent_cyan,
                layout.status_bar.right() - right_margin,
            );
        }

        self.batch.push_rect(layout.cmdline_bar, col_cmd_bg);
        self.batch.push_rect(
            Rect::new(
                layout.cmdline_bar.x,
                layout.cmdline_bar.y,
                layout.cmdline_bar.w,
                s.max(1.0).round(),
            ),
            rgba_srgb(31, 38, 51, 1.0),
        );

        let cmd_baseline = self
            .atlas
            .centered_baseline_y(layout.cmdline_bar.y, layout.cmdline_bar.h);
        let cmd_x0 = layout.cmdline_bar.x + 10.0 * s;
        let cmd_max_x = layout.cmdline_bar.right() - 10.0 * s;

        match hud.mode {
            VimMode::Command => {
                let x = self.batch.push_text(
                    &mut self.atlas,
                    cmd_x0,
                    cmd_baseline,
                    ":",
                    col_accent_green,
                    cmd_max_x,
                );
                let cursor_x = self.batch.push_text(
                    &mut self.atlas,
                    x,
                    cmd_baseline,
                    &hud.cmdline_raw,
                    col_text,
                    cmd_max_x - 10.0 * s,
                );
                let cursor_h = (self.atlas.font_px() * 1.1).min(layout.cmdline_bar.h - 4.0 * s);
                let cursor_y = layout.cmdline_bar.y + (layout.cmdline_bar.h - cursor_h) * 0.5;
                self.batch.push_rect(
                    Rect::new(cursor_x + 1.0, cursor_y, (7.0 * s).round(), cursor_h),
                    col_accent_green,
                );
            }
            VimMode::Search => {
                let x = self.batch.push_text(
                    &mut self.atlas,
                    cmd_x0,
                    cmd_baseline,
                    "/",
                    col_accent_purple,
                    cmd_max_x,
                );
                let cursor_x = self.batch.push_text(
                    &mut self.atlas,
                    x,
                    cmd_baseline,
                    &hud.search_query,
                    col_text,
                    cmd_max_x * 0.5,
                );
                let cursor_h = (self.atlas.font_px() * 1.1).min(layout.cmdline_bar.h - 4.0 * s);
                let cursor_y = layout.cmdline_bar.y + (layout.cmdline_bar.h - cursor_h) * 0.5;
                self.batch.push_rect(
                    Rect::new(cursor_x + 1.0, cursor_y, (7.0 * s).round(), cursor_h),
                    col_accent_purple,
                );
                let preview = if hud.search_matches.is_empty() {
                    "  (no matches)".to_string()
                } else {
                    let head: Vec<&str> = hud
                        .search_matches
                        .iter()
                        .take(6)
                        .map(String::as_str)
                        .collect();
                    format!("  → {} ({})", head.join(", "), hud.search_matches.len())
                };
                self.batch.push_text(
                    &mut self.atlas,
                    cursor_x + 10.0 * s,
                    cmd_baseline,
                    &preview,
                    col_text_dim,
                    cmd_max_x,
                );
            }
            _ => {
                if let Some(ref st) = hud.status {
                    let color = match st.level {
                        StatusLevel::Error => col_accent_red,
                        StatusLevel::Warning => col_accent_amber,
                        StatusLevel::Info => col_text,
                    };
                    self.batch.push_text(
                        &mut self.atlas,
                        cmd_x0,
                        cmd_baseline,
                        &st.text,
                        color,
                        cmd_max_x,
                    );
                } else {
                    let hint = "h/j/k/l:cursor  ]/[:t  }/{:z  gt:var  :sel  :isel  :d <expr>  :ts  :xsec  :i  :h  q:quit";
                    self.batch.push_text(
                        &mut self.atlas,
                        cmd_x0,
                        cmd_baseline,
                        hint,
                        col_text_dim,
                        cmd_max_x,
                    );
                }
            }
        }

        if let Some(pixels) = self.atlas.take_dirty_pixels() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_WIDTH),
                    rows_per_image: Some(ATLAS_HEIGHT),
                },
                wgpu::Extent3d {
                    width: ATLAS_WIDTH,
                    height: ATLAS_HEIGHT,
                    depth_or_array_layers: 1,
                },
            );
        }

        let uniforms = UiUniforms {
            surface_size: [layout.surface_w as f32, layout.surface_h as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        if self.batch.vertices.len() > self.vertex_capacity {
            let new_cap = (self.batch.vertices.len() * 2).max(2048);
            self.vertex_buffer = create_dynamic_buffer(
                device,
                "ncvi-ui-vbuf",
                new_cap * std::mem::size_of::<UiVertex>(),
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            );
            self.vertex_capacity = new_cap;
        }
        if self.batch.indices.len() > self.index_capacity {
            let new_cap = (self.batch.indices.len() * 2).max(3072);
            self.index_buffer = create_dynamic_buffer(
                device,
                "ncvi-ui-ibuf",
                new_cap * std::mem::size_of::<u32>(),
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            );
            self.index_capacity = new_cap;
        }

        if !self.batch.vertices.is_empty() && !self.batch.indices.is_empty() {
            queue.write_buffer(
                &self.vertex_buffer,
                0,
                bytemuck::cast_slice(&self.batch.vertices),
            );
            queue.write_buffer(
                &self.index_buffer,
                0,
                bytemuck::cast_slice(&self.batch.indices),
            );
            self.index_count = self.batch.indices.len() as u32;
        } else {
            self.index_count = 0;
        }
    }

    pub fn draw<'a>(&'a self, rpass: &mut wgpu::RenderPass<'a>) {
        if self.index_count == 0 {
            return;
        }
        rpass.set_pipeline(&self.pipeline);
        rpass.set_bind_group(0, &self.bind_group, &[]);
        rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        rpass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        rpass.draw_indexed(0..self.index_count, 0, 0..1);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_time_series_pane(
        &mut self,
        sec: Rect,
        hdr: Rect,
        plot: Rect,
        ts: &crate::vim_state::TimeSeriesData,
        hud: &HudSnapshot,
        is_focused: bool,
        s: f32,
    ) {
        let col_bg = rgba_srgb(15, 19, 27, 1.0);
        let col_hdr_bg = if is_focused {
            rgba_srgb(30, 44, 66, 1.0)
        } else {
            rgba_srgb(22, 28, 40, 1.0)
        };
        let col_plot_bg = rgba_srgb(11, 14, 21, 1.0);
        let col_grid = rgba_srgb(34, 43, 59, 0.9);
        let col_border = rgba_srgb(58, 69, 90, 1.0);
        let col_text = rgba_srgb(226, 232, 240, 1.0);
        let col_text_dark = rgba_srgb(15, 20, 28, 1.0);
        let col_dim = rgba_srgb(148, 163, 184, 1.0);
        let col_cyan = rgba_srgb(125, 211, 252, 1.0);
        let col_band = rgba_srgb(56, 189, 248, 0.18);
        let col_amber = rgba_srgb(245, 198, 92, 1.0);
        let col_white = rgba_srgb(248, 250, 252, 1.0);

        self.batch.push_rect(sec, col_bg);
        self.batch.push_rect(hdr, col_hdr_bg);
        self.batch.push_rect(
            Rect::new(
                hdr.x,
                hdr.bottom() - s.max(1.0).round(),
                hdr.w,
                s.max(1.0).round(),
            ),
            if is_focused { col_cyan } else { col_border },
        );

        let hb = self.atlas.centered_baseline_y(hdr.y, hdr.h);
        let pad_x = (10.0 * s).round();
        let mut title_x = hdr.x + pad_x;
        if is_focused {
            let pill_txt = "ACTIVE";
            let pill_w = (self.atlas.measure_text(pill_txt) + 10.0 * s).round();
            let pill_h = (hdr.h - 6.0 * s).max(12.0 * s).round();
            let pill = Rect::new(title_x, hdr.y + (hdr.h - pill_h) * 0.5, pill_w, pill_h);
            self.batch.push_rect(pill, col_cyan);
            let pb = self.atlas.centered_baseline_y(pill.y, pill.h);
            self.batch.push_text(
                &mut self.atlas,
                pill.x + 5.0 * s,
                pb,
                pill_txt,
                col_text_dark,
                pill.right(),
            );
            title_x = pill.right() + 8.0 * s;
        }

        let is_ens = ts.axis == LogicalAxis::E;
        let right_hint = if is_focused {
            if is_ens {
                "h/l:member  v:range  Tab/C-w:map  :close"
            } else {
                "h/l:time  j/k:lev  v:range  Tab/C-w:map  :close"
            }
        } else {
            "Tab/C-w:focus  [:only]"
        };
        let hint_w = self.atlas.measure_text(right_hint);
        let zoom_tag = hud
            .ts_viewport
            .map(|(a, b)| {
                let ax = if is_ens { "e" } else { "t" };
                format!("  [ZOOM {ax}={a}..{b}]")
            })
            .unwrap_or_default();
        let header_title = format!("{}  —  {}{}", ts.title, ts.subtitle, zoom_tag);
        self.batch.push_text(
            &mut self.atlas,
            title_x,
            hb,
            &header_title,
            if is_focused { col_cyan } else { col_dim },
            hdr.right() - pad_x - hint_w - 10.0 * s,
        );
        self.batch.push_text(
            &mut self.atlas,
            hdr.right() - pad_x - hint_w,
            hb,
            right_hint,
            col_dim,
            hdr.right() - pad_x + 2.0,
        );

        self.batch.push_rect(plot, col_plot_bg);
        self.batch.push_rect_outline(
            plot,
            if is_focused {
                (1.5 * s).max(1.0).round()
            } else {
                s.max(1.0).round()
            },
            if is_focused { col_cyan } else { col_border },
        );

        let n_total = ts.mean.len();
        if n_total == 0 {
            return;
        }
        let (t_lo, t_hi) = match hud.ts_viewport {
            Some((a, b)) => (a.min(b).min(n_total - 1), a.max(b).min(n_total - 1)),
            None => (0, n_total - 1),
        };
        let n_vis = t_hi - t_lo + 1;

        let (y_min, y_max) = if hud.ts_viewport.is_some() {
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for i in t_lo..=t_hi {
                let v = ts.mean[i];
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                if let (Some(bmin), Some(bmax)) = (&ts.band_min, &ts.band_max) {
                    if bmin[i].is_finite() {
                        lo = lo.min(bmin[i]);
                    }
                    if bmax[i].is_finite() {
                        hi = hi.max(bmax[i]);
                    }
                }
            }
            if !lo.is_finite() || !hi.is_finite() {
                (ts.y_min, ts.y_max)
            } else if (hi - lo).abs() < 1e-12 {
                (lo - 0.5, hi + 0.5)
            } else {
                let pad = (hi - lo) * 0.06;
                (lo - pad, hi + pad)
            }
        } else {
            (ts.y_min, ts.y_max)
        };
        let y_span = (y_max - y_min).max(1e-12);
        let map_y = |v: f32| -> f32 {
            let norm = ((v - y_min) / y_span).clamp(0.0, 1.0);
            plot.bottom() - norm * plot.h
        };
        let map_x = |t_idx: usize| -> f32 {
            if n_vis <= 1 {
                plot.x + plot.w * 0.5
            } else {
                let rel = (t_idx.saturating_sub(t_lo)) as f32 / ((n_vis - 1) as f32);
                plot.x + rel * plot.w
            }
        };

        let num_y_ticks = 5_usize;
        let tick_len = (4.0 * s).round().max(2.0);
        for idx in 0..num_y_ticks {
            let frac = (idx as f32) / ((num_y_ticks - 1) as f32);
            let val = y_max + (y_min - y_max) * frac;
            let ty = (plot.y + frac * plot.h).round();
            if idx > 0 && idx < num_y_ticks - 1 {
                self.batch.push_rect(
                    Rect::new(plot.x, ty, plot.w, s.max(1.0).round()),
                    col_grid,
                );
            }
            self.batch.push_rect(
                Rect::new(plot.x - tick_len, ty, tick_len, s.max(1.0).round()),
                col_dim,
            );
            let label = format_compact_value(val);
            let lw = self.atlas.measure_text(&label);
            let lx = (plot.x - tick_len - 4.0 * s - lw).max(sec.x + 2.0 * s);
            let baseline = (ty + (self.atlas.ascent() + self.atlas.descent()) * 0.5)
                .clamp(plot.y + self.atlas.ascent() * 0.6, plot.bottom() + 2.0 * s)
                .round();
            self.batch.push_text(
                &mut self.atlas,
                lx,
                baseline,
                &label,
                col_dim,
                plot.x - tick_len - 2.0 * s,
            );
        }

        let max_ticks = 5_usize.min(n_vis);
        let tick_indices: Vec<usize> = if max_ticks <= 1 {
            vec![t_lo]
        } else {
            (0..max_ticks)
                .map(|k| t_lo + (k * (n_vis - 1)) / (max_ticks - 1))
                .collect()
        };
        let x_label_y = (plot.bottom() + tick_len + self.atlas.ascent() + 2.0 * s)
            .min(sec.bottom() - 3.0 * s)
            .round();
        for (k, &ti) in tick_indices.iter().enumerate() {
            let tx = map_x(ti).round();
            if ti > t_lo && ti < t_hi {
                self.batch.push_rect(
                    Rect::new(tx, plot.y, s.max(1.0).round(), plot.h),
                    rgba_srgb(34, 43, 59, 0.45),
                );
            }
            self.batch.push_rect(
                Rect::new(tx, plot.bottom(), s.max(1.0).round(), tick_len),
                col_dim,
            );
            let raw_lbl = ts.t_labels.get(ti).map(String::as_str).unwrap_or("");
            let short_lbl = if raw_lbl.len() >= 16 && raw_lbl.as_bytes()[4] == b'-' {
                &raw_lbl[5..16]
            } else {
                raw_lbl
            };
            let lw = self.atlas.measure_text(short_lbl);
            let lx = if k == 0 {
                plot.x
            } else if k + 1 == tick_indices.len() {
                (plot.right() - lw).max(plot.x)
            } else {
                (tx - lw * 0.5).clamp(plot.x, (plot.right() - lw).max(plot.x))
            };
            self.batch.push_text(
                &mut self.atlas,
                lx,
                x_label_y,
                short_lbl,
                col_dim,
                sec.right() - 4.0 * s,
            );
        }

        if let Some((s0, s1)) = hud.ts_selection {
            let vis_s0 = s0.max(t_lo);
            let vis_s1 = s1.min(t_hi);
            if vis_s0 <= vis_s1 {
                let mut x0 = map_x(vis_s0);
                let mut x1 = map_x(vis_s1);
                if (x1 - x0) < 4.0 * s {
                    x0 = (x0 - 2.0 * s).max(plot.x);
                    x1 = (x1 + 2.0 * s).min(plot.right());
                }
                self.batch.push_rect(
                    Rect::new(x0, plot.y, (x1 - x0).max(1.0), plot.h),
                    rgba_srgb(245, 198, 92, 0.16),
                );
                let edge_w = (1.5 * s).max(1.0).round();
                self.batch.push_rect(
                    Rect::new(x0, plot.y, edge_w, plot.h),
                    rgba_srgb(245, 198, 92, 0.72),
                );
                self.batch.push_rect(
                    Rect::new((x1 - edge_w).max(x0), plot.y, edge_w, plot.h),
                    rgba_srgb(245, 198, 92, 0.72),
                );
            }
        }

        if let (Some(bmin), Some(bmax)) = (&ts.band_min, &ts.band_max) {
            for i in t_lo..t_hi {
                let (lo0, hi0, lo1, hi1) = (bmin[i], bmax[i], bmin[i + 1], bmax[i + 1]);
                if lo0.is_finite() && hi0.is_finite() && lo1.is_finite() && hi1.is_finite() {
                    self.batch.push_trapezoid(
                        map_x(i),
                        map_y(hi0),
                        map_y(lo0),
                        map_x(i + 1),
                        map_y(hi1),
                        map_y(lo1),
                        col_band,
                    );
                }
            }
        }

        let stroke = (2.0 * s).max(1.5);
        for i in t_lo..t_hi {
            let (v0, v1) = (ts.mean[i], ts.mean[i + 1]);
            if v0.is_finite() && v1.is_finite() {
                self.batch.push_line_segment(
                    map_x(i),
                    map_y(v0),
                    map_x(i + 1),
                    map_y(v1),
                    stroke,
                    col_cyan,
                );
            }
        }

        if n_vis <= 48 {
            let r = (2.4 * s).round().max(2.0);
            for (offset, &v) in ts.mean[t_lo..=t_hi].iter().enumerate() {
                if v.is_finite() {
                    let cx = map_x(t_lo + offset);
                    let cy = map_y(v);
                    self.batch
                        .push_rect(Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r), col_cyan);
                }
            }
        }

        let is_ens_series = ts.axis == LogicalAxis::E;
        let cur_t = if is_ens_series {
            hud.e_index.min(n_total - 1)
        } else {
            hud.t_index.min(n_total - 1)
        };
        if cur_t >= t_lo && cur_t <= t_hi {
            let cx = map_x(cur_t).round();
            self.batch.push_rect(
                Rect::new(
                    cx - (0.5 * s).round(),
                    plot.y,
                    (1.8 * s).max(1.5).round(),
                    plot.h,
                ),
                rgba_srgb(245, 198, 92, if is_focused { 0.92 } else { 0.72 }),
            );
            let cur_v = ts.mean[cur_t];
            if cur_v.is_finite() {
                let cy = map_y(cur_v);
                let r_out = (4.8 * s).round().max(3.0);
                let r_in = (2.6 * s).round().max(2.0);
                self.batch.push_rect(
                    Rect::new(cx - r_out, cy - r_out, 2.0 * r_out, 2.0 * r_out),
                    col_white,
                );
                self.batch.push_rect(
                    Rect::new(cx - r_in, cy - r_in, 2.0 * r_in, 2.0 * r_in),
                    col_amber,
                );
            }
        }

        let cur_v = ts.mean[cur_t];
        let pill_text = if let Some(ref range_str) = hud.ts_range_summary {
            format!("RANGE {range_str}")
        } else {
            let t_lbl = ts.t_labels.get(cur_t).map(String::as_str).unwrap_or("");
            let val_str = if cur_v.is_finite() {
                format_compact_value(cur_v)
            } else {
                "NaN".to_string()
            };
            let unit_str = ts
                .units
                .as_deref()
                .map(|u| format!(" {u}"))
                .unwrap_or_default();
            let ax = if is_ens_series { "e" } else { "t" };
            format!(
                "{ax}={cur_t} ({t_lbl}): {val_str}{unit_str}  |  μ={}",
                format_compact_value(ts.overall_mean)
            )
        };
        let pw = self.atlas.measure_text(&pill_text) + 12.0 * s;
        let ph = (18.0 * s).round();
        let px = (plot.right() - pw - 6.0 * s).max(plot.x + 4.0 * s);
        let py = plot.y + 5.0 * s;
        let pill_rect = Rect::new(px, py, pw.min(plot.w - 8.0 * s), ph);
        self.batch
            .push_rect(pill_rect, rgba_srgb(18, 24, 36, 0.90));
        self.batch.push_rect_outline(
            pill_rect,
            s.max(1.0).round(),
            if hud.ts_selection.is_some() {
                col_amber
            } else {
                col_border
            },
        );
        let pb = self.atlas.centered_baseline_y(pill_rect.y, pill_rect.h);
        self.batch.push_text(
            &mut self.atlas,
            pill_rect.x + 6.0 * s,
            pb,
            &pill_text,
            if hud.ts_selection.is_some() {
                col_amber
            } else {
                col_text
            },
            pill_rect.right() - 4.0 * s,
        );
    }

    fn render_xsec_pane(
        &mut self,
        sec: Rect,
        hdr: Rect,
        plot: Rect,
        xsec: &super::hud::XSecHudInfo,
        is_focused: bool,
        s: f32,
    ) {
        let col_bg = rgba_srgb(15, 19, 27, 1.0);
        let col_hdr_bg = if is_focused {
            rgba_srgb(30, 44, 66, 1.0)
        } else {
            rgba_srgb(22, 28, 40, 1.0)
        };
        let col_border = rgba_srgb(58, 69, 90, 1.0);
        let col_text = rgba_srgb(226, 232, 240, 1.0);
        let col_text_dark = rgba_srgb(15, 20, 28, 1.0);
        let col_dim = rgba_srgb(148, 163, 184, 1.0);
        let col_amber = rgba_srgb(245, 198, 92, 1.0);
        let col_cyan = rgba_srgb(125, 211, 252, 1.0);

        self.batch.push_rect(hdr, col_hdr_bg);
        self.batch.push_rect(
            Rect::new(sec.x, hdr.bottom(), sec.w, (plot.y - hdr.bottom()).max(0.0)),
            col_bg,
        );
        self.batch.push_rect(
            Rect::new(
                sec.x,
                plot.bottom(),
                sec.w,
                (sec.bottom() - plot.bottom()).max(0.0),
            ),
            col_bg,
        );
        self.batch.push_rect(
            Rect::new(sec.x, plot.y, (plot.x - sec.x).max(0.0), plot.h),
            col_bg,
        );
        self.batch.push_rect(
            Rect::new(
                plot.right(),
                plot.y,
                (sec.right() - plot.right()).max(0.0),
                plot.h,
            ),
            col_bg,
        );
        self.batch.push_rect(
            Rect::new(
                hdr.x,
                hdr.bottom() - s.max(1.0).round(),
                hdr.w,
                s.max(1.0).round(),
            ),
            if is_focused { col_cyan } else { col_border },
        );
        self.batch.push_rect_outline(
            plot,
            if is_focused {
                (1.5 * s).max(1.0).round()
            } else {
                s.max(1.0).round()
            },
            if is_focused { col_cyan } else { col_border },
        );

        let hb = self.atlas.centered_baseline_y(hdr.y, hdr.h);
        let pad_x = (10.0 * s).round();
        let mut title_x = hdr.x + pad_x;
        if is_focused {
            let pill_txt = "ACTIVE";
            let pill_w = (self.atlas.measure_text(pill_txt) + 10.0 * s).round();
            let pill_h = (hdr.h - 6.0 * s).max(12.0 * s).round();
            let pill = Rect::new(title_x, hdr.y + (hdr.h - pill_h) * 0.5, pill_w, pill_h);
            self.batch.push_rect(pill, col_cyan);
            let pb = self.atlas.centered_baseline_y(pill.y, pill.h);
            self.batch.push_text(
                &mut self.atlas,
                pill.x + 5.0 * s,
                pb,
                pill_txt,
                col_text_dark,
                pill.right(),
            );
            title_x = pill.right() + 8.0 * s;
        }
        let right_hint = if is_focused {
            match xsec.vertical_axis {
                LogicalAxis::E => "h/l:transect  j/k:member  Tab/C-w:map  :close",
                LogicalAxis::T => "h/l:transect  j/k:time  Tab/C-w:map  :close",
                _ => "h/l:transect  j/k:lev  Tab/C-w:map  :close",
            }
        } else {
            "Tab/C-w:focus  [:only]"
        };
        let hint_w = self.atlas.measure_text(right_hint);
        let unit_str = xsec
            .units
            .as_deref()
            .map(|u| format!(" {u}"))
            .unwrap_or_default();
        let header_title = format!(
            "{}  —  {}  [{}..{}{}]",
            xsec.title,
            xsec.subtitle,
            format_compact_value(xsec.vmin),
            format_compact_value(xsec.vmax),
            unit_str
        );
        self.batch.push_text(
            &mut self.atlas,
            title_x,
            hb,
            &header_title,
            if is_focused { col_cyan } else { col_dim },
            hdr.right() - pad_x - hint_w - 10.0 * s,
        );
        self.batch.push_text(
            &mut self.atlas,
            hdr.right() - pad_x - hint_w,
            hb,
            right_hint,
            col_dim,
            hdr.right() - pad_x + 2.0,
        );

        if let (Some(xi), Some(val)) = (xsec.active_x_index, xsec.probe_value) {
            let x_str = if let Some(ref x_labels) = xsec.x_labels {
                let raw = x_labels.get(xi).map(String::as_str).unwrap_or("");
                shorten_iso_label(raw).to_string()
            } else if let Some((lo, la)) = xsec.active_geo_coord
                && xsec.x_axis_kind == XSecXAxisKind::DistanceKm
            {
                let ld = if lo >= 0.0 { "E" } else { "W" };
                let ad = if la >= 0.0 { "N" } else { "S" };
                let km = xsec.x_coords.get(xi).copied().unwrap_or(0.0);
                format!("{:.2}°{ld},{:.2}°{ad} ({km:.0}km)", lo.abs(), la.abs())
            } else {
                format_xsec_x_tick(xsec, xi)
            };
            let y_str = format_xsec_y_tick(xsec, xsec.z_index);
            let val_str = if val.is_finite() {
                format_compact_value(val)
            } else {
                "NaN".to_string()
            };
            let pill_text = format!("{x_str}, {y_str} = {val_str}{unit_str}");
            let pw = self.atlas.measure_text(&pill_text) + 12.0 * s;
            let ph = (18.0 * s).round();
            let px = (plot.right() - pw - 6.0 * s).max(plot.x + 4.0 * s);
            let py = plot.y + 5.0 * s;
            let pill_rect = Rect::new(px, py, pw.min(plot.w - 8.0 * s), ph);
            self.batch
                .push_rect(pill_rect, rgba_srgb(18, 24, 36, 0.88));
            self.batch
                .push_rect_outline(pill_rect, s.max(1.0).round(), col_border);
            let pb = self.atlas.centered_baseline_y(pill_rect.y, pill_rect.h);
            self.batch.push_text(
                &mut self.atlas,
                pill_rect.x + 6.0 * s,
                pb,
                &pill_text,
                col_text,
                pill_rect.right() - 4.0 * s,
            );
        }

        let nz = xsec.height.max(1);
        let tick_len = (4.0 * s).round().max(2.0);
        let row_y = |z: usize| -> f32 {
            let frac = (z as f32 + 0.5) / (nz as f32);
            if xsec.flip_z {
                plot.y + frac * plot.h
            } else {
                plot.bottom() - frac * plot.h
            }
            .round()
        };
        let active_ty = (xsec.z_index < nz).then(|| row_y(xsec.z_index));
        let min_label_gap = self.atlas.font_px() * 1.15;
        let z_indices: Vec<usize> = if nz <= 7 {
            (0..nz).collect()
        } else {
            let steps = 5_usize;
            let mut v: Vec<usize> = (0..steps).map(|k| (k * (nz - 1)) / (steps - 1)).collect();
            if !v.contains(&xsec.z_index) && xsec.z_index < nz {
                v.push(xsec.z_index);
            }
            v
        };
        for z in z_indices {
            let ty = row_y(z);
            let is_active = z == xsec.z_index;
            let tick_col = if is_active { col_amber } else { col_dim };
            self.batch.push_rect(
                Rect::new(plot.x - tick_len, ty, tick_len, s.max(1.0).round()),
                tick_col,
            );
            if !is_active
                && let Some(aty) = active_ty
                && (ty - aty).abs() < min_label_gap
            {
                continue;
            }
            let z_lbl = format_xsec_y_tick(xsec, z);
            let lw = self.atlas.measure_text(&z_lbl);
            let lx = (plot.x - tick_len - 4.0 * s - lw).max(sec.x + 2.0 * s);
            let baseline = (ty + (self.atlas.ascent() + self.atlas.descent()) * 0.5)
                .clamp(plot.y + self.atlas.ascent() * 0.5, plot.bottom() + 2.0 * s)
                .round();
            self.batch.push_text(
                &mut self.atlas,
                lx,
                baseline,
                &z_lbl,
                tick_col,
                plot.x - tick_len - 2.0 * s,
            );
        }

        let nx = xsec.width.max(1);
        let max_x_ticks = 5_usize.min(nx);
        let x_indices: Vec<usize> = if max_x_ticks <= 1 {
            vec![0]
        } else {
            (0..max_x_ticks)
                .map(|k| (k * (nx - 1)) / (max_x_ticks - 1))
                .collect()
        };
        let x_label_y = (plot.bottom() + tick_len + self.atlas.ascent() + 2.0 * s)
            .min(sec.bottom() - 3.0 * s)
            .round();
        for (k, &xi) in x_indices.iter().enumerate() {
            let frac = if nx <= 1 {
                0.5
            } else {
                (xi as f32 + 0.5) / (nx as f32)
            };
            let tx = (plot.x + frac * plot.w).round();
            self.batch.push_rect(
                Rect::new(tx, plot.bottom(), s.max(1.0).round(), tick_len),
                col_dim,
            );
            let lbl = format_xsec_x_tick(xsec, xi);
            let lw = self.atlas.measure_text(&lbl);
            let lx = if k == 0 {
                plot.x
            } else if k + 1 == x_indices.len() {
                (plot.right() - lw).max(plot.x)
            } else {
                (tx - lw * 0.5).clamp(plot.x, (plot.right() - lw).max(plot.x))
            };
            self.batch.push_text(
                &mut self.atlas,
                lx,
                x_label_y,
                &lbl,
                col_dim,
                sec.right() - 4.0 * s,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_text_pane(
        &mut self,
        sec: Rect,
        hdr: Rect,
        panel: &crate::vim_state::InfoPanel,
        scroll_row: usize,
        scroll_col: usize,
        is_focused: bool,
        s: f32,
    ) {
        let col_bg = rgba_srgb(12, 16, 23, 1.0);
        let col_hdr_bg = if is_focused {
            rgba_srgb(30, 44, 66, 1.0)
        } else {
            rgba_srgb(22, 28, 40, 1.0)
        };
        let col_border = rgba_srgb(58, 69, 90, 1.0);
        let col_text = rgba_srgb(226, 232, 240, 1.0);
        let col_text_dark = rgba_srgb(15, 20, 28, 1.0);
        let col_dim = rgba_srgb(148, 163, 184, 1.0);
        let col_amber = rgba_srgb(245, 198, 92, 1.0);
        let col_cyan = rgba_srgb(125, 211, 252, 1.0);
        let col_red = rgba_srgb(248, 113, 113, 1.0);

        self.batch.push_rect(sec, col_bg);
        self.batch.push_rect(hdr, col_hdr_bg);
        self.batch.push_rect(
            Rect::new(
                hdr.x,
                hdr.bottom() - s.max(1.0).round(),
                hdr.w,
                s.max(1.0).round(),
            ),
            if is_focused { col_cyan } else { col_border },
        );

        let body = Rect::new(
            sec.x,
            hdr.bottom(),
            sec.w,
            (sec.bottom() - hdr.bottom()).max(1.0),
        );
        let line_h = (self.atlas.font_px() * 1.24).max(16.0 * s).round();
        let pad_y = (6.0 * s).round();
        let pad_x = (12.0 * s).round();
        let sb_gutter = (12.0 * s).round();
        let visible_rows = ((body.h - 2.0 * pad_y) / line_h).floor().max(1.0) as usize;

        let total = panel.lines.len();
        let start = scroll_row.min(total.saturating_sub(visible_rows));
        let end = (start + visible_rows).min(total);

        let hb = self.atlas.centered_baseline_y(hdr.y, hdr.h);
        let hdr_pad_x = (10.0 * s).round();
        let mut title_x = hdr.x + hdr_pad_x;
        if is_focused {
            let pill_txt = "ACTIVE";
            let pill_w = (self.atlas.measure_text(pill_txt) + 10.0 * s).round();
            let pill_h = (hdr.h - 6.0 * s).max(12.0 * s).round();
            let pill = Rect::new(title_x, hdr.y + (hdr.h - pill_h) * 0.5, pill_w, pill_h);
            self.batch.push_rect(pill, col_cyan);
            let pb = self.atlas.centered_baseline_y(pill.y, pill.h);
            self.batch.push_text(
                &mut self.atlas,
                pill.x + 5.0 * s,
                pb,
                pill_txt,
                col_text_dark,
                pill.right(),
            );
            title_x = pill.right() + 8.0 * s;
        }

        let right_hint = if is_focused {
            "j/k:scroll  C-d/u:page  gg/G  h/l/0/$:pan  Tab/C-w:map  :close"
        } else {
            "Tab/C-w:focus  [:only]"
        };
        let hint_w = self.atlas.measure_text(right_hint);
        let pos_tag = if total == 0 {
            "[empty]".to_string()
        } else if scroll_col > 0 {
            format!("  [{}-{} / {}, col +{}]", start + 1, end, total, scroll_col)
        } else {
            format!("  [{}-{} / {}]", start + 1, end, total)
        };
        let header_title = format!("{}{}", panel.title, pos_tag);
        self.batch.push_text(
            &mut self.atlas,
            title_x,
            hb,
            &header_title,
            if is_focused { col_cyan } else { col_dim },
            (hdr.right() - hdr_pad_x - hint_w - 10.0 * s).max(title_x + 24.0 * s),
        );
        self.batch.push_text(
            &mut self.atlas,
            hdr.right() - hdr_pad_x - hint_w,
            hb,
            right_hint,
            col_dim,
            hdr.right() - hdr_pad_x + 2.0,
        );

        let text_max_x = sec.right() - sb_gutter - 4.0 * s;
        for (idx, line) in panel.lines[start..end].iter().enumerate() {
            let row_top = body.y + pad_y + (idx as f32) * line_h;
            let baseline = self.atlas.centered_baseline_y(row_top, line_h);
            if scroll_col > 0 && !line.is_empty() {
                self.batch.push_text(
                    &mut self.atlas,
                    sec.x + 3.0 * s,
                    baseline,
                    "‹",
                    col_dim,
                    sec.x + pad_x,
                );
            }
            let scrolled: String = if scroll_col > 0 {
                line.chars().skip(scroll_col).collect()
            } else {
                line.clone()
            };
            let trimmed = line.trim_start();
            let color = if line.contains("[MISMATCH]") || line.starts_with("[stderr]") {
                col_red
            } else if line.starts_with('[')
                || line.contains("[UNKNOWN]")
                || line.contains("[WARN]")
                || line.starts_with("$ ")
                || (line.ends_with(':') && !line.starts_with(' '))
            {
                col_amber
            } else if line.starts_with("Tip:") || trimmed.starts_with('#') {
                col_dim
            } else {
                col_text
            };
            self.batch.push_text(
                &mut self.atlas,
                sec.x + pad_x,
                baseline,
                &scrolled,
                color,
                text_max_x,
            );
        }

        if total > visible_rows {
            let track_w = (4.0 * s).round().max(3.0);
            let track_x = (sec.right() - track_w - 4.0 * s).round();
            let track_y = body.y + 4.0 * s;
            let track_h = (body.h - 8.0 * s).max(12.0);
            self.batch.push_rect(
                Rect::new(track_x, track_y, track_w, track_h),
                rgba_srgb(30, 39, 54, 0.85),
            );
            let thumb_h = ((visible_rows as f32 / total as f32) * track_h)
                .clamp(14.0 * s, track_h)
                .round();
            let max_s = (total - visible_rows).max(1) as f32;
            let thumb_y = (track_y + (start as f32 / max_s) * (track_h - thumb_h)).round();
            self.batch.push_rect(
                Rect::new(track_x, thumb_y, track_w, thumb_h),
                if is_focused { col_cyan } else { col_dim },
            );
        }
    }

    fn render_geo_lines(&mut self, map_rect: Rect, hud: &HudSnapshot, s: f32) {
        let geom = self.geo_cache.prepare_geometry(
            hud.viewport,
            hud.geo_viewport,
            hud.full_geo_bounds,
            hud.y_descending,
            hud.coastline_mode,
            hud.show_graticule,
            map_rect,
            s,
        );

        if hud.show_graticule && !geom.graticule_segments.is_empty() {
            let dash_len = (5.0 * s).max(4.0);
            let gap_len = (4.0 * s).max(3.0);
            emit_dashed_segments(
                &mut self.batch,
                &geom.graticule_segments,
                dash_len,
                gap_len,
                (1.8 * s).max(1.4),
                rgba_srgb(8, 12, 18, 0.28),
            );
            emit_dashed_segments(
                &mut self.batch,
                &geom.graticule_segments,
                dash_len,
                gap_len,
                (1.0 * s).max(0.85),
                rgba_srgb(206, 217, 232, 0.38),
            );
        }

        if hud.coastline_mode.is_enabled() && !geom.coastline_segments.is_empty() {
            let halo_w = (2.1 * s).max(1.8);
            let core_w = (1.15 * s).max(1.0);
            let halo_col = rgba_srgb(8, 12, 18, 0.64);
            let core_col = rgba_srgb(
                234,
                240,
                248,
                if hud.is_unstructured { 0.72 } else { 0.88 },
            );
            for &(a, b) in &geom.coastline_segments {
                let (ea, eb) = extend_interior_join(a, b, map_rect, 0.28 * core_w);
                self.batch
                    .push_line_segment(ea[0], ea[1], eb[0], eb[1], halo_w, halo_col);
            }
            for &(a, b) in &geom.coastline_segments {
                let (ea, eb) = extend_interior_join(a, b, map_rect, 0.28 * core_w);
                self.batch
                    .push_line_segment(ea[0], ea[1], eb[0], eb[1], core_w, core_col);
            }
        }
    }

    fn render_geo_ticks_and_labels(&mut self, mr: Rect, hud: &HudSnapshot, s: f32) {
        if !hud.show_graticule {
            return;
        }
        let geom = self.geo_cache.prepare_geometry(
            hud.viewport,
            hud.geo_viewport,
            hud.full_geo_bounds,
            hud.y_descending,
            hud.coastline_mode,
            hud.show_graticule,
            mr,
            s,
        );
        if geom.ticks.is_empty() {
            return;
        }

        let ticks = geom.ticks.clone();
        let tick_len = (4.5 * s).round().max(3.0);
        let tick_w = (1.25 * s).max(1.0);
        let corner_guard = (5.0 * s).round();
        let col_tick_halo = rgba_srgb(8, 12, 18, 0.68);
        let col_tick = rgba_srgb(214, 224, 238, 0.84);
        let col_pill = rgba_srgb(13, 17, 25, 0.68);
        let col_lbl = rgba_srgb(218, 228, 240, 0.92);

        let draw_labels = mr.w >= 180.0 * s && mr.h >= 120.0 * s;
        let pad_x = (3.5 * s).round();
        let pill_h = (14.5 * s).round();
        let gap = tick_len + (2.0 * s).round();
        let label_corner_pad = (6.0 * s).round();
        let collide_pad = (4.0 * s).round();
        let mut placed: Vec<Rect> = Vec::with_capacity(ticks.len());

        for tick in &ticks {
            let [tx, ty] = tick.pos_px;
            let near_corner = match tick.side {
                BorderSide::Left | BorderSide::Right => {
                    ty < mr.y + corner_guard || ty > mr.bottom() - corner_guard
                }
                BorderSide::Bottom | BorderSide::Top => {
                    tx < mr.x + corner_guard || tx > mr.right() - corner_guard
                }
            };
            if near_corner {
                continue;
            }

            let (x0, y0, x1, y1) = match tick.side {
                BorderSide::Left => (mr.x, ty, (mr.x + tick_len).min(mr.right()), ty),
                BorderSide::Right => ((mr.right() - tick_len).max(mr.x), ty, mr.right(), ty),
                BorderSide::Bottom => (tx, (mr.bottom() - tick_len).max(mr.y), tx, mr.bottom()),
                BorderSide::Top => (tx, mr.y, tx, (mr.y + tick_len).min(mr.bottom())),
            };
            self.batch
                .push_line_segment(x0, y0, x1, y1, tick_w + 1.0 * s, col_tick_halo);
            self.batch
                .push_line_segment(x0, y0, x1, y1, tick_w, col_tick);

            if !draw_labels {
                continue;
            }
            let tw = self.atlas.measure_text(&tick.label).ceil();
            let pill_w = tw + 2.0 * pad_x;
            let (px, py) = match tick.side {
                BorderSide::Left => (mr.x + gap, (ty - pill_h * 0.5).round()),
                BorderSide::Right => (mr.right() - gap - pill_w, (ty - pill_h * 0.5).round()),
                BorderSide::Bottom => ((tx - pill_w * 0.5).round(), mr.bottom() - gap - pill_h),
                BorderSide::Top => ((tx - pill_w * 0.5).round(), mr.y + gap),
            };
            if px < mr.x + label_corner_pad
                || px + pill_w > mr.right() - label_corner_pad
                || py < mr.y + label_corner_pad
                || py + pill_h > mr.bottom() - label_corner_pad
            {
                continue;
            }
            let cand = Rect::new(px, py, pill_w, pill_h);
            let padded_cand = Rect::new(
                cand.x - collide_pad,
                cand.y - collide_pad,
                cand.w + 2.0 * collide_pad,
                cand.h + 2.0 * collide_pad,
            );
            if placed.iter().any(|r| rects_overlap(*r, padded_cand)) {
                continue;
            }
            placed.push(cand);

            self.batch.push_rect(cand, col_pill);
            let baseline = self.atlas.centered_baseline_y(cand.y, cand.h);
            self.batch.push_text(
                &mut self.atlas,
                cand.x + pad_x,
                baseline,
                &tick.label,
                col_lbl,
                cand.right() - pad_x + 1.0,
            );
        }
    }
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

fn extend_interior_join(a: [f32; 2], b: [f32; 2], mr: Rect, ext: f32) -> ([f32; 2], [f32; 2]) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = dx.hypot(dy);
    if len < 1e-3 {
        return (a, b);
    }
    let ux = (dx / len) * ext;
    let uy = (dy / len) * ext;
    let mut ea = a;
    let mut eb = b;
    if a[0] > mr.x + 1.0 && a[0] < mr.right() - 1.0 && a[1] > mr.y + 1.0 && a[1] < mr.bottom() - 1.0
    {
        ea = [
            (a[0] - ux).clamp(mr.x, mr.right()),
            (a[1] - uy).clamp(mr.y, mr.bottom()),
        ];
    }
    if b[0] > mr.x + 1.0 && b[0] < mr.right() - 1.0 && b[1] > mr.y + 1.0 && b[1] < mr.bottom() - 1.0
    {
        eb = [
            (b[0] + ux).clamp(mr.x, mr.right()),
            (b[1] + uy).clamp(mr.y, mr.bottom()),
        ];
    }
    (ea, eb)
}

fn emit_dashed_segments(
    batch: &mut UiBatch,
    segs: &[([f32; 2], [f32; 2])],
    dash_len: f32,
    gap_len: f32,
    thickness: f32,
    color: [f32; 4],
) {
    let period = (dash_len + gap_len).max(1.0);
    let mut phase = 0.0_f32;
    let mut prev_end: Option<[f32; 2]> = None;

    for &(a, b) in segs {
        if prev_end.is_none_or(|pe| (a[0] - pe[0]).hypot(a[1] - pe[1]) > 0.35) {
            phase = 0.0;
        }
        prev_end = Some(b);

        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let seg_len = dx.hypot(dy);
        if seg_len < 1e-3 {
            continue;
        }
        let ux = dx / seg_len;
        let uy = dy / seg_len;
        let mut pos = 0.0_f32;
        while pos < seg_len {
            let rem_in_period = period - phase;
            let step = rem_in_period.min(seg_len - pos);
            if phase < dash_len {
                let draw_len = (dash_len - phase).min(step);
                if draw_len > 0.2 {
                    let x0 = a[0] + ux * pos;
                    let y0 = a[1] + uy * pos;
                    let x1 = a[0] + ux * (pos + draw_len);
                    let y1 = a[1] + uy * (pos + draw_len);
                    batch.push_line_segment(x0, y0, x1, y1, thickness, color);
                }
            }
            pos += step;
            phase = (phase + step) % period;
            if phase.abs() < 1e-4 {
                phase = 0.0;
            }
        }
    }
}

fn shorten_iso_label(raw: &str) -> &str {
    if raw.len() >= 16 && raw.as_bytes()[4] == b'-' {
        &raw[5..16]
    } else {
        raw
    }
}

fn format_xsec_y_tick(xsec: &super::hud::XSecHudInfo, idx: usize) -> String {
    if let Some(ref y_labels) = xsec.y_labels
        && let Some(lbl) = y_labels.get(idx)
    {
        return shorten_iso_label(lbl).to_string();
    }
    match (xsec.z_coords.get(idx), xsec.z_units.as_deref()) {
        (Some(&v), Some(u)) => format!("{v:.0}{u}"),
        (Some(&v), None) => format!("{v:.1}"),
        _ => format!("#{idx}"),
    }
}

fn format_xsec_x_tick(xsec: &super::hud::XSecHudInfo, idx: usize) -> String {
    if let Some(ref x_labels) = xsec.x_labels
        && let Some(lbl) = x_labels.get(idx)
    {
        return shorten_iso_label(lbl).to_string();
    }
    match xsec.x_axis_kind {
        XSecXAxisKind::Lon => match xsec.x_coords.get(idx) {
            Some(&v) => {
                let d = if v >= 0.0 { "E" } else { "W" };
                format!("{:.1}°{d}", v.abs())
            }
            None => format!("#{idx}"),
        },
        XSecXAxisKind::Lat => match xsec.x_coords.get(idx) {
            Some(&v) => {
                let d = if v >= 0.0 { "N" } else { "S" };
                format!("{:.1}°{d}", v.abs())
            }
            None => format!("#{idx}"),
        },
        XSecXAxisKind::DistanceKm => match xsec.x_coords.get(idx) {
            Some(&km) => format!("{km:.0}km"),
            None => format!("#{idx}"),
        },
        XSecXAxisKind::Ensemble => format!("e{idx}"),
        XSecXAxisKind::Time | XSecXAxisKind::Index => match xsec.x_coords.get(idx) {
            Some(&v) => format!("{v:.1}"),
            None => format!("#{idx}"),
        },
    }
}

fn create_dynamic_buffer(
    device: &wgpu::Device,
    label: &str,
    size_bytes: usize,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (size_bytes.max(64)) as u64,
        usage,
        mapped_at_creation: false,
    })
}
