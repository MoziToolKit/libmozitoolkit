// Lightweight Minecraft voxel preview shader (two-pass: opaque/cutout + back-to-front translucent):
// - Albedo + Overlay atlas sampling with greedy-mesh UV window tiling
// - Linear biome tint + baked vertex AO + crisp directional lambert
// - Instant GPU top-down surface-only culling (+Y) and Y-clip ceiling cut

struct CameraUniform {
    view_proj: mat4x4<f32>,
    // x: y_clip_enabled (0 or 1), y: y_clip_max + 1.0, z: top_down_only (0 or 1), w: elapsed_secs
    flags: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_cam: CameraUniform;

@group(1) @binding(0)
var t_albedo: texture_2d<f32>;
@group(1) @binding(1)
var t_overlay: texture_2d<f32>;
@group(1) @binding(2)
var s_atlas: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color_ao: vec4<f32>,      // linear tint rgb + baked ao
    @location(4) tint_weights: vec2<f32>,  // base tint factor, overlay tint factor
    @location(5) uv_transform: vec4<f32>,  // greedy tile [u_min, v_min, u_size, v_size]
    @location(6) anim_params: vec4<f32>,   // [total_frames, frametime, interp, step_v]
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color_ao: vec4<f32>,
    @location(4) tint_weights: vec2<f32>,
    @location(5) uv_transform: vec4<f32>,
    @location(6) anim_params: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = u_cam.view_proj * vec4<f32>(v.position, 1.0);
    out.world_pos = v.position;
    out.normal = v.normal;
    out.uv = v.uv;
    out.color_ao = v.color_ao;
    out.tint_weights = v.tint_weights;
    out.uv_transform = v.uv_transform;
    out.anim_params = v.anim_params;
    return out;
}

fn resolve_atlas_uv(raw_uv: vec2<f32>, uv_tf: vec4<f32>) -> vec2<f32> {
    let is_tiled = step(1e-6, uv_tf.z) * step(1e-6, uv_tf.w);
    let tiled = uv_tf.xy + fract(raw_uv) * uv_tf.zw;
    let gl_uv = mix(raw_uv, tiled, is_tiled);
    // Convert OpenGL/Blender bottom-left V to wgpu top-left V without CPU image flip.
    return vec2<f32>(gl_uv.x, 1.0 - gl_uv.y);
}

fn shade_voxel(in: VertexOut) -> vec4<f32> {
    let is_tiled = step(1e-6, in.uv_transform.z) * step(1e-6, in.uv_transform.w);
    let grad_scale = mix(vec2<f32>(1.0), in.uv_transform.zw, is_tiled);
    let uv_grad = vec2<f32>(in.uv.x, -in.uv.y) * grad_scale;
    let ddx = dpdx(uv_grad);
    let ddy = dpdy(uv_grad);

    let base_uv = resolve_atlas_uv(in.uv, in.uv_transform);
    var curr_uv = base_uv;
    var next_uv = base_uv;
    var blend_fac = 0.0;
    if (in.anim_params.x > 1.0 && in.anim_params.w > 0.0) {
        let total_frames = in.anim_params.x;
        let frametime = max(in.anim_params.y, 1.0);
        let phase = (u_cam.flags.w * 20.0) / frametime;
        let curr_frame = floor(phase) - floor(floor(phase) / total_frames) * total_frames;
        let next_frame = (curr_frame + 1.0) - floor((curr_frame + 1.0) / total_frames) * total_frames;
        blend_fac = fract(phase) * in.anim_params.z;
        curr_uv = vec2<f32>(base_uv.x, base_uv.y + curr_frame * in.anim_params.w);
        next_uv = vec2<f32>(base_uv.x, base_uv.y + next_frame * in.anim_params.w);
    }

    var base_sample = textureSampleGrad(t_albedo, s_atlas, curr_uv, ddx, ddy);
    var overlay_sample = textureSampleGrad(t_overlay, s_atlas, curr_uv, ddx, ddy);
    if (blend_fac > 0.001) {
        let next_base = textureSampleGrad(t_albedo, s_atlas, next_uv, ddx, ddy);
        let next_ov = textureSampleGrad(t_overlay, s_atlas, next_uv, ddx, ddy);
        base_sample = mix(base_sample, next_base, blend_fac);
        overlay_sample = mix(overlay_sample, next_ov, blend_fac);
    }

    let alpha = max(base_sample.a, overlay_sample.a);

    let base_tint = mix(vec3<f32>(1.0), in.color_ao.rgb, in.tint_weights.x);
    let overlay_tint = mix(vec3<f32>(1.0), in.color_ao.rgb, in.tint_weights.y);
    let tinted_base = base_sample.rgb * base_tint;
    let tinted_overlay = overlay_sample.rgb * overlay_tint;
    let albedo = mix(tinted_base, tinted_overlay, overlay_sample.a);

    // Classic crisp Minecraft directional shading (no PBR / shadow overhead)
    let n = normalize(in.normal);
    var dir_shade = 0.85;
    if (n.y > 0.5) {
        dir_shade = 1.0;
    } else if (n.y < -0.5) {
        dir_shade = 0.55;
    } else if (abs(n.x) > 0.5) {
        dir_shade = 0.72;
    } else {
        dir_shade = 0.84;
    }

    let ao = mix(0.45, 1.0, clamp(in.color_ao.a, 0.0, 1.0));
    return vec4<f32>(albedo * dir_shade * ao, alpha);
}

// Pass 1A: Opaque + Alpha-Cutout (foliage, grass, flowers) with depth write enabled.
@fragment
fn fs_opaque(in: VertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    if (u_cam.flags.z > 0.5 && in.normal.y < 0.45) {
        discard;
    }
    let col = shade_voxel(in);
    if (col.a < 0.90) {
        discard;
    }
    return vec4<f32>(col.rgb, 1.0);
}

// Pass 1B: Translucent (water, stained glass, ice, portals) with alpha blend & depth_write = false.
@fragment
fn fs_translucent(in: VertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    if (u_cam.flags.z > 0.5 && in.normal.y < 0.45) {
        discard;
    }
    let col = shade_voxel(in);
    if (col.a >= 0.90 || col.a < 0.05) {
        discard;
    }
    return col;
}
