struct Uniforms {
    screen_size: vec2<f32>,
    rug_center: vec2<f32>,
    rug_rect: vec4<f32>,     // (left, top, width, height)
    fold_anchor: vec2<f32>,  // (anchor_x, anchor_y)
    fold_dir: vec2<f32>,     // unit inward pull direction (dir_x, dir_y)
    fold_info: vec4<f32>,    // (active 0/1, crease_pos, radius, carry_lift)
    opacity: f32,
    rotation: f32,           // 0 = 0 deg, 1 = 90 deg CW, 2 = 180 deg, 3 = 270 deg CW
    is_paid: f32,
    active_rug: f32,         // 0 = marble velvet, 1 = minimal corded boucle, 2 = geometric tufted wool, 3 = persian hand-knotted wool + fringes
    emb_dark: vec4<f32>,     // (r, g, b, luma_threshold)
    emb_light: vec4<f32>,    // (r, g, b, visual_angle_rad)
    carry_info: vec4<f32>,   // (sway_x, sway_y, grab_u, grab_v)
    anim_info: vec4<f32>,    // (anim_mode: 0=Classic, 1=RealisticCloth, shadow_tex_w, shadow_tex_h, 0.0)
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

@group(1) @binding(0)
var rug_tex: texture_2d<f32>;

@group(1) @binding(1)
var rug_sampler: sampler;

@group(2) @binding(0)
var unpaid_tex: texture_2d<f32>;

@group(2) @binding(1)
var unpaid_sampler: sampler;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) shade_ao: f32,
    @location(4) front_ao: f32,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) height_z: f32,
    @location(3) world_xy: vec2<f32>,
    @location(4) shade_ao: f32,
    @location(5) front_ao: f32,
};

fn project_to_clip(px: f32, py: f32, z: f32) -> vec4<f32> {
    let persp = 1.0 + z * 0.00042;
    let sx = u.rug_center.x + (px - u.rug_center.x) * persp;
    let sy = u.rug_center.y + (py - u.rug_center.y) * persp - z * 0.24;
    let ndc_x = (sx / u.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (sy / u.screen_size.y) * 2.0;
    let depth = clamp(0.92 - z * 0.0045, 0.02, 0.96);
    return vec4<f32>(ndc_x, ndc_y, depth, 1.0);
}

// Rotate point p around center c by angle rad
fn rot_around(p: vec2<f32>, c: vec2<f32>, rad: f32) -> vec2<f32> {
    if (abs(rad) < 0.0001) {
        return p;
    }
    let d = p - c;
    let sn = sin(rad);
    let cs = cos(rad);
    return c + vec2<f32>(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
}

// Signed distance to the rug rectangle: negative = inside, positive = outside
fn sd_box(p: vec2<f32>, rect: vec4<f32>) -> f32 {
    let half_size = rect.zw * 0.5;
    let center = rect.xy + half_size;
    let q = abs(p - center) - half_size;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0);
}

// =========================================================================
// PASS 1: PIXEL-PERFECT ANALYTICAL SOFT DESKTOP SHADOW (ZERO TRIANGLES!)
// =========================================================================
struct ShadowQuadOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) screen_xy: vec2<f32>,
};

@vertex
fn vs_shadow(@builtin(vertex_index) vid: u32) -> ShadowQuadOut {
    // Full-window 2-triangle quad (6 vertices)
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let c = corners[vid];
    let pos = c * u.screen_size;
    let ndc_x = c.x * 2.0 - 1.0;
    let ndc_y = 1.0 - c.y * 2.0;

    var out: ShadowQuadOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.98, 1.0);
    out.screen_xy = pos;
    return out;
}

@fragment
fn fs_shadow(in: ShadowQuadOut) -> @location(0) vec4<f32> {
    let lift = u.fold_info.w;
    let sway = u.carry_info.xy;
    let grab_uv = u.carry_info.zw;

    // Slight soft studio shadow offset to bottom-right, shifting naturally with lift
    let vis_angle = u.emb_light.w;
    let offset = vec2<f32>(4.0 + lift * 8.0, 6.0 + lift * 12.0);
    var p = rot_around(in.screen_xy - offset, u.rug_center, -vis_angle);

    // Warp shadow inversely to follow heavy-carpet trailing edge sway in 1:1 sync
    let sway_mag = length(sway);
    if (sway_mag > 0.05) {
        let uv_s = clamp((p - u.rug_rect.xy) / max(u.rug_rect.zw, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        let du = (uv_s.x - grab_uv.x) * 2.0;
        let dv = (uv_s.y - grab_uv.y) * 2.0;
        let outer = clamp((du * du + dv * dv) * 0.46, 0.0, 1.0);
        let lag_dir = sway / sway_mag;
        let along_lag = clamp(du * lag_dir.x + dv * lag_dir.y, -1.0, 1.0);
        let dir_weight = (0.72 + 0.42 * along_lag) * outer;
        p = p - sway * dir_weight;
    }

    // 1. Exact smooth SDF of the flat resting portion of the rug
    var d_flat = sd_box(p, u.rug_rect);
    let is_folded = u.fold_info.x > 0.5;
    if (is_folded) {
        let crease_pos = u.fold_info.y;
        let radius = u.fold_info.z;
        // Cut off the lifted corner cleanly along the curved crease line
        let s = dot(p - u.fold_anchor, u.fold_dir);
        let d_cut = (crease_pos - radius * 0.25) - s;
        // Smooth intersection (max) with slight rounded crease transition
        d_flat = max(d_flat, d_cut);
    }

    let blur = 12.0 + lift * 13.0;
    let wide_shadow = (1.0 - smoothstep(-2.0, blur, d_flat)) * mix(0.28, 0.22, lift);

    // Tight physical 3D carpet contact AO shadow hugging the 6-8mm thick bottom-right wool rim
    let p_contact = rot_around(in.screen_xy - vec2<f32>(2.0 + lift * 5.0, 2.5 + lift * 6.0), u.rug_center, -vis_angle);
    var d_contact = sd_box(p_contact, u.rug_rect);
    if (is_folded) {
        let crease_pos = u.fold_info.y;
        let radius = u.fold_info.z;
        let s_c = dot(p_contact - u.fold_anchor, u.fold_dir);
        d_contact = max(d_contact, (crease_pos - radius * 0.25) - s_c);
    }
    let contact_shadow = (1.0 - smoothstep(-0.5, 4.2 + lift * 6.0, d_contact)) * mix(0.56, 0.20, lift);
    let flat_shadow = max(wide_shadow, contact_shadow);

    // 2. Delicate feathered shadow under cotton fringes for Persian Classic (active_rug == 3)
    var fringe_shadow = 0.0;
    if (u.active_rug > 2.5) {
        let fringe_len = clamp(min(u.rug_rect.z, u.rug_rect.w) * 0.015, 5.5, 9.0);
        let is_port = u.rug_rect.z < u.rug_rect.w;
        let f_rect = select(
            vec4<f32>(u.rug_rect.x - fringe_len, u.rug_rect.y, u.rug_rect.z + fringe_len * 2.0, u.rug_rect.w),
            vec4<f32>(u.rug_rect.x, u.rug_rect.y - fringe_len, u.rug_rect.z, u.rug_rect.w + fringe_len * 2.0),
            is_port
        );
        var d_fr = sd_box(p, f_rect);
        if (is_folded) {
            let crease_pos = u.fold_info.y;
            let radius = u.fold_info.z;
            let s_f = dot(p - u.fold_anchor, u.fold_dir);
            d_fr = max(d_fr, (crease_pos - radius * 0.25) - s_f);
        }
        fringe_shadow = (1.0 - smoothstep(-2.0, blur * 0.60, d_fr)) * mix(0.11, 0.06, lift);
    }

    // 3. Soft elevated cast shadow from the folded-over flap (aligned with -z * 0.24 projection)
    var flap_shadow = 0.0;
    if (is_folded) {
        let crease_pos = u.fold_info.y;
        let radius = u.fold_info.z;
        let p_flap = rot_around(in.screen_xy - vec2<f32>(8.0, 11.0 - radius * 0.26), u.rug_center, -vis_angle);
        let s = dot(p_flap - u.fold_anchor, u.fold_dir);
        let dist_behind = s - crease_pos;
        if (dist_behind > -radius * 1.2) {
            let src_dist = max(dist_behind, 0.0) * 2.0 + 3.14159265 * radius;
            let src_pt = p_flap - u.fold_dir * src_dist;
            let d_src = sd_box(src_pt, u.rug_rect);
            let flap_mask = 1.0 - smoothstep(-3.0, 22.0, d_src);
            let crease_fade = smoothstep(-radius * 1.1, radius * 0.3, dist_behind);
            flap_shadow = flap_mask * crease_fade * 0.24;
        }
    }

    let a = max(max(flat_shadow, fringe_shadow), flap_shadow) * u.opacity;
    if (a < 0.002) {
        discard;
    }
    return vec4<f32>(0.0, 0.0, 0.0, a);
}

// =========================================================================
// PASS 1B: DYNAMIC DEFORMED-MESH DROP SHADOW + SEPARABLE BLUR (REALISTIC MODE)
// =========================================================================
struct MeshShadowOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) height_z: f32,
};

