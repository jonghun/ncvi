// UI modes: 0 = solid quad, 1 = R8Unorm glyph mask, 2 = 256x1 colormap strip, 3 = NaN hatch.

struct UiUniforms {
    // [surface_width, surface_height, _pad, _pad]
    surface_size: vec4<f32>,
};

@group(0) @binding(0) var atlas_tex: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(0) @binding(2) var cmap_tex: texture_2d<f32>;
@group(0) @binding(3) var cmap_sampler: sampler;
@group(0) @binding(4) var<uniform> u: UiUniforms;

struct VsIn {
    @location(0) pos_px: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) mode: f32,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) mode: f32,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let sw = max(u.surface_size.x, 1.0);
    let sh = max(u.surface_size.y, 1.0);
    let ndc_x = (in.pos_px.x / sw) * 2.0 - 1.0;
    let ndc_y = 1.0 - (in.pos_px.y / sh) * 2.0;

    var out: VsOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.mode = in.mode;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (in.mode < 0.5) {
        return in.color;
    } else if (in.mode < 1.5) {
        let cov = textureSampleLevel(atlas_tex, atlas_sampler, in.uv, 0.0).r;
        return vec4<f32>(in.color.rgb, in.color.a * cov);
    } else if (in.mode < 2.5) {
        let t = clamp(in.uv.y, 0.0, 1.0);
        return textureSampleLevel(cmap_tex, cmap_sampler, vec2<f32>(t, 0.5), 0.0);
    } else {
        let px = i32(in.clip_pos.x);
        let py = i32(in.clip_pos.y);
        let stripe = (((px + py) / 6) & 1) == 0;
        let bg_a = in.color.rgb;
        let bg_b = bg_a * 0.65;
        return vec4<f32>(select(bg_b, bg_a, stripe), in.color.a);
    }
}
