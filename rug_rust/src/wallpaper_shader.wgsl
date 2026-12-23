struct FloorUniforms {
    screen_size: vec2<f32>,
    tile_px: f32,
    is_ceramic: f32,
};

@group(0) @binding(0) var<uniform> u: FloorUniforms;
@group(1) @binding(0) var floor_tex: texture_2d<f32>;
@group(1) @binding(1) var floor_sampler: sampler;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_floor(@builtin(vertex_index) vid: u32) -> VertexOut {
    var p = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
    );
    let xy = p[vid];
    var out: VertexOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    // Top-left origin UV (0..1)
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 0.5 - xy.y * 0.5);
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_floor(in: VertexOut) -> @location(0) vec4<f32> {
    let pixel_xy = in.uv * u.screen_size;
    let tiled_uv = pixel_xy / u.tile_px;

    let base_srgb = textureSample(floor_tex, floor_sampler, tiled_uv).rgb;
    var base_lin = srgb_to_linear(base_srgb);

    // Derive crisp micro-bevel normals from texture luminance (grout lines / parquet seams)
    let tex_step = 1.5 / 768.0;
    let h_r = luma(textureSample(floor_tex, floor_sampler, tiled_uv + vec2<f32>(tex_step, 0.0)).rgb);
    let h_l = luma(textureSample(floor_tex, floor_sampler, tiled_uv - vec2<f32>(tex_step, 0.0)).rgb);
    let h_d = luma(textureSample(floor_tex, floor_sampler, tiled_uv + vec2<f32>(0.0, tex_step)).rgb);
    let h_u = luma(textureSample(floor_tex, floor_sampler, tiled_uv - vec2<f32>(0.0, tex_step)).rgb);

    let relief_strength = select(1.45, 1.65, u.is_ceramic > 0.5);
    let nx = (h_l - h_r) * relief_strength;
    let ny = (h_u - h_d) * relief_strength;
    let n = normalize(vec3<f32>(nx, ny, 1.0));

    // Match the rug's studio overhead light direction (-0.30, -0.42, 0.85)
    let light_dir = normalize(vec3<f32>(-0.30, -0.42, 0.85));
    let raw_ndotl = dot(n, light_dir);
    let wrap = clamp(raw_ndotl * 0.5 + 0.5, 0.0, 1.0);
    let diffuse = 0.42 + 0.58 * pow(wrap, 1.18);

    // Subtle specular reflection across polished wood varnish / glazed ceramic
    let view_dir = normalize(vec3<f32>(
        (0.5 - in.uv.x) * 0.25,
        (0.5 - in.uv.y) * 0.25,
        1.0
    ));
    let half_v = normalize(light_dir + view_dir);
    let spec_power = select(26.0, 48.0, u.is_ceramic > 0.5);
    let spec_intensity = select(0.055, 0.110, u.is_ceramic > 0.5);
    let spec = pow(max(dot(n, half_v), 0.0), spec_power) * spec_intensity;

    // Bright, clean interior studio daylight pool (subtle soft depth without darkening corners)
    let room_offset = (in.uv - vec2<f32>(0.44, 0.40)) * vec2<f32>(1.10, 1.0);
    let room_dist = length(room_offset);
    let studio_pool = mix(1.04, 0.88, smoothstep(0.20, 0.98, room_dist));

    // Subtle contact micro-AO in dark seams
    let center_h = luma(base_srgb);
    let seam_ao = mix(0.90, 1.0, smoothstep(0.08, 0.35, center_h));

    var lit_lin = (base_lin * diffuse * seam_ao + vec3<f32>(1.0, 0.985, 0.96) * spec) * studio_pool;

    // Gentle soft-shoulder highlight compression + 8-bit dither to prevent gradient banding
    lit_lin = lit_lin / (lit_lin + vec3<f32>(1.15)) * 2.15;
    let dither = (hash12(pixel_xy) - 0.5) / 255.0;
    let out_srgb = clamp(linear_to_srgb(lit_lin) + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(out_srgb, 1.0);
}
