// Lightweight Minecraft voxel preview shader:
// - Three canonical layers: Opaque (zero discard), Cutout (alpha >= 0.5), Translucent (exact Depth Peeling OIT)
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

// Bound only by `fs_translucent_peel` (Exact Front-to-Back Depth Peeling).
@group(2) @binding(0)
var t_opaque_depth: texture_depth_2d;
@group(2) @binding(1)
var t_prev_depth: texture_depth_2d;
@group(2) @binding(2)
var<uniform> u_peel: vec4<u32>; // x: 0 = first peel layer, 1 = subsequent peel layers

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
    @invariant @builtin(position) clip_pos: vec4<f32>,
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
    // Inset tiled fract() away from exact {0.0, 1.0} edges so float rounding never steps across
    // adjacent animation frames inside a vertical strip.
    let local = clamp(fract(raw_uv), vec2<f32>(0.0001), vec2<f32>(0.9999));
    let tiled = uv_tf.xy + local * uv_tf.zw;
    let gl_uv = mix(raw_uv, tiled, is_tiled);
    // Convert OpenGL/Blender bottom-left V to wgpu top-left V without CPU image flip.
    return vec2<f32>(gl_uv.x, 1.0 - gl_uv.y);
}

fn shade_voxel(in: VertexOut) -> vec4<f32> {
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

    // Atlas textures are single-mip Nearest; `textureSampleLevel(..., 0.0)` avoids derivative quad
    // overhead and remains safe after early depth-peel discards.
    var base_sample = textureSampleLevel(t_albedo, s_atlas, curr_uv, 0.0);
    var overlay_sample = textureSampleLevel(t_overlay, s_atlas, curr_uv, 0.0);
    if (blend_fac > 0.001) {
        let next_base = textureSampleLevel(t_albedo, s_atlas, next_uv, 0.0);
        let next_ov = textureSampleLevel(t_overlay, s_atlas, next_uv, 0.0);
        base_sample = mix(base_sample, next_base, blend_fac);
        overlay_sample = mix(overlay_sample, next_ov, blend_fac);
    }

    let alpha = overlay_sample.a + base_sample.a * (1.0 - overlay_sample.a);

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

// Pass 1A-Opaque: Fully opaque terrain & blocks (no alpha discard).
@fragment
fn fs_opaque(in: VertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    if (u_cam.flags.z > 0.5 && in.normal.y < 0.45) {
        discard;
    }
    let col = shade_voxel(in);
    return vec4<f32>(col.rgb, 1.0);
}

// Pass 1A-Cutout: Binary alpha-tested blocks (leaves, grass, flowers, clear glass, doors).
@fragment
fn fs_cutout(in: VertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    if (u_cam.flags.z > 0.5 && in.normal.y < 0.45) {
        discard;
    }
    let col = shade_voxel(in);
    if (col.a < 0.5) {
        discard;
    }
    return vec4<f32>(col.rgb, 1.0);
}

// Pass 1B-Peel: Exact Front-to-Back Depth Peeling for translucent surfaces (water, ice, stained glass, portals).
// Outputs premultiplied linear RGBA into `peel_layer` with hardware Z-buffer selecting the exact nearest layer.
@fragment
fn fs_translucent_peel(in: VertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    if (u_cam.flags.z > 0.5 && in.normal.y < 0.45) {
        discard;
    }
    let px = vec2<i32>(in.clip_pos.xy);
    let opaque_z = textureLoad(t_opaque_depth, px, 0);
    if (in.clip_pos.z >= opaque_z) {
        discard;
    }
    if (u_peel.x > 0u) {
        let prev_z = textureLoad(t_prev_depth, px, 0);
        if (in.clip_pos.z <= prev_z) {
            discard;
        }
    }
    let col = shade_voxel(in);
    if (col.a < 0.01) {
        discard;
    }
    return vec4<f32>(col.rgb * col.a, col.a);
}