@vertex
fn vs_shadow_mesh(v: VertexIn) -> MeshShadowOut {
    // Top-left studio light casts shadow slightly down-right proportional to z height
    let sx = v.pos.x + 3.5 + v.pos.z * 0.28;
    let sy = v.pos.y + 5.0 + v.pos.z * 0.36;
    let ndc_x = (sx / u.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (sy / u.screen_size.y) * 2.0;

    var out: MeshShadowOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.5, 1.0);
    out.height_z = v.pos.z;
    return out;
}

@fragment
fn fs_shadow_mesh(in: MeshShadowOut) -> @location(0) f32 {
    // Rich dark contact shadow where rug touches floor (z ~ 0), soft penumbra under raised waves
    return mix(0.68, 0.34, clamp(in.height_z / 42.0, 0.0, 1.0));
}

@fragment
fn fs_shadow_fringe(in: MeshShadowOut) -> @location(0) f32 {
    return mix(0.18, 0.09, clamp(in.height_z / 34.0, 0.0, 1.0));
}

@fragment
fn fs_shadow_blur_h(in: ShadowQuadOut) -> @location(0) f32 {
    let uv = in.screen_xy / max(u.screen_size, vec2<f32>(1.0));
    let dx = 1.25 / max(u.anim_info.y, 1.0);
    // 9-tap Gaussian horizontal blur in half-res shadow buffer
    var sum = 0.0;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(-4.0 * dx, 0.0), 0.0).r * 0.045;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(-3.0 * dx, 0.0), 0.0).r * 0.075;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(-2.0 * dx, 0.0), 0.0).r * 0.115;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(-1.0 * dx, 0.0), 0.0).r * 0.165;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv, 0.0).r * 0.200;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(1.0 * dx, 0.0), 0.0).r * 0.165;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(2.0 * dx, 0.0), 0.0).r * 0.115;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(3.0 * dx, 0.0), 0.0).r * 0.075;
    sum += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(4.0 * dx, 0.0), 0.0).r * 0.045;
    return sum;
}

@fragment
fn fs_shadow_composite(in: ShadowQuadOut) -> @location(0) vec4<f32> {
    let uv = in.screen_xy / max(u.screen_size, vec2<f32>(1.0));
    let dy = 1.25 / max(u.anim_info.z, 1.0);
    // Fast 3-tap early-out over empty transparent padding outside the rug
    let c0 = textureSampleLevel(rug_tex, rug_sampler, uv, 0.0).r;
    let cm4 = textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, -4.0 * dy), 0.0).r;
    let cp4 = textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, 4.0 * dy), 0.0).r;
    if (c0 + cm4 + cp4 < 0.001) {
        discard;
    }
    // Vertical 9-tap Gaussian pass on blurred buffer -> smooth studio penumbra
    var soft = c0 * 0.200 + (cm4 + cp4) * 0.045;
    soft += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, -3.0 * dy), 0.0).r * 0.075;
    soft += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, -2.0 * dy), 0.0).r * 0.115;
    soft += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, -1.0 * dy), 0.0).r * 0.165;
    soft += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, 1.0 * dy), 0.0).r * 0.165;
    soft += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, 2.0 * dy), 0.0).r * 0.115;
    soft += textureSampleLevel(rug_tex, rug_sampler, uv + vec2<f32>(0.0, 3.0 * dy), 0.0).r * 0.075;

    // Tight crisp contact shadow right under resting edges from unblurred half-res buffer (group 2)
    let contact_d = 0.85 / max(u.anim_info.z, 1.0);
    let contact_x = 0.85 / max(u.anim_info.y, 1.0);
    let tight = (
        textureSampleLevel(unpaid_tex, unpaid_sampler, uv, 0.0).r * 0.40
        + textureSampleLevel(unpaid_tex, unpaid_sampler, uv - vec2<f32>(contact_x, contact_d), 0.0).r * 0.20
        + textureSampleLevel(unpaid_tex, unpaid_sampler, uv + vec2<f32>(contact_x, contact_d), 0.0).r * 0.20
        + textureSampleLevel(unpaid_tex, unpaid_sampler, uv + vec2<f32>(-contact_x, contact_d), 0.0).r * 0.10
        + textureSampleLevel(unpaid_tex, unpaid_sampler, uv + vec2<f32>(contact_x, -contact_d), 0.0).r * 0.10
    ) * 0.78;

    let a = max(soft * 1.05, tight) * u.opacity;
    if (a < 0.002) {
        discard;
    }
    return vec4<f32>(0.0, 0.0, 0.0, a);
}

