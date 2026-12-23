use crate::cloth::{ClothVertex, Lump};

pub const XPBD_COLS: usize = 52;
pub const XPBD_ROWS: usize = 39;
pub const XPBD_COUNT: usize = XPBD_COLS * XPBD_ROWS;

// Integrate on the same clock at 30, 60 and 120 Hz. Each tick already has
// 3-9 adaptive constraint/collision substeps.
const TICK: f32 = 1.0 / 60.0;
const MIN_SUBSTEPS_IDLE: usize = 4;
const MIN_SUBSTEPS_GRAB: usize = 3;
const MAX_SUBSTEPS: usize = 9;
const SOLVER_ITERS: usize = 5;
const MAX_HINGE_THETA: f32 = 1.30; // ~74.5 deg max per single hinge -> forces >=3-cell smooth rolls, zero 180-deg wrap/inversion!
const GRAVITY_Z: f32 = 2250.0;
const MAX_CLOTH_Z: f32 = 180.0;
const AIR_DRAG: f32 = 5.2;

#[derive(Clone, Copy)]
struct Constraint {
    a: usize,
    b: usize,
    rest_len: f32,
    compliance: f32,
}

#[derive(Clone, Copy)]
struct BendConstraint {
    p1: usize,
    p2: usize,
    p3: usize,
    p4: usize,
}

#[derive(Clone, Copy)]
struct SpatialEntry {
    idx: usize,
    next: i32,
}

#[derive(Clone, Copy, Default)]
struct BBox3 {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    min_z: f32,
    max_z: f32,
}

// Low-order bending modes for moving an unfolded rug. Towing it shouldn't
// require solving thousands of self-contact constraints per pointer event.
#[derive(Default)]
struct Carry {
    // Rest center relative to the cursor. Independent of window recentering.
    offset: [f32; 2],
    lag: [f32; 2],
    velocity: [f32; 2],
    lift: f32,
}

impl Carry {
    fn advance(&mut self, delta: [f32; 2], held: bool, dt: f32, size: f32) {
        let speed = delta[0].hypot(delta[1]) / dt;
        let wave = (speed / (size * 1.45)).min(1.0);
        let target_lift = if held { 0.44 + 0.56 * wave } else { 0.0 };
        self.lift += (target_lift - self.lift) * (1.0 - (-16.0 * dt).exp());

        // Exact damped spring response to a constant input velocity over dt.
        // Bound tension during jumps without limiting pointer travel.
        let gain = (size * 1.45 / speed.max(1.0)).min(1.0) * 0.074 / dt;
        let (s, c) = (18.0 * dt).sin_cos();
        let decay = (-15.0 * dt).exp();
        for (axis, d) in delta.into_iter().enumerate() {
            let target = d * gain;
            let x = self.lag[axis] - target;
            let v = self.velocity[axis];
            self.lag[axis] = target + decay * (x * c + (v + 15.0 * x) * s / 18.0);
            self.velocity[axis] = decay * (v * c - (549.0 * x + 15.0 * v) * s / 18.0);
        }
    }

    fn settled(&self) -> bool {
        self.lift < 0.001
            && self.lag.iter().all(|d| d.abs() < 0.04)
            && self.velocity.iter().all(|v| v.abs() < 0.6)
    }
}

pub struct XpbdCloth {
    carry: Option<Carry>,
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub z: Vec<f32>,
    prev_x: Vec<f32>,
    prev_y: Vec<f32>,
    prev_z: Vec<f32>,
    ref_x: Vec<f32>,
    ref_y: Vec<f32>,
    ref_z: Vec<f32>,
    vx: Vec<f32>,
    vy: Vec<f32>,
    vz: Vec<f32>,

    // Rest layout shape in rug-local coordinates centered at (0, 0)
    rest_local_x: Vec<f32>,
    rest_local_y: Vec<f32>,
    stretch_cons: Vec<Constraint>,
    shear_cons: Vec<Constraint>,
    min_2hop_cons: Vec<(usize, usize, f32)>,
    bend_cons: Vec<BendConstraint>,
    triangles: Vec<[usize; 3]>,
    edges: Vec<[usize; 2]>,
    lambda_stretch: Vec<f32>,
    lambda_shear: Vec<f32>,
    lambda_bend: Vec<f32>,

    pub width: f32,
    pub height: f32,
    pub center_x: f32,
    pub center_y: f32,
    pub angle: f32,

    remainder: f32,
    // Screen-space samples. Keep the offset to the picked vertex so pressing
    // between mesh nodes never snaps the material to the pointer.
    pointer: [f32; 2],
    previous_pointer: [f32; 2],
    pick_offset: [f32; 2],
    grab_start_z: f32,
    // Grab state
    pub is_grabbing: bool,
    grab_idx: usize,
    grab_start_x: f32,
    grab_start_y: f32,
    grab_target_x: f32,
    grab_target_y: f32,
    grab_smooth_x: f32,
    grab_smooth_y: f32,
    grab_prev_smooth_x: f32,
    grab_prev_smooth_y: f32,
    grab_lift_z: f32,
    grab_target_z: f32,
    grab_is_interior: bool,
    grab_started_folded: bool,
    grab_pulling_outward: bool,
    grab_moved: bool,
    grab_weights: Vec<(usize, f32)>,
    grab_in_cluster: Vec<bool>,
    grab_start_corner_dist: f32,
    pub peel_counted_this_grab: bool,
    pub lift_just_counted: bool,
    pub lift_just_completed: bool,

    // Smooth flatten / Alt-ironing
    pub is_flattening: bool,
    pub iron_strength: f32,
    clock: f32,

    // Scripted foot-lift (used by the Arabic witch broom sweep; never consumes free hand-lifts)
    pub scripted_lift_active: bool,
    scripted_idx: usize,
    scripted_weights: Vec<(usize, f32)>,
    scripted_base_x: f32,
    scripted_base_y: f32,
    scripted_inward_dx: f32,
    scripted_inward_dy: f32,
    scripted_target_x: f32,
    scripted_target_y: f32,
    scripted_target_z: f32,

    // Preallocated scratch buffers for zero-alloc spatial hashes, AABBs, AO & normals
    grid_heads: Vec<i32>,
    used_buckets: Vec<u16>,
    grid_entries: Vec<SpatialEntry>,
    tri_boxes: Vec<BBox3>,
    edge_boxes: Vec<BBox3>,
    edge_cell_x: Vec<i32>,
    edge_cell_y: Vec<i32>,
    edge_is_flat: Vec<bool>,
    floor_z_cache: Vec<f32>,
    norm_x: Vec<f32>,
    norm_y: Vec<f32>,
    norm_z: Vec<f32>,
    ao_raw: Vec<f32>,
    ao_smooth: Vec<f32>,
    contact_cloth: Vec<f32>,
    supported_below: Vec<bool>,
    z_order: Vec<(f32, usize)>,
    pub proj_bounds: [f32; 4], // [min_x, min_y, max_x, max_y] in screen coords for O(1) hit_test & dirty-band readback
}

#[inline]
fn hash_cell_coords(gx: i32, gy: i32) -> usize {
    (((gx.wrapping_mul(73856093)) ^ (gy.wrapping_mul(19349663))) & 0x0FFF) as usize
}

/// Exact closest point on triangle (A, B, C) to point P plus barycentric coordinates (u, v, w).
/// Based on Christer Ericson's Real-Time Collision Detection Voronoi-region method.
#[inline]
#[allow(clippy::too_many_arguments)]
fn closest_point_on_triangle(
    px: f32,
    py: f32,
    pz: f32,
    ax: f32,
    ay: f32,
    az: f32,
    bx: f32,
    by: f32,
    bz: f32,
    cx: f32,
    cy: f32,
    cz: f32,
) -> (f32, f32, f32, f32, f32, f32) {
    let abx = bx - ax;
    let aby = by - ay;
    let abz = bz - az;
    let acx = cx - ax;
    let acy = cy - ay;
    let acz = cz - az;
    let apx = px - ax;
    let apy = py - ay;
    let apz = pz - az;

    let d1 = abx * apx + aby * apy + abz * apz;
    let d2 = acx * apx + acy * apy + acz * apz;
    if d1 <= 0.0 && d2 <= 0.0 {
        return (ax, ay, az, 1.0, 0.0, 0.0);
    }

    let bpx = px - bx;
    let bpy = py - by;
    let bpz = pz - bz;
    let d3 = abx * bpx + aby * bpy + abz * bpz;
    let d4 = acx * bpx + acy * bpy + acz * bpz;
    if d3 >= 0.0 && d4 <= d3 {
        return (bx, by, bz, 0.0, 1.0, 0.0);
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let denom = d1 - d3;
        let v = if denom.abs() > 1e-12 { d1 / denom } else { 0.0 };
        return (
            ax + abx * v,
            ay + aby * v,
            az + abz * v,
            1.0 - v,
            v,
            0.0,
        );
    }

    let cpx = px - cx;
    let cpy = py - cy;
    let cpz = pz - cz;
    let d5 = abx * cpx + aby * cpy + abz * cpz;
    let d6 = acx * cpx + acy * cpy + acz * cpz;
    if d6 >= 0.0 && d5 <= d6 {
        return (cx, cy, cz, 0.0, 0.0, 1.0);
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let denom = d2 - d6;
        let w = if denom.abs() > 1e-12 { d2 / denom } else { 0.0 };
        return (
            ax + acx * w,
            ay + acy * w,
            az + acz * w,
            1.0 - w,
            0.0,
            w,
        );
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let denom = (d4 - d3) + (d5 - d6);
        let w = if denom.abs() > 1e-12 {
            (d4 - d3) / denom
        } else {
            0.0
        };
        return (
            bx + (cx - bx) * w,
            by + (cy - by) * w,
            bz + (cz - bz) * w,
            0.0,
            1.0 - w,
            w,
        );
    }

    let sum = va + vb + vc;
    let denom = if sum.abs() > 1e-12 { 1.0 / sum } else { 0.0 };
    let v = vb * denom;
    let w = vc * denom;
    let u = 1.0 - v - w;
    (
        ax + abx * v + acx * w,
        ay + aby * v + acy * w,
        az + abz * v + acz * w,
        u,
        v,
        w,
    )
}

