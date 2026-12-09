struct Uniforms {
    // [vmin, vmax, grid_width, grid_height]
    scale_and_dims: vec4<f32>,
    // [viewport_i_min, viewport_j_min, viewport_i_max, viewport_j_max]
    viewport: vec4<f32>,
    // [cursor_i, cursor_j, show_cursor, has_selection]
    cursor_and_flags: vec4<f32>,
    // [sel_i_min, sel_j_min, sel_i_max, sel_j_max]
    selection: vec4<f32>,
    // [surface_w, surface_h, flip_y, scale_factor]
    surface_info: vec4<f32>,
    // [r, g, b, a] base tint for NaN / masked grid cells
    nan_color: vec4<f32>,
};

@group(0) @binding(0) var data_tex: texture_2d<f32>;
@group(0) @binding(1) var cmap_tex: texture_2d<f32>;
@group(0) @binding(2) var cmap_sampler: sampler;
@group(0) @binding(3) var<uniform> u: Uniforms;
@group(0) @binding(4) var sel_mask_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = pos[vid];
    var out: VsOut;
    out.clip_pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (p.y + 1.0) * 0.5);
    return out;
}

fn is_nan_or_inf_f32(v: f32) -> bool {
    let bits = bitcast<u32>(v);
    let exp_mask = 0x7f800000u;
    return (bits & exp_mask) == exp_mask;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let grid_w = max(u.scale_and_dims.z, 1.0);
    let grid_h = max(u.scale_and_dims.w, 1.0);

    let vp_i_min = u.viewport.x;
    let vp_j_min = u.viewport.y;
    let vp_i_max = u.viewport.z;
    let vp_j_max = u.viewport.w;

    let vp_w = max(vp_i_max - vp_i_min + 1.0, 1.0);
    let vp_h = max(vp_j_max - vp_j_min + 1.0, 1.0);

    let surf_w = max(u.surface_info.x, 1.0);
    let surf_h = max(u.surface_info.y, 1.0);
    let dpi = clamp(u.surface_info.w, 1.0, 4.0);
    let px_per_cell_x = surf_w / vp_w;
    let px_per_cell_y = surf_h / vp_h;

    let uv_y = select(in.uv.y, 1.0 - in.uv.y, u.surface_info.z > 0.5);
    let frag_px_x = in.uv.x * surf_w;
    let frag_px_y = uv_y * surf_h;
    let grid_x_f = vp_i_min + in.uv.x * vp_w;
    let grid_y_f = vp_j_min + uv_y * vp_h;

    let cell_i = clamp(i32(floor(grid_x_f)), 0, i32(grid_w) - 1);
    let cell_j = clamp(i32(floor(grid_y_f)), 0, i32(grid_h) - 1);

    let raw_val = textureLoad(data_tex, vec2<i32>(cell_i, cell_j), 0).r;

    var color: vec4<f32>;
    if (is_nan_or_inf_f32(raw_val)) {
        let px = i32(in.clip_pos.x);
        let py = i32(in.clip_pos.y);
        let stripe = (((px + py) / 6) & 1) == 0;
        let bg_a = u.nan_color.rgb;
        let bg_b = bg_a * 0.65;
        color = vec4<f32>(select(bg_b, bg_a, stripe), 1.0);
    } else {
        let vmin = u.scale_and_dims.x;
        let vmax = u.scale_and_dims.y;
        let denom = max(vmax - vmin, 1e-12);
        let norm = clamp((raw_val - vmin) / denom, 0.0, 1.0);
        color = textureSampleLevel(cmap_tex, cmap_sampler, vec2<f32>(norm, 0.5), 0.0);
    }

    // PointSelection overlay: 1.0 = contiguous GridBox, 2.0 = arbitrary PointSet R8 mask.
    if (u.cursor_and_flags.w > 1.5) {
        let m = textureLoad(sel_mask_tex, vec2<i32>(cell_i, cell_j), 0).r;
        if (m > 0.5) {
            let sel_tint = vec3<f32>(1.0, 0.88, 0.25);
            color = vec4<f32>(mix(color.rgb, sel_tint, 0.34), 1.0);
        }
    } else if (u.cursor_and_flags.w > 0.5) {
        var sx0 = round((u.selection.x - vp_i_min) * px_per_cell_x);
        var sx1 = round((u.selection.z + 1.0 - vp_i_min) * px_per_cell_x);
        var sy0 = round((u.selection.y - vp_j_min) * px_per_cell_y);
        var sy1 = round((u.selection.w + 1.0 - vp_j_min) * px_per_cell_y);
        let min_sel_px = round(2.0 * dpi);
        if (sx1 - sx0 < min_sel_px) {
            let cx = round(0.5 * (sx0 + sx1));
            sx0 = cx - 0.5 * min_sel_px;
            sx1 = cx + 0.5 * min_sel_px;
        }
        if (sy1 - sy0 < min_sel_px) {
            let cy = round(0.5 * (sy0 + sy1));
            sy0 = cy - 0.5 * min_sel_px;
            sy1 = cy + 0.5 * min_sel_px;
        }
        if (frag_px_x >= sx0 && frag_px_x <= sx1 && frag_px_y >= sy0 && frag_px_y <= sy1) {
            let edge_px = min(
                min(frag_px_x - sx0, sx1 - frag_px_x),
                min(frag_px_y - sy0, sy1 - frag_px_y),
            );
            let border_px = max(round(1.5 * dpi), 1.0);
            let on_edge = edge_px < border_px;
            let sel_tint = vec3<f32>(1.0, 0.88, 0.25);
            let alpha = select(0.18, 0.82, on_edge);
            color = vec4<f32>(mix(color.rgb, sel_tint, alpha), 1.0);
        }
    }

    // Screen-space pixel-snapped cursor guide lines and reticle so sub-pixel high-res grids never drop lines.
    if (u.cursor_and_flags.z > 0.5) {
        let cur_x_raw = u.cursor_and_flags.x;
        let cur_y_raw = u.cursor_and_flags.y;
        let has_cur_x = cur_x_raw >= vp_i_min && cur_x_raw <= vp_i_max;
        let has_cur_y = cur_y_raw >= vp_j_min && cur_y_raw <= vp_j_max;

        let hi_dpi = dpi >= 1.5;
        let raw_cx = (floor(cur_x_raw) + 0.5 - vp_i_min) * px_per_cell_x;
        let raw_cy = (floor(cur_y_raw) + 0.5 - vp_j_min) * px_per_cell_y;
        let cur_px_x = select(
            clamp(floor(raw_cx) + 0.5, 0.5, max(surf_w - 0.5, 0.5)),
            clamp(round(raw_cx), 1.0, max(surf_w - 1.0, 1.0)),
            hi_dpi,
        );
        let cur_px_y = select(
            clamp(floor(raw_cy) + 0.5, 0.5, max(surf_h - 0.5, 0.5)),
            clamp(round(raw_cy), 1.0, max(surf_h - 1.0, 1.0)),
            hi_dpi,
        );

        var in_reticle_hole = false;
        var drew_reticle = false;

        if (has_cur_x && has_cur_y) {
            let min_half = select(3.5, round(3.5 * dpi), hi_dpi);
            var rx0 = round((floor(cur_x_raw) - vp_i_min) * px_per_cell_x);
            var rx1 = round((floor(cur_x_raw) + 1.0 - vp_i_min) * px_per_cell_x);
            var ry0 = round((floor(cur_y_raw) - vp_j_min) * px_per_cell_y);
            var ry1 = round((floor(cur_y_raw) + 1.0 - vp_j_min) * px_per_cell_y);
            if (rx1 - rx0 < 2.0 * min_half) {
                rx0 = round(cur_px_x - min_half);
                rx1 = round(cur_px_x + min_half);
            }
            if (ry1 - ry0 < 2.0 * min_half) {
                ry0 = round(cur_px_y - min_half);
                ry1 = round(cur_px_y + min_half);
            }
            let border_px = select(1.0, 2.0, hi_dpi);
            if (frag_px_x >= rx0 - 1.0 && frag_px_x <= rx1 + 1.0 &&
                frag_px_y >= ry0 - 1.0 && frag_px_y <= ry1 + 1.0) {
                let inside_box = frag_px_x >= rx0 && frag_px_x <= rx1 &&
                                 frag_px_y >= ry0 && frag_px_y <= ry1;
                let inside_hole = frag_px_x >= rx0 + border_px && frag_px_x <= rx1 - border_px &&
                                  frag_px_y >= ry0 + border_px && frag_px_y <= ry1 - border_px;
                if (inside_hole) {
                    in_reticle_hole = true;
                } else if (inside_box) {
                    color = vec4<f32>(1.0, 1.0, 1.0, 1.0);
                    drew_reticle = true;
                } else {
                    color = vec4<f32>(mix(color.rgb, vec3<f32>(0.0, 0.0, 0.0), 0.42), 1.0);
                    drew_reticle = true;
                }
            }
        }

        if (!in_reticle_hole && !drew_reticle) {
            let line_core_px = select(0.5, 1.0, hi_dpi);
            let line_halo_px = line_core_px + 1.0;
            let dx = select(1e9, abs(frag_px_x - cur_px_x), has_cur_x);
            let dy = select(1e9, abs(frag_px_y - cur_px_y), has_cur_y);
            let d = min(dx, dy);
            if (d < line_core_px) {
                color = vec4<f32>(mix(color.rgb, vec3<f32>(1.0, 1.0, 1.0), 0.72), 1.0);
            } else if (d < line_halo_px) {
                color = vec4<f32>(mix(color.rgb, vec3<f32>(0.0, 0.0, 0.0), 0.28), 1.0);
            }
        }
    }

    return color;
}