// =========================================================================
// PASS 2: HEAVY WOVEN CARPET (PER-PIXEL SMOOTH SELF-SHADOW + BACKING)
// =========================================================================
@vertex
fn vs_cloth(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = project_to_clip(v.pos.x, v.pos.y, v.pos.z);
    out.normal = v.normal;
    out.uv = v.uv;
    out.height_z = v.pos.z;
    out.world_xy = v.pos.xy;
    out.shade_ao = v.shade_ao;
    out.front_ao = v.front_ao;
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow(max((c + 0.055) / 1.055, vec3<f32>(0.0)), vec3<f32>(2.4));
    return select(lo, hi, c > vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let cl = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = cl * 12.92;
    let hi = 1.055 * pow(cl, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(lo, hi, cl > vec3<f32>(0.0031308));
}

fn weave_hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn weave_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u_s = f * f * (3.0 - 2.0 * f);
    let a = weave_hash(i);
    let b = weave_hash(i + vec2<f32>(1.0, 0.0));
    let c = weave_hash(i + vec2<f32>(0.0, 1.0));
    let d = weave_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u_s.x), mix(c, d, u_s.x), u_s.y);
}

fn dir2_to_3d(dir2: vec2<f32>, raw_n: vec3<f32>, fd: vec2<f32>) -> vec3<f32> {
    let c_fd = dot(dir2, fd);
    let perp = dir2 - fd * c_fd;
    let fd_3d = vec3<f32>(fd.x * raw_n.z, fd.y * raw_n.z, -dot(fd, raw_n.xy));
    return vec3<f32>(perp.x, perp.y, 0.0) + fd_3d * c_fd;
}

struct TangentFrame {
    t: vec3<f32>,
    b: vec3<f32>,
};

fn safe_norm3(v: vec3<f32>, alt: vec3<f32>) -> vec3<f32> {
    let l2 = dot(v, v);
    if (l2 > 1e-8) {
        return v * inverseSqrt(l2);
    }
    return alt;
}

fn ortho_fallback(n: vec3<f32>) -> TangentFrame {
    let up = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(n.z) < 0.9);
    var frame: TangentFrame;
    frame.t = safe_norm3(cross(up, n), vec3<f32>(1.0, 0.0, 0.0));
    frame.b = safe_norm3(cross(n, frame.t), vec3<f32>(0.0, 1.0, 0.0));
    return frame;
}

fn compute_tangent_frame(raw_n: vec3<f32>, n: vec3<f32>, rot: f32, fd: vec2<f32>) -> TangentFrame {
    var t0 = vec2<f32>(1.0, 0.0);
    var b0 = vec2<f32>(0.0, 1.0);
    if (rot >= 0.5 && rot < 1.5) {
        t0 = vec2<f32>(0.0, 1.0);
        b0 = vec2<f32>(-1.0, 0.0);
    } else if (rot >= 1.5 && rot < 2.5) {
        t0 = vec2<f32>(-1.0, 0.0);
        b0 = vec2<f32>(0.0, -1.0);
    } else if (rot >= 2.5) {
        t0 = vec2<f32>(0.0, -1.0);
        b0 = vec2<f32>(1.0, 0.0);
    }
    let va = u.emb_light.w;
    if (abs(va) > 0.0001) {
        let sn = sin(va);
        let cs = cos(va);
        t0 = vec2<f32>(t0.x * cs - t0.y * sn, t0.x * sn + t0.y * cs);
        b0 = vec2<f32>(b0.x * cs - b0.y * sn, b0.x * sn + b0.y * cs);
    }
    let fb = ortho_fallback(n);
    let t_raw = dir2_to_3d(t0, raw_n, fd);
    let b_raw = dir2_to_3d(b0, raw_n, fd);
    var frame: TangentFrame;
    frame.t = safe_norm3(t_raw - n * dot(t_raw, n), fb.t);
    frame.b = safe_norm3(b_raw - n * dot(b_raw, n), fb.b);
    return frame;
}

fn compute_surface_tangent_frame(
    dp1: vec3<f32>,
    dp2: vec3<f32>,
    duv1: vec2<f32>,
    duv2: vec2<f32>,
    n: vec3<f32>,
    fallback: TangentFrame,
) -> TangentFrame {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t_raw = dp2perp * duv1.x + dp1perp * duv2.x;
    let b_raw = dp2perp * duv1.y + dp1perp * duv2.y;
    let invmax = max(dot(t_raw, t_raw), dot(b_raw, b_raw));
    if (invmax > 1e-6) {
        let s = inverseSqrt(invmax);
        var frame: TangentFrame;
        frame.t = safe_norm3(t_raw * s, fallback.t);
        frame.b = safe_norm3(b_raw * s, fallback.b);
        return frame;
    }
    return fallback;
}

fn rotate_uv(uv: vec2<f32>, rot: f32) -> vec2<f32> {
    if (rot < 0.5) {
        return uv;
    }
    if (rot < 1.5) {
        return vec2<f32>(uv.y, 1.0 - uv.x);
    }
    if (rot < 2.5) {
        return vec2<f32>(1.0 - uv.x, 1.0 - uv.y);
    }
    return vec2<f32>(1.0 - uv.y, uv.x);
}

