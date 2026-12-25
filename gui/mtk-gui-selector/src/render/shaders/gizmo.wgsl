// Unlit 3D line & translucent fill shader for selection box, face handles, and ground grid.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    flags: vec4<f32>,
    preview_flags: vec4<f32>,
    sel_min: vec4<f32>,
    sel_max: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_cam: CameraUniform;

struct GizmoVertexIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct GizmoVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(v: GizmoVertexIn) -> GizmoVertexOut {
    var out: GizmoVertexOut;
    out.clip_pos = u_cam.view_proj * vec4<f32>(v.position, 1.0);
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: GizmoVertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
