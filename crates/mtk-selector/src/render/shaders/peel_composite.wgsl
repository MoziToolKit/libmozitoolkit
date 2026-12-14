// Fullscreen triangle compositor for 4-layer Front-to-Back Depth Peeling OIT:
// - `peel_under_pipeline`: blends `layer_color` (premultiplied rgb, alpha) UNDER `accum_color`
// - `peel_over_pipeline`: blends `accum_color` (premultiplied rgb, remaining transmittance) OVER swapchain

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> VsOut {
    var out: VsOut;
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid & 2u) * 2 - 1);
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

@group(0) @binding(0)
var t_src: texture_2d<f32>;

@fragment
fn fs_copy(in: VsOut) -> @location(0) vec4<f32> {
    return textureLoad(t_src, vec2<i32>(in.pos.xy), 0);
}
