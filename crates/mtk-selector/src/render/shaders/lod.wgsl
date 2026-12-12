// Distant Horizons / Horizon-inspired textureless average-color LOD shader:
// - Compact 20-byte vertices (position, discrete 6-way face direction, packed sRGB RGBA8)
// - Zero texture fetches -> zero atlas cache misses and zero shimmer when zoomed far out
// - Identical directional Lambert shading to voxel.wgsl for seamless Near <-> LOD transitions
// - Supports instant GPU Y-Clip ceiling cuts (Nether bedrock / caves)

struct CameraUniform {
    view_proj: mat4x4<f32>,
    // x: y_clip_enabled (0 or 1), y: y_clip_max + 1.0, z: top_down_only (0 or 1), w: reserved
    flags: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_cam: CameraUniform;

struct LodVertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal_dir: u32,
    @location(2) color_rgba: u32,
};

struct LodVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) color: vec4<f32>,
};

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn dir_lambert(dir: u32) -> f32 {
    switch (dir) {
        case 2u: { return 1.00; } // +Y top
        case 3u: { return 0.55; } // -Y bottom
        case 0u, 1u: { return 0.72; } // ±X east/west
        default: { return 0.84; } // ±Z north/south
    }
}

@vertex
fn vs_main(v: LodVertexIn) -> LodVertexOut {
    var out: LodVertexOut;
    out.clip_pos = u_cam.view_proj * vec4<f32>(v.position, 1.0);
    out.world_pos = v.position;

    let rgba = unpack4x8unorm(v.color_rgba);
    let lin = vec3<f32>(
        srgb_to_linear_channel(rgba.r),
        srgb_to_linear_channel(rgba.g),
        srgb_to_linear_channel(rgba.b),
    );
    let shade = dir_lambert(v.normal_dir);
    out.color = vec4<f32>(lin * shade, rgba.a);
    return out;
}

@fragment
fn fs_opaque(in: LodVertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    return vec4<f32>(in.color.rgb, 1.0);
}

@fragment
fn fs_translucent(in: LodVertexOut) -> @location(0) vec4<f32> {
    if (u_cam.flags.x > 0.5 && in.world_pos.y > u_cam.flags.y) {
        discard;
    }
    return in.color;
}
