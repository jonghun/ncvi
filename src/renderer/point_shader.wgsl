// Per-instance flags: 0.0 = normal, 1.0 = selected, 2.0 = cursor, 3.0 = Visual-Box anchor.

struct PointUniforms {
    // [vmin, vmax, point_radius_px, _pad]
    scale_and_size: vec4<f32>,
    // [lon_min, lat_min, lon_max, lat_max]
    geo_bounds: vec4<f32>,
    // [map_w_px, map_h_px, _pad, _pad]
    viewport_size: vec4<f32>,
    // [r, g, b, a] base tint for NaN / missing points
    nan_color: vec4<f32>,
};

@group(0) @binding(0) var cmap_tex: texture_2d<f32>;
@group(0) @binding(1) var cmap_sampler: sampler;
@group(0) @binding(2) var<uniform> u: PointUniforms;

struct InstanceIn {
    @location(0) lon_lat_val_flags: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
    @location(1) value: f32,
    @location(2) flags: f32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    inst: InstanceIn,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let local = corners[vid];

    let lon = inst.lon_lat_val_flags.x;
    let lat = inst.lon_lat_val_flags.y;
    let val = inst.lon_lat_val_flags.z;
    let flags = inst.lon_lat_val_flags.w;

    let lon_span = max(u.geo_bounds.z - u.geo_bounds.x, 1e-6);
    let lat_span = max(u.geo_bounds.w - u.geo_bounds.y, 1e-6);

    let nx = (lon - u.geo_bounds.x) / lon_span;
    let ny = (lat - u.geo_bounds.y) / lat_span;
    let center_ndc = vec2<f32>(nx * 2.0 - 1.0, ny * 2.0 - 1.0);

    let is_anchor = flags > 2.5;
    let is_cursor = flags > 1.5 && flags <= 2.5;
    let is_selected = flags > 0.5 && flags <= 1.5;
    let radius_mult = select(
        select(select(1.0, 1.25, is_selected), 1.85, is_cursor),
        1.65,
        is_anchor,
    );
    let radius_px = max(u.scale_and_size.z * radius_mult, 2.0);

    let vp_w = max(u.viewport_size.x, 1.0);
    let vp_h = max(u.viewport_size.y, 1.0);
    let offset_ndc = vec2<f32>(
        local.x * (2.0 * radius_px / vp_w),
        local.y * (2.0 * radius_px / vp_h),
    );

    var out: VsOut;
    out.clip_pos = vec4<f32>(center_ndc + offset_ndc, 0.0, 1.0);
    out.local_uv = local;
    out.value = val;
    out.flags = flags;
    return out;
}

fn is_nan_or_inf_f32(v: f32) -> bool {
    let bits = bitcast<u32>(v);
    let exp_mask = 0x7f800000u;
    return (bits & exp_mask) == exp_mask;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let r = length(in.local_uv);
    if (r > 1.0) {
        discard;
    }
    let aa = 1.0 - smoothstep(0.82, 1.0, r);

    var rgb: vec3<f32>;
    var alpha = aa;

    if (is_nan_or_inf_f32(in.value)) {
        if (r < 0.42) {
            rgb = vec3<f32>(0.06, 0.07, 0.10);
        } else {
            rgb = u.nan_color.rgb * 1.45;
        }
    } else {
        let vmin = u.scale_and_size.x;
        let vmax = u.scale_and_size.y;
        let denom = max(vmax - vmin, 1e-12);
        let norm = clamp((in.value - vmin) / denom, 0.0, 1.0);
        rgb = textureSampleLevel(cmap_tex, cmap_sampler, vec2<f32>(norm, 0.5), 0.0).rgb;
    }

    let is_anchor = in.flags > 2.5;
    let is_cursor = in.flags > 1.5 && in.flags <= 2.5;
    let is_selected = in.flags > 0.5 && in.flags <= 1.5;

    if (is_cursor) {
        if (r > 0.62) {
            rgb = vec3<f32>(1.0, 1.0, 1.0);
            alpha = aa;
        } else if (r > 0.50) {
            rgb = vec3<f32>(0.05, 0.07, 0.10);
        }
    } else if (is_anchor) {
        if (r > 0.60) {
            rgb = vec3<f32>(1.0, 0.86, 0.24);
            alpha = aa;
        } else if (r > 0.48) {
            rgb = vec3<f32>(0.05, 0.07, 0.10);
        }
    } else if (is_selected && r > 0.66) {
        rgb = vec3<f32>(1.0, 0.86, 0.24);
    }

    return vec4<f32>(rgb, alpha);
}
