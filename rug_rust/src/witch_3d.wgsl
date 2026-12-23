// Real-time 3D GLB witch renderer shader (supports both rigged skeletal skinning & static meshes)
// Lighting matches shader.wgsl top-left studio key light: normalize(-0.34, -0.45, 0.82)

struct WitchUniforms {
    view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
    base_color_factor: vec4<f32>, // RGBA fallback / tint
    params: vec4<f32>,            // (has_texture, has_skin, opacity, floor_y)
    shadow_offset: vec4<f32>,     // (sun_dx, sun_dz, shadow_alpha, 0.0)
    occlusion: vec4<f32>,
    joints: array<mat4x4<f32>, 128>,
};

@group(0) @binding(0)
var<uniform> u: WitchUniforms;

@group(1) @binding(0)
var base_tex: texture_2d<f32>;

@group(1) @binding(1)
var base_samp: sampler;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
};

fn apply_skin_pos(pos: vec3<f32>, j: vec4<u32>, w: vec4<f32>) -> vec3<f32> {
    if (u.params.y < 0.5) {
        return pos;
    }
    let wsum = w.x + w.y + w.z + w.w;
    if (wsum < 0.001) {
        return pos;
    }
    let nw = w / wsum;
    let p4 = vec4<f32>(pos, 1.0);
    let m = u.joints[min(j.x, 127u)] * nw.x
          + u.joints[min(j.y, 127u)] * nw.y
          + u.joints[min(j.z, 127u)] * nw.z
          + u.joints[min(j.w, 127u)] * nw.w;
    return (m * p4).xyz;
}

fn apply_skin_norm(nrm: vec3<f32>, j: vec4<u32>, w: vec4<f32>) -> vec3<f32> {
    if (u.params.y < 0.5) {
        return nrm;
    }
    let wsum = w.x + w.y + w.z + w.w;
    if (wsum < 0.001) {
        return nrm;
    }
    let nw = w / wsum;
    let m = u.joints[min(j.x, 127u)] * nw.x
          + u.joints[min(j.y, 127u)] * nw.y
          + u.joints[min(j.z, 127u)] * nw.z
          + u.joints[min(j.w, 127u)] * nw.w;
    return (m * vec4<f32>(nrm, 0.0)).xyz;
}

@vertex
fn vs_witch_3d(v: VertexIn) -> VertexOut {
    let sp = apply_skin_pos(v.pos, v.joints, v.weights);
    let sn = apply_skin_norm(v.normal, v.joints, v.weights);
    let world_pos = u.model * vec4<f32>(sp, 1.0);
    let world_n = normalize((u.model * vec4<f32>(sn, 0.0)).xyz + vec3<f32>(0.0, 1e-5, 0.0));

    var out: VertexOut;
    out.clip_pos = u.view_proj * world_pos;
    out.world_normal = world_n;
    out.uv = v.uv;
    out.world = world_pos.xyz;
    return out;
}

@fragment
fn fs_witch_3d(in: VertexOut) -> @location(0) vec4<f32> {
    var col = u.base_color_factor.rgb;
    var alpha = u.base_color_factor.a;
    if (u.params.x > 0.5) {
        let tex = textureSampleBias(base_tex, base_samp, in.uv, -0.95);
        col = col * tex.rgb;
        alpha = alpha * tex.a;
    }
    alpha = alpha * u.params.z;
    // The lifted cloth occludes the low part of the shaft and the straw.
    let depth = in.world.x * u.occlusion.z - u.occlusion.x;
    let low = in.world.y < max(0.13, u.occlusion.y + 0.09) + depth * 0.32;
    if (u.occlusion.w > 0.5 && depth > 0.0 && low) { discard; }
    if (alpha < 0.02) {
        discard;
    }

    let n = normalize(in.world_normal);
    // Studio key light from top-left-front (aligned with the rug shader!)
    let key_dir = normalize(vec3<f32>(-0.34, 0.62, 0.71));
    let ndotl = max(dot(n, key_dir), 0.0);
    let wrap = clamp(dot(n, key_dir) * 0.5 + 0.5, 0.0, 1.0);

    // Subtle warm bounce from the rug floor + soft rim light separating the tarha silhouette
    let fill_dir = normalize(vec3<f32>(0.45, -0.30, 0.55));
    let fill = max(dot(n, fill_dir), 0.0) * 0.24;
    let view_dir = vec3<f32>(0.0, 0.14, 0.99);
    let rim = pow(1.0 - clamp(dot(n, view_dir), 0.0, 1.0), 3.0) * 0.18;

    let lighting = 0.24 + 0.54 * wrap + 0.26 * ndotl + fill;
    let bounce = vec3<f32>(0.98, 0.92, 0.82) * rim;
    let lit = mix(col * lighting + bounce, col * (0.37 + 0.60 * lighting) + bounce * 0.16, u.params.x);
    let cl = clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(cl * alpha, alpha);
}

// Projected planar ground shadow cast onto the desktop floor plane matching sun direction
struct ShadowVertex {
    @builtin(position) pos: vec4<f32>,
    @location(0) height: f32,
};

@vertex
fn vs_shadow_3d(v: VertexIn) -> ShadowVertex {
    let sp = apply_skin_pos(v.pos, v.joints, v.weights);
    var wp = (u.model * vec4<f32>(sp, 1.0)).xyz;
    let floor_y = u.params.w;
    let h = max(wp.y - floor_y, 0.0);
    wp.x = wp.x + h * u.shadow_offset.x;
    wp.z = wp.z + h * u.shadow_offset.y;
    wp.y = floor_y - 0.002 - 0.085*h;
    wp.z = -1.5;
    return ShadowVertex(u.view_proj * vec4<f32>(wp, 1.0), h);
}

@fragment
fn fs_shadow_3d(in: ShadowVertex) -> @location(0) vec4<f32> {
    let falloff = 0.65 * exp(-2.5 * in.height) + 0.85 * exp(-11.0 * in.height) + 0.18;
    let a = u.shadow_offset.z * u.params.z * falloff;
    return vec4<f32>(0.0, 0.0, 0.0, a);
}