/// Closest parameters (s, t) in [0, 1] between segments AB and CD.
#[inline]
#[allow(clippy::too_many_arguments)]
fn closest_params_segments(
    ax: f32,
    ay: f32,
    az: f32,
    bx: f32,
    by: f32,
    bz: f32,
    cx: f32,
    cy: f32,
    cz: f32,
    dx: f32,
    dy: f32,
    dz: f32,
) -> (f32, f32) {
    let d1x = bx - ax;
    let d1y = by - ay;
    let d1z = bz - az;
    let d2x = dx - cx;
    let d2y = dy - cy;
    let d2z = dz - cz;
    let rx = ax - cx;
    let ry = ay - cy;
    let rz = az - cz;

    let a = d1x * d1x + d1y * d1y + d1z * d1z;
    let e = d2x * d2x + d2y * d2y + d2z * d2z;
    let f = d2x * rx + d2y * ry + d2z * rz;

    if a <= 1e-8 && e <= 1e-8 {
        return (0.0, 0.0);
    }
    if a <= 1e-8 {
        return (0.0, (f / e).clamp(0.0, 1.0));
    }
    let c = d1x * rx + d1y * ry + d1z * rz;
    if e <= 1e-8 {
        return ((-c / a).clamp(0.0, 1.0), 0.0);
    }

    let b = d1x * d2x + d1y * d2y + d1z * d2z;
    let denom = a * e - b * b;
    let mut s = if denom.abs() > 1e-10 {
        ((b * f - c * e) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut t = (b * s + f) / e;
    if t < 0.0 {
        t = 0.0;
        s = (-c / a).clamp(0.0, 1.0);
    } else if t > 1.0 {
        t = 1.0;
        s = ((b - c) / a).clamp(0.0, 1.0);
    }
    (s, t)
}

#[inline]
fn point_in_tri_2d_bary(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
) -> Option<(f32, f32, f32)> {
    let v0x = bx - ax;
    let v0y = by - ay;
    let v1x = cx - ax;
    let v1y = cy - ay;
    let v2x = px - ax;
    let v2y = py - ay;
    let area2 = v0x * v1y - v0y * v1x;
    if area2.abs() < 1e-4 {
        return None;
    }
    let inv = 1.0 / area2;
    let v = (v2x * v1y - v2y * v1x) * inv;
    let w = (v0x * v2y - v0y * v2x) * inv;
    let u = 1.0 - v - w;
    if u >= -0.004 && v >= -0.004 && w >= -0.004 {
        Some((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0), w.clamp(0.0, 1.0)))
    } else {
        None
    }
}

impl XpbdCloth {
    pub fn new(left: f32, top: f32, width: f32, height: f32, angle: f32) -> Self {
        let cx = left + width * 0.5;
        let cy = top + height * 0.5;
        let max_tris = (XPBD_COLS - 1) * (XPBD_ROWS - 1) * 2;
        let max_edges = (XPBD_COLS - 1) * XPBD_ROWS + XPBD_COLS * (XPBD_ROWS - 1);

        let mut sim = Self {
            carry: None,
            x: vec![0.0; XPBD_COUNT],
            y: vec![0.0; XPBD_COUNT],
            z: vec![0.0; XPBD_COUNT],
            prev_x: vec![0.0; XPBD_COUNT],
            prev_y: vec![0.0; XPBD_COUNT],
            prev_z: vec![0.0; XPBD_COUNT],
            ref_x: vec![0.0; XPBD_COUNT],
            ref_y: vec![0.0; XPBD_COUNT],
            ref_z: vec![0.0; XPBD_COUNT],
            vx: vec![0.0; XPBD_COUNT],
            vy: vec![0.0; XPBD_COUNT],
            vz: vec![0.0; XPBD_COUNT],
            rest_local_x: vec![0.0; XPBD_COUNT],
            rest_local_y: vec![0.0; XPBD_COUNT],
            stretch_cons: Vec::with_capacity(max_edges),
            shear_cons: Vec::with_capacity(max_tris),
            min_2hop_cons: Vec::with_capacity(XPBD_COUNT * 4),
            bend_cons: Vec::with_capacity(max_edges + (XPBD_COLS - 1) * (XPBD_ROWS - 1)),
            triangles: Vec::with_capacity(max_tris),
            edges: Vec::with_capacity(max_edges),
            lambda_stretch: Vec::new(),
            lambda_shear: Vec::new(),
            lambda_bend: Vec::new(),
            width,
            height,
            center_x: cx,
            center_y: cy,
            angle,
            is_grabbing: false,
            remainder: 0.0,
            pointer: [0.0; 2],
            previous_pointer: [0.0; 2],
            pick_offset: [0.0; 2],
            grab_start_z: 0.0,
            grab_idx: 0,
            grab_start_x: cx,
            grab_start_y: cy,
            grab_target_x: cx,
            grab_target_y: cy,
            grab_smooth_x: cx,
            grab_smooth_y: cy,
            grab_prev_smooth_x: cx,
            grab_prev_smooth_y: cy,
            grab_lift_z: 0.0,
            grab_target_z: 0.0,
            grab_is_interior: false,
            grab_started_folded: false,
            grab_pulling_outward: false,
            grab_moved: false,
            grab_weights: Vec::with_capacity(128),
            grab_in_cluster: vec![false; XPBD_COUNT],
            grab_start_corner_dist: 0.0,
            peel_counted_this_grab: false,
            lift_just_counted: false,
            lift_just_completed: false,
            is_flattening: false,
            iron_strength: 0.0,
            clock: 0.0,
            scripted_lift_active: false,
            scripted_idx: 0,
            scripted_weights: Vec::with_capacity(96),
            scripted_base_x: cx,
            scripted_base_y: cy,
            scripted_inward_dx: 1.0,
            scripted_inward_dy: 0.0,
            scripted_target_x: cx,
            scripted_target_y: cy,
            scripted_target_z: 0.0,
            grid_heads: vec![-1; 4096],
            used_buckets: Vec::with_capacity(2048),
            grid_entries: Vec::with_capacity(max_tris * 2),
            tri_boxes: vec![BBox3::default(); max_tris],
            edge_boxes: vec![BBox3::default(); max_edges],
            edge_cell_x: vec![0; max_edges],
            edge_cell_y: vec![0; max_edges],
            edge_is_flat: vec![false; max_edges],
            floor_z_cache: vec![0.0; XPBD_COUNT],
            norm_x: vec![0.0; XPBD_COUNT],
            norm_y: vec![0.0; XPBD_COUNT],
            norm_z: vec![1.0; XPBD_COUNT],
            ao_raw: vec![0.0; XPBD_COUNT],
            ao_smooth: vec![0.0; XPBD_COUNT],
            contact_cloth: vec![0.0; XPBD_COUNT],
            supported_below: vec![false; XPBD_COUNT],
            z_order: (0..XPBD_COUNT).map(|i| (0.0, i)).collect(),
            proj_bounds: [0.0, 0.0, cx * 2.0, cy * 2.0],
        };
        sim.rebuild_rest_geometry(width, height);
        sim.reset_flat(cx, cy, angle, &[]);
        sim
    }

    #[inline]
    fn idx(c: usize, r: usize) -> usize {
        r * XPBD_COLS + c
    }

    #[inline]
    fn cell_spacing(&self) -> f32 {
        (self.width / (XPBD_COLS - 1) as f32)
            .min(self.height / (XPBD_ROWS - 1) as f32)
            .max(4.0)
    }

    #[inline]
    fn carpet_thickness(&self) -> f32 {
        let scale_ratio = (self.width.max(self.height) / 540.0).clamp(0.55, 2.0);
        let spacing = self.cell_spacing();
        (8.6 * scale_ratio.sqrt()).max(6.0).min(spacing * 0.86)
    }

    #[inline]
    fn project_screen_xy(px: f32, py: f32, pz: f32, cx: f32, cy: f32) -> (f32, f32) {
        let persp = 1.0 + pz * 0.00042;
        (cx + (px - cx) * persp, cy + (py - cy) * persp - pz * 0.24)
    }

    #[inline]
    fn unproject_screen_xy(sx: f32, sy: f32, pz: f32, cx: f32, cy: f32) -> (f32, f32) {
        let persp = 1.0 + pz * 0.00042;
        let inv_p = 1.0 / persp;
        (cx + (sx - cx) * inv_p, cy + (sy + pz * 0.24 - cy) * inv_p)
    }

    pub fn rebuild_rest_geometry(&mut self, width: f32, height: f32) {
        self.width = width.max(40.0);
        self.height = height.max(40.0);
        for r in 0..XPBD_ROWS {
            let v = r as f32 / (XPBD_ROWS - 1) as f32 - 0.5;
            for c in 0..XPBD_COLS {
                let u = c as f32 / (XPBD_COLS - 1) as f32 - 0.5;
                let i = Self::idx(c, r);
                self.rest_local_x[i] = u * self.width;
                self.rest_local_y[i] = v * self.height;
            }
        }

        self.stretch_cons.clear();
        self.shear_cons.clear();
        self.min_2hop_cons.clear();
        self.bend_cons.clear();
        self.triangles.clear();
        self.edges.clear();

        let lx = &self.rest_local_x;
        let ly = &self.rest_local_y;

        let push_dist = |list: &mut Vec<Constraint>, a: usize, b: usize, comp: f32| {
            let dx = lx[b] - lx[a];
            let dy = ly[b] - ly[a];
            list.push(Constraint {
                a,
                b,
                rest_len: dx.hypot(dy),
                compliance: comp,
            });
        };

        // 1. Structural stretch in Red-Black parity batches (eliminates Gauss-Seidel directional bias)
        for parity in 0..2 {
            for r in 0..XPBD_ROWS {
                for c in (parity..(XPBD_COLS - 1)).step_by(2) {
                    let a = Self::idx(c, r);
                    let b = Self::idx(c + 1, r);
                    push_dist(&mut self.stretch_cons, a, b, 0.0);
                    self.edges.push([a, b]);
                }
            }
        }
        for parity in 0..2 {
            for r in (parity..(XPBD_ROWS - 1)).step_by(2) {
                for c in 0..XPBD_COLS {
                    let a = Self::idx(c, r);
                    let b = Self::idx(c, r + 1);
                    push_dist(&mut self.stretch_cons, a, b, 0.0);
                    self.edges.push([a, b]);
                }
            }
        }

        // 2. Woven shear diagonals (tight diagonal resistance keeps quad weave crisp)
        for parity in 0..2 {
            for r in 0..(XPBD_ROWS - 1) {
                for c in 0..(XPBD_COLS - 1) {
                    if ((r + c) & 1) != parity {
                        continue;
                    }
                    let tl = Self::idx(c, r);
                    let tr = Self::idx(c + 1, r);
                    let bl = Self::idx(c, r + 1);
                    let br = Self::idx(c + 1, r + 1);
                    push_dist(&mut self.shear_cons, tl, br, 3.2e-7);
                    push_dist(&mut self.shear_cons, tr, bl, 3.2e-7);
                }
            }
        }

        // 2b. One-sided 2-hop anti-accordion / anti-pinch barrier (zero force when >= 0.56 * rest_2hop; blocks 1-cell kinks & S-tucks!)
        for r in 0..XPBD_ROWS {
            for c in 0..XPBD_COLS {
                let i = Self::idx(c, r);
                if c + 2 < XPBD_COLS {
                    let b = Self::idx(c + 2, r);
                    let d = (lx[b] - lx[i]).hypot(ly[b] - ly[i]) * 0.56;
                    self.min_2hop_cons.push((i, b, d));
                }
                if r + 2 < XPBD_ROWS {
                    let b = Self::idx(c, r + 2);
                    let d = (lx[b] - lx[i]).hypot(ly[b] - ly[i]) * 0.56;
                    self.min_2hop_cons.push((i, b, d));
                }
                if c + 2 < XPBD_COLS && r + 2 < XPBD_ROWS {
                    let b = Self::idx(c + 2, r + 2);
                    let d = (lx[b] - lx[i]).hypot(ly[b] - ly[i]) * 0.54;
                    self.min_2hop_cons.push((i, b, d));
                }
                if c >= 2 && r + 2 < XPBD_ROWS {
                    let b = Self::idx(c - 2, r + 2);
                    let d = (lx[b] - lx[i]).hypot(ly[b] - ly[i]) * 0.54;
                    self.min_2hop_cons.push((i, b, d));
                }
            }
        }

        // 3. Alternating triangulation matching rendered mesh 1:1, diagonal edges & exact dihedral bending constraints
        let add_bend = |list: &mut Vec<BendConstraint>, mut p1: usize, mut p2: usize, p3: usize, p4: usize| {
            let e_x = lx[p2] - lx[p1];
            let e_y = ly[p2] - ly[p1];
            let u1_z = e_x * (ly[p3] - ly[p1]) - e_y * (lx[p3] - lx[p1]);
            if u1_z < 0.0 {
                std::mem::swap(&mut p1, &mut p2);
            }
            list.push(BendConstraint { p1, p2, p3, p4 });
        };

        for r in 0..(XPBD_ROWS - 1) {
            for c in 0..(XPBD_COLS - 1) {
                let tl = Self::idx(c, r);
                let tr = Self::idx(c + 1, r);
                let bl = Self::idx(c, r + 1);
                let br = Self::idx(c + 1, r + 1);
                if (r + c) & 1 == 0 {
                    self.triangles.push([tl, tr, br]);
                    self.triangles.push([tl, br, bl]);
                    self.edges.push([tl, br]);
                    add_bend(&mut self.bend_cons, tl, br, bl, tr);
                } else {
                    self.triangles.push([tl, tr, bl]);
                    self.triangles.push([tr, br, bl]);
                    self.edges.push([tr, bl]);
                    add_bend(&mut self.bend_cons, tr, bl, tl, br);
                }
            }
        }

        // Horizontal interior edges shared by upper quad (c, r-1) and lower quad (c, r)
        for r in 1..(XPBD_ROWS - 1) {
            for c in 0..(XPBD_COLS - 1) {
                let left = Self::idx(c, r);
                let right = Self::idx(c + 1, r);
                let p3_up = if ((r - 1 + c) & 1) == 0 {
                    Self::idx(c + 1, r - 1)
                } else {
                    Self::idx(c, r - 1)
                };
                let p4_dn = if ((r + c) & 1) == 0 {
                    Self::idx(c, r + 1)
                } else {
                    Self::idx(c + 1, r + 1)
                };
                add_bend(&mut self.bend_cons, right, left, p3_up, p4_dn);
            }
        }

        // Vertical interior edges shared by left quad (c-1, r) and right quad (c, r)
        for r in 0..(XPBD_ROWS - 1) {
            for c in 1..(XPBD_COLS - 1) {
                let top = Self::idx(c, r);
                let bot = Self::idx(c, r + 1);
                let p3_lt = if ((r + c - 1) & 1) == 0 {
                    Self::idx(c - 1, r)
                } else {
                    Self::idx(c - 1, r + 1)
                };
                let p4_rt = if ((r + c) & 1) == 0 {
                    Self::idx(c + 1, r + 1)
                } else {
                    Self::idx(c + 1, r)
                };
                add_bend(&mut self.bend_cons, top, bot, p3_lt, p4_rt);
            }
        }

        self.lambda_stretch.resize(self.stretch_cons.len(), 0.0);
        self.lambda_shear.resize(self.shear_cons.len(), 0.0);
        self.lambda_bend.resize(self.bend_cons.len(), 0.0);
        self.tri_boxes.resize(self.triangles.len(), BBox3::default());
        self.edge_boxes.resize(self.edges.len(), BBox3::default());
        self.edge_cell_x.resize(self.edges.len(), 0);
        self.edge_cell_y.resize(self.edges.len(), 0);
        self.edge_is_flat.resize(self.edges.len(), false);
    }

    pub fn reset_flat(&mut self, center_x: f32, center_y: f32, angle: f32, lumps: &[Lump]) {
        self.center_x = center_x;
        self.center_y = center_y;
        self.angle = angle;
        self.carry = None;
        self.remainder = 0.0;
        self.is_grabbing = false;
        self.is_flattening = false;
        self.grab_in_cluster.fill(false);
        let (s, c) = angle.sin_cos();
        for i in 0..XPBD_COUNT {
            let lx = self.rest_local_x[i];
            let ly = self.rest_local_y[i];
            let px = center_x + lx * c - ly * s;
            let py = center_y + lx * s + ly * c;
            let pz = Self::eval_floor_z(px, py, lumps);
            self.x[i] = px;
            self.y[i] = py;
            self.z[i] = pz;
            self.floor_z_cache[i] = pz;
            self.prev_x[i] = px;
            self.prev_y[i] = py;
            self.prev_z[i] = pz;
            self.ref_x[i] = px;
            self.ref_y[i] = py;
            self.ref_z[i] = pz;
            self.vx[i] = 0.0;
            self.vy[i] = 0.0;
            self.vz[i] = 0.0;
            self.norm_x[i] = 0.0;
            self.norm_y[i] = 0.0;
            self.norm_z[i] = 1.0;
        }
        self.proj_bounds = [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY];
    }

    pub fn update_scale_and_angle(&mut self, width: f32, height: f32, angle: f32, iron: bool) {
        let old_w = self.width.max(1.0);
        let old_h = self.height.max(1.0);
        let sx = width / old_w;
        let sy = height / old_h;
        let sz = (sx * sy).sqrt().clamp(0.5, 2.0);
        let d_ang = angle - self.angle;
        let (cx, cy) = self.current_centroid();

        if (sx - 1.0).abs() > 1e-4 || (sy - 1.0).abs() > 1e-4 || d_ang.abs() > 1e-5 {
            self.carry = None;
            let (s_old, c_old) = self.angle.sin_cos();
            let (s_new, c_new) = angle.sin_cos();
            for i in 0..XPBD_COUNT {
                let dx = self.x[i] - cx;
                let dy = self.y[i] - cy;
                let lx = (dx * c_old + dy * s_old) * sx;
                let ly = (-dx * s_old + dy * c_old) * sy;
                self.x[i] = cx + lx * c_new - ly * s_new;
                self.y[i] = cy + lx * s_new + ly * c_new;
                if (sz - 1.0).abs() > 1e-4 {
                    self.z[i] = (self.z[i] * sz).min(MAX_CLOTH_Z);
                }
                self.prev_x[i] = self.x[i];
                self.prev_y[i] = self.y[i];
                self.prev_z[i] = self.z[i];
            }
            if (width - self.width).abs() > 0.25 || (height - self.height).abs() > 0.25 {
                self.rebuild_rest_geometry(width, height);
            }
            self.angle = angle;
            self.center_x = cx;
            self.center_y = cy;
        }
        if iron {
            self.iron_strength = 1.0;
        }
    }

    pub fn shift_all(&mut self, dx: f32, dy: f32) {
        for i in 0..XPBD_COUNT {
            self.x[i] -= dx;
            self.y[i] -= dy;
            self.prev_x[i] -= dx;
            self.prev_y[i] -= dy;
            self.ref_x[i] -= dx;
            self.ref_y[i] -= dy;
        }
        self.center_x -= dx;
        self.center_y -= dy;
        for point in [&mut self.pointer, &mut self.previous_pointer] {
            point[0] -= dx;
            point[1] -= dy;
        }
        self.grab_start_x -= dx;
        self.grab_start_y -= dy;
        self.grab_target_x -= dx;
        self.grab_target_y -= dy;
        self.grab_smooth_x -= dx;
        self.grab_smooth_y -= dy;
        self.grab_prev_smooth_x -= dx;
        self.grab_prev_smooth_y -= dy;
        self.scripted_base_x -= dx;
        self.scripted_base_y -= dy;
        self.scripted_target_x -= dx;
        self.scripted_target_y -= dy;
        self.proj_bounds[0] -= dx;
        self.proj_bounds[1] -= dy;
        self.proj_bounds[2] -= dx;
        self.proj_bounds[3] -= dy;
    }

    pub fn current_centroid(&self) -> (f32, f32) {
        let mut sx = 0.0f32;
        let mut sy = 0.0f32;
        for i in 0..XPBD_COUNT {
            sx += self.x[i];
            sy += self.y[i];
        }
        let inv = 1.0 / XPBD_COUNT as f32;
        (sx * inv, sy * inv)
    }

    pub fn bounding_box(&self) -> (f32, f32, f32, f32) {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for i in 0..XPBD_COUNT {
            min_x = min_x.min(self.x[i]);
            min_y = min_y.min(self.y[i]);
            max_x = max_x.max(self.x[i]);
            max_y = max_y.max(self.y[i]);
        }
        (min_x, min_y, max_x, max_y)
    }

    pub fn is_idle(&self) -> bool {
        if self.is_grabbing
            || self.carry.is_some()
            || self.scripted_lift_active
            || self.is_flattening
            || self.iron_strength > 0.01
        {
            return false;
        }
        let mut max_v2 = 0.0f32;
        for i in 0..XPBD_COUNT {
            let v2 = self.vx[i] * self.vx[i] + self.vy[i] * self.vy[i] + self.vz[i] * self.vz[i];
            if v2 > max_v2 {
                max_v2 = v2;
            }
        }
        max_v2 < 3.0
    }

    pub fn nudge_for_lumps(&mut self, lumps: &[Lump]) {
        for i in 0..XPBD_COUNT {
            let fz = Self::eval_floor_z(self.x[i], self.y[i], lumps);
            if self.z[i] < fz {
                self.z[i] = fz;
                self.prev_z[i] = fz;
                self.vz[i] = self.vz[i].max(8.0);
            } else if fz + 0.1 < self.floor_z_cache[i] && self.z[i] <= self.floor_z_cache[i] + 0.5 {
                // Wake resting fabric when an icon is moved out from below it.
                self.vz[i] = self.vz[i].min(-8.0);
            }
            self.floor_z_cache[i] = fz;
        }
    }

    pub fn max_fold_ratio(&self) -> f32 {
        let (cx, cy) = self.current_centroid();
        let (s, c) = self.angle.sin_cos();
        let diag = self.width.hypot(self.height).max(1.0);
        let mut max_d = 0.0f32;
        let corners = [
            Self::idx(0, 0),
            Self::idx(XPBD_COLS - 1, 0),
            Self::idx(0, XPBD_ROWS - 1),
            Self::idx(XPBD_COLS - 1, XPBD_ROWS - 1),
        ];
        for i in corners {
            let tx = cx + self.rest_local_x[i] * c - self.rest_local_y[i] * s;
            let ty = cy + self.rest_local_x[i] * s + self.rest_local_y[i] * c;
            let d = (self.x[i] - tx).hypot(self.y[i] - ty);
            max_d = max_d.max(d);
        }
        (max_d / diag).clamp(0.0, 1.5)
    }

    pub fn hit_test(&self, px: f32, py: f32) -> bool {
        if px < self.proj_bounds[0] - 4.0
            || px > self.proj_bounds[2] + 4.0
            || py < self.proj_bounds[1] - 4.0
            || py > self.proj_bounds[3] + 4.0
        {
            return false;
        }
        let (cx, cy) = self.current_centroid();
        for &[ia, ib, ic] in &self.triangles {
            let (ax, ay) = Self::project_screen_xy(self.x[ia], self.y[ia], self.z[ia], cx, cy);
            let (bx, by) = Self::project_screen_xy(self.x[ib], self.y[ib], self.z[ib], cx, cy);
            let (dx, dy) = Self::project_screen_xy(self.x[ic], self.y[ic], self.z[ic], cx, cy);
            let min_x = ax.min(bx).min(dx) - 1.0;
            let max_x = ax.max(bx).max(dx) + 1.0;
            let min_y = ay.min(by).min(dy) - 1.0;
            let max_y = ay.max(by).max(dy) + 1.0;
            if px < min_x || px > max_x || py < min_y || py > max_y {
                continue;
            }
            if point_in_tri_2d_bary(px, py, ax, ay, bx, by, dx, dy).is_some() {
                return true;
            }
        }
        false
    }

    /// Picks the topmost visible cloth layer under the cursor via projected triangle ray-picking.
    /// Does NOT lift Z until actual inward drag movement occurs (prevents corner dents on click!).
    pub fn start_grab(&mut self, px: f32, py: f32, trial_locked: bool) -> bool {
        self.is_flattening = false;
        self.iron_strength = 0.0;
        let (cx, cy) = self.current_centroid();

        let mut best_idx = None;
        let mut best_hit_z = f32::NEG_INFINITY;

        for &[ia, ib, ic] in &self.triangles {
            let (ax, ay) = Self::project_screen_xy(self.x[ia], self.y[ia], self.z[ia], cx, cy);
            let (bx, by) = Self::project_screen_xy(self.x[ib], self.y[ib], self.z[ib], cx, cy);
            let (dx, dy) = Self::project_screen_xy(self.x[ic], self.y[ic], self.z[ic], cx, cy);
            let min_x = ax.min(bx).min(dx) - 1.0;
            let max_x = ax.max(bx).max(dx) + 1.0;
            let min_y = ay.min(by).min(dy) - 1.0;
            let max_y = ay.max(by).max(dy) + 1.0;
            if px < min_x || px > max_x || py < min_y || py > max_y {
                continue;
            }
            if let Some((u, v, w)) = point_in_tri_2d_bary(px, py, ax, ay, bx, by, dx, dy) {
                let hit_z = u * self.z[ia] + v * self.z[ib] + w * self.z[ic];
                if hit_z > best_hit_z {
                    best_hit_z = hit_z;
                    let d_a = (ax - px).powi(2) + (ay - py).powi(2);
                    let d_b = (bx - px).powi(2) + (by - py).powi(2);
                    let d_c = (dx - px).powi(2) + (dy - py).powi(2);
                    best_idx = Some(if d_a <= d_b && d_a <= d_c {
                        ia
                    } else if d_b <= d_c {
                        ib
                    } else {
                        ic
                    });
                }
            }
        }

        // Border fallback if user clicked slightly outside the outermost silhouette edge
        if best_idx.is_none() {
            let max_pick_sq = 34.0 * 34.0;
            let mut best_score = f32::NEG_INFINITY;
            for i in 0..XPBD_COUNT {
                let (sx, sy) = Self::project_screen_xy(self.x[i], self.y[i], self.z[i], cx, cy);
                let d2 = (sx - px).powi(2) + (sy - py).powi(2);
                if d2 <= max_pick_sq {
                    let score = self.z[i] * 2.5 - d2.sqrt();
                    if score > best_score {
                        best_score = score;
                        best_idx = Some(i);
                    }
                }
            }
        }

        let Some(gc_idx) = best_idx else {
            return false;
        };

        let gc = gc_idx % XPBD_COLS;
        let gr = gc_idx / XPBD_COLS;
        let u = gc as f32 / (XPBD_COLS - 1) as f32;
        let v = gr as f32 / (XPBD_ROWS - 1) as f32;
        let edge_dist = u.min(1.0 - u).min(v.min(1.0 - v));

        // Detect whether the user clicked an already-folded / elevated flap or crease:
        // grabbing a folded flap must manipulate/unfold/S-fold that flap in 3D, NEVER rigid-slide the whole rug!
        let (ang_s, ang_c) = self.angle.sin_cos();
        let flat_wx = cx + self.rest_local_x[gc_idx] * ang_c - self.rest_local_y[gc_idx] * ang_s;
        let flat_wy = cy + self.rest_local_x[gc_idx] * ang_s + self.rest_local_y[gc_idx] * ang_c;
        let disp_from_flat = (self.x[gc_idx] - flat_wx).hypot(self.y[gc_idx] - flat_wy);
        let started_folded = self.carry.is_none() && (self.norm_z[gc_idx] < 0.65
            || self.z[gc_idx] > self.floor_z_cache[gc_idx] + self.carpet_thickness() * 0.45
            || disp_from_flat > self.cell_spacing() * 1.35);
        self.grab_started_folded = started_folded;

        let is_interior = edge_dist > 0.20 && !started_folded;
        if trial_locked && !is_interior {
            return true;
        }
        self.grab_is_interior = is_interior;
        // Preserve genuine folds, creases and stacked layers in the full solver.
        self.carry = if is_interior && self.carry.is_some() {
            // Re-grabbing during release should not mistake the moving crest for a fold.
            let mut carry = self.carry.take().unwrap();
            carry.offset[0] += self.pointer[0] - px;
            carry.offset[1] += self.pointer[1] - py;
            Some(carry)
        } else if is_interior && self.max_fold_ratio() < 0.035
            && (0..XPBD_COUNT).all(|i| {
                self.norm_z[i] > 0.75 && self.z[i] < self.floor_z_cache[i] + 5.0
            })
        {
            Some(Carry { offset: [cx - px, cy - py], ..Carry::default() })
        } else {
            None
        };

        let radius_cells = if edge_dist < 0.10 {
            3.0f32
        } else if !is_interior {
            3.8f32
        } else {
            5.2f32
        };

        self.grab_weights.clear();
        self.grab_in_cluster.fill(false);
        let r2_max = radius_cells * radius_cells;
        for r in 0..XPBD_ROWS {
            let dr = r as f32 - gr as f32;
            if dr.abs() > radius_cells {
                continue;
            }
            for c in 0..XPBD_COLS {
                let dc = c as f32 - gc as f32;
                let d2 = dc * dc + dr * dr;
                if d2 <= r2_max {
                    let w = (-d2 / (r2_max * 0.34)).exp();
                    if w > 0.03 {
                        let vi = Self::idx(c, r);
                        self.grab_weights.push((vi, w));
                        self.grab_in_cluster[vi] = true;
                    }
                }
            }
        }

        let (sx, sy) = Self::project_screen_xy(
            self.x[gc_idx], self.y[gc_idx], self.z[gc_idx], cx, cy,
        );
        self.pointer = [px, py];
        self.previous_pointer = self.pointer;
        self.pick_offset = [sx - px, sy - py];
        self.grab_start_z = self.z[gc_idx];
        self.is_grabbing = true;
        self.grab_moved = self.carry.as_ref().is_some_and(|c| !c.settled());
        self.grab_pulling_outward = false;
        self.grab_idx = gc_idx;
        self.grab_start_x = self.x[gc_idx];
        self.grab_start_y = self.y[gc_idx];
        self.grab_target_x = self.x[gc_idx];
        self.grab_target_y = self.y[gc_idx];
        self.grab_smooth_x = self.x[gc_idx];
        self.grab_smooth_y = self.y[gc_idx];
        self.grab_prev_smooth_x = self.x[gc_idx];
        self.grab_prev_smooth_y = self.y[gc_idx];
        self.grab_lift_z = self.z[gc_idx];
        self.grab_target_z = self.z[gc_idx];
        self.grab_start_corner_dist = self.max_fold_ratio();
        self.peel_counted_this_grab = false;
        false
    }

    pub fn update_grab(&mut self, px: f32, py: f32) {
        if self.is_grabbing {
            self.pointer = [px, py];
        }
    }

    fn target_grab(&mut self, px: f32, py: f32) {
        let (cx, cy) = self.current_centroid();
        let ref_z = self.z[self.grab_idx].max(self.grab_lift_z);
        let (ux, uy) = Self::unproject_screen_xy(
            px + self.pick_offset[0], py + self.pick_offset[1], ref_z, cx, cy,
        );
        self.grab_target_x = ux;
        self.grab_target_y = uy;

        let drag_dist = (self.grab_target_x - self.grab_start_x)
            .hypot(self.grab_target_y - self.grab_start_y);
        if drag_dist > 3.5 {
            self.grab_moved = true;
        }
        if !self.grab_moved {
            return;
        }

        let scale_ratio = (self.width.max(self.height) / 540.0).clamp(0.65, 2.0);
        // A moving hand rolls a larger arc than a stationary pinch. Bound
        // lift by the rug scale, independent of mouse event frequency.
        let speed = (ux - self.grab_smooth_x).hypot(uy - self.grab_smooth_y) / TICK;
        let sweep = (speed / (850.0 * scale_ratio)).min(1.0);
        let max_lift_z = (26.0 + 16.0 * sweep) * scale_ratio.sqrt();
        if self.grab_is_interior {
            self.grab_target_z = 2.5;
            self.grab_pulling_outward = false;
        } else if self.grab_started_folded {
            // Manipulating/unfolding/S-folding an already-folded flap: lift smoothly in ANY drag direction!
            let base_z = self.grab_start_z.max(self.carpet_thickness() * 1.05);
            self.grab_target_z =
                (base_z + ((drag_dist - 3.5) * 0.16).clamp(0.0, max_lift_z * 0.65)).min(max_lift_z * 1.45);
            self.grab_pulling_outward = false;
        } else {
            let dir_x = cx - self.grab_start_x;
            let dir_y = cy - self.grab_start_y;
            let dlen = dir_x.hypot(dir_y).max(1.0);
            let pull_x = self.grab_target_x - self.grab_start_x;
            let pull_y = self.grab_target_y - self.grab_start_y;
            let inward_px = (pull_x * dir_x + pull_y * dir_y) / dlen;
            if inward_px > 4.0 {
                self.grab_target_z = ((inward_px - 4.0) * (0.30 + 0.14 * sweep)).clamp(0.0, max_lift_z);
                self.grab_pulling_outward = false;
            } else if inward_px < -10.0 && self.max_fold_ratio() < 0.12 {
                // Only tug/slide the whole rug when pulling a flat resting outer edge straight outward
                self.grab_target_z = 2.5;
                self.grab_pulling_outward = true;
            } else {
                self.grab_target_z = ((drag_dist - 3.5) * 0.18).clamp(2.5, max_lift_z);
                self.grab_pulling_outward = false;
            }
        }
    }

    pub fn end_grab(&mut self, lumps: &[Lump]) {
        if !self.is_grabbing {
            return;
        }
        if self.carry.is_some() {
            if self.pointer != self.previous_pointer {
                self.step_carry(TICK, lumps);
            }
            self.is_grabbing = false;
            self.grab_weights.clear();
            self.grab_in_cluster.fill(false);
            if !self.grab_moved {
                self.carry = None;
            }
            return;
        }
        // A quick flick can start and finish between physics ticks.
        let [x, y] = self.pointer;
        if (x - self.previous_pointer[0]).hypot(y - self.previous_pointer[1]) > 3.5 {
            self.target_grab(x, y);
            self.step_tick(TICK, lumps);
            self.remainder = 0.0;
        }
        let moved = self.grab_moved;
        // Cap the impulse retained by the pin, leaving the rest of the
        // wave free to roll out under gravity and inter-layer friction.
        for &(i, weight) in &self.grab_weights {
            let speed = self.vx[i].hypot(self.vy[i]);
            let keep = 1.0 - weight * (1.0 - 420.0 / speed.max(420.0));
            self.vx[i] *= keep;
            self.vy[i] *= keep;
            self.vz[i] = self.vz[i].clamp(-360.0, 180.0);
        }
        self.is_grabbing = false;
        self.grab_moved = false;
        self.grab_weights.clear();
        self.grab_in_cluster.fill(false);
        if self.peel_counted_this_grab {
            self.lift_just_completed = true;
            self.peel_counted_this_grab = false;
        }

        // A small turned-over lip is a real fold even when the corners
        // barely moved. Only iron out tiny dents left by a nudge.
        if moved
            && !self.grab_started_folded
            && self.max_fold_ratio() < 0.04
            && self.norm_z.iter().all(|&nz| nz > 0.0)
            && (0..XPBD_COUNT).all(|i| self.z[i] - self.floor_z_cache[i] < 12.0)
        {
            self.flatten();
        }
    }

    pub fn start_scripted_lift(
        &mut self,
        edge_screen_x: f32,
        edge_screen_y: f32,
        inward_dx: f32,
        inward_dy: f32,
    ) {
        let (cx, cy) = self.current_centroid();
        let mut best_idx = 0usize;
        let mut best_d2 = f32::INFINITY;
        for r in 0..XPBD_ROWS {
            for c in 0..XPBD_COLS {
                if c != 0 && c != XPBD_COLS - 1 && r != 0 && r != XPBD_ROWS - 1 {
                    continue;
                }
                let vi = Self::idx(c, r);
                let (sx, sy) = Self::project_screen_xy(self.x[vi], self.y[vi], self.z[vi], cx, cy);
                let d2 = (sx - edge_screen_x).powi(2) + (sy - edge_screen_y).powi(2);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_idx = vi;
                }
            }
        }
        let gc = (best_idx % XPBD_COLS) as f32;
        let gr = (best_idx / XPBD_COLS) as f32;
        let radius_cells = 4.6f32;
        let r2_max = radius_cells * radius_cells;
        self.scripted_weights.clear();
        for r in 0..XPBD_ROWS {
            let dr = r as f32 - gr;
            if dr.abs() > radius_cells {
                continue;
            }
            for c in 0..XPBD_COLS {
                let dc = c as f32 - gc;
                let d2 = dc * dc + dr * dr;
                if d2 <= r2_max {
                    let w = (-d2 / (r2_max * 0.36)).exp();
                    if w > 0.04 {
                        self.scripted_weights.push((Self::idx(c, r), w));
                    }
                }
            }
        }
        let len = inward_dx.hypot(inward_dy);
        let (nx, ny) = if len > 1e-4 {
            (inward_dx / len, inward_dy / len)
        } else {
            let dx = cx - self.x[best_idx];
            let dy = cy - self.y[best_idx];
            let dl = dx.hypot(dy).max(1.0);
            (dx / dl, dy / dl)
        };
        self.is_flattening = false;
        self.scripted_idx = best_idx;
        self.scripted_base_x = self.x[best_idx];
        self.scripted_base_y = self.y[best_idx];
        self.scripted_inward_dx = nx;
        self.scripted_inward_dy = ny;
        self.scripted_target_x = self.x[best_idx];
        self.scripted_target_y = self.y[best_idx];
        self.scripted_target_z = self.z[best_idx];
        self.carry = None;
        self.scripted_lift_active = true;
    }

    pub fn update_scripted_lift(&mut self, lift_z: f32, inward_pull_px: f32) {
        if !self.scripted_lift_active {
            return;
        }
        self.scripted_target_x = self.scripted_base_x + self.scripted_inward_dx * inward_pull_px;
        self.scripted_target_y = self.scripted_base_y + self.scripted_inward_dy * inward_pull_px;
        self.scripted_target_z = lift_z.clamp(0.0, MAX_CLOTH_Z - 4.0);
    }

    pub fn release_scripted_lift(&mut self) {
        if !self.scripted_lift_active {
            return;
        }
        for &(vi, w) in &self.scripted_weights {
            self.vz[vi] -= 72.0 * w;
        }
        self.scripted_lift_active = false;
        self.scripted_weights.clear();
    }

    pub fn scripted_lift_screen_pos(&self) -> Option<(f32, f32)> {
        if !self.scripted_lift_active {
            return None;
        }
        let (cx, cy) = self.current_centroid();
        let si = self.scripted_idx.min(XPBD_COUNT - 1);
        Some(Self::project_screen_xy(self.x[si], self.y[si], self.z[si], cx, cy))
    }

    pub fn flatten(&mut self) {
        self.carry = None;
        self.scripted_lift_active = false;
        self.scripted_weights.clear();
        self.is_grabbing = false;
        self.grab_moved = false;
        self.grab_weights.clear();
        self.grab_in_cluster.fill(false);
        self.is_flattening = true;
        let (cx, cy) = self.current_centroid();
        self.center_x = cx;
        self.center_y = cy;
    }

    pub fn grab_motion_speed(&self) -> f32 {
        if !self.is_grabbing || !self.grab_moved {
            return 0.0;
        }
        let gi = self.grab_idx;
        self.vx[gi].hypot(self.vy[gi])
    }

    pub fn grab_world_pos(&self) -> (f32, f32) {
        let gi = self.grab_idx.min(XPBD_COUNT - 1);
        (self.x[gi], self.y[gi])
    }

    #[inline]
    fn eval_floor_z(x: f32, y: f32, lumps: &[Lump]) -> f32 {
        let mut h = 0.0f32;
        for l in lumps {
            let dx = x - l.x;
            let dy = y - l.y;
            let d2 = dx * dx + dy * dy;
            let r2 = l.radius * l.radius;
            if d2 < r2 * 4.5 {
                h += l.height * (-d2 / (2.0 * r2)).exp();
            }
        }
        h.min(18.0)
    }

    #[inline]
    fn settle_z(u: f32, v: f32) -> f32 {
        let edge_fade = (u * (1.0 - u) * 4.0) * (v * (1.0 - v) * 4.0);
        let wave1 = (u * std::f32::consts::PI * 2.2 + 0.6).sin()
            * (v * std::f32::consts::PI * 1.8 + 0.4).cos();
        let wave2 = (u * std::f32::consts::PI * 4.1 - v * std::f32::consts::PI * 2.7).sin();
        edge_fade * (0.95 + 0.55 * wave1 + 0.25 * wave2).max(0.0)
    }

    /// Support Z height directly under the grabbed cursor from floor + non-cluster cloth layers.
    fn support_z_under_grab(&self, gx: f32, gy: f32, cell_spacing: f32, lumps: &[Lump]) -> f32 {
        let mut sup = Self::eval_floor_z(gx, gy, lumps);
        let r2 = (cell_spacing * 2.1).powi(2);
        for i in 0..XPBD_COUNT {
            if self.grab_in_cluster[i] {
                continue;
            }
            let d2 = (self.x[i] - gx).powi(2) + (self.y[i] - gy).powi(2);
            if d2 < r2 {
                sup = sup.max(self.z[i]);
            }
        }
        sup
    }

    pub fn carrying(&self) -> bool {
        self.carry.is_some()
    }

    fn step_carry(&mut self, dt: f32, lumps: &[Lump]) {
        let [px, py] = self.pointer;
        let delta = [px - self.previous_pointer[0], py - self.previous_pointer[1]];
        self.previous_pointer = self.pointer;
        self.grab_moved |= delta[0] != 0.0 || delta[1] != 0.0;
        if !self.grab_moved {
            return;
        }
        let size = self.width.min(self.height);
        let carry = self.carry.as_mut().unwrap();
        carry.advance(delta, self.is_grabbing, dt, size);
        let [ox, oy] = carry.offset;
        let cx = px + ox;
        let cy = py + oy;
        if !self.is_grabbing && carry.settled() {
            self.reset_flat(cx, cy, self.angle, lumps);
            return;
        }

        let [lx, ly] = carry.lag;
        let tension = lx.hypot(ly);
        let weight = (tension / (size * 0.09)).min(1.0);
        let (s, c) = self.angle.sin_cos();
        // Pulling away from the center applies torque around the grip.
        let twist = ((ox * ly - oy * lx) * 4.6 / (size * size)).clamp(-0.16, 0.16);
        let (st, ct) = twist.sin_cos();
        let dir_x = lx / tension.max(0.1);
        let dir_y = ly / tension.max(0.1);
        let inv = 1.0 / size;
        // Project the apex back under the cursor even as it rises.
        let lift = size * 0.105 * carry.lift;
        let (pin_x, pin_y) = Self::unproject_screen_xy(px, py, lift, cx, cy);
        for i in 0..XPBD_COUNT {
            let rx = self.rest_local_x[i];
            let ry = self.rest_local_y[i];
            let dx = ox + rx * c - ry * s;
            let dy = oy + rx * s + ry * c;
            let d2 = (dx * dx + dy * dy) * inv * inv;
            let rim = (d2 * 1.65).min(1.0);
            let along = (dx * dir_x + dy * dir_y) * inv;
            // The leading side compresses and rolls up. The other side
            // stays taut and follows the hand with a smaller delay.
            let slack = rim * (0.58 + 0.58 * along).clamp(0.16, 1.0);
            let dome = (1.0 - 3.2 * d2).max(0.0);
            let x = px + (pin_x - px) * dome + dx * ct - dy * st - lx * slack;
            let y = py + (pin_y - py) * dome + dx * st + dy * ct - ly * slack;
            let ridge = (1.0 - 22.0 * (along - 0.36).powi(2)).max(0.0);
            let edge = (2.0 * rx / self.width).powi(4) + (2.0 * ry / self.height).powi(4);
            let height = lift * dome * dome
                + size * weight * (0.076 * ridge * ridge + 0.046 * edge * rim);
            let floor = Self::eval_floor_z(x, y, lumps);
            self.x[i] = x;
            self.y[i] = y;
            self.z[i] = floor.max(height);
            self.floor_z_cache[i] = floor;
            self.vx[i] = 0.0;
            self.vy[i] = 0.0;
            self.vz[i] = 0.0;
        }
        self.vx[self.grab_idx] = delta[0] / dt;
        self.vy[self.grab_idx] = delta[1] / dt;
    }

    // Number of completed ticks and fractional progress to the next tick.
    pub fn step(&mut self, raw_dt: f32, lumps: &[Lump]) -> (u32, f32) {
        // Bound catch-up after a pause. Interpolate input at tick boundaries
        // instead of applying the final cursor position on every catch-up tick.
        if !raw_dt.is_finite() || raw_dt <= 0.0 {
            return (0, self.remainder / TICK);
        }
        if self.carry.is_some() {
            self.step_carry(raw_dt.clamp(0.001, 0.05), lumps);
            return (1, 1.0);
        }
        let mut ticks = 0;
        // Do not double the solver workload when a frame already missed
        // the 30 Hz budget. Always sample the latest pointer on recovery.
        let elapsed = if raw_dt > 2.1 * TICK { TICK } else { raw_dt.min(2.0 * TICK) };
        self.remainder += elapsed;
        while self.remainder >= TICK {
            self.remainder -= TICK;
            if self.is_grabbing {
                let t = (1.0 - self.remainder / elapsed).clamp(0.0, 1.0);
                let [x, y] = self.previous_pointer;
                self.target_grab(
                    x + (self.pointer[0] - x) * t,
                    y + (self.pointer[1] - y) * t,
                );
            }
            self.step_tick(TICK, lumps);
            ticks += 1;
        }
        self.previous_pointer = self.pointer;
        (ticks, self.remainder / TICK)
    }

    fn step_tick(&mut self, dt: f32, lumps: &[Lump]) {
        self.clock += dt;
        let thickness = self.carpet_thickness();

        let mut frame_grab_move = 0.0f32;
        if self.is_grabbing {
            let dx_t = self.grab_target_x - self.grab_smooth_x;
            let dy_t = self.grab_target_y - self.grab_smooth_y;
            let dist_t = dx_t.hypot(dy_t);
            // Limit travel per collision pass even on a sudden cursor jump.
            let max_frame_step = self.cell_spacing() * 0.68 * MAX_SUBSTEPS as f32;
            if dist_t > max_frame_step && dist_t > 1e-4 {
                let s = max_frame_step / dist_t;
                self.grab_smooth_x += dx_t * s;
                self.grab_smooth_y += dy_t * s;
                frame_grab_move = max_frame_step;
            } else {
                self.grab_smooth_x = self.grab_target_x;
                self.grab_smooth_y = self.grab_target_y;
                frame_grab_move = dist_t;
            }

            let rate = 1.0 - (-16.0 * dt).exp();
            self.grab_lift_z += (self.grab_target_z - self.grab_lift_z) * rate;
            if self.grab_moved && !self.peel_counted_this_grab && !self.grab_is_interior {
                let fold_r = self.max_fold_ratio();
                if (fold_r - self.grab_start_corner_dist).abs() > 0.14 || fold_r > 0.18 {
                    self.peel_counted_this_grab = true;
                    self.lift_just_counted = true;
                }
            }
        }

        if self.is_flattening || self.iron_strength > 0.01 {
            let (s, c) = self.angle.sin_cos();
            let pull = if self.is_flattening {
                1.0 - (-14.0 * dt).exp()
            } else {
                (1.0 - (-9.0 * dt).exp()) * self.iron_strength
            };
            let mut max_err2 = 0.0f32;
            for i in 0..XPBD_COUNT {
                let tx = self.center_x + self.rest_local_x[i] * c - self.rest_local_y[i] * s;
                let ty = self.center_y + self.rest_local_x[i] * s + self.rest_local_y[i] * c;
                let tz = Self::eval_floor_z(tx, ty, lumps);
                let dxy = (tx - self.x[i]).hypot(ty - self.y[i]);
                let arc_lift = if self.is_flattening && (self.norm_z[i] < 0.35 || self.z[i] > tz + 1.5) {
                    (dxy * 0.12).min(thickness * 2.2) * (1.0 - pull * 0.4)
                } else {
                    0.0
                };
                self.x[i] += (tx - self.x[i]) * pull;
                self.y[i] += (ty - self.y[i]) * pull;
                self.z[i] += ((tz + arc_lift) - self.z[i]) * pull;
                self.prev_x[i] = self.x[i];
                self.prev_y[i] = self.y[i];
                self.prev_z[i] = self.z[i];
                self.vx[i] *= 0.45;
                self.vy[i] *= 0.45;
                self.vz[i] *= 0.45;
                let e2 = (tx - self.x[i]).powi(2) + (ty - self.y[i]).powi(2) + (tz - self.z[i]).powi(2);
                max_err2 = max_err2.max(e2);
            }
            if self.is_flattening && max_err2 < 0.25 {
                self.is_flattening = false;
                for i in 0..XPBD_COUNT {
                    let tx = self.center_x + self.rest_local_x[i] * c - self.rest_local_y[i] * s;
                    let ty = self.center_y + self.rest_local_x[i] * s + self.rest_local_y[i] * c;
                    let tz = Self::eval_floor_z(tx, ty, lumps);
                    self.x[i] = tx;
                    self.y[i] = ty;
                    self.z[i] = tz;
                    self.vx[i] = 0.0;
                    self.vy[i] = 0.0;
                    self.vz[i] = 0.0;
                }
            }
            self.iron_strength *= (-8.0 * dt).exp();
            if self.iron_strength < 0.01 {
                self.iron_strength = 0.0;
            }
            return;
        }

        let min_subs = if self.is_grabbing || self.scripted_lift_active {
            MIN_SUBSTEPS_GRAB
        } else {
            MIN_SUBSTEPS_IDLE
        };
        let max_subs = if self.is_grabbing && self.grab_is_interior {
            5
        } else {
            MAX_SUBSTEPS
        };
        let needed_subs = ((frame_grab_move / (thickness * 0.44).max(2.6)).ceil() as usize)
            .clamp(min_subs, max_subs);
        let sub_dt = dt / needed_subs as f32;
        let inv_dt2 = 1.0 / (sub_dt * sub_dt);
        // A heavy weave dissipates energy quickly after release. Keep a
        // consistent substep count at rest to avoid contact chatter.
        let drag = if self.is_grabbing || self.scripted_lift_active {
            AIR_DRAG
        } else {
            AIR_DRAG + 5.0
        };
        let air_decay = (-drag * sub_dt).exp();
        let cell_spacing = self.cell_spacing();
        let bend_scale = 1.0 / (cell_spacing * cell_spacing);

        let start_x = self.grab_prev_smooth_x;
        let start_y = self.grab_prev_smooth_y;
        let carry_sub_dx = (self.grab_smooth_x - start_x) / needed_subs as f32;
        let carry_sub_dy = (self.grab_smooth_y - start_y) / needed_subs as f32;
        self.grab_prev_smooth_x = self.grab_smooth_x;
        self.grab_prev_smooth_y = self.grab_smooth_y;
        let gc_f = (self.grab_idx % XPBD_COLS) as f32;
        let gr_f = (self.grab_idx / XPBD_COLS) as f32;
        let max_grid_r = ((XPBD_COLS as f32).hypot(XPBD_ROWS as f32) * 0.5).max(1.0);

        for sub in 0..needed_subs {
            // 1. Save start-of-substep reference positions (for continuous collision side tracking) & integrate
            for i in 0..XPBD_COUNT {
                self.prev_x[i] = self.x[i];
                self.prev_y[i] = self.y[i];
                self.prev_z[i] = self.z[i];
                self.ref_x[i] = self.x[i];
                self.ref_y[i] = self.y[i];
                self.ref_z[i] = self.z[i];
                self.contact_cloth[i] = 0.0;

                self.vz[i] -= GRAVITY_Z * sub_dt;
                self.vx[i] *= air_decay;
                self.vy[i] *= air_decay;
                self.vz[i] *= air_decay;

                self.x[i] += self.vx[i] * sub_dt;
                self.y[i] += self.vy[i] * sub_dt;
                self.z[i] += self.vz[i] * sub_dt;

                if self.is_grabbing && self.grab_moved && (self.grab_is_interior || self.grab_pulling_outward) {
                    let dc = (i % XPBD_COLS) as f32 - gc_f;
                    let dr = (i / XPBD_COLS) as f32 - gr_f;
                    let norm_d = (dc.hypot(dr) / max_grid_r).clamp(0.0, 1.0);
                    let base = if self.grab_is_interior { 0.99 } else { 0.90 };
                    let follow = base - 0.03 * norm_d;
                    let dx_c = carry_sub_dx * follow;
                    let dy_c = carry_sub_dy * follow;
                    self.x[i] += dx_c;
                    self.y[i] += dy_c;
                    self.prev_x[i] += dx_c;
                    self.prev_y[i] += dy_c;
                    self.ref_x[i] += dx_c;
                    self.ref_y[i] += dy_c;
                }
                self.floor_z_cache[i] = Self::eval_floor_z(self.x[i], self.y[i], lumps);
            }

            // Sweep the pin across the substeps, so collision and friction
            // see the same hand path as the rest of the fabric.
            let hand_x = start_x + (sub + 1) as f32 * carry_sub_dx;
            let hand_y = start_y + (sub + 1) as f32 * carry_sub_dy;
            // 2. Apply hand grab gently in topology space without shoving through underlying layers
            let grab_desired_z = if self.is_grabbing && self.grab_moved {
                let gi = self.grab_idx;
                let support_z = self.support_z_under_grab(
                    hand_x,
                    hand_y,
                    cell_spacing,
                    lumps,
                );
                let floor_under = Self::eval_floor_z(hand_x, hand_y, lumps);
                let desired_z = if self.grab_is_interior || self.grab_pulling_outward {
                    self.grab_lift_z.max(floor_under + 1.5)
                } else {
                    self.grab_lift_z
                        .max(support_z + thickness * 0.9)
                        .max(floor_under + thickness * 0.9)
                };
                let dx_g = hand_x - self.x[gi];
                let dy_g = hand_y - self.y[gi];
                let dz_raw = desired_z - self.z[gi];
                let dz_g = if dz_raw >= 0.0 {
                    dz_raw
                } else {
                    dz_raw * 0.20
                };
                let xy_gain = if self.grab_is_interior { 0.48 } else { 0.65 };
                let z_gain = if self.grab_is_interior { 0.45 } else { 0.65 };
                for &(idx, w) in &self.grab_weights {
                    self.x[idx] += dx_g * (w * xy_gain);
                    self.y[idx] += dy_g * (w * xy_gain);
                    self.z[idx] += dz_g * (w * z_gain);
                }
                desired_z
            } else if self.scripted_lift_active {
                let si = self.scripted_idx;
                let floor_under =
                    Self::eval_floor_z(self.scripted_target_x, self.scripted_target_y, lumps);
                let desired_z = self
                    .scripted_target_z
                    .max(floor_under + thickness * 0.65);
                let dx_s = self.scripted_target_x - self.x[si];
                let dy_s = self.scripted_target_y - self.y[si];
                let dz_s = desired_z - self.z[si];
                for &(idx, w) in &self.scripted_weights {
                    self.x[idx] += dx_s * (w * 0.58);
                    self.y[idx] += dy_s * (w * 0.58);
                    self.z[idx] += dz_s * (w * 0.64);
                }
                desired_z
            } else {
                0.0
            };

            // 3. Solve XPBD inextensible stretch, shear & exact dihedral bending constraints
            self.lambda_stretch.fill(0.0);
            self.lambda_shear.fill(0.0);
            self.lambda_bend.fill(0.0);

            for iter in 0..SOLVER_ITERS {
                let rev = (iter & 1) == 1;
                self.solve_distance_batch(true, rev, inv_dt2);
                self.solve_distance_batch(false, rev, inv_dt2);

                // Solve one-sided 2-hop anti-accordion barrier + dihedral bending with hard 71-deg hinge cap
                if (iter & 1) == 0 {
                    self.solve_min_2hop_barriers(rev);
                }
                if iter == 0 || iter == 3 {
                    self.solve_dihedral_bending(rev, inv_dt2, bend_scale, iter == 3);
                }

                if self.is_grabbing && self.grab_moved {
                    let gi = self.grab_idx;
                    let pull = if self.grab_is_interior { 0.80 } else { 0.82 };
                    self.x[gi] += (hand_x - self.x[gi]) * pull;
                    self.y[gi] += (hand_y - self.y[gi]) * pull;
                    if self.z[gi] < grab_desired_z {
                        self.z[gi] += (grab_desired_z - self.z[gi]) * pull;
                    } else if !self.grab_is_interior && !self.grab_pulling_outward {
                        self.z[gi] += (grab_desired_z - self.z[gi]) * 0.12;
                    }
                } else if self.scripted_lift_active {
                    let si = self.scripted_idx;
                    let pull = 0.78;
                    self.x[si] += (self.scripted_target_x - self.x[si]) * pull;
                    self.y[si] += (self.scripted_target_y - self.y[si]) * pull;
                    self.z[si] += (grab_desired_z - self.z[si]) * pull;
                }

                // Keep particles above cached floor during constraint loop (zero exp() inside inner loop)
                for i in 0..XPBD_COUNT {
                    let fz = self.floor_z_cache[i];
                    if self.z[i] < fz {
                        self.z[i] = fz;
                    } else if self.z[i] > MAX_CLOTH_Z {
                        self.z[i] = MAX_CLOTH_Z;
                    }
                }
            }

            // 4. Refresh floor heights & apply scale-aware Coulomb floor friction
            let (static_slip_thresh, kinetic_damp): (f32, f32) = if self.is_grabbing {
                if self.grab_is_interior || self.grab_pulling_outward {
                    (0.0, 0.03)
                } else {
                    ((cell_spacing * 0.004).clamp(0.02, 0.08), 0.22)
                }
            } else {
                ((cell_spacing * 0.012).clamp(0.08, 0.28), 0.65)
            };

            for i in 0..XPBD_COUNT {
                let fz = Self::eval_floor_z(self.x[i], self.y[i], lumps);
                self.floor_z_cache[i] = fz;
                if self.z[i] < fz {
                    self.z[i] = fz;
                }
                if self.z[i] <= fz + 0.35 {
                    let ddx = self.x[i] - self.prev_x[i];
                    let ddy = self.y[i] - self.prev_y[i];
                    let slip_sq = ddx * ddx + ddy * ddy;
                    if slip_sq < static_slip_thresh * static_slip_thresh {
                        self.x[i] = self.prev_x[i];
                        self.y[i] = self.prev_y[i];
                    } else {
                        let keep = (1.0f32 - kinetic_damp).max(0.0);
                        self.x[i] = self.prev_x[i] + ddx * keep;
                        self.y[i] = self.prev_y[i] + ddy * keep;
                    }
                }
            }

            // 5. Monotonic bottom-up 3D V-T + E-E collision EVERY substep (zero tunneling!), plus final V-T cleanup
            self.update_fast_grid_normals();
            let final_cleanup = sub + 1 == needed_subs;
            let collided = self.resolve_3d_collisions(thickness, cell_spacing, lumps, final_cleanup);

            // Re-project inextensible stretch after collision pushes (only when collision actually ran)
            if collided {
                self.lambda_stretch.fill(0.0);
                self.solve_distance_batch(true, false, inv_dt2);
                self.solve_distance_batch(true, true, inv_dt2);
            }

            // Final floor & ceiling clamp
            for i in 0..XPBD_COUNT {
                let fz = self.floor_z_cache[i];
                if self.z[i] < fz {
                    self.z[i] = fz;
                } else if self.z[i] > MAX_CLOTH_Z {
                    self.z[i] = MAX_CLOTH_Z;
                }
            }

            // 6. Derive velocities for next substep with calm contact settle damping
            let inv_dt = 1.0 / sub_dt;
            for i in 0..XPBD_COUNT {
                let mut vx = ((self.x[i] - self.prev_x[i]) * inv_dt).clamp(-1900.0, 1900.0);
                let mut vy = ((self.y[i] - self.prev_y[i]) * inv_dt).clamp(-1900.0, 1900.0);
                let mut vz = ((self.z[i] - self.prev_z[i]) * inv_dt).clamp(-1500.0, 1500.0);
                if self.contact_cloth[i] > 0.0 {
                    // Position-based collision already resolved overlap; kill artificial bounce
                    vz = vz.min(0.0) * 0.10;
                    vx *= 0.85;
                    vy *= 0.85;
                }
                if !self.is_grabbing {
                    let v2 = vx * vx + vy * vy + vz * vz;
                    if v2 < 100.0 {
                        let k = if v2 < 9.0 { 0.55 } else { 0.80 };
                        vx *= k;
                        vy *= k;
                        vz *= k;
                    }
                }
                self.vx[i] = vx;
                self.vy[i] = vy;
                self.vz[i] = vz;
            }
        }
    }

    #[inline]
    fn update_fast_grid_normals(&mut self) {
        for r in 0..XPBD_ROWS {
            let r_prev = r.saturating_sub(1);
            let r_next = (r + 1).min(XPBD_ROWS - 1);
            for c in 0..XPBD_COLS {
                let c_prev = c.saturating_sub(1);
                let c_next = (c + 1).min(XPBD_COLS - 1);
                let il = Self::idx(c_prev, r);
                let ir = Self::idx(c_next, r);
                let iu = Self::idx(c, r_prev);
                let id = Self::idx(c, r_next);

                let tx_x = self.x[ir] - self.x[il];
                let tx_y = self.y[ir] - self.y[il];
                let tx_z = self.z[ir] - self.z[il];
                let ty_x = self.x[id] - self.x[iu];
                let ty_y = self.y[id] - self.y[iu];
                let ty_z = self.z[id] - self.z[iu];

                let nx = tx_y * ty_z - tx_z * ty_y;
                let ny = tx_z * ty_x - tx_x * ty_z;
                let nz = tx_x * ty_y - tx_y * ty_x;
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                let i = Self::idx(c, r);
                if len > 1e-5 {
                    self.norm_x[i] = nx / len;
                    self.norm_y[i] = ny / len;
                    self.norm_z[i] = nz / len;
                } else {
                    self.norm_x[i] = 0.0;
                    self.norm_y[i] = 0.0;
                    self.norm_z[i] = 1.0;
                }
            }
        }
    }

    #[inline]
    fn solve_distance_batch(&mut self, is_stretch: bool, rev: bool, inv_dt2: f32) {
        let (cons, lambdas) = if is_stretch {
            (&self.stretch_cons, &mut self.lambda_stretch)
        } else {
            (&self.shear_cons, &mut self.lambda_shear)
        };
        let n = cons.len();
        for step_i in 0..n {
            let ci = if rev { n - 1 - step_i } else { step_i };
            let c = cons[ci];
            let a = c.a;
            let b = c.b;
            let dx = self.x[b] - self.x[a];
            let dy = self.y[b] - self.y[a];
            let dz = self.z[b] - self.z[a];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist < 1e-5 {
                continue;
            }
            let err = dist - c.rest_len;
            let alpha = c.compliance * inv_dt2;
            let dlambda = (-err - alpha * lambdas[ci]) / (2.0 + alpha);
            lambdas[ci] += dlambda;

            let corr = dlambda / dist;
            let cx = dx * corr;
            let cy = dy * corr;
            let cz = dz * corr;
            self.x[a] -= cx;
            self.y[a] -= cy;
            self.z[a] -= cz;
            self.x[b] += cx;
            self.y[b] += cy;
            self.z[b] += cz;
        }
    }

    #[inline]
    fn solve_min_2hop_barriers(&mut self, rev: bool) {
        let n = self.min_2hop_cons.len();
        for step_i in 0..n {
            let ci = if rev { n - 1 - step_i } else { step_i };
            let (a, b, min_d) = self.min_2hop_cons[ci];
            let dx = self.x[b] - self.x[a];
            let dy = self.y[b] - self.y[a];
            let dz = self.z[b] - self.z[a];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 >= min_d * min_d || d2 < 1e-10 {
                continue;
            }
            let d = d2.sqrt();
            let corr = (min_d - d) * 0.5 / d;
            self.x[a] -= dx * corr;
            self.y[a] -= dy * corr;
            self.z[a] -= dz * corr;
            self.x[b] += dx * corr;
            self.y[b] += dy * corr;
            self.z[b] += dz * corr;
        }
    }

    /// Exact Bridson-style singularity-free dihedral bending constraint across all interior edges,
    /// with a hard max-angle barrier (`MAX_HINGE_THETA` ~71 deg) so 1-hop hinges NEVER invert past 180 deg!
    fn solve_dihedral_bending(&mut self, rev: bool, inv_dt2: f32, bend_scale: f32, limit_only: bool) {
        let n = self.bend_cons.len();
        // Larger cells have smaller angular gradients. Compensate for the
        // inverse-square factor so a scaled-up crease won't spring open.
        let base_comp = 7.5e-6 * (self.cell_spacing() / 10.0).max(1.0).powi(2);
        for step_i in 0..n {
            let ci = if rev { n - 1 - step_i } else { step_i };
            let b = self.bend_cons[ci];
            let p1 = b.p1;
            let p2 = b.p2;
            let p3 = b.p3;
            let p4 = b.p4;

            let ex = self.x[p2] - self.x[p1];
            let ey = self.y[p2] - self.y[p1];
            let ez = self.z[p2] - self.z[p1];
            let le2 = ex * ex + ey * ey + ez * ez;
            if le2 < 1e-8 {
                continue;
            }
            let le = le2.sqrt();
            let inv_le = 1.0 / le;
            let ehx = ex * inv_le;
            let ehy = ey * inv_le;
            let ehz = ez * inv_le;

            let d3x = self.x[p3] - self.x[p1];
            let d3y = self.y[p3] - self.y[p1];
            let d3z = self.z[p3] - self.z[p1];

            let d4x = self.x[p4] - self.x[p1];
            let d4y = self.y[p4] - self.y[p1];
            let d4z = self.z[p4] - self.z[p1];

            // u1 = e x (p3 - p1), u2 = (p4 - p1) x e
            let u1x = ey * d3z - ez * d3y;
            let u1y = ez * d3x - ex * d3z;
            let u1z = ex * d3y - ey * d3x;
            let a1_2 = u1x * u1x + u1y * u1y + u1z * u1z;

            let u2x = d4y * ez - d4z * ey;
            let u2y = d4z * ex - d4x * ez;
            let u2z = d4x * ey - d4y * ex;
            let a2_2 = u2x * u2x + u2y * u2y + u2z * u2z;

            if a1_2 < 1e-8 || a2_2 < 1e-8 {
                continue;
            }
            let a1 = a1_2.sqrt();
            let a2 = a2_2.sqrt();
            let n1x = u1x / a1;
            let n1y = u1y / a1;
            let n1z = u1z / a1;
            let n2x = u2x / a2;
            let n2y = u2y / a2;
            let n2z = u2z / a2;

            let cos_t = (n1x * n2x + n1y * n2y + n1z * n2z).clamp(-1.0, 1.0);
            let cx = n2y * n1z - n2z * n1y;
            let cy = n2z * n1x - n2x * n1z;
            let cz = n2x * n1y - n2y * n1x;
            let sin_t = cx * ehx + cy * ehy + cz * ehz;
            // A limit-only pass cannot correct an angle below the cap.
            if limit_only && cos_t > MAX_HINGE_THETA.cos() {
                continue;
            }
            let theta = sin_t.atan2(cos_t);
            let abs_t = theta.abs();
            if abs_t < 1e-4 || (limit_only && abs_t <= MAX_HINGE_THETA) {
                continue;
            }

            let f3 = le / a1;
            let f4 = le / a2;
            let g3x = n1x * f3;
            let g3y = n1y * f3;
            let g3z = n1z * f3;
            let g4x = n2x * f4;
            let g4y = n2y * f4;
            let g4z = n2z * f4;

            let inv_le2 = 1.0 / le2;
            let a3 = (d3x * ex + d3y * ey + d3z * ez) * inv_le2;
            let a4 = (d4x * ex + d4y * ey + d4z * ez) * inv_le2;

            let g2x = -(a3 * g3x + a4 * g4x);
            let g2y = -(a3 * g3y + a4 * g4y);
            let g2z = -(a3 * g3z + a4 * g4z);

            let o3 = 1.0 - a3;
            let o4 = 1.0 - a4;
            let g1x = -(o3 * g3x + o4 * g4x);
            let g1y = -(o3 * g3y + o4 * g4y);
            let g1z = -(o3 * g3z + o4 * g4z);

            let w_sum = (g1x * g1x + g1y * g1y + g1z * g1z)
                + (g2x * g2x + g2y * g2y + g2z * g2z)
                + (g3x * g3x + g3y * g3y + g3z * g3z)
                + (g4x * g4x + g4y * g4y + g4z * g4z);
            if w_sum < 1e-10 {
                continue;
            }

            let dlambda = if abs_t > MAX_HINGE_THETA {
                // Hard hinge limit prevents 1-cell razor creases & 180-deg atan2 wrap-around inversion!
                let excess = theta - theta.signum() * MAX_HINGE_THETA;
                let soft_part = if limit_only {
                    0.0
                } else {
                    let clamped_t = theta.signum() * MAX_HINGE_THETA;
                    let alpha = base_comp * (1.0 + 32.0 * clamped_t * clamped_t) * inv_dt2 * bend_scale;
                    (-clamped_t - alpha * self.lambda_bend[ci]) / (w_sum + alpha)
                };
                self.lambda_bend[ci] += soft_part;
                (-excess * 0.85) / w_sum + soft_part
            } else {
                let yield_factor = 1.0 + 32.0 * theta * theta;
                let alpha = base_comp * yield_factor * inv_dt2 * bend_scale;
                let dl = (-theta - alpha * self.lambda_bend[ci]) / (w_sum + alpha);
                self.lambda_bend[ci] += dl;
                dl
            };

            self.x[p1] += dlambda * g1x;
            self.y[p1] += dlambda * g1y;
            self.z[p1] += dlambda * g1z;
            self.x[p2] += dlambda * g2x;
            self.y[p2] += dlambda * g2y;
            self.z[p2] += dlambda * g2z;
            self.x[p3] += dlambda * g3x;
            self.y[p3] += dlambda * g3y;
            self.z[p3] += dlambda * g3z;
            self.x[p4] += dlambda * g4x;
            self.y[p4] += dlambda * g4y;
            self.z[p4] += dlambda * g4z;
        }
    }

    #[inline]
    fn clear_grid_heads(&mut self) {
        for &b in &self.used_buckets {
            self.grid_heads[b as usize] = -1;
        }
        self.used_buckets.clear();
        self.grid_entries.clear();
    }

    #[inline]
    fn insert_grid_entry(&mut self, h: usize, idx: usize) {
        let next = self.grid_heads[h];
        if next < 0 {
            self.used_buckets.push(h as u16);
        }
        let ei = self.grid_entries.len() as i32;
        self.grid_entries.push(SpatialEntry { idx, next });
        self.grid_heads[h] = ei;
    }

    fn resolve_3d_collisions(
        &mut self,
        thickness: f32,
        cell_spacing: f32,
        lumps: &[Lump],
        final_cleanup: bool,
    ) -> bool {
        // Compute tight XY bounding box of all non-flat / lump-elevated vertices for O(active) spatial hashing!
        let mut act_min_x = f32::INFINITY;
        let mut act_min_y = f32::INFINITY;
        let mut act_max_x = f32::NEG_INFINITY;
        let mut act_max_y = f32::NEG_INFINITY;
        let mut has_active = false;
        for i in 0..XPBD_COUNT {
            let fz = self.floor_z_cache[i];
            // Entire rug resting flat within one thickness of the floor can have no stacked layers: skip all collision work
            let idle_flat = self.z[i] <= fz + thickness * 0.6 && self.norm_z[i] > 0.85;
            if !idle_flat {
                has_active = true;
                act_min_x = act_min_x.min(self.x[i]);
                act_min_y = act_min_y.min(self.y[i]);
                act_max_x = act_max_x.max(self.x[i]);
                act_max_y = act_max_y.max(self.y[i]);
            }
        }
        if !has_active {
            return false;
        }

        let contact_shell = thickness * 1.14;
        let contact_shell2 = contact_shell * contact_shell;
        let hash_cell = (cell_spacing * 1.35).max(contact_shell * 1.55);
        let inv_cell = 1.0 / hash_cell;
        let min_rest_coll_d = cell_spacing * 1.32;
        let min_rest_coll_d2 = min_rest_coll_d * min_rest_coll_d;
        let thickness2 = thickness * thickness;
        let cloth_static_thresh = if self.is_grabbing && !self.grab_is_interior && !self.grab_pulling_outward {
            (cell_spacing * 0.004).clamp(0.025, 0.07)
        } else {
            (cell_spacing * 0.018).clamp(0.10, 0.36)
        };

        let n_tris = self.triangles.len();
        let mut max_edge2 = cell_spacing * cell_spacing * 2.0;
        let cull_pad = contact_shell + cell_spacing * 0.5;
        let c_min_x = act_min_x - cull_pad;
        let c_max_x = act_max_x + cull_pad;
        let c_min_y = act_min_y - cull_pad;
        let c_max_y = act_max_y + cull_pad;

        self.clear_grid_heads();
        for ti in 0..n_tris {
            let [a, b, c] = self.triangles[ti];
            let ax = self.x[a];
            let ay = self.y[a];
            let bx = self.x[b];
            let by = self.y[b];
            let cx = self.x[c];
            let cy = self.y[c];
            let min_x = ax.min(bx).min(cx);
            let max_x = ax.max(bx).max(cx);
            if max_x < c_min_x || min_x > c_max_x {
                continue;
            }
            let min_y = ay.min(by).min(cy);
            let max_y = ay.max(by).max(cy);
            if max_y < c_min_y || min_y > c_max_y {
                continue;
            }
            let az = self.z[a];
            let bz = self.z[b];
            let cz = self.z[c];

            let bb = BBox3 {
                min_x,
                max_x,
                min_y,
                max_y,
                min_z: az.min(bz).min(cz),
                max_z: az.max(bz).max(cz),
            };
            self.tri_boxes[ti] = bb;

            let eab = (bx - ax).powi(2) + (by - ay).powi(2) + (bz - az).powi(2);
            let ebc = (cx - bx).powi(2) + (cy - by).powi(2) + (cz - bz).powi(2);
            let eca = (ax - cx).powi(2) + (ay - cy).powi(2) + (az - cz).powi(2);
            max_edge2 = max_edge2.max(eab).max(ebc).max(eca);

            let gx0 = ((bb.min_x - contact_shell) * inv_cell).floor() as i32;
            let gx1 = ((bb.max_x + contact_shell) * inv_cell).floor() as i32;
            let gy0 = ((bb.min_y - contact_shell) * inv_cell).floor() as i32;
            let gy1 = ((bb.max_y + contact_shell) * inv_cell).floor() as i32;
            for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    let h = hash_cell_coords(gx, gy);
                    self.insert_grid_entry(h, ti);
                }
            }
        }

        let total_stages = 1usize;
        for stage in 0..total_stages {
            if stage == 1 {
                // Rebuild active triangle AABBs after E-E pass before final V-T cleanup
                let pad2 = contact_shell + cell_spacing * 0.8;
                let s_min_x = act_min_x - pad2;
                let s_max_x = act_max_x + pad2;
                let s_min_y = act_min_y - pad2;
                let s_max_y = act_max_y + pad2;
                self.clear_grid_heads();
                for ti in 0..n_tris {
                    let [a, b, c] = self.triangles[ti];
                    let ax = self.x[a];
                    let bx = self.x[b];
                    let cx = self.x[c];
                    let min_x = ax.min(bx).min(cx);
                    let max_x = ax.max(bx).max(cx);
                    if max_x < s_min_x || min_x > s_max_x {
                        continue;
                    }
                    let ay = self.y[a];
                    let by = self.y[b];
                    let cy = self.y[c];
                    let min_y = ay.min(by).min(cy);
                    let max_y = ay.max(by).max(cy);
                    if max_y < s_min_y || min_y > s_max_y {
                        continue;
                    }
                    let az = self.z[a];
                    let bz = self.z[b];
                    let cz = self.z[c];
                    let bb = BBox3 {
                        min_x,
                        max_x,
                        min_y,
                        max_y,
                        min_z: az.min(bz).min(cz),
                        max_z: az.max(bz).max(cz),
                    };
                    self.tri_boxes[ti] = bb;
                    let gx0 = ((bb.min_x - contact_shell) * inv_cell).floor() as i32;
                    let gx1 = ((bb.max_x + contact_shell) * inv_cell).floor() as i32;
                    let gy0 = ((bb.min_y - contact_shell) * inv_cell).floor() as i32;
                    let gy1 = ((bb.max_y + contact_shell) * inv_cell).floor() as i32;
                    for gy in gy0..=gy1 {
                        for gx in gx0..=gx1 {
                            let h = hash_cell_coords(gx, gy);
                            self.insert_grid_entry(h, ti);
                        }
                    }
                }
            }
            let pass = stage;
            for i in 0..XPBD_COUNT {
                self.z_order[i] = (self.z[i], i);
                self.supported_below[i] = self.z[i] <= self.floor_z_cache[i] + thickness * 0.38;
            }
            self.z_order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

            for sorted_i in 0..XPBD_COUNT {
                let p = self.z_order[sorted_i].1;
                let p_fz = self.floor_z_cache[p];
                let p_on_floor = self.z[p] <= p_fz + thickness * 0.25 && self.norm_z[p] > 0.7;
                if p_on_floor && p_fz < 0.8 {
                    continue;
                }
                let p_folded_down = self.norm_z[p] < -0.20;
                let gx = (self.x[p] * inv_cell).floor() as i32;
                let gy = (self.y[p] * inv_cell).floor() as i32;

                let h = hash_cell_coords(gx, gy);
                let mut e = self.grid_heads[h];
                while e >= 0 {
                    let entry = self.grid_entries[e as usize];
                    let ti = entry.idx;
                    e = entry.next;

                            let [a, b, c] = self.triangles[ti];
                            if p == a || p == b || p == c {
                                continue;
                            }

                            let bb = self.tri_boxes[ti];
                            let px = self.x[p];
                            let py = self.y[p];
                            let pz = self.z[p];

                            if px < bb.min_x - contact_shell
                                || px > bb.max_x + contact_shell
                                || py < bb.min_y - contact_shell
                                || py > bb.max_y + contact_shell
                                || pz > bb.max_z + contact_shell
                            {
                                continue;
                            }

                            // Allow folded underside vertices that dipped below a tall lump triangle to be caught & lifted
                            let tri_ground_candidate =
                                p_folded_down && self.norm_z[a] > 0.35 && self.norm_z[b] > 0.35 && self.norm_z[c] > 0.35;
                            if !tri_ground_candidate && pz < bb.min_z - contact_shell {
                                continue;
                            }

                            if p_on_floor
                                && bb.max_z
                                    <= self.floor_z_cache[a]
                                        .max(self.floor_z_cache[b])
                                        .max(self.floor_z_cache[c])
                                        + thickness * 0.30
                                && self.norm_z[a] > 0.7
                                && self.norm_z[b] > 0.7
                                && self.norm_z[c] > 0.7
                            {
                                continue;
                            }

                            let ax = self.x[a];
                            let ay = self.y[a];
                            let az = self.z[a];
                            let bx = self.x[b];
                            let by = self.y[b];
                            let bz = self.z[b];
                            let cx = self.x[c];
                            let cy = self.y[c];
                            let cz = self.z[c];

                            let (qx, qy, qz, u, v, w) = closest_point_on_triangle(
                                px, py, pz, ax, ay, az, bx, by, bz, cx, cy, cz,
                            );
                            let dx = px - qx;
                            let dy = py - qy;
                            let dz = pz - qz;
                            let d2 = dx * dx + dy * dy + dz * dz;
                            let under_ground_tri = tri_ground_candidate
                                && pz < qz + thickness
                                && (dx * dx + dy * dy) < contact_shell2;
                            if d2 >= contact_shell2 && !under_ground_tri {
                                continue;
                            }

                            // Exclude adjacent topology in rest material space
                            let rqx = u * self.rest_local_x[a]
                                + v * self.rest_local_x[b]
                                + w * self.rest_local_x[c];
                            let rqy = u * self.rest_local_y[a]
                                + v * self.rest_local_y[b]
                                + w * self.rest_local_y[c];
                            let rdx = self.rest_local_x[p] - rqx;
                            let rdy = self.rest_local_y[p] - rqy;
                            if rdx * rdx + rdy * rdy < min_rest_coll_d2 {
                                continue;
                            }

                            // Triangle current & reference normals
                            let abx = bx - ax;
                            let aby = by - ay;
                            let abz = bz - az;
                            let acx = cx - ax;
                            let acy = cy - ay;
                            let acz = cz - az;
                            let mut nx = aby * acz - abz * acy;
                            let mut ny = abz * acx - abx * acz;
                            let mut nz = abx * acy - aby * acx;
                            let n_len = (nx * nx + ny * ny + nz * nz).sqrt();
                            if n_len < 1e-6 {
                                continue;
                            }
                            nx /= n_len;
                            ny /= n_len;
                            nz /= n_len;

                            let r_abx = self.ref_x[b] - self.ref_x[a];
                            let r_aby = self.ref_y[b] - self.ref_y[a];
                            let r_abz = self.ref_z[b] - self.ref_z[a];
                            let r_acx = self.ref_x[c] - self.ref_x[a];
                            let r_acy = self.ref_y[c] - self.ref_y[a];
                            let r_acz = self.ref_z[c] - self.ref_z[a];
                            let mut rnx = r_aby * r_acz - r_abz * r_acy;
                            let mut rny = r_abz * r_acx - r_abx * r_acz;
                            let mut rnz = r_abx * r_acy - r_aby * r_acx;
                            let rn_len = (rnx * rnx + rny * rny + rnz * rnz).sqrt();
                            if rn_len > 1e-6 {
                                rnx /= rn_len;
                                rny /= rn_len;
                                rnz /= rn_len;
                            } else {
                                rnx = nx;
                                rny = ny;
                                rnz = nz;
                            }

                            let ref_qx =
                                u * self.ref_x[a] + v * self.ref_x[b] + w * self.ref_x[c];
                            let ref_qy =
                                u * self.ref_y[a] + v * self.ref_y[b] + w * self.ref_y[c];
                            let ref_qz =
                                u * self.ref_z[a] + v * self.ref_z[b] + w * self.ref_z[c];
                            let ref_dx = self.ref_x[p] - ref_qx;
                            let ref_dy = self.ref_y[p] - ref_qy;
                            let ref_dz = self.ref_z[p] - ref_qz;

                            let s_ref = ref_dx * rnx + ref_dy * rny + ref_dz * rnz;
                            let s_curr = dx * nx + dy * ny + dz * nz;

                            let tri_fz = (self.floor_z_cache[a]
                                + self.floor_z_cache[b]
                                + self.floor_z_cache[c])
                                * (1.0 / 3.0);
                            let tri_z = (az + bz + cz) * (1.0 / 3.0);
                            let tri_on_floor = (tri_z <= tri_fz + thickness * 0.45 && nz > 0.45)
                                || (under_ground_tri && tri_z <= tri_fz + thickness * 1.4 && nz > 0.35);

                            let d = d2.sqrt();
                            let (push_x, push_y, push_z, pen) = if tri_on_floor {
                                if s_curr < 0.0 {
                                    (nx, ny, nz, thickness - s_curr)
                                } else if u > 0.001 && v > 0.001 && w > 0.001 {
                                    (nx, ny, nz, (thickness - s_curr).max(0.0))
                                } else if d > 1e-5 {
                                    (dx / d, dy / d, dz / d, (thickness - d).max(0.0))
                                } else {
                                    (nx, ny, nz, thickness)
                                }
                            } else if s_ref.abs() > thickness * 0.04 {
                                let side = s_ref.signum();
                                if s_curr * side < 0.0 {
                                    (nx * side, ny * side, nz * side, thickness - s_curr * side)
                                } else if d > 1e-5 {
                                    (dx / d, dy / d, dz / d, (thickness - d).max(0.0))
                                } else {
                                    (nx * side, ny * side, nz * side, thickness)
                                }
                            } else if d > 1e-5 {
                                (dx / d, dy / d, dz / d, (thickness - d).max(0.0))
                            } else {
                                let side = if pz >= qz { 1.0 } else { -1.0 };
                                (nx * side, ny * side, nz * side, thickness)
                            };

                            let tri_supported =
                                self.supported_below[a] && self.supported_below[b] && self.supported_below[c];
                            let tri_pinned = (tri_on_floor || tri_supported) && push_z > 0.30;
                            let mp = 1.0f32;
                            let m_tri = if tri_pinned { 0.0f32 } else { 1.0f32 };
                            let w_sum = mp + m_tri * (u * u + v * v + w * w);
                            if w_sum < 1e-6 {
                                continue;
                            }

                            if pen > 1e-5 {
                                let lambda = pen / w_sum;
                                self.x[p] += lambda * mp * push_x;
                                self.y[p] += lambda * mp * push_y;
                                self.z[p] += lambda * mp * push_z;

                                if m_tri > 0.0 {
                                    let da = lambda * m_tri * u;
                                    let db = lambda * m_tri * v;
                                    let dc = lambda * m_tri * w;
                                    self.x[a] -= da * push_x;
                                    self.y[a] -= da * push_y;
                                    self.z[a] -= da * push_z;
                                    self.x[b] -= db * push_x;
                                    self.y[b] -= db * push_y;
                                    self.z[b] -= db * push_z;
                                    self.x[c] -= dc * push_x;
                                    self.y[c] -= dc * push_y;
                                    self.z[c] -= dc * push_z;
                                }

                                if !tri_pinned {
                                    for &vi in &[a, b, c] {
                                        if self.z[vi] < self.floor_z_cache[vi] {
                                            self.z[vi] = self.floor_z_cache[vi];
                                        }
                                    }
                                }
                                if self.z[p] < self.floor_z_cache[p] {
                                    self.z[p] = self.floor_z_cache[p];
                                }
                            }

                            if push_z > 0.30 && (tri_on_floor || tri_supported) {
                                self.supported_below[p] = true;
                            }
                            self.contact_cloth[p] = 1.0;

                            // True static + kinetic pairwise Coulomb cloth-on-cloth friction (skip grabbed cluster so corners never bunch!)
                            if pass == 0 && !(self.is_grabbing && self.grab_in_cluster[p]) {
                                let vpx = self.x[p] - self.prev_x[p];
                                let vpy = self.y[p] - self.prev_y[p];
                                let vpz = self.z[p] - self.prev_z[p];

                                let vqx = u * (self.x[a] - self.prev_x[a])
                                    + v * (self.x[b] - self.prev_x[b])
                                    + w * (self.x[c] - self.prev_x[c]);
                                let vqy = u * (self.y[a] - self.prev_y[a])
                                    + v * (self.y[b] - self.prev_y[b])
                                    + w * (self.y[c] - self.prev_y[c]);
                                let vqz = u * (self.z[a] - self.prev_z[a])
                                    + v * (self.z[b] - self.prev_z[b])
                                    + w * (self.z[c] - self.prev_z[c]);

                                let rvx = vpx - vqx;
                                let rvy = vpy - vqy;
                                let rvz = vpz - vqz;
                                let rvn = rvx * push_x + rvy * push_y + rvz * push_z;
                                let tx = rvx - rvn * push_x;
                                let ty = rvy - rvn * push_y;
                                let tz = rvz - rvn * push_z;
                                let t_len = (tx * tx + ty * ty + tz * tz).sqrt();
                                if t_len > 1e-6 {
                                    let fric = if t_len < cloth_static_thresh {
                                        1.0
                                    } else if self.is_grabbing && !self.grab_is_interior && !self.grab_pulling_outward {
                                        0.30
                                    } else {
                                        0.62
                                    };
                                    let s_f = fric / w_sum;
                                    self.x[p] -= tx * (mp * s_f);
                                    self.y[p] -= ty * (mp * s_f);
                                    self.z[p] -= tz * (mp * s_f);
                                    if m_tri > 0.0 {
                                        self.x[a] += tx * (m_tri * u * s_f);
                                        self.y[a] += ty * (m_tri * u * s_f);
                                        self.z[a] += tz * (m_tri * u * s_f);
                                        self.x[b] += tx * (m_tri * v * s_f);
                                        self.y[b] += ty * (m_tri * v * s_f);
                                        self.z[b] += tz * (m_tri * v * s_f);
                                        self.x[c] += tx * (m_tri * w * s_f);
                                        self.y[c] += ty * (m_tri * w * s_f);
                                        self.z[c] += tz * (m_tri * w * s_f);
                                    }
                                }
                            }

                            // Update triangle AABB conservatively after displacement
                            self.tri_boxes[ti] = BBox3 {
                                min_x: self.x[a].min(self.x[b]).min(self.x[c]),
                                max_x: self.x[a].max(self.x[b]).max(self.x[c]),
                                min_y: self.y[a].min(self.y[b]).min(self.y[c]),
                                max_y: self.y[a].max(self.y[b]).max(self.y[c]),
                                min_z: self.z[a].min(self.z[b]).min(self.z[c]),
                                max_z: self.z[a].max(self.z[b]).max(self.z[c]),
                            };
                }
            }

            if stage == 0 && final_cleanup {
                // Edge-Edge crossing pass across active structural & diagonal edges (floor Layer-0 edges strictly pinned!)
                let ee_hash_cell = (0.90 * max_edge2.sqrt() + thickness).max(cell_spacing * 1.65 + thickness);
                let ee_inv_cell = 1.0 / ee_hash_cell;
                let n_edges = self.edges.len();
                let ee_min_x = act_min_x - cull_pad;
                let ee_max_x = act_max_x + cull_pad;
                let ee_min_y = act_min_y - cull_pad;
                let ee_max_y = act_max_y + cull_pad;
                self.clear_grid_heads();
                for ei in 0..n_edges {
                    let [a, b] = self.edges[ei];
                    let ax = self.x[a];
                    let bx = self.x[b];
                    let min_x = ax.min(bx);
                    let max_x = ax.max(bx);
                    if max_x < ee_min_x || min_x > ee_max_x {
                        self.edge_is_flat[ei] = true;
                        continue;
                    }
                    let ay = self.y[a];
                    let by = self.y[b];
                    let min_y = ay.min(by);
                    let max_y = ay.max(by);
                    if max_y < ee_min_y || min_y > ee_max_y {
                        self.edge_is_flat[ei] = true;
                        continue;
                    }
                    let az = self.z[a];
                    let bz = self.z[b];
                    self.edge_is_flat[ei] = az <= self.floor_z_cache[a] + thickness * 0.25
                        && bz <= self.floor_z_cache[b] + thickness * 0.25
                        && self.norm_z[a] > 0.75
                        && self.norm_z[b] > 0.75;
                    self.edge_boxes[ei] = BBox3 {
                        min_x,
                        max_x,
                        min_y,
                        max_y,
                        min_z: az.min(bz),
                        max_z: az.max(bz),
                    };

                    let mx = (ax + bx) * 0.5;
                    let my = (ay + by) * 0.5;
                    let gx = (mx * ee_inv_cell).floor() as i32;
                    let gy = (my * ee_inv_cell).floor() as i32;
                    self.edge_cell_x[ei] = gx;
                    self.edge_cell_y[ei] = gy;
                    let h = hash_cell_coords(gx, gy);
                    self.insert_grid_entry(h, ei);
                }

                for ei in 0..n_edges {
                    if self.edge_is_flat[ei] {
                        continue;
                    }
                    let [a, b] = self.edges[ei];
                    let gx = self.edge_cell_x[ei];
                    let gy = self.edge_cell_y[ei];
                    let ebi = self.edge_boxes[ei];

                    for oy in -1..=1 {
                        for ox in -1..=1 {
                            let h = hash_cell_coords(gx + ox, gy + oy);
                            let mut entry_i = self.grid_heads[h];
                            while entry_i >= 0 {
                                let entry = self.grid_entries[entry_i as usize];
                                let ej = entry.idx;
                                entry_i = entry.next;
                                if !self.edge_is_flat[ej] && ej <= ei {
                                    continue;
                                }
                                let ebj = self.edge_boxes[ej];
                                if ebi.max_x + thickness < ebj.min_x
                                    || ebi.min_x - thickness > ebj.max_x
                                    || ebi.max_y + thickness < ebj.min_y
                                    || ebi.min_y - thickness > ebj.max_y
                                    || ebi.max_z + thickness < ebj.min_z
                                    || ebi.min_z - thickness > ebj.max_z
                                {
                                    continue;
                                }

                                let [c, d] = self.edges[ej];
                                if a == c || a == d || b == c || b == d {
                                    continue;
                                }

                                let (s, t) = closest_params_segments(
                                    self.x[a], self.y[a], self.z[a],
                                    self.x[b], self.y[b], self.z[b],
                                    self.x[c], self.y[c], self.z[c],
                                    self.x[d], self.y[d], self.z[d],
                                );
                                // Endpoint contacts are already resolved by V-T; E-E strictly handles interior segment crossings!
                                if s <= 0.03 || s >= 0.97 || t <= 0.03 || t >= 0.97 {
                                    continue;
                                }

                                let px = self.x[a] + (self.x[b] - self.x[a]) * s;
                                let py = self.y[a] + (self.y[b] - self.y[a]) * s;
                                let pz = self.z[a] + (self.z[b] - self.z[a]) * s;
                                let qx = self.x[c] + (self.x[d] - self.x[c]) * t;
                                let qy = self.y[c] + (self.y[d] - self.y[c]) * t;
                                let qz = self.z[c] + (self.z[d] - self.z[c]) * t;

                                let dx = px - qx;
                                let dy = py - qy;
                                let dz = pz - qz;
                                let dist2 = dx * dx + dy * dy + dz * dz;
                                if dist2 >= thickness2 {
                                    continue;
                                }

                                let min_ee_rest_d2 = (cell_spacing * 1.82) * (cell_spacing * 1.82);
                                let rpx = self.rest_local_x[a] + (self.rest_local_x[b] - self.rest_local_x[a]) * s;
                                let rpy = self.rest_local_y[a] + (self.rest_local_y[b] - self.rest_local_y[a]) * s;
                                let rqx = self.rest_local_x[c] + (self.rest_local_x[d] - self.rest_local_x[c]) * t;
                                let rqy = self.rest_local_y[c] + (self.rest_local_y[d] - self.rest_local_y[c]) * t;
                                if (rpx - rqx).powi(2) + (rpy - rqy).powi(2) < min_ee_rest_d2 {
                                    continue;
                                }

                                let dist = dist2.sqrt();
                                let cd_on_floor = self.edge_is_flat[ej];
                                let (nx, ny, nz, pen) = if cd_on_floor {
                                    // Nothing can ever tunnel UNDER the resting floor/lump Layer 0 or lift Layer 0 off the floor!
                                    if dz < 0.0 {
                                        (0.0, 0.0, 1.0, thickness - dz)
                                    } else if dist > 1e-5 {
                                        let mut rx = dx / dist;
                                        let mut ry = dy / dist;
                                        let mut rz = (dz / dist).max(0.25);
                                        let rlen = (rx * rx + ry * ry + rz * rz).sqrt();
                                        rx /= rlen;
                                        ry /= rlen;
                                        rz /= rlen;
                                        (rx, ry, rz, (thickness - dist).max(0.0))
                                    } else {
                                        (0.0, 0.0, 1.0, thickness)
                                    }
                                } else if dist > 1e-5 {
                                    (dx / dist, dy / dist, dz / dist, (thickness - dist).max(0.0))
                                } else {
                                    (0.0, 0.0, 1.0, thickness)
                                };

                                let ab_sup = self.supported_below[a] && self.supported_below[b] && nz < -0.25;
                                let cd_sup = cd_on_floor || (self.supported_below[c] && self.supported_below[d] && nz > 0.25);
                                let m_ab = if ab_sup && !cd_sup { 0.0f32 } else { 1.0f32 };
                                let m_cd = if cd_sup { 0.0f32 } else { 1.0f32 };

                                let wa0 = 1.0 - s;
                                let wb0 = s;
                                let wc0 = 1.0 - t;
                                let wd0 = t;
                                let w_sum = m_ab * (wa0 * wa0 + wb0 * wb0) + m_cd * (wc0 * wc0 + wd0 * wd0);
                                if w_sum < 1e-5 {
                                    continue;
                                }
                                let lam = pen / w_sum;

                                if m_ab > 0.0 {
                                    self.x[a] += lam * m_ab * wa0 * nx;
                                    self.y[a] += lam * m_ab * wa0 * ny;
                                    self.z[a] += lam * m_ab * wa0 * nz;
                                    self.x[b] += lam * m_ab * wb0 * nx;
                                    self.y[b] += lam * m_ab * wb0 * ny;
                                    self.z[b] += lam * m_ab * wb0 * nz;
                                }
                                if m_cd > 0.0 {
                                    self.x[c] -= lam * m_cd * wc0 * nx;
                                    self.y[c] -= lam * m_cd * wc0 * ny;
                                    self.z[c] -= lam * m_cd * wc0 * nz;
                                    self.x[d] -= lam * m_cd * wd0 * nx;
                                    self.y[d] -= lam * m_cd * wd0 * ny;
                                    self.z[d] -= lam * m_cd * wd0 * nz;
                                }

                                for &vi in &[a, b, c, d] {
                                    if self.z[vi] < self.floor_z_cache[vi] {
                                        self.z[vi] = self.floor_z_cache[vi];
                                    }
                                }
                                self.edge_boxes[ei] = BBox3 {
                                    min_x: self.x[a].min(self.x[b]),
                                    max_x: self.x[a].max(self.x[b]),
                                    min_y: self.y[a].min(self.y[b]),
                                    max_y: self.y[a].max(self.y[b]),
                                    min_z: self.z[a].min(self.z[b]),
                                    max_z: self.z[a].max(self.z[b]),
                                };
                                self.edge_boxes[ej] = BBox3 {
                                    min_x: self.x[c].min(self.x[d]),
                                    max_x: self.x[c].max(self.x[d]),
                                    min_y: self.y[c].min(self.y[d]),
                                    max_y: self.y[c].max(self.y[d]),
                                    min_z: self.z[c].min(self.z[d]),
                                    max_z: self.z[c].max(self.z[d]),
                                };
                            }
                        }
                    }
                }
            }
        }
        let _ = lumps;
        true
    }

    // Project once into light space. Search one neighborhood per receiver
    // instead of repeatedly walking the same buckets at four ray heights.
    fn shadow_xy(&self, i: usize) -> (f32, f32) {
        (self.x[i] + self.z[i] * (0.34 / 0.82), self.y[i] + self.z[i] * (0.45 / 0.82))
    }

    fn build_shadow_hash(&mut self, hash_cell: f32) {
        self.clear_grid_heads();
        let inv_cell = 1.0 / hash_cell;
        for i in 0..XPBD_COUNT {
            if self.z[i] <= 2.2 {
                continue;
            }
            let (x, y) = self.shadow_xy(i);
            let gx = (x * inv_cell).floor() as i32;
            let gy = (y * inv_cell).floor() as i32;
            let h = hash_cell_coords(gx, gy);
            self.insert_grid_entry(h, i);
        }
    }

    pub fn fill_render_mesh(
        &mut self,
        vertices: &mut Vec<ClothVertex>,
        indices: &mut Vec<u32>,
        lumps: &[Lump],
    ) {
        vertices.resize(
            XPBD_COUNT,
            ClothVertex {
                pos: [0.0; 3],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0; 2],
                shade_ao: 0.0,
                front_ao: 0.0,
            },
        );

        // 1. Exact 1:1 triangulation matching self.triangles & self.bend_cons (zero collision/render diagonal mismatch!)
        let expected_idx_len = self.triangles.len() * 3;
        if indices.len() != expected_idx_len {
            indices.clear();
            indices.reserve(expected_idx_len);
            for &[a, b, c] in &self.triangles {
                indices.push(a as u32);
                indices.push(b as u32);
                indices.push(c as u32);
            }
        }

        // 2. Smooth area-weighted 3D normals directly from deformed triangles
        self.norm_x.fill(0.0);
        self.norm_y.fill(0.0);
        self.norm_z.fill(0.0);
        for tri in indices.chunks_exact(3) {
            let i0 = tri[0] as usize;
            let i1 = tri[1] as usize;
            let i2 = tri[2] as usize;
            let ux = self.x[i1] - self.x[i0];
            let uy = self.y[i1] - self.y[i0];
            let uz = self.z[i1] - self.z[i0];
            let vx = self.x[i2] - self.x[i0];
            let vy = self.y[i2] - self.y[i0];
            let vz = self.z[i2] - self.z[i0];
            let nx = uy * vz - uz * vy;
            let ny = uz * vx - ux * vz;
            let nz = ux * vy - uy * vx;
            for &vi in &[i0, i1, i2] {
                self.norm_x[vi] += nx;
                self.norm_y[vi] += ny;
                self.norm_z[vi] += nz;
            }
        }
        for i in 0..XPBD_COUNT {
            let len = (self.norm_x[i].powi(2) + self.norm_y[i].powi(2) + self.norm_z[i].powi(2)).sqrt();
            if len > 1e-5 {
                self.norm_x[i] /= len;
                self.norm_y[i] /= len;
                self.norm_z[i] /= len;
            } else {
                self.norm_x[i] = 0.0;
                self.norm_y[i] = 0.0;
                self.norm_z[i] = 1.0;
            }
        }

        // 3. Fast spatial-hash ray self-shadowing + concave-valley-only crease AO
        let max_z_any = self.z.iter().copied().fold(0.0f32, f32::max);
        let cell_spacing = self.cell_spacing();
        if max_z_any < 2.5 || self.carry.is_some() {
            self.ao_smooth.fill(0.0);
        } else {
            let hash_cell = (cell_spacing * 1.9).max(12.0);
            self.build_shadow_hash(hash_cell);
            let inv_cell = 1.0 / hash_cell;
            for r in 0..XPBD_ROWS {
                let r0 = r.saturating_sub(1);
                let r1 = (r + 1).min(XPBD_ROWS - 1);
                for c in 0..XPBD_COLS {
                    let c0 = c.saturating_sub(1);
                    let c1 = (c + 1).min(XPBD_COLS - 1);
                    let i = Self::idx(c, r);
                    let ci = c as i32;
                    let ri = r as i32;
                    let pz = self.z[i];
                    let (sx, sy) = self.shadow_xy(i);
                    let gx = (sx * inv_cell).floor() as i32;
                    let gy = (sy * inv_cell).floor() as i32;
                    let mut max_occ = 0.0f32;
                    for oy in -1..=1 {
                        for ox in -1..=1 {
                            let mut e = self.grid_heads[hash_cell_coords(gx + ox, gy + oy)];
                            while e >= 0 {
                                let entry = self.grid_entries[e as usize];
                                let j = entry.idx;
                                e = entry.next;
                                let dz = self.z[j] - pz;
                                let cj = (j % XPBD_COLS) as i32;
                                let rj = (j / XPBD_COLS) as i32;
                                if dz <= 2.2 || (ci - cj).abs() + (ri - rj).abs() < 3 {
                                    continue;
                                }
                                let (x, y) = self.shadow_xy(j);
                                let d2 = (x - sx).powi(2) + (y - sy).powi(2);
                                let radius = (cell_spacing * 1.25 + dz * 0.24).min(hash_cell);
                                if d2 < radius * radius {
                                    let t = 1.0 - d2.sqrt() / radius;
                                    let soft = t * t * (3.0 - 2.0 * t);
                                    let hw = ((dz - 2.2) / 4.0).min(1.0);
                                    let fade = 1.0 / (1.0 + 0.012 * (dz - 8.0).max(0.0));
                                    max_occ = max_occ.max(soft * hw * 0.72 * fade);
                                }
                            }
                        }
                    }

                    // Only darken concave valleys (never darken sunlit convex fold crests!)
                    let avg_nz = (self.z[Self::idx(c0, r)]
                        + self.z[Self::idx(c1, r)]
                        + self.z[Self::idx(c, r0)]
                        + self.z[Self::idx(c, r1)])
                        * 0.25;
                    let concavity = ((avg_nz - pz) / (cell_spacing * 0.35)).clamp(0.0, 1.0);
                    let crease_ao = concavity * (1.0 - self.norm_z[i].abs()).clamp(0.0, 1.0) * 0.28;
                    self.ao_raw[i] = (max_occ + crease_ao).clamp(0.0, 0.72);
                }
            }

            // Box-smooth AO once across grid neighbors
            for r in 0..XPBD_ROWS {
                for c in 0..XPBD_COLS {
                    let mut sum = 0.0f32;
                    let mut cnt = 0.0f32;
                    for dr in -1i32..=1 {
                        let rr = r as i32 + dr;
                        if rr < 0 || rr >= XPBD_ROWS as i32 {
                            continue;
                        }
                        for dc in -1i32..=1 {
                            let cc = c as i32 + dc;
                            if cc < 0 || cc >= XPBD_COLS as i32 {
                                continue;
                            }
                            sum += self.ao_raw[Self::idx(cc as usize, rr as usize)];
                            cnt += 1.0;
                        }
                    }
                    self.ao_smooth[Self::idx(c, r)] = sum / cnt.max(1.0);
                }
            }
        }

        // 4. Write final ClothVertex buffer & refresh projected screen AABB for O(1) WM_NCHITTEST
        let (cx, cy) = self.current_centroid();
        let mut pmin_x = f32::INFINITY;
        let mut pmin_y = f32::INFINITY;
        let mut pmax_x = f32::NEG_INFINITY;
        let mut pmax_y = f32::NEG_INFINITY;
        for r in 0..XPBD_ROWS {
            let v = r as f32 / (XPBD_ROWS - 1) as f32;
            for c in 0..XPBD_COLS {
                let u = c as f32 / (XPBD_COLS - 1) as f32;
                let i = Self::idx(c, r);
                let px = self.x[i];
                let py = self.y[i];
                let base_z = Self::eval_floor_z(px, py, lumps);
                let lump_ao = if base_z > 0.12 && base_z < 6.5 {
                    let t = (base_z / 6.5).clamp(0.0, 1.0);
                    4.0 * t * (1.0 - t) * 0.18
                } else {
                    0.0
                };
                let flat_z = self.z[i] + if self.z[i] <= base_z + 0.35 {
                    Self::settle_z(u, v) * 0.7
                } else {
                    0.0
                };
                let (sx, sy) = Self::project_screen_xy(px, py, flat_z, cx, cy);
                pmin_x = pmin_x.min(sx);
                pmin_y = pmin_y.min(sy);
                pmax_x = pmax_x.max(sx);
                pmax_y = pmax_y.max(sy);
                vertices[i] = ClothVertex {
                    pos: [px, py, flat_z],
                    normal: [self.norm_x[i], self.norm_y[i], self.norm_z[i]],
                    uv: [u, v],
                    shade_ao: self.ao_smooth[i],
                    front_ao: lump_ao,
                };
            }
        }
        self.proj_bounds = [pmin_x, pmin_y, pmax_x, pmax_y];
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    #[test]
    fn same_corner_path_is_consistent_across_frame_rates() {
        fn replay(hz: usize) -> XpbdCloth {
            let mut sim = XpbdCloth::new(80.0, 74.0, 480.0, 360.0, 0.0);
            sim.start_grab(556.0, 78.0, false);
            for frame in 1..=hz / 2 {
                let seconds = frame as f32 / hz as f32;
                sim.update_grab(556.0 - 480.0 * seconds, 78.0 + 360.0 * seconds);
                sim.step(1.0 / hz as f32, &[]);
            }
            assert!(sim.z[sim.grab_idx] > 28.0);
            sim.end_grab(&[]);
            for _ in 0..hz / 2 {
                sim.step(1.0 / hz as f32, &[]);
            }
            assert!(sim.max_fold_ratio() > 0.25);
            assert!(!sim.hit_test(550.0, 84.0));
            sim
        }
        let reference = replay(60);
        for hz in [30, 120] {
            let other = replay(hz);
            for i in 0..XPBD_COUNT {
                let error = (reference.x[i] - other.x[i])
                    .hypot(reference.y[i] - other.y[i])
                    .hypot(reference.z[i] - other.z[i]);
                assert!(error < 2.0, "vertex {i} at {hz} Hz deviated by {error}px");
            }
        }
    }

    #[test]
    fn removing_icon_wakes_the_rug_and_releases_its_bump() {
        let mut sim = XpbdCloth::new(0.0, 0.0, 480.0, 360.0, 0.0);
        let icon = Lump { x: 240.0, y: 180.0, radius: 34.0, height: 8.5 };
        sim.reset_flat(240.0, 180.0, 0.0, &[icon]);
        assert!(sim.is_idle());
        assert!(sim.z.iter().any(|&z| z > 8.0));
        sim.nudge_for_lumps(&[]);
        assert!(!sim.is_idle());
        for _ in 0..40 {
            sim.step(TICK, &[]);
        }
        assert!(sim.z.iter().all(|&z| z < 1.0));
    }

    #[test]
    fn off_grid_grab_survives_window_recenter_without_snapping() {
        let mut sim = XpbdCloth::new(80.0, 74.0, 480.0, 360.0, 0.0);
        sim.start_grab(556.0, 78.0, false);
        sim.step(TICK / 2.0, &[]);
        sim.shift_all(70.0, -42.0);
        sim.update_grab(486.0, 120.0);
        sim.step(TICK / 2.0, &[]);
        assert!(!sim.grab_moved);
        assert!(sim.z[sim.grab_idx] < 0.5);
    }
}