@fragment
fn fs_cloth(in: VertexOut) -> @location(0) vec4<f32> {
    let tex_uv = rotate_uv(in.uv, u.rotation);
    let raw_srgb = textureSample(rug_tex, rug_sampler, tex_uv).rgb;
    // Sample 4 crisp micro-neighbors once for both detail sharpening and 3D sculpted relief carving
    let dp_tex = vec2<f32>(0.0022, 0.0029);
    let c_r = textureSampleLevel(rug_tex, rug_sampler, tex_uv + vec2<f32>(dp_tex.x, 0.0), 0.0).rgb;
    let c_l = textureSampleLevel(rug_tex, rug_sampler, tex_uv - vec2<f32>(dp_tex.x, 0.0), 0.0).rgb;
    let c_d = textureSampleLevel(rug_tex, rug_sampler, tex_uv + vec2<f32>(0.0, dp_tex.y), 0.0).rgb;
    let c_u = textureSampleLevel(rug_tex, rug_sampler, tex_uv - vec2<f32>(0.0, dp_tex.y), 0.0).rgb;
    let avg4_srgb = (c_r + c_l + c_d + c_u) * 0.25;
    let sharp_amt = select(0.18, select(0.32, 0.44, u.active_rug > 2.5), u.active_rug > 1.5);
    let base_srgb = clamp(raw_srgb + (raw_srgb - avg4_srgb) * sharp_amt, vec3<f32>(0.0), vec3<f32>(1.0));
    var base_lin = srgb_to_linear(base_srgb);
    if (u.active_rug > 1.5) {
        // Rich velvet wool dye depth (prevents bright floor environments from washing out darks & terracotta)
        base_lin = pow(max(base_lin, vec3<f32>(0.0)), vec3<f32>(1.08));
    }

    // Preserve 4:3 calligraphy aspect ratio even when rug is rotated 90/270 (portrait 3:4)
    let is_portrait = u.rug_rect.z < u.rug_rect.w;
    var emb_uv = in.uv;
    if (is_portrait) {
        emb_uv = vec2<f32>(in.uv.x, (in.uv.y - 0.5) * 1.333333 + 0.5);
    }
    let stitch = textureSample(unpaid_tex, unpaid_sampler, emb_uv);
    let gx = dpdx(stitch.g);
    let gy = dpdy(stitch.g);

    // Determine front/back from geometric 3D surface normal so -z*0.24 projection shear
    // never exposes a false front-facing glowing strip past the 90-degree fold crest
    let raw_n = safe_norm3(in.normal, vec3<f32>(0.0, 0.0, 1.0));
    let front_side = raw_n.z >= 0.0;
    let need_front = front_side || (u.anim_info.x > 0.5 && raw_n.z > -0.06);
    let need_back = !front_side || (u.anim_info.x > 0.5 && raw_n.z < 0.06);
    let macro_n = select(-raw_n, raw_n, front_side);
    var n = macro_n;

    // Uniform screen-space derivatives computed before any branch (zero 2x2 quad seam artifacts!)
    let p3 = vec3<f32>(in.world_xy, in.height_z);
    let dp1 = dpdx(p3);
    let dp2 = dpdy(p3);
    let dtex1 = dpdx(tex_uv);
    let dtex2 = dpdy(tex_uv);
    let duv1 = dpdx(in.uv);
    let duv2 = dpdy(in.uv);
    let tex_fw_uv = max(abs(dtex1) + abs(dtex2), vec2<f32>(1e-5));

    let fold_dir_safe = select(vec2<f32>(1.0, 0.0), normalize(u.fold_dir), dot(u.fold_dir, u.fold_dir) > 0.001);
    let analytic_tang = compute_tangent_frame(raw_n, n, u.rotation, fold_dir_safe);
    var tang = analytic_tang;
    if (u.anim_info.x > 0.5) {
        tang = compute_surface_tangent_frame(dp1, dp2, dtex1, dtex2, n, analytic_tang);
    }
    let uv_tang = compute_surface_tangent_frame(dp1, dp2, duv1, duv2, n, analytic_tang);

    // Precompute sculpted pattern height gradients from 4-tap neighbor luminance
    let lum_w = vec3<f32>(0.299, 0.587, 0.114);
    let carve_gx = clamp(dot(c_r - c_l, lum_w), -0.55, 0.55);
    let carve_gy = clamp(dot(c_d - c_u, lum_w), -0.55, 0.55);
    let carve_edge = abs(carve_gx) + abs(carve_gy);

    // Per-rug tactile textile weave, carved 3D relief & wool/velvet sheen (sweet-spot pitch, zero brick seams!)
    let long_px = max(u.rug_rect.z, u.rug_rect.w);
    let scale_pitch = clamp(long_px / 640.0, 0.78, 1.32);
    var weave_ao = 1.0;
    var sheen_strength = 0.11;
    if (need_front) {
        if (u.active_rug < 0.5) {
            // Rug 0 (Marble): Fine short-pile chenille/velvet weave with organic tuft directionality
            let cell = tex_uv * vec2<f32>(182.0, 136.0) * scale_pitch;
            let fw = max(tex_fw_uv.x * 182.0, tex_fw_uv.y * 136.0) * scale_pitch;
            let fade = 1.0 - smoothstep(0.65, 1.45, fw);
            let g1 = weave_noise(cell * 1.15) - 0.5;
            let g2 = weave_noise(cell * 1.15 + vec2<f32>(3.1, 7.7)) - 0.5;
            let ph_u = cell.x * 6.2831853 + g1 * 1.6;
            let ph_v = cell.y * 6.2831853 + g2 * 1.6;
            let su = (sin(ph_u) * 0.16 + g1 * 0.10) * fade - carve_gx * 0.42;
            let sv = (sin(ph_v) * 0.16 + g2 * 0.10) * fade - carve_gy * 0.42;
            n = normalize(n + tang.t * su + tang.b * sv);
            let dome = (0.5 + 0.5 * cos(ph_u)) * (0.5 + 0.5 * cos(ph_v));
            weave_ao = mix(1.0, 0.84 + 0.16 * dome, fade) * (1.0 - clamp(carve_edge * 0.25, 0.0, 0.14));
            sheen_strength = 0.15;
        } else if (u.active_rug < 1.5) {
            // Rug 1 (Minimal Arches): Align cleanly with the real photo's horizontal corded boucle rows (no brick cuts)
            let cell = tex_uv * vec2<f32>(196.0, 92.0);
            let fw = max(tex_fw_uv.x * 196.0, tex_fw_uv.y * 92.0);
            let fade = 1.0 - smoothstep(0.65, 1.45, fw);
            let cord_ph = cell.y * 6.2831853;
            let stitch_ph = cell.x * 6.2831853 + floor(cell.y) * 1.5708;
            let slub = weave_noise(vec2<f32>(cell.x * 0.25, floor(cell.y) * 1.3)) - 0.5;
            let su = (sin(stitch_ph) * 0.11 + slub * 0.08) * fade - carve_gx * 0.48;
            let sv = (sin(cord_ph) * 0.28) * fade - carve_gy * 0.48;
            n = normalize(n + tang.t * su + tang.b * sv);
            let cord_top = 0.5 + 0.5 * cos(cord_ph);
            weave_ao = mix(1.0, 0.78 + 0.22 * cord_top * (0.86 + 0.14 * sin(stitch_ph)), fade) * (1.0 - clamp(carve_edge * 0.28, 0.0, 0.15));
            sheen_strength = 0.09;
        } else if (u.active_rug < 2.5) {
            // Rug 2 (Modern Geometric): Organic tufted wool pile + deep 3D carved diagonal channels
            let cell = tex_uv * vec2<f32>(160.0, 120.0) * scale_pitch;
            let fw = max(tex_fw_uv.x * 160.0, tex_fw_uv.y * 120.0) * scale_pitch;
            let fade = 1.0 - smoothstep(0.65, 1.45, fw);

            let g1 = weave_noise(cell * 0.95) - 0.5;
            let g2 = weave_noise(cell * 0.95 + vec2<f32>(4.3, 2.9)) - 0.5;
            let clump = weave_noise(cell * 0.38 + vec2<f32>(1.7, 8.3)) - 0.5;
            let ph_u = cell.x * 6.2831853 + g1 * 2.4;
            let ph_v = cell.y * 6.2831853 + g2 * 2.4;
            let dome = (0.5 + 0.5 * cos(ph_u)) * (0.5 + 0.5 * cos(ph_v));

            let carve_groove = clamp(carve_edge * 0.85, 0.0, 0.40);
            let su = (sin(ph_u) * 0.22 + g1 * 0.20 + clump * 0.12) * fade - carve_gx * 0.98;
            let sv = (sin(ph_v) * 0.22 + g2 * 0.20 + clump * 0.12) * fade - carve_gy * 0.98;
            n = normalize(n + tang.t * su + tang.b * sv);

            let raw_weave_ao = (0.76 + 0.24 * dome) * (0.90 + 0.10 * clump);
            weave_ao = mix(1.0, raw_weave_ao, fade) * (1.0 - carve_groove);
            sheen_strength = 0.13;
        } else {
            // Rug 3 (Persian Classic): Fine continuous hand-knotted wool + weft ribs + 3D floral carving & directional nap
            let cell = tex_uv * vec2<f32>(188.0, 144.0) * scale_pitch;
            let fw = max(tex_fw_uv.x * 188.0, tex_fw_uv.y * 144.0) * scale_pitch;
            let fade = 1.0 - smoothstep(0.65, 1.45, fw);

            let g1 = weave_noise(cell * 1.05) - 0.5;
            let g2 = weave_noise(cell * 1.05 + vec2<f32>(3.7, 5.1)) - 0.5;
            let slub = weave_noise(vec2<f32>(cell.x * 0.18, floor(cell.y) * 1.5)) - 0.5;
            let ph_u = cell.x * 6.2831853 + g1 * 2.2;
            let ph_v = cell.y * 6.2831853 + g2 * 2.0;

            // Continuous woven weft cord + fine wool tuft domes (zero synthetic brick lines!)
            let weft_rib = 0.5 + 0.5 * cos(ph_v);
            let knot_dome = weft_rib * (0.62 + 0.38 * (0.5 + 0.5 * cos(ph_u)));

            let carve_groove = clamp(carve_edge * 0.72, 0.0, 0.28);
            let nap_bias = 0.13;
            let su = (sin(ph_u) * 0.21 + g1 * 0.18) * fade - carve_gx * 0.90 + nap_bias * (0.65 + 0.35 * fade);
            let sv = (sin(ph_v) * 0.26 + g2 * 0.18) * fade - carve_gy * 0.90;
            n = normalize(n + tang.t * su + tang.b * sv);

            let abrash = (weave_noise(vec2<f32>(tex_uv.x * 18.0, tex_uv.y * 2.5)) - 0.5) * 0.055 + slub * 0.025;
            base_lin = base_lin * (1.0 + abrash);

            let raw_weave_ao = (0.76 + 0.24 * knot_dome) * (0.91 + 0.09 * slub);
            weave_ao = mix(1.0, raw_weave_ao, fade) * (1.0 - carve_groove);

            let motif_luma = dot(base_srgb, lum_w);
            sheen_strength = mix(0.15, 0.23, smoothstep(0.35, 0.72, motif_luma));
        }
    }

    // Realistic 3D raised satin-stitch embroidery when unpaid
    var emb_cov = 0.0;
    var emb_spec = 0.0;
    var active_thread_lin = srgb_to_linear(u.emb_dark.rgb);
    if (u.is_paid < 0.5) {
        let in_bounds = step(0.0, emb_uv.y) * step(emb_uv.y, 1.0);
        emb_cov = stitch.r * in_bounds;
        let tuck_shadow = stitch.b * in_bounds;

        // Indented needle-tuck depression in carpet pile hugging every letter
        base_lin = base_lin * (1.0 - tuck_shadow * 0.50 * (1.0 - emb_cov * 0.75));

        if (emb_cov > 0.01) {
            // 5-tap local neighborhood average luminance ignores fine 2px carpet weave grooves
            // so thread switches cleanly between dark arches/blocks and light areas for max contrast
            let d = 0.008;
            let c1 = textureSampleLevel(rug_tex, rug_sampler, tex_uv + vec2<f32>(d, 0.0), 0.0).rgb;
            let c2 = textureSampleLevel(rug_tex, rug_sampler, tex_uv - vec2<f32>(d, 0.0), 0.0).rgb;
            let c3 = textureSampleLevel(rug_tex, rug_sampler, tex_uv + vec2<f32>(0.0, d), 0.0).rgb;
            let c4 = textureSampleLevel(rug_tex, rug_sampler, tex_uv - vec2<f32>(0.0, d), 0.0).rgb;
            let avg_rgb = (base_srgb + c1 + c2 + c3 + c4) * 0.2;
            let avg_luma = dot(avg_rgb, vec3<f32>(0.299, 0.587, 0.114));

            let thresh = u.emb_dark.w;
            let use_dark = smoothstep(thresh - 0.015, thresh + 0.015, avg_luma);
            active_thread_lin = mix(srgb_to_linear(u.emb_light.rgb), srgb_to_linear(u.emb_dark.rgb), use_dark);

            let s_coord = dot(emb_uv * vec2<f32>(1280.0, 960.0), normalize(vec2<f32>(0.82, 0.57)));
            let stitch_wave = sin(s_coord * 2.15 + stitch.g * 2.6);
            let thread_rib = 0.90 + 0.10 * stitch_wave;

            let thread_lin = active_thread_lin * thread_rib;
            base_lin = mix(base_lin, thread_lin, emb_cov);

            let scale_norm = clamp(u.rug_rect.z / 640.0, 0.55, 1.65);
            let emb_n = normalize(n + vec3<f32>(-gx * 3.2 * scale_norm + stitch_wave * 0.06, -gy * 3.2 * scale_norm - stitch_wave * 0.04, 0.0));
            n = normalize(mix(n, emb_n, emb_cov));

            let spec_light = normalize(vec3<f32>(-0.30, -0.42, 0.85));
            let half_v = normalize(spec_light + vec3<f32>(0.0, 0.0, 1.0));
            emb_spec = pow(max(dot(n, half_v), 0.0), 18.0) * mix(0.42, 0.18, use_dark) * emb_cov;
        }
    }

    // Metric pixel-space outer edge, subtle corner rounding, overlock whipstitching & pillowed bevel
    let edge_u = min(in.uv.x, 1.0 - in.uv.x) * u.rug_rect.z;
    let edge_v = min(in.uv.y, 1.0 - in.uv.y) * u.rug_rect.w;
    let corner_r = 3.5;
    let in_corner = (edge_u < corner_r) && (edge_v < corner_r);
    var edge_px = min(edge_u, edge_v);
    if (in_corner) {
        let d_c = length(vec2<f32>(corner_r - edge_u, corner_r - edge_v));
        edge_px = corner_r - d_c;
    }

    let perim_px = select(in.uv.x * u.rug_rect.z, in.uv.y * u.rug_rect.w, edge_u < edge_v);
    let edge_wobble = (weave_noise(vec2<f32>(perim_px * 0.09, 1.7)) - 0.5) * 0.85;
    let organic_edge_px = edge_px + edge_wobble;

    let out_u = select(1.0, -1.0, in.uv.x < 0.5);
    let out_v = select(1.0, -1.0, in.uv.y < 0.5);
    let raw_out2 = normalize(
        vec2<f32>(out_u * max(1.0 - edge_u / 8.0, 0.0), out_v * max(1.0 - edge_v / 8.0, 0.0))
        + vec2<f32>(1e-4, 0.0)
    );
    let edge_out_3d = select(
        safe_norm3(dir2_to_3d(raw_out2, raw_n, fold_dir_safe), vec3<f32>(0.0, 0.0, 1.0)),
        safe_norm3(uv_tang.t * raw_out2.x + uv_tang.b * raw_out2.y, vec3<f32>(0.0, 0.0, 1.0)),
        u.anim_info.x > 0.5
    );
    let bevel_amt = (1.0 - smoothstep(0.0, 7.5, organic_edge_px)) * 0.66;
    n = safe_norm3(n + edge_out_3d * bevel_amt, macro_n);

    let bind_mask = 1.0 - smoothstep(4.5, 7.8, organic_edge_px);
    var whipstitch = 0.86 + 0.14 * sin(perim_px * 1.496);
    if (u.active_rug > 2.5) {
        let on_short_end = (edge_u < edge_v) != (u.rug_rect.z < u.rug_rect.w);
        // Short ends: flat-woven kilim hem leading to fringes; long edges: overcast shirazi wool cord
        whipstitch = select(0.84 + 0.16 * sin(perim_px * 1.08), 0.92 + 0.08 * sin(perim_px * 1.85), on_short_end);
    }
    let thickness_lip = mix(0.64, 1.0, smoothstep(0.0, 2.6, organic_edge_px));
    let rim_bevel = thickness_lip * mix(0.86, 1.0, smoothstep(0.0, 6.0, organic_edge_px)) * mix(1.0, whipstitch, bind_mask * 0.85);

    // Overhead studio lighting from top-left + crisp raking directional relief for 3D wool knots, carvings & thickness
    let light_dir = normalize(vec3<f32>(-0.34, -0.45, 0.82));
    let raw_ndotl = dot(n, light_dir);
    let wrap = clamp(raw_ndotl * 0.5 + 0.5, 0.0, 1.0);

    let raking_dir = normalize(vec3<f32>(-0.56, -0.60, 0.57));
    let relief_delta = dot(n, raking_dir) - dot(macro_n, raking_dir);
    let relief_light = clamp(1.0 + relief_delta * 1.25, 0.42, 1.38);

    // PER-PIXEL ANALYTICAL SELF-SHADOW (Classic) OR MESH RAY SELF-SHADOW (RealisticCloth)
    var shadow_ao = 0.0;
    if (need_front) {
        if (u.anim_info.x > 0.5) {
            shadow_ao = clamp(in.shade_ao, 0.0, 0.65);
        } else if (u.fold_info.x > 0.5) {
            let crease_pos = u.fold_info.y;
            let radius = u.fold_info.z;
            let height_fade = 1.0 - smoothstep(radius * 0.45, radius * 1.05, in.height_z);

            if (height_fade > 0.001) {
                let p = rot_around(in.world_xy, u.rug_center, -u.emb_light.w);
                // Subtle directional light offset matching settled flap height (~10-14px above flat rug)
                let p_lit = p - vec2<f32>(0.35, 0.49) * 11.0;
                let dist_behind_lit = dot(p_lit - u.fold_anchor, u.fold_dir) - crease_pos;

                let src_dist = max(dist_behind_lit, 0.0) * 2.0 + 3.14159265 * radius;
                let src_pt = p_lit - u.fold_dir * src_dist;
                let d_flap = sd_box(src_pt, u.rug_rect);
                let flap_mask = 1.0 - smoothstep(-5.0, 7.0, d_flap);
                let flap_entry = smoothstep(-radius * 0.55, 4.0, dist_behind_lit);
                let flap_dark = flap_mask * flap_entry * (0.26 + 0.22 * exp(-max(dist_behind_lit, 0.0) / 110.0));

                // Tight crease contact shadow hugging the entire fold line all the way to the rug borders
                let dist_crease = dot(p - u.fold_anchor, u.fold_dir) - crease_pos;
                let edge_mask = 1.0 - smoothstep(0.0, 8.0, sd_box(p, u.rug_rect));
                let crease_side = smoothstep(-radius * 0.95, 2.0, dist_crease);
                let crease_dark = exp(-max(dist_crease, 0.0) / (radius * 0.68)) * 0.40 * edge_mask * crease_side;

                shadow_ao = clamp((flap_dark + crease_dark) * height_fade, 0.0, 0.62);
            }
        }
    }

    let front_contact_ao = 1.0 - clamp(in.front_ao, 0.0, 0.35);
    let shadow_factor = (1.0 - shadow_ao) * front_contact_ao;

    var lit_front = vec3<f32>(0.0);
    if (need_front) {
        let base_diffuse = 0.24 + 0.76 * pow(wrap, 1.28);
        // Keep raised satin embroidery bright and readable without washing out dark silk
        let diffuse = mix(base_diffuse, 0.78 + 0.22 * wrap, emb_cov * 0.55);

        // Saturated wool/velvet grazing sheen (never adds milky white haze onto dark blacks/navies/reds!)
        let view_dir = normalize(vec3<f32>(0.0, 0.08, 1.0));
        let ndotv = clamp(dot(n, view_dir), 0.0, 1.0);
        let fuzz = pow(1.0 - ndotv, 2.8) * sheen_strength * (0.35 + 0.65 * wrap);
        let fuzz_tint = base_lin * 1.32 + vec3<f32>(0.008, 0.007, 0.006);

        let spec_tint = mix(vec3<f32>(1.0), active_thread_lin, 0.35);
        lit_front = (base_lin * weave_ao * diffuse * relief_light + fuzz_tint * fuzz + spec_tint * emb_spec) * shadow_factor * rim_bevel;
    }
    var lit_back = vec3<f32>(0.0);
    if (need_back) {
        // Authentic heavy woven jute/canvas carpet underside (over-under warp & weft + 3D thread normals)
        let b_cell = tex_uv * vec2<f32>(148.0, 112.0);
        let b_fw = max(tex_fw_uv.x * 148.0, tex_fw_uv.y * 112.0);
        let b_fade = 1.0 - smoothstep(0.45, 1.15, b_fw);

        let warp_x = cos(b_cell.x * 6.2831853);
        let weft_y = cos(b_cell.y * 6.2831853);
        let over_under = sin(b_cell.x * 3.14159265) * sin(b_cell.y * 3.14159265);
        let thread_h = max(warp_x * (0.5 + 0.5 * over_under), weft_y * (0.5 - 0.5 * over_under));

        let b_su = -sin(b_cell.x * 6.2831853) * 0.22 * b_fade;
        let b_sv = -sin(b_cell.y * 6.2831853) * 0.22 * b_fade;
        let back_n = normalize(n + tang.t * b_su + tang.b * b_sv);
        let back_wrap = clamp(dot(back_n, light_dir) * 0.5 + 0.5, 0.0, 1.0);

        let slub_b = weave_noise(vec2<f32>(floor(b_cell.x) * 0.55, b_cell.y * 0.25));
        let canvas_tone = srgb_to_linear(vec3<f32>(0.76, 0.71, 0.64))
            * (0.91 + 0.09 * slub_b)
            * mix(1.0, 0.80 + 0.20 * clamp(thread_h * 0.5 + 0.5, 0.0, 1.0), b_fade);

        let pattern_bleed = base_lin * 0.82;
        // Authentic hand-knotted Persian rugs in RealisticCloth mode preserve deep reverse-weave colors (no beige washout)
        let classic_bleed = select(0.18, 0.54, u.active_rug > 2.5);
        let classic_back = mix(select(canvas_tone, canvas_tone * 0.92, u.active_rug > 2.5), pattern_bleed, classic_bleed);
        let weave_grain = mix(0.86, 1.0, clamp(thread_h * 0.5 + 0.5, 0.0, 1.0));
        let video_back = base_lin * select(0.86, 0.94, u.active_rug > 2.5) * weave_grain;
        let backing_lin = select(classic_back, video_back, u.anim_info.x > 0.5);

        let back_diffuse = (0.26 + 0.72 * pow(back_wrap, 1.38)) * select(1.0, 0.88, u.anim_info.x > 0.5);
        let valley_ao = 1.0 - clamp(in.shade_ao * 1.15 + (1.0 - abs(n.z)) * 0.22, 0.0, 0.56);
        lit_back = backing_lin * back_diffuse * valley_ao * rim_bevel;
    }
    let front_w = select(
        select(0.0, 1.0, front_side),
        smoothstep(-0.06, 0.06, raw_n.z),
        u.anim_info.x > 0.5
    );
    let lit_lin = mix(lit_back, lit_front, front_w);

    let lit_rgb = linear_to_srgb(lit_lin);
    let aa_w = clamp(fwidth(organic_edge_px), 0.75, 1.8);
    let edge_alpha = smoothstep(0.0, aa_w, organic_edge_px);
    let final_alpha = u.opacity * edge_alpha;
    return vec4<f32>(clamp(lit_rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * final_alpha, final_alpha);
}

// =========================================================================
// PASS 3: PHOTOREALISTIC SUNLIT DUST MICRO-SPECKS + WISPY POWDER PUFFS
// =========================================================================
struct DustIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) alpha: f32,
    @location(3) kind_seed: f32,
};

struct DustOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) kind_seed: f32,
};

fn dust_hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn dust_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u_s = f * f * (3.0 - 2.0 * f);
    let a = dust_hash(i);
    let b = dust_hash(i + vec2<f32>(1.0, 0.0));
    let c = dust_hash(i + vec2<f32>(0.0, 1.0));
    let d = dust_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u_s.x), mix(c, d, u_s.x), u_s.y);
}

@vertex
fn vs_dust(v: DustIn) -> DustOut {
    let ndc_x = (v.pos.x / u.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (v.pos.y / u.screen_size.y) * 2.0;

    var out: DustOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.01, 1.0);
    out.uv = v.uv;
    out.alpha = v.alpha;
    out.kind_seed = v.kind_seed;
    return out;
}

@fragment
fn fs_dust(in: DustOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.uv, in.uv);
    if (r2 > 1.0) {
        discard;
    }

    if (in.kind_seed >= 0.5) {
        let p = in.uv * 2.6 + vec2<f32>(in.kind_seed * 1.37, in.kind_seed * 0.73);
        let n = dust_noise(p) * 0.65 + dust_noise(p * 2.3 + vec2<f32>(4.1, 2.7)) * 0.35;
        let radial = pow(1.0 - r2, 1.8);
        let a = radial * smoothstep(0.28, 0.85, n) * in.alpha;
        let dust_rgb = vec3<f32>(0.82, 0.78, 0.72);
        return vec4<f32>(dust_rgb * a, a);
    } else {
        let core = exp(-r2 * 5.5) * (1.0 - r2);
        let a = core * in.alpha;
        let mote_rgb = mix(vec3<f32>(0.88, 0.85, 0.80), vec3<f32>(0.98, 0.94, 0.86), in.kind_seed * 2.0);
        return vec4<f32>(mote_rgb * a, a);
    }
}

// =========================================================================
// PASS 4: AUTHENTIC 3D SOFT COTTON FRINGES (PERSIAN CLASSIC RUG)
// =========================================================================
@fragment
fn fs_fringe(in: VertexOut) -> @location(0) vec4<f32> {
    let side = select(0.0, 1.0, in.uv.x >= 1.5);
    let u_along = clamp(in.uv.x - side * 2.0, 0.0, 1.0);
    let t = clamp(in.uv.y, 0.0, 1.0);
    let side_seed = side * 19.37;

    // Taper cleanly at the very selvedge corners (0..1.5% and 98.5..100%)
    let corner_mask = smoothstep(0.002, 0.018, u_along) * smoothstep(0.998, 0.982, u_along);

    // Organic leaning cotton locks: adjacent threads gently clump & lean together naturally
    let lock_n1 = weave_noise(vec2<f32>(u_along * 52.0 + side_seed, 3.7)) - 0.5;
    let lock_n2 = weave_noise(vec2<f32>(u_along * 124.0 + side_seed, 9.1)) - 0.5;
    let u_lean = u_along + (lock_n1 * 0.0065 + lock_n2 * 0.0025) * t;

    // Multi-octave organic uneven cut-cotton tip envelope (0.50 .. 0.94)
    let env_macro = weave_noise(vec2<f32>(u_lean * 38.0 + side_seed, 17.3));
    let env_micro = weave_noise(vec2<f32>(u_lean * 145.0 + side_seed, 41.9));
    let tuft_env = 0.54 + 0.28 * env_macro + 0.16 * env_micro;

    // Dense overlapping cotton warp fibers (shoulder-to-shoulder at root, feathery separation at tips)
    let n_fibers = 340.0;
    let s_pos = u_lean * n_fibers;
    let base_id = floor(s_pos);
    let aa_base = fwidth(s_pos);

    var cov_sum = 0.0;
    var color_acc = vec3<f32>(0.0);
    var shade_acc = 0.0;

    for (var k: i32 = -1; k <= 1; k = k + 1) {
        let sid = base_id + f32(k);
        if (sid >= -0.5 && sid <= n_fibers - 0.5) {
            let h1 = weave_hash(vec2<f32>(sid + side_seed, 11.3));
            let h2 = weave_hash(vec2<f32>(sid + side_seed, 27.9));
            let h3 = weave_hash(vec2<f32>(sid + side_seed, 43.1));
            let h4 = weave_hash(vec2<f32>(sid + side_seed, 61.7));

            // Natural hand-trimmed fiber length combining tuft envelope + per-thread variation
            let fiber_len = clamp(tuft_env * (0.84 + 0.30 * h1), 0.42, 0.99);
            let wiggle = (h2 - 0.5) * 0.34 * t + sin(t * 7.5 + h3 * 6.28318) * 0.14 * t;
            let cx = sid + 0.5 + wiggle;

            // Thick overlapping cotton bank near kilim root (0.64), tapering to delicate tips (0.32)
            let half_w = mix(0.64, 0.32, smoothstep(0.18, 0.88, t));
            let dx = s_pos - cx;
            let dist_r = abs(dx) / half_w;
            let aa = clamp(aa_base / half_w * 0.85, 0.16, 0.55);
            let rad_cov = 1.0 - smoothstep(1.0 - aa, 1.0 + aa, dist_r);
            // Soft feathery cotton tip fade (no hard pill cutoffs!)
            let tip_cov = 1.0 - smoothstep(fiber_len - 0.22, fiber_len + 0.02, t);
            let c_i = rad_cov * tip_cov;

            if (c_i > 0.005) {
                let d_norm = clamp(dx / half_w, -1.0, 1.0);
                let cyl = sqrt(max(1.0 - d_norm * d_norm, 0.0));
                let twist = sin(t * 18.0 + d_norm * 2.2 + h3 * 6.28318);
                let lock_groove = 0.88 + 0.12 * env_macro;
                let yarn_shade = (0.84 + 0.16 * cyl) * (0.93 + 0.07 * twist) * lock_groove;

                let cotton_srgb = mix(vec3<f32>(0.82, 0.78, 0.72), vec3<f32>(0.93, 0.89, 0.83), h4);
                let w = c_i * (1.0 - clamp(cov_sum, 0.0, 0.92));
                color_acc = color_acc + cotton_srgb * w;
                shade_acc = shade_acc + yarn_shade * w;
                cov_sum = cov_sum + w;
            }
        }
    }

    let alpha = clamp(cov_sum, 0.0, 1.0) * corner_mask * u.opacity;
    if (alpha < 0.01) {
        discard;
    }

    let cotton_lin = srgb_to_linear(color_acc / max(cov_sum, 0.001));
    let yarn_rel = shade_acc / max(cov_sum, 0.001);

    let raw_n = safe_norm3(in.normal, vec3<f32>(0.0, 0.0, 1.0));
    let front_side = raw_n.z >= 0.0;
    let n = select(-raw_n, raw_n, front_side);
    let light_dir = normalize(vec3<f32>(-0.30, -0.42, 0.85));
    let wrap = clamp(dot(n, light_dir) * 0.5 + 0.5, 0.0, 1.0);
    let diffuse = (0.32 + 0.68 * pow(wrap, 1.25)) * select(0.76, 1.0, front_side);

    // Kilim knot-row contact AO near t = 0 + folded-flap AO
    let root_ao = mix(0.70, 1.0, smoothstep(0.0, 0.24, t));
    let ao = (1.0 - clamp(in.shade_ao, 0.0, 0.58)) * (1.0 - clamp(in.front_ao, 0.0, 0.25)) * root_ao;
    let lit_rgb = linear_to_srgb(cotton_lin * yarn_rel * diffuse * ao);
    return vec4<f32>(clamp(lit_rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * alpha, alpha);
}
