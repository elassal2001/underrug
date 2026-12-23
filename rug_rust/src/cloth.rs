use bytemuck::{Pod, Zeroable};

use crate::cloth_xpbd::{XPBD_COLS, XPBD_ROWS, XpbdCloth};
use crate::config::AnimationMode;

pub const COLS: usize = 88;
pub const ROWS: usize = 68;
pub const MAX_DUST: usize = 420;
pub const FRINGE_SAMPLES: usize = 88;
pub const FRINGE_RINGS: usize = 4;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct ClothVertex {
    pub pos: [f32; 3],    // window-local (x, y) + height z
    pub normal: [f32; 3], // smooth 3D surface normal
    pub uv: [f32; 2],     // texture coordinates 0..1
    /// 0.0 = fully lit, 1.0 = deep shadow under the folded flap / crease
    pub shade_ao: f32,
    /// Subtle contact AO around desktop icon lumps under the front of the rug
    pub front_ao: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct DustVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],   // -1..1 quad coords
    pub alpha: f32,
    /// < 0.5 = crisp sunlit micro-speck, >= 0.5 = ultra-soft wispy powder cloud
    pub kind_seed: f32,
}

#[derive(Clone, Copy)]
pub struct Lump {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub height: f32,
}

struct DustParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    radius: f32,
    grow_rate: f32,
    life: f32,
    max_life: f32,
    is_wisp: bool,
    seed: f32,
}

struct FastRng(u32);
impl FastRng {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x & 0x00FF_FFFF) as f32 / 16_777_215.0
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.next_f32() * (hi - lo)
    }
}

pub struct ClothSim {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,

    pub indices: Vec<u32>,
    classic_indices: Vec<u32>,
    pub vertices: Vec<ClothVertex>,
    previous_mesh: Vec<ClothVertex>,
    solved_mesh: Vec<ClothVertex>,
    mesh_ticks: u32,
    pub fringe_indices: Vec<u32>,
    pub fringe_vertices: Vec<ClothVertex>,
    pub dust_vertices: Vec<DustVertex>,
    pub lumps: Vec<Lump>,

    pub mode: AnimationMode,
    pub xpbd: XpbdCloth,

    pub dust_enabled: bool,

    // Trial / paid gate (counts genuine peel lifts up to 3 when unpaid)
    pub trial_locked: bool,
    peel_counted_this_drag: bool,
    pub lift_just_counted: bool,
    pub lift_just_completed: bool,
    pub blocked_lift_attempt: bool,

    // Edge/corner fold state
    pub is_dragging: bool,
    pub is_pinned_open: bool,
    pub scripted_classic_active: bool,
    scripted_inward_dx: f32,
    scripted_inward_dy: f32,

    anchor_x: f32,
    anchor_y: f32,
    target_x: f32,
    target_y: f32,
    curr_x: f32,
    curr_y: f32,
    vel_x: f32,
    vel_y: f32,

    fold_amount: f32,
    prev_fold_amount: f32,
    peel_start_dist: f32,
    flap_lift_z: f32,

    // Carry / slide-from-center physics (critically-damped, natural grounded heavy wool)
    pub is_carrying: bool,
    grab_u: f32,         // normalized grab point U (0..1) inside the rug
    grab_v: f32,         // normalized grab point V (0..1) inside the rug
    carry_lift: f32,     // 0.0 = resting flat, 1.0 = gripped for moving
    carry_accum_dx: f32, // accumulated mouse delta per step
    carry_accum_dy: f32,
    carry_vel_x: f32,    // smoothed screen movement velocity (px/sec)
    carry_vel_y: f32,
    sway_x: f32,         // critically-damped trailing friction lag (max +/-14px)
    sway_y: f32,
    sway_vx: f32,
    sway_vy: f32,
    resize_pulse: f32,

    // Continuous free-angle rotation (Shift/Alt + Wheel) & subtle drag swing torque
    free_angle: f32,
    target_free_angle: f32,
    free_angle_vel: f32,
    swing_angle: f32,
    swing_vel: f32,

    // Tactile corner hover peek (subtle lift when hovering over a corner while flat)
    hover_corner: Option<u8>,
    hover_lift: [f32; 4],

    clock: f32,
    dust: Vec<DustParticle>,
    rng: FastRng,
}

impl ClothSim {
    pub fn new(left: f32, top: f32, width: f32, height: f32) -> Self {
        let idx = |c: usize, r: usize| (r * COLS + c) as u32;
        let mut indices = Vec::with_capacity((COLS - 1) * (ROWS - 1) * 6);
        for r in 0..(ROWS - 1) {
            for c in 0..(COLS - 1) {
                let tl = idx(c, r);
                let tr = tl + 1;
                let bl = tl + COLS as u32;
                let br = bl + 1;
                // Alternate quad diagonals to eliminate directional sawtooth along diagonal folds
                if (r + c) & 1 == 0 {
                    indices.push(tl);
                    indices.push(tr);
                    indices.push(br);
                    indices.push(tl);
                    indices.push(br);
                    indices.push(bl);
                } else {
                    indices.push(tl);
                    indices.push(tr);
                    indices.push(bl);
                    indices.push(tr);
                    indices.push(br);
                    indices.push(bl);
                }
            }
        }

        let vertices = vec![
            ClothVertex {
                pos: [0.0; 3],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0; 2],
                shade_ao: 0.0,
                front_ao: 0.0,
            };
            COLS * ROWS
        ];

        let mut fringe_indices = Vec::with_capacity(2 * (FRINGE_RINGS - 1) * (FRINGE_SAMPLES - 1) * 6);
        for side in 0..2 {
            let base = (side * FRINGE_RINGS * FRINGE_SAMPLES) as u32;
            for ring in 0..(FRINGE_RINGS - 1) {
                for i in 0..(FRINGE_SAMPLES - 1) {
                    let a = base + (ring * FRINGE_SAMPLES + i) as u32;
                    let b = a + 1;
                    let c = a + FRINGE_SAMPLES as u32;
                    let d = c + 1;
                    fringe_indices.push(a);
                    fringe_indices.push(b);
                    fringe_indices.push(d);
                    fringe_indices.push(a);
                    fringe_indices.push(d);
                    fringe_indices.push(c);
                }
            }
        }
        let fringe_vertices = vec![
            ClothVertex {
                pos: [0.0; 3],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0; 2],
                shade_ao: 0.0,
                front_ao: 0.0,
            };
            2 * FRINGE_RINGS * FRINGE_SAMPLES
        ];

        let classic_indices = indices.clone();
        let xpbd = XpbdCloth::new(left, top, width, height, 0.0);

        let mut sim = Self {
            left,
            top,
            width,
            height,
            indices,
            classic_indices,
            previous_mesh: Vec::new(),
            solved_mesh: Vec::new(),
            mesh_ticks: 1,
            vertices,
            fringe_indices,
            fringe_vertices,
            dust_vertices: Vec::with_capacity(MAX_DUST * 6),
            lumps: Vec::new(),
            mode: AnimationMode::Classic,
            xpbd,
            dust_enabled: true,
            trial_locked: false,
            peel_counted_this_drag: false,
            lift_just_counted: false,
            lift_just_completed: false,
            blocked_lift_attempt: false,
            is_dragging: false,
            is_pinned_open: false,
            scripted_classic_active: false,
            scripted_inward_dx: 1.0,
            scripted_inward_dy: 0.0,
            anchor_x: left + width,
            anchor_y: top + height,
            target_x: left + width,
            target_y: top + height,
            curr_x: left + width,
            curr_y: top + height,
            vel_x: 0.0,
            vel_y: 0.0,
            fold_amount: 0.0,
            prev_fold_amount: 0.0,
            peel_start_dist: 0.0,
            flap_lift_z: 10.5,
            is_carrying: false,
            grab_u: 0.5,
            grab_v: 0.5,
            carry_lift: 0.0,
            carry_accum_dx: 0.0,
            carry_accum_dy: 0.0,
            carry_vel_x: 0.0,
            carry_vel_y: 0.0,
            sway_x: 0.0,
            sway_y: 0.0,
            sway_vx: 0.0,
            sway_vy: 0.0,
            resize_pulse: 0.0,
            free_angle: 0.0,
            target_free_angle: 0.0,
            free_angle_vel: 0.0,
            swing_angle: 0.0,
            swing_vel: 0.0,
            hover_corner: None,
            hover_lift: [0.0; 4],
            clock: 0.0,
            dust: Vec::with_capacity(MAX_DUST),
            rng: FastRng(0xA531_9E47),
        };
        sim.rebuild_mesh();
        sim
    }

    #[inline]
    pub fn is_xpbd(&self) -> bool {
        self.mode == AnimationMode::RealisticCloth
    }

    #[inline]
    fn grid_cols(&self) -> usize {
        if self.is_xpbd() { XPBD_COLS } else { COLS }
    }

    #[inline]
    fn grid_rows(&self) -> usize {
        if self.is_xpbd() { XPBD_ROWS } else { ROWS }
    }

    pub fn set_animation_mode(&mut self, mode: AnimationMode) {
        if self.mode == mode {
            return;
        }
        let (cx, cy) = self.active_center();
        let ang = self.visual_angle();
        self.mode = mode;
        if mode == AnimationMode::RealisticCloth {
            self.is_dragging = false;
            self.is_pinned_open = false;
            self.scripted_classic_active = false;
            self.is_carrying = false;
            self.hover_corner = None;
            self.xpbd.rebuild_rest_geometry(self.width, self.height);
            self.xpbd.reset_flat(cx, cy, ang, &self.lumps);
        } else {
            self.xpbd.is_grabbing = false;
            self.xpbd.scripted_lift_active = false;
            self.xpbd.is_flattening = false;
            self.left = cx - self.width * 0.5;
            self.top = cy - self.height * 0.5;
            self.indices = self.classic_indices.clone();
            self.vertices.resize(
                COLS * ROWS,
                ClothVertex {
                    pos: [0.0; 3],
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                    shade_ao: 0.0,
                    front_ao: 0.0,
                },
            );
            self.resize_bounds(self.left, self.top, self.width, self.height);
            return;
        }
        self.rebuild_mesh();
    }

    pub fn active_center(&self) -> (f32, f32) {
        if self.is_xpbd() {
            self.xpbd.current_centroid()
        } else {
            (self.left + self.width * 0.5, self.top + self.height * 0.5)
        }
    }

    pub fn shift_window_space(&mut self, dx: f32, dy: f32) {
        self.left -= dx;
        self.top -= dy;
        self.anchor_x -= dx;
        self.anchor_y -= dy;
        self.target_x -= dx;
        self.target_y -= dy;
        self.curr_x -= dx;
        self.curr_y -= dy;
        self.xpbd.shift_all(dx, dy);
        for l in &mut self.lumps {
            l.x -= dx;
            l.y -= dy;
        }
        for p in &mut self.dust {
            p.x -= dx;
            p.y -= dy;
        }
        if self.is_xpbd() {
            self.rebuild_mesh();
            self.rebuild_dust_vertices();
        }
    }

    pub fn resize_bounds(&mut self, left: f32, top: f32, width: f32, height: f32) {
        self.left = left;
        self.top = top;
        self.width = width;
        self.height = height;
        self.is_dragging = false;
        self.is_pinned_open = false;
        self.anchor_x = left + width;
        self.anchor_y = top + height;
        self.target_x = self.anchor_x;
        self.target_y = self.anchor_y;
        self.curr_x = self.anchor_x;
        self.curr_y = self.anchor_y;
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        self.fold_amount = 0.0;
        self.sway_x = 0.0;
        self.sway_y = 0.0;
        self.sway_vx = 0.0;
        self.sway_vy = 0.0;
        if self.is_xpbd() {
            self.xpbd
                .update_scale_and_angle(width, height, self.visual_angle(), false);
        }
        self.rebuild_mesh();
    }

    /// Updates rug bounds smoothly during animated scaling without snapping fold state.
    pub fn update_bounds_animated(
        &mut self,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        scale_vel: f32,
    ) {
        self.left = left;
        self.top = top;
        self.width = width;
        self.height = height;
        if self.is_xpbd() {
            self.xpbd
                .update_scale_and_angle(width, height, self.visual_angle(), false);
        } else if !self.is_dragging && !self.is_pinned_open {
            self.anchor_x = left + width;
            self.anchor_y = top + height;
            self.target_x = self.anchor_x;
            self.target_y = self.anchor_y;
            self.curr_x = self.anchor_x;
            self.curr_y = self.anchor_y;
        }
        self.resize_pulse = (scale_vel * 0.65).clamp(-1.0, 1.0);
        self.rebuild_mesh();
    }

    pub fn trigger_settle_wave(&mut self, strength: f32) {
        self.resize_pulse = strength.clamp(-1.0, 1.0);
        self.spawn_edge_dust(8);
        self.rebuild_mesh();
    }

    pub fn is_idle(&self) -> bool {
        if self.is_xpbd() {
            return self.xpbd.is_idle()
                && (self.target_free_angle - self.free_angle).abs() < 0.0005
                && self.free_angle_vel.abs() < 0.001
                && self.dust.is_empty();
        }
        !self.is_dragging
            && !self.is_pinned_open
            && !self.scripted_classic_active
            && !self.is_carrying
            && self.fold_amount < 0.001
            && (self.flap_lift_z - 10.5).abs() < 0.05
            && self.carry_lift < 0.002
            && self.carry_vel_x.abs() < 0.5
            && self.carry_vel_y.abs() < 0.5
            && self.sway_x.abs() < 0.08
            && self.sway_y.abs() < 0.08
            && self.sway_vx.abs() < 0.2
            && self.sway_vy.abs() < 0.2
            && self.resize_pulse.abs() < 0.002
            && self.vel_x.abs() < 0.2
            && self.vel_y.abs() < 0.2
            && (self.target_free_angle - self.free_angle).abs() < 0.0005
            && self.free_angle_vel.abs() < 0.001
            && self.swing_angle.abs() < 0.0005
            && self.swing_vel.abs() < 0.001
            && (0..4).all(|i| {
                let target = if self.hover_corner == Some(i as u8) { 1.0 } else { 0.0 };
                (self.hover_lift[i] - target).abs() < 0.002
            })
            && self.dust.is_empty()
    }

    fn fold_geometry(raw_dist: f32) -> (f32, f32) {
        let taper = (raw_dist / 36.0).clamp(0.0, 1.0);
        let radius = ((18.0 + (raw_dist * 0.14).min(18.0)) * taper).max(1.0);
        let crease_pos = ((raw_dist * 0.5 + radius * 0.55) * taper).max(0.0);
        (radius, crease_pos)
    }

    /// Returns analytical fold geometry for pixel-perfect GPU shadows:
    /// (active, anchor_x, anchor_y, dir_x, dir_y, crease_pos, radius, carry_lift)
    pub fn fold_params(&self) -> (bool, f32, f32, f32, f32, f32, f32, f32) {
        let dx = self.curr_x - self.anchor_x;
        let dy = self.curr_y - self.anchor_y;
        let raw_dist = (dx * dx + dy * dy).sqrt();

        let center_x = self.left + self.width * 0.5;
        let center_y = self.top + self.height * 0.5;
        let inward_dot = dx * (center_x - self.anchor_x) + dy * (center_y - self.anchor_y);
        let active = raw_dist > 1.5 && inward_dot > 0.0;

        if !active {
            return (false, self.anchor_x, self.anchor_y, 1.0, 0.0, 0.0, 18.0, self.carry_lift);
        }
        let dir_x = dx / raw_dist;
        let dir_y = dy / raw_dist;
        let (radius, crease_pos) = Self::fold_geometry(raw_dist);
        (true, self.anchor_x, self.anchor_y, dir_x, dir_y, crease_pos, radius, self.carry_lift)
    }

    /// Returns carry sway & grab point for dynamic shadow synchronization:
    /// [sway_x, sway_y, grab_u, grab_v]
    pub fn carry_info(&self) -> [f32; 4] {
        [self.sway_x, self.sway_y, self.grab_u, self.grab_v]
    }

    /// Total visual rotation in radians (user free-angle + subtle drag swing).
    pub fn visual_angle(&self) -> f32 {
        self.free_angle + self.swing_angle
    }

    /// True when a visible fold is open or mid-animation closing (blocks accidental opposite-side peel).
    pub fn is_folding_or_closing(&self) -> bool {
        self.is_dragging || self.is_pinned_open || self.fold_amount > 0.06
    }

    /// True if (px, py) is near the folded-back flap tip so user can drag-adjust an open flap.
    pub fn is_near_pinned_flap_tip(&self, px: f32, py: f32) -> bool {
        if !self.is_pinned_open {
            return false;
        }
        let (lx, ly) = self.to_local(px, py);
        let dx = lx - self.curr_x;
        let dy = ly - self.curr_y;
        dx * dx + dy * dy <= 115.0 * 115.0
    }

    pub fn start_xpbd_grab(&mut self, px: f32, py: f32) {
        self.xpbd.release_scripted_lift();
        let blocked = self.xpbd.start_grab(px, py, self.trial_locked);
        if blocked {
            self.blocked_lift_attempt = true;
            return;
        }
        if self.xpbd.is_grabbing {
            let (gx, gy) = self.xpbd.grab_world_pos();
            self.spawn_realistic_dust(gx, gy, 0.0, 0.0, 7, 0.85);
        }
    }

    pub fn update_xpbd_grab(&mut self, px: f32, py: f32) {
        self.xpbd.update_grab(px, py);
    }

    pub fn end_xpbd_grab(&mut self) {
        let was_grab = self.xpbd.is_grabbing;
        let (gx, gy) = self.xpbd.grab_world_pos();
        self.xpbd.end_grab(&self.lumps);
        if was_grab {
            self.spawn_realistic_dust(gx, gy, 0.0, 8.0, 7, 0.9);
        }
    }

    pub fn adjust_free_angle(&mut self, delta_rad: f32) {
        self.target_free_angle += delta_rad;
    }

    pub fn set_target_free_angle(&mut self, angle_rad: f32) {
        self.target_free_angle = angle_rad;
    }

    pub fn reset_free_angle(&mut self) {
        self.target_free_angle = 0.0;
    }

    fn to_local(&self, px: f32, py: f32) -> (f32, f32) {
        let a = self.visual_angle();
        if a.abs() < 1e-4 {
            return (px, py);
        }
        let cx = self.left + self.width * 0.5;
        let cy = self.top + self.height * 0.5;
        let dx = px - cx;
        let dy = py - cy;
        let (s, c) = (-a).sin_cos();
        (cx + dx * c - dy * s, cy + dx * s + dy * c)
    }

    pub fn update_hover(&mut self, px: f32, py: f32) {
        if self.is_dragging || self.is_pinned_open || self.is_carrying || self.fold_amount > 0.04 {
            self.hover_corner = None;
            return;
        }
        let (lx, ly) = self.to_local(px, py);
        let u = (lx - self.left) / self.width.max(1.0);
        let v = (ly - self.top) / self.height.max(1.0);
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            self.hover_corner = None;
            return;
        }
        let cz = 0.28;
        self.hover_corner = if u < cz && v < cz {
            Some(0)
        } else if u > 1.0 - cz && v < cz {
            Some(1)
        } else if u < cz && v > 1.0 - cz {
            Some(2)
        } else if u > 1.0 - cz && v > 1.0 - cz {
            Some(3)
        } else {
            None
        };
    }

    pub fn clear_hover(&mut self) {
        self.hover_corner = None;
    }

    pub fn set_lumps_from_desktop_icons(&mut self, icons: &[(f32, f32)]) -> bool {
        let mut new_lumps = Vec::new();
        let margin = 18.0;
        if self.is_xpbd() {
            let (min_x, min_y, max_x, max_y) = self.xpbd.bounding_box();
            for &(ix, iy) in icons {
                if ix >= min_x - margin
                    && ix <= max_x + margin
                    && iy >= min_y - margin
                    && iy <= max_y + margin
                {
                    new_lumps.push(Lump {
                        x: ix,
                        y: iy,
                        radius: 34.0,
                        height: 8.5,
                    });
                }
            }
            let same = new_lumps.len() == self.lumps.len()
                && new_lumps.iter().zip(self.lumps.iter()).all(|(a, b)| {
                    (a.x - b.x).abs() < 0.25 && (a.y - b.y).abs() < 0.25
                });
            if same {
                return false;
            }
            self.lumps = new_lumps;
            self.xpbd.nudge_for_lumps(&self.lumps);
        } else {
            for &(raw_x, raw_y) in icons {
                let (ix, iy) = self.to_local(raw_x, raw_y);
                if ix >= self.left + margin
                    && ix <= self.left + self.width - margin
                    && iy >= self.top + margin
                    && iy <= self.top + self.height - margin
                {
                    new_lumps.push(Lump {
                        x: ix,
                        y: iy,
                        radius: 34.0,
                        height: 8.5,
                    });
                }
            }
            let same = new_lumps.len() == self.lumps.len()
                && new_lumps.iter().zip(self.lumps.iter()).all(|(a, b)| {
                    (a.x - b.x).abs() < 0.25 && (a.y - b.y).abs() < 0.25
                });
            if same {
                return false;
            }
            self.lumps = new_lumps;
        }
        self.rebuild_mesh();
        true
    }

    /// Tight active vertical pixel band [y0, y1) covering deformed cloth, perspective, fringes, soft shadow & dust.
    pub fn active_render_y_band(&self, win_h: u32) -> (u32, u32) {
        if win_h == 0 {
            return (0, 0);
        }
        if !self.is_xpbd() {
            return (0, win_h);
        }
        // Include the interpolated surface and projected mesh shadow using
        // the same projection as shader.wgsl, plus room for the blur kernel.
        let (_, cy) = self.active_center();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for v in self.vertices.iter().chain(&self.fringe_vertices) {
            let [_, y, z] = v.pos;
            let visible = y + ((y - cy) * 0.00042 - 0.24) * z;
            min_y = min_y.min(visible).min(y);
            max_y = max_y.max(visible).max(y + 5.0 + 0.36 * z);
        }
        for dv in &self.dust_vertices {
            min_y = min_y.min(dv.pos[1]);
            max_y = max_y.max(dv.pos[1]);
        }
        let y0 = (min_y - 32.0).floor().max(0.0) as u32;
        let y1 = ((max_y + 32.0).ceil() as u32).min(win_h);
        if y0 >= y1 {
            (0, win_h)
        } else {
            (y0, y1)
        }
    }

    pub fn is_center_move_zone(&self, px: f32, py: f32) -> bool {
        if self.is_pinned_open || self.is_dragging {
            return false;
        }
        let (lx, ly) = self.to_local(px, py);
        let u = (lx - self.left) / self.width;
        let v = (ly - self.top) / self.height;
        u > 0.24 && u < 0.76 && v > 0.22 && v < 0.78
    }

    pub fn hit_test(&self, px: f32, py: f32) -> bool {
        if self.is_xpbd() {
            return self.xpbd.hit_test(px, py);
        }
        if px < self.left - 180.0
            || px > self.left + self.width + 180.0
            || py < self.top - 180.0
            || py > self.top + self.height + 180.0
        {
            return false;
        }
        let thresh_sq = 16.0 * 16.0;
        for r in (0..ROWS).step_by(2) {
            for c in (0..COLS).step_by(2) {
                let v = &self.vertices[r * COLS + c];
                let sx = v.pos[0];
                let sy = v.pos[1] - v.pos[2] * 0.24;
                let dx = sx - px;
                let dy = sy - py;
                if dx * dx + dy * dy <= thresh_sq {
                    return true;
                }
            }
        }
        false
    }

    // ---- Grounded, critically-damped heavy-rug carry (triggered by direct center drag) ----
    pub fn start_carry(&mut self, px: f32, py: f32) {
        let (lx, ly) = self.to_local(px, py);
        self.is_carrying = true;
        self.hover_corner = None;
        self.grab_u = ((lx - self.left) / self.width.max(1.0)).clamp(0.18, 0.82);
        self.grab_v = ((ly - self.top) / self.height.max(1.0)).clamp(0.18, 0.82);
        self.carry_accum_dx = 0.0;
        self.carry_accum_dy = 0.0;
        self.carry_vel_x = 0.0;
        self.carry_vel_y = 0.0;
        // Subtle dust whisper around edges as rug lifts slightly off the desktop
        self.spawn_edge_dust(6);
    }

    pub fn push_carry_delta(&mut self, dx: f32, dy: f32) {
        let a = self.visual_angle();
        let (ldx, ldy) = if a.abs() > 1e-4 {
            let (s, c) = (-a).sin_cos();
            (dx * c - dy * s, dx * s + dy * c)
        } else {
            (dx, dy)
        };
        self.carry_accum_dx += ldx;
        self.carry_accum_dy += ldy;
        let speed = dx.hypot(dy);
        if speed > 3.5 && self.rng.next_f32() < 0.35 {
            self.spawn_edge_dust(2);
        }
    }

    pub fn end_carry(&mut self) {
        if !self.is_carrying {
            return;
        }
        self.is_carrying = false;
        self.carry_accum_dx = 0.0;
        self.carry_accum_dy = 0.0;
        // Soft dust puff around perimeter when the heavy rug settles back onto the floor
        self.spawn_edge_dust(10);
    }

    // ---- Edge / corner cylindrical carpet peel ----
    pub fn start_scripted_lift(
        &mut self,
        edge_x: f32,
        edge_y: f32,
        inward_dx: f32,
        inward_dy: f32,
    ) {
        if self.is_xpbd() {
            self.xpbd
                .start_scripted_lift(edge_x, edge_y, inward_dx, inward_dy);
            return;
        }
        let (lx, ly) = self.to_local(edge_x, edge_y);
        let ax = lx.clamp(self.left, self.left + self.width);
        let ay = ly.clamp(self.top, self.top + self.height);
        let len = inward_dx.hypot(inward_dy);
        let (nx, ny) = if len > 1e-4 {
            (inward_dx / len, inward_dy / len)
        } else {
            let cx = self.left + self.width * 0.5;
            let cy = self.top + self.height * 0.5;
            let d = (cx - ax).hypot(cy - ay).max(1.0);
            ((cx - ax) / d, (cy - ay) / d)
        };
        self.is_dragging = false;
        self.is_pinned_open = false;
        self.peel_counted_this_drag = false;
        self.anchor_x = ax;
        self.anchor_y = ay;
        self.curr_x = ax;
        self.curr_y = ay;
        self.target_x = ax;
        self.target_y = ay;
        self.scripted_inward_dx = nx;
        self.scripted_inward_dy = ny;
        self.scripted_classic_active = true;
    }

    pub fn update_scripted_lift(&mut self, lift_z: f32, inward_pull_px: f32) {
        if self.is_xpbd() {
            self.xpbd.update_scripted_lift(lift_z, inward_pull_px);
            return;
        }
        if !self.scripted_classic_active {
            return;
        }
        let max_pull = self.width.min(self.height) * 0.45;
        let pull = (inward_pull_px + lift_z * 1.15).clamp(0.0, max_pull);
        self.target_x = self.anchor_x + self.scripted_inward_dx * pull;
        self.target_y = self.anchor_y + self.scripted_inward_dy * pull;
    }

    pub fn release_scripted_lift(&mut self) {
        if self.is_xpbd() {
            if self.xpbd.scripted_lift_active {
                let pos = self.xpbd.scripted_lift_screen_pos();
                self.xpbd.release_scripted_lift();
                if let Some((sx, sy)) = pos {
                    self.spawn_sweep_dust(sx, sy, 0.0, 1.0, 1.25);
                }
            }
            return;
        }
        if self.scripted_classic_active {
            self.scripted_classic_active = false;
            self.target_x = self.anchor_x;
            self.target_y = self.anchor_y;
            self.spawn_sweep_dust(self.anchor_x, self.anchor_y, -self.scripted_inward_dx, -self.scripted_inward_dy, 1.2);
        }
    }

    pub fn scripted_lift_screen_pos(&self) -> Option<(f32, f32)> {
        if self.is_xpbd() {
            return self.xpbd.scripted_lift_screen_pos();
        }
        if !self.scripted_classic_active {
            return None;
        }
        let a = self.visual_angle();
        let (s, c) = a.sin_cos();
        let cx = self.left + self.width * 0.5;
        let cy = self.top + self.height * 0.5;
        let dx = self.curr_x - cx;
        let dy = self.curr_y - cy;
        Some((cx + dx * c - dy * s, cy + dx * s + dy * c))
    }

    #[allow(dead_code)]
    pub fn is_scripted_lifting(&self) -> bool {
        if self.is_xpbd() {
            self.xpbd.scripted_lift_active
        } else {
            self.scripted_classic_active
        }
    }

    /// Spawns directional wispy dust & sunlit micro-specks driven by the broom stroke.
    pub fn spawn_sweep_dust(
        &mut self,
        origin_x: f32,
        origin_y: f32,
        dir_x: f32,
        dir_y: f32,
        intensity: f32,
    ) {
        let len = dir_x.hypot(dir_y);
        let (nx, ny) = if len > 1e-4 {
            (dir_x / len, dir_y / len)
        } else {
            (0.0, -1.0)
        };
        let scale = intensity.clamp(0.4, 2.0);
        let count = (6.0 * scale).round() as usize;
        self.spawn_realistic_dust(origin_x, origin_y, nx * 85.0 * scale, ny * 65.0 * scale, count, scale);
    }

    pub fn start_peel(&mut self, px: f32, py: f32) {
        self.scripted_classic_active = false;
        if self.trial_locked {
            self.blocked_lift_attempt = true;
            return;
        }
        self.hover_corner = None;
        let (px, py) = self.to_local(px, py);
        if self.is_pinned_open {
            self.peel_start_dist = (self.curr_x - self.anchor_x).hypot(self.curr_y - self.anchor_y);
            self.is_dragging = true;
            self.is_pinned_open = false;
            self.target_x = px;
            self.target_y = py;
            return;
        }

        self.peel_start_dist = 0.0;
        self.peel_counted_this_drag = false;

        let u = ((px - self.left) / self.width).clamp(0.0, 1.0);
        let v = ((py - self.top) / self.height).clamp(0.0, 1.0);

        let dl = u;
        let dr = 1.0 - u;
        let dt = v;
        let db = 1.0 - v;

        let corner_zone = 0.34;
        let (ax, ay) = if dl < corner_zone && dt < corner_zone {
            (self.left, self.top)
        } else if dr < corner_zone && dt < corner_zone {
            (self.left + self.width, self.top)
        } else if dl < corner_zone && db < corner_zone {
            (self.left, self.top + self.height)
        } else if dr < corner_zone && db < corner_zone {
            (self.left + self.width, self.top + self.height)
        } else {
            let m = dl.min(dr).min(dt).min(db);
            if (m - dl).abs() < 1e-4 {
                (self.left, py.clamp(self.top, self.top + self.height))
            } else if (m - dr).abs() < 1e-4 {
                (self.left + self.width, py.clamp(self.top, self.top + self.height))
            } else if (m - dt).abs() < 1e-4 {
                (px.clamp(self.left, self.left + self.width), self.top)
            } else {
                (px.clamp(self.left, self.left + self.width), self.top + self.height)
            }
        };

        // If visibly closing from a DIFFERENT side, finish closing instead of opening the opposite side!
        let same_anchor = (ax - self.anchor_x).hypot(ay - self.anchor_y) <= 24.0;
        if self.fold_amount > 0.06 && !same_anchor {
            self.flatten();
            return;
        }

        if !same_anchor || self.fold_amount < 0.01 {
            self.anchor_x = ax;
            self.anchor_y = ay;
            self.curr_x = ax;
            self.curr_y = ay;
            self.vel_x = 0.0;
            self.vel_y = 0.0;
        }
        self.target_x = px;
        self.target_y = py;
        self.is_dragging = true;
        self.is_pinned_open = false;

        self.spawn_realistic_dust(ax, ay, 0.0, 0.0, 10, 0.9);
    }

    pub fn update_peel(&mut self, px: f32, py: f32) {
        if !self.is_dragging {
            return;
        }
        let (px, py) = self.to_local(px, py);
        // Keep fold smoothly inside the generous layered canvas (NEVER clips!)
        let diag = (self.width * self.width + self.height * self.height).sqrt();
        let max_pull = diag * 1.18;
        let dx = px - self.anchor_x;
        let dy = py - self.anchor_y;
        let center_x = self.left + self.width * 0.5;
        let center_y = self.top + self.height * 0.5;
        let inward_dot = dx * (center_x - self.anchor_x) + dy * (center_y - self.anchor_y);
        if inward_dot <= 0.0 {
            // Pushed past the corner while closing -> clamp cleanly to flat anchor!
            self.target_x = self.anchor_x;
            self.target_y = self.anchor_y;
            return;
        }
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > max_pull && dist > 1e-4 {
            let s = max_pull / dist;
            self.target_x = self.anchor_x + dx * s;
            self.target_y = self.anchor_y + dy * s;
        } else {
            self.target_x = px;
            self.target_y = py;
        }
    }

    pub fn end_peel(&mut self) {
        if !self.is_dragging {
            return;
        }
        self.is_dragging = false;

        if self.peel_counted_this_drag {
            self.lift_just_completed = true;
        }

        let dx = self.curr_x - self.anchor_x;
        let dy = self.curr_y - self.anchor_y;
        let dist = (dx * dx + dy * dy).sqrt();
        // If re-grabbed an open flap and pulled it toward closed, ALWAYS flatten decisively!
        let pulled_toward_close = self.peel_start_dist > 0.0 && dist < self.peel_start_dist - 16.0;
        self.peel_start_dist = 0.0;
        if !self.trial_locked && !pulled_toward_close && dist > self.width.min(self.height) * 0.30 {
            self.is_pinned_open = true;
            self.target_x = self.curr_x;
            self.target_y = self.curr_y;
        } else {
            self.flatten();
        }
    }

    pub fn flatten(&mut self) {
        if self.is_xpbd() {
            self.xpbd.flatten();
            let (cx, cy) = self.active_center();
            self.spawn_realistic_dust(cx, cy, 0.0, 0.0, 14, 1.0);
            return;
        }
        let was_open = self.fold_amount > 0.08;
        self.is_dragging = false;
        self.is_pinned_open = false;
        self.scripted_classic_active = false;
        self.peel_counted_this_drag = false;
        self.target_x = self.anchor_x;
        self.target_y = self.anchor_y;
        if was_open {
            let dir_x = (self.anchor_x - (self.left + self.width * 0.5)).signum();
            let dir_y = (self.anchor_y - (self.top + self.height * 0.5)).signum();
            self.spawn_realistic_dust(
                self.anchor_x,
                self.anchor_y,
                dir_x * 42.0,
                dir_y * 36.0,
                22,
                1.15,
            );
        }
    }

    fn spawn_edge_dust(&mut self, count: usize) {
        if !self.dust_enabled {
            return;
        }
        for _ in 0..count {
            let side = (self.rng.next_f32() * 4.0) as u32;
            let (ox, oy, bx, by) = match side {
                0 => (self.left + self.rng.range(0.0, self.width), self.top, 0.0, -24.0),
                1 => (self.left + self.rng.range(0.0, self.width), self.top + self.height, 0.0, 24.0),
                2 => (self.left, self.top + self.rng.range(0.0, self.height), -24.0, 0.0),
                _ => (self.left + self.width, self.top + self.rng.range(0.0, self.height), 24.0, 0.0),
            };
            self.spawn_realistic_dust(ox, oy, bx, by, 1, 0.85);
        }
    }

    /// Spawns a photorealistic mix of:
    /// 1) Ultra-fine sunlit micro-specks (0.9..2.2px) drifting lazily in the air
    /// 2) Very subtle, translucent wispy powder puffs (low alpha, noisy edges)
    fn spawn_realistic_dust(
        &mut self,
        origin_x: f32,
        origin_y: f32,
        bias_vx: f32,
        bias_vy: f32,
        count: usize,
        scale: f32,
    ) {
        if !self.dust_enabled {
            return;
        }
        for _ in 0..count {
            if self.dust.len() >= MAX_DUST {
                self.dust.remove(0);
            }
            // 75% tiny sharp micro-specks + 25% ultra-faint wispy powder puffs
            let is_wisp = self.rng.next_f32() < 0.25;
            let angle = self.rng.range(0.0, std::f32::consts::TAU);
            let speed = if is_wisp {
                self.rng.range(12.0, 38.0) * scale
            } else {
                self.rng.range(18.0, 68.0) * scale
            };
            let max_life = if is_wisp {
                self.rng.range(0.55, 1.15)
            } else {
                self.rng.range(0.85, 1.95)
            };

            self.dust.push(DustParticle {
                x: origin_x + self.rng.range(-22.0, 22.0),
                y: origin_y + self.rng.range(-22.0, 22.0),
                vx: angle.cos() * speed + bias_vx * self.rng.range(0.5, 1.1),
                vy: angle.sin() * speed + bias_vy * self.rng.range(0.5, 1.1) - 6.0,
                radius: if is_wisp {
                    self.rng.range(7.0, 15.0) * scale
                } else {
                    self.rng.range(1.0, 2.3)
                },
                grow_rate: if is_wisp { 14.0 } else { 0.15 },
                life: max_life,
                max_life,
                is_wisp,
                seed: self.rng.range(0.0, 100.0),
            });
        }
    }

    fn floor_z(&self, x: f32, y: f32) -> f32 {
        let mut h = 0.0f32;
        for l in &self.lumps {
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

    /// Subtle organic heavy-carpet floor-settle undulations (0 at borders/corners, ~0..1.7px across interior)
    /// so resting rugs catch realistic 3D studio light gradients rather than looking dead-flat 2D.
    fn settle_z(u: f32, v: f32) -> f32 {
        let edge_fade = (u * (1.0 - u) * 4.0) * (v * (1.0 - v) * 4.0);
        let wave1 = (u * std::f32::consts::PI * 2.2 + 0.6).sin()
            * (v * std::f32::consts::PI * 1.8 + 0.4).cos();
        let wave2 = (u * std::f32::consts::PI * 4.1 - v * std::f32::consts::PI * 2.7).sin();
        edge_fade * (0.95 + 0.55 * wave1 + 0.25 * wave2).max(0.0)
    }

    pub fn step(&mut self, raw_dt: f32) {
        let dt = raw_dt.clamp(0.002, 0.025);
        self.clock += dt;

        if self.is_xpbd() {
            // Smooth free-angle rotation spring (used by Alt+Drag / Wheel)
            let angle_diff = self.target_free_angle - self.free_angle;
            if angle_diff.abs() > 0.0005 || self.free_angle_vel.abs() > 0.001 {
                let acc = angle_diff * 160.0 - self.free_angle_vel * 22.0;
                self.free_angle_vel += acc * dt;
                self.free_angle += self.free_angle_vel * dt;
                if (self.target_free_angle - self.free_angle).abs() < 0.0005
                    && self.free_angle_vel.abs() < 0.001
                {
                    self.free_angle = self.target_free_angle;
                    self.free_angle_vel = 0.0;
                }
                self.xpbd
                    .update_scale_and_angle(self.width, self.height, self.visual_angle(), false);
            }

            let carrying = self.xpbd.carrying();
            let (ticks, fraction) = self.xpbd.step(raw_dt, &self.lumps);

            if self.xpbd.lift_just_counted {
                self.xpbd.lift_just_counted = false;
                self.lift_just_counted = true;
            }
            if self.xpbd.lift_just_completed {
                self.xpbd.lift_just_completed = false;
                self.lift_just_completed = true;
            }

            let speed = self.xpbd.grab_motion_speed();
            if speed > 180.0 && self.rng.next_f32() < 0.28 {
                let (gx, gy) = self.xpbd.grab_world_pos();
                self.spawn_realistic_dust(gx, gy, 0.0, 0.0, 2, 0.75);
            }

            let clock = self.clock;
            self.dust.retain_mut(|p| {
                p.life -= dt;
                if p.life <= 0.0 {
                    return false;
                }
                let turb_x = (clock * 3.1 + p.seed).sin() * 10.0;
                let turb_y = (clock * 2.4 + p.seed * 1.7).cos() * 8.0;
                p.x += (p.vx + turb_x) * dt;
                p.y += (p.vy + turb_y) * dt;
                let drag = if p.is_wisp { (-3.2 * dt).exp() } else { (-2.0 * dt).exp() };
                p.vx *= drag;
                p.vy = p.vy * drag - 4.0 * dt;
                p.radius += p.grow_rate * dt;
                true
            });

            if carrying {
                // The carry spring is sampled at display rate, with no queued tick.
                self.rebuild_mesh();
            } else {
                self.present_xpbd(ticks, fraction);
            }
            self.rebuild_dust_vertices();
            return;
        }

        // 1. Update carry lift & heavy, taut carpet inertial sway when moving from center
        let target_lift = if self.is_carrying { 1.0 } else { 0.0 };
        let lift_rate = if self.is_carrying { 15.0 } else { 11.0 };
        self.carry_lift += (target_lift - self.carry_lift) * (1.0 - (-lift_rate * dt).exp());
        if !self.is_carrying && self.carry_lift < 0.002 {
            self.carry_lift = 0.0;
        }

        // Smooth gravity settle for the folded corner tip when released (10.5px clears thickness cleanly)
        let target_flap_z = if self.is_dragging {
            22.0 + (self.fold_amount * 14.0).min(16.0)
        } else {
            10.5
        };
        self.flap_lift_z += (target_flap_z - self.flap_lift_z) * (10.0 * dt).min(1.0);
        if !self.is_dragging && (self.flap_lift_z - 10.5).abs() < 0.05 {
            self.flap_lift_z = 10.5;
        }

        // Critically-damped heavy-carpet friction lag (zero bounce, zero synthetic wave wobble)
        let inst_vx = (self.carry_accum_dx / dt).clamp(-2200.0, 2200.0);
        let inst_vy = (self.carry_accum_dy / dt).clamp(-2200.0, 2200.0);
        self.carry_accum_dx = 0.0;
        self.carry_accum_dy = 0.0;

        if self.is_carrying {
            let alpha = 1.0 - (-22.0 * dt).exp();
            self.carry_vel_x += (inst_vx - self.carry_vel_x) * alpha;
            self.carry_vel_y += (inst_vy - self.carry_vel_y) * alpha;
        } else {
            let decay = (-16.0 * dt).exp();
            self.carry_vel_x *= decay;
            self.carry_vel_y *= decay;
            if self.carry_vel_x.abs() < 0.5 {
                self.carry_vel_x = 0.0;
            }
            if self.carry_vel_y.abs() < 0.5 {
                self.carry_vel_y = 0.0;
            }
        }

        // Tasteful, natural heavy-carpet sway (+35% livelier while keeping zero rubbery bounce)
        let target_sway_x = (-self.carry_vel_x * 0.022).clamp(-20.0, 20.0);
        let target_sway_y = (-self.carry_vel_y * 0.022).clamp(-20.0, 20.0);
        let sax = (target_sway_x - self.sway_x) * 195.0 - self.sway_vx * 25.0;
        let say = (target_sway_y - self.sway_y) * 195.0 - self.sway_vy * 25.0;
        self.sway_vx += sax * dt;
        self.sway_vy += say * dt;
        self.sway_x += self.sway_vx * dt;
        self.sway_y += self.sway_vy * dt;

        if !self.is_carrying
            && self.sway_x.abs() < 0.08
            && self.sway_y.abs() < 0.08
            && self.sway_vx.abs() < 0.2
            && self.sway_vy.abs() < 0.2
        {
            self.sway_x = 0.0;
            self.sway_y = 0.0;
            self.sway_vx = 0.0;
            self.sway_vy = 0.0;
        }

        // Smooth free-angle rotation spring
        let angle_diff = self.target_free_angle - self.free_angle;
        if angle_diff.abs() > 0.0005 || self.free_angle_vel.abs() > 0.001 {
            let acc = angle_diff * 160.0 - self.free_angle_vel * 22.0;
            self.free_angle_vel += acc * dt;
            self.free_angle += self.free_angle_vel * dt;
            if (self.target_free_angle - self.free_angle).abs() < 0.0005
                && self.free_angle_vel.abs() < 0.001
            {
                self.free_angle = self.target_free_angle;
                self.free_angle_vel = 0.0;
            }
        }

        // Subtle off-center drag rotational swing (+/-1.8 deg max, critically damped)
        let target_swing = if self.is_carrying {
            let rx = (self.grab_u - 0.5) * 2.0;
            let ry = (self.grab_v - 0.5) * 2.0;
            let torque = rx * (-self.carry_vel_y) - ry * (-self.carry_vel_x);
            (torque * 0.000048).clamp(-0.032, 0.032)
        } else {
            0.0
        };
        let swing_acc = (target_swing - self.swing_angle) * 175.0 - self.swing_vel * 24.5;
        self.swing_vel += swing_acc * dt;
        self.swing_angle += self.swing_vel * dt;
        if !self.is_carrying && self.swing_angle.abs() < 0.0005 && self.swing_vel.abs() < 0.001 {
            self.swing_angle = 0.0;
            self.swing_vel = 0.0;
        }

        // Smooth tactile corner hover-peek easing
        let hover_rate = 1.0 - (-14.0 * dt).exp();
        for i in 0..4 {
            let target = if self.hover_corner == Some(i as u8) { 1.0 } else { 0.0 };
            self.hover_lift[i] += (target - self.hover_lift[i]) * hover_rate;
            if (self.hover_lift[i] - target).abs() < 0.002 {
                self.hover_lift[i] = target;
            }
        }

        self.resize_pulse *= (-8.5 * dt).exp();
        if self.resize_pulse.abs() < 0.002 {
            self.resize_pulse = 0.0;
        }

        // 2. Critically-damped heavy-carpet fold spring (crisp, decisive one-shot flatten!)
        let (stiffness, damping) = if self.is_dragging || self.scripted_classic_active {
            (215.0f32, 29.5f32)
        } else if self.is_pinned_open {
            (105.0f32, 20.5f32)
        } else {
            (210.0f32, 29.0f32)
        };

        // Sub-step if raw_dt is large so spring integration stays stable without slow-motion clamping
        let clamped_dt = raw_dt.clamp(0.002, 0.05);
        let substeps = if clamped_dt > 0.022 { 2 } else { 1 };
        let sub_dt = clamped_dt / substeps as f32;
        for _ in 0..substeps {
            let ax = (self.target_x - self.curr_x) * stiffness - self.vel_x * damping;
            let ay = (self.target_y - self.curr_y) * stiffness - self.vel_y * damping;
            self.vel_x += ax * sub_dt;
            self.vel_y += ay * sub_dt;
            self.curr_x += self.vel_x * sub_dt;
            self.curr_y += self.vel_y * sub_dt;
        }

        if !self.is_dragging && !self.is_pinned_open && !self.scripted_classic_active {
            let dist_sq = (self.curr_x - self.anchor_x).powi(2)
                + (self.curr_y - self.anchor_y).powi(2);
            if dist_sq < 0.5 && (self.vel_x * self.vel_x + self.vel_y * self.vel_y) < 9.0 {
                self.curr_x = self.anchor_x;
                self.curr_y = self.anchor_y;
                self.vel_x = 0.0;
                self.vel_y = 0.0;
            }
        }

        let pull_dx = self.curr_x - self.anchor_x;
        let pull_dy = self.curr_y - self.anchor_y;
        let pull_dist = (pull_dx * pull_dx + pull_dy * pull_dy).sqrt();
        self.prev_fold_amount = self.fold_amount;
        self.fold_amount = (pull_dist / self.width.min(self.height).max(1.0)).clamp(0.0, 1.5);

        if self.is_dragging && !self.peel_counted_this_drag && self.fold_amount >= 0.16 {
            self.peel_counted_this_drag = true;
            self.lift_just_counted = true;
        }

        // Spawn fine realistic dust along the crease when actively moving the fold
        let fold_speed = ((self.fold_amount - self.prev_fold_amount).abs() / dt).min(10.0);
        if fold_speed > 0.25 && self.fold_amount > 0.02 {
            let fold_mid_x = (self.anchor_x + self.curr_x) * 0.5;
            let fold_mid_y = (self.anchor_y + self.curr_y) * 0.5;
            let (nx, ny) = if pull_dist > 1.0 {
                (pull_dx / pull_dist, pull_dy / pull_dist)
            } else {
                (1.0, 0.0)
            };
            let perp_x = -ny;
            let perp_y = nx;
            let along = self.rng.range(-80.0, 80.0) * self.fold_amount.min(0.8);
            let px = (fold_mid_x + perp_x * along).clamp(self.left, self.left + self.width);
            let py = (fold_mid_y + perp_y * along).clamp(self.top, self.top + self.height);
            let count = if fold_speed > 1.3 { 3 } else { 1 };
            self.spawn_realistic_dust(px, py, -nx * 20.0, -ny * 20.0, count, 0.8);
        }

        // Update dust particles with gentle turbulent air currents (looks like real sunlit dust!)
        let clock = self.clock;
        self.dust.retain_mut(|p| {
            p.life -= dt;
            if p.life <= 0.0 {
                return false;
            }
            let turb_x = (clock * 3.1 + p.seed).sin() * 10.0;
            let turb_y = (clock * 2.4 + p.seed * 1.7).cos() * 8.0;
            p.x += (p.vx + turb_x) * dt;
            p.y += (p.vy + turb_y) * dt;
            let drag = if p.is_wisp { (-3.2 * dt).exp() } else { (-2.0 * dt).exp() };
            p.vx *= drag;
            p.vy = p.vy * drag - 4.0 * dt;
            p.radius += p.grow_rate * dt;
            true
        });

        self.rebuild_mesh();
        self.rebuild_dust_vertices();
    }

    // Interpolate only the display mesh. Collision and picking always use
    // solved positions. On faster displays intermediate frames need no
    // additional solver or shadow pass.
    fn present_xpbd(&mut self, ticks: u32, fraction: f32) {
        if self.solved_mesh.is_empty() {
            self.solved_mesh.clone_from(&self.vertices);
            self.previous_mesh.clone_from(&self.vertices);
        }
        if ticks > 0 {
            std::mem::swap(&mut self.previous_mesh, &mut self.solved_mesh);
            self.xpbd.fill_render_mesh(&mut self.solved_mesh, &mut self.indices, &self.lumps);
            self.mesh_ticks = ticks;
        }
        let t = if self.xpbd.is_idle() {
            // Avoid replaying the last settling frame on the next press.
            self.previous_mesh.clone_from(&self.solved_mesh);
            1.0
        } else {
            1.0 - (1.0 - fraction) / self.mesh_ticks as f32
        };
        for ((out, a), b) in self.vertices.iter_mut().zip(&self.previous_mesh).zip(&self.solved_mesh) {
            *out = Self::lerp_vertex(a, b, t);
        }
        self.rebuild_fringe_mesh();
    }

    fn rebuild_mesh(&mut self) {
        // A resize, recenter or mode change invalidates both snapshots.
        self.solved_mesh.clear();
        self.previous_mesh.clear();
        if self.is_xpbd() {
            self.xpbd
                .fill_render_mesh(&mut self.vertices, &mut self.indices, &self.lumps);
            self.rebuild_fringe_mesh();
            return;
        }

        let dx = self.curr_x - self.anchor_x;
        let dy = self.curr_y - self.anchor_y;
        let raw_dist = (dx * dx + dy * dy).sqrt();

        let center_x = self.left + self.width * 0.5;
        let center_y = self.top + self.height * 0.5;
        let to_center_x = center_x - self.anchor_x;
        let to_center_y = center_y - self.anchor_y;
        let inward_dot = dx * to_center_x + dy * to_center_y;

        let active_fold = raw_dist > 1.5 && inward_dot > 0.0;

        let (dir_x, dir_y) = if active_fold {
            (dx / raw_dist, dy / raw_dist)
        } else {
            (1.0, 0.0)
        };

        let fold_dist = if active_fold { raw_dist } else { 0.0 };
        let (radius, crease_pos) = Self::fold_geometry(fold_dist);
        let pi = std::f32::consts::PI;

        let right = self.left + self.width;
        let bottom = self.top + self.height;

        // Grounded, natural heavy-carpet carry state
        let carrying_active = self.carry_lift > 0.002
            || self.sway_x.abs() > 0.08
            || self.sway_y.abs() > 0.08;
        let pulse_active = self.resize_pulse.abs() > 0.002;
        let hover_active = self.hover_lift.iter().any(|&h| h > 0.002);
        let sway_mag = self.sway_x.hypot(self.sway_y);
        let (lag_x, lag_y) = if sway_mag > 0.05 {
            (self.sway_x / sway_mag, self.sway_y / sway_mag)
        } else {
            (1.0, 0.0)
        };
        let pull_tension = (sway_mag / 20.0).clamp(0.0, 1.0);

        for r in 0..ROWS {
            let v = r as f32 / (ROWS - 1) as f32;
            let rest_y = self.top + v * self.height;
            for c in 0..COLS {
                let u = c as f32 / (COLS - 1) as f32;
                let rest_x = self.left + u * self.width;
                let idx = r * COLS + c;

                let base_z = self.floor_z(rest_x, rest_y) * (1.0 - self.carry_lift);
                let lump_ao = if base_z > 0.12 && base_z < 6.5 {
                    let t = (base_z / 6.5).clamp(0.0, 1.0);
                    4.0 * t * (1.0 - t) * 0.18 * (1.0 - self.carry_lift)
                } else {
                    0.0
                };

                if !active_fold {
                    let mut px = rest_x;
                    let mut py = rest_y;
                    let mut pz = base_z + Self::settle_z(u, v) * (1.0 - self.carry_lift);

                    if carrying_active {
                        let du = (u - self.grab_u) * 2.0;
                        let dv = (v - self.grab_v) * 2.0;
                        let dist_sq = du * du + dv * dv;
                        let dist = dist_sq.sqrt();
                        let outer = (dist_sq * 0.46).clamp(0.0, 1.0);
                        let grab_dome = (-dist_sq * 2.6).exp();

                        // 1. Tactile hand grip & natural lift under cursor
                        if self.carry_lift > 0.002 {
                            let pinch = self.carry_lift * 3.6 * dist * (-dist_sq * 2.5).exp();
                            let inv_d = 1.0 / (dist + 0.001);
                            px -= du * inv_d * pinch;
                            py -= dv * inv_d * pinch;
                            pz += self.carry_lift * (9.5 * grab_dome + 2.2);
                        }

                        // 2. Smooth, organic floor-friction drag + subtle trailing flex & corner lift
                        if sway_mag > 0.05 {
                            let along_lag = (du * lag_x + dv * lag_y).clamp(-1.0, 1.25);
                            let perp = -du * lag_y + dv * lag_x;
                            let dir_weight = (0.72 + 0.42 * along_lag.clamp(-1.0, 1.0)) * outer;
                            px += self.sway_x * dir_weight;
                            py += self.sway_y * dir_weight;

                            // Subtle transverse weave tightening perpendicular to pull
                            let poisson = pull_tension * 2.4 * outer * (1.0 - 0.3 * along_lag.abs().min(1.0));
                            px -= -lag_y * perp * poisson * 0.5;
                            py -= lag_x * perp * poisson * 0.5;

                            // Natural tension arch + slight leading glide & trailing corner curl
                            let tension_ridge = (-perp * perp * 2.2).exp()
                                * along_lag.max(0.0)
                                * (1.0 - outer * 0.4)
                                * pull_tension
                                * 4.2;
                            let lead_glide = (-along_lag).max(0.0) * outer * pull_tension * 2.4;
                            let trail_curl = along_lag.max(0.0) * outer * outer * pull_tension * 2.6;
                            pz += tension_ridge + lead_glide + trail_curl;
                        }
                    } else if pulse_active {
                        // Taut heavy-wool stretch/settle wave during animated resize
                        let cu = (u - 0.5) * 2.0;
                        let cv = (v - 0.5) * 2.0;
                        let r = (cu * cu + cv * cv).sqrt();
                        let wave = (r * 3.4 - self.clock * 10.0).sin() * 0.30 + 0.70;
                        let lift = self.resize_pulse.abs() * (7.0 * (-r * r * 1.4).exp() + 2.8 * wave);
                        pz += lift;
                    }

                    // Tactile corner hover-peek curl when resting flat
                    if hover_active && !carrying_active {
                        const CORNERS: [(f32, f32); 4] = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
                        for (ci, &(cu, cv)) in CORNERS.iter().enumerate() {
                            let hl = self.hover_lift[ci];
                            if hl > 0.002 {
                                let dc = ((u - cu).powi(2) + (v - cv).powi(2)).sqrt();
                                if dc < 0.28 {
                                    let t = 1.0 - dc / 0.28;
                                    let w = t * t * (3.0 - 2.0 * t);
                                    pz += hl * w * 9.5;
                                    px += (0.5 - cu).signum() * hl * w * 2.2;
                                    py += (0.5 - cv).signum() * hl * w * 2.2;
                                }
                            }
                        }
                    }

                    self.vertices[idx] = ClothVertex {
                        pos: [px, py, pz],
                        normal: [0.0, 0.0, 1.0],
                        uv: [u, v],
                        shade_ao: 0.0,
                        front_ao: lump_ao,
                    };
                    continue;
                }

                let s = (rest_x - self.anchor_x) * dir_x + (rest_y - self.anchor_y) * dir_y;
                let d = crease_pos - s;

                if d <= 0.0 {
                    // EXACT 2D FLAP SHADOW CHECK!
                    // Project this flat point BACK across the crease line to find which point
                    // on the folded flap sits directly above (rest_x, rest_y):
                    let dist_behind = -d;
                    let src_dist = dist_behind * 2.0 + pi * radius * 0.65;
                    let src_x = rest_x - dir_x * src_dist;
                    let src_y = rest_y - dir_y * src_dist;

                    // Signed distance inside the rug rectangle (positive = inside flap!)
                    let in_x = (src_x - self.left).min(right - src_x);
                    let in_y = (src_y - self.top).min(bottom - src_y);
                    let in_flap = in_x.min(in_y);

                    // Soft penumbra ONLY where the folded flap actually overlaps this point!
                    let penumbra = 22.0;
                    let flap_mask = ((in_flap + penumbra * 0.5) / penumbra).clamp(0.0, 1.0);
                    let smooth_mask = flap_mask * flap_mask * (3.0 - 2.0 * flap_mask);

                    // Also check crease-line overlap (cylinder roll itself casts tight shadow right next to crease)
                    let cyl_src_x = rest_x - dir_x * (dist_behind + radius * 0.6);
                    let cyl_src_y = rest_y - dir_y * (dist_behind + radius * 0.6);
                    let cyl_in = (cyl_src_x - self.left)
                        .min(right - cyl_src_x)
                        .min((cyl_src_y - self.top).min(bottom - cyl_src_y));
                    let cyl_mask = ((cyl_in + 10.0) / 16.0).clamp(0.0, 1.0);

                    let crease_ao = (-dist_behind / (radius * 0.85)).exp() * 0.42 * cyl_mask;
                    let flap_shadow = smooth_mask * (0.28 + 0.24 * (-dist_behind / 110.0).exp());
                    let total_ao = (flap_shadow + crease_ao).clamp(0.0, 0.68);

                    self.vertices[idx] = ClothVertex {
                        pos: [rest_x, rest_y, base_z],
                        normal: [0.0, 0.0, 1.0],
                        uv: [u, v],
                        shade_ao: total_ao,
                        front_ao: lump_ao,
                    };
                } else if d < pi * radius {
                    let theta = d / radius;
                    let shift = d - radius * theta.sin();
                    let px = rest_x + dir_x * shift;
                    let py = rest_y + dir_y * shift;
                    let cylinder_fade = (1.0 - theta / pi).clamp(0.0, 1.0);
                    // Smoothly clear any desktop icon lumps underneath as the cylinder rolls over top
                    let over_t = ((theta - pi * 0.35) / (pi * 0.65)).clamp(0.0, 1.0);
                    let over_smooth = over_t * over_t * (3.0 - 2.0 * over_t);
                    let under_z = self.floor_z(px, py).max(self.floor_z(px, py + 4.0)) * over_smooth;
                    let pz = base_z * cylinder_fade + under_z + radius * (1.0 - theta.cos());

                    let nx = dir_x * theta.sin();
                    let ny = dir_y * theta.sin();
                    let nz = theta.cos();

                    // Smooth continuous crease AO: 0.0 at theta=0 -> 0.08 at pi/2 -> 0.28 at theta=pi
                    let crease_ao = if theta < pi * 0.5 {
                        0.08 * (theta / (pi * 0.5))
                    } else {
                        0.08 + 0.20 * ((theta - pi * 0.5) / (pi * 0.5))
                    };

                    self.vertices[idx] = ClothVertex {
                        pos: [px, py, pz],
                        normal: [nx, ny, nz],
                        uv: [u, v],
                        shade_ao: crease_ao,
                        front_ao: lump_ao * cylinder_fade,
                    };
                } else {
                    let past = d - pi * radius;
                    let shift = d + past;
                    let px = rest_x + dir_x * shift;
                    let py = rest_y + dir_y * shift;

                    let span = radius * 4.5;
                    let start_z = 2.0 * radius;
                    let end_z = self.flap_lift_z;
                    let sag = (past / span).min(1.0);
                    let smooth_sag = sag * sag * (3.0 - 2.0 * sag);
                    // Drape the folded flap cleanly OVER any desktop icon lumps underneath (zero punch-through!)
                    let under_z = self.floor_z(px, py).max(self.floor_z(px, py + 4.0));
                    let pz = start_z + (end_z - start_z) * smooth_sag + under_z;

                    // Exact geometric derivative dpz/dpast of the cubic drape curve (smoothly 0 at both ends)
                    let dpz_dpast = (end_z - start_z) * (6.0 * sag * (1.0 - sag)) / span;
                    let nx = dpz_dpast * dir_x;
                    let ny = dpz_dpast * dir_y;
                    let nz = -1.0f32;
                    let len = (nx * nx + ny * ny + nz * nz).sqrt();

                    // Smoothly continues from 0.28 at past=0 (matching theta=pi) into the flap
                    let valley_ao = 0.28 * (-past / (radius * 1.4)).exp();

                    self.vertices[idx] = ClothVertex {
                        pos: [px, py, pz],
                        normal: [nx / len, ny / len, nz / len],
                        uv: [u, v],
                        shade_ao: valley_ao,
                        front_ao: 0.0,
                    };
                }
            }
        }

        // True 3D finite-difference surface normals for carry folds, settle waves, hover peek, resize pulse & lumps
        if !active_fold {
            for r in 0..ROWS {
                let r_prev = r.saturating_sub(1);
                let r_next = (r + 1).min(ROWS - 1);
                for c in 0..COLS {
                    let c_prev = c.saturating_sub(1);
                    let c_next = (c + 1).min(COLS - 1);
                    let pl = self.vertices[r * COLS + c_prev].pos;
                    let pr = self.vertices[r * COLS + c_next].pos;
                    let pu = self.vertices[r_prev * COLS + c].pos;
                    let pd = self.vertices[r_next * COLS + c].pos;

                    let tx = [pr[0] - pl[0], pr[1] - pl[1], pr[2] - pl[2]];
                    let ty = [pd[0] - pu[0], pd[1] - pu[1], pd[2] - pu[2]];
                    // Cross product tx x ty gives upward-facing normal (+z in screen coords)
                    let mut nx = tx[1] * ty[2] - tx[2] * ty[1];
                    let mut ny = tx[2] * ty[0] - tx[0] * ty[2];
                    let mut nz = tx[0] * ty[1] - tx[1] * ty[0];
                    if nz < 0.0 {
                        nx = -nx;
                        ny = -ny;
                        nz = -nz;
                    }
                    let len = (nx * nx + ny * ny + nz * nz).sqrt();
                    if len > 1e-5 {
                        self.vertices[r * COLS + c].normal = [nx / len, ny / len, nz / len];
                    }
                }
            }
        }

        // Build 3D physical cotton fringe strips along the two short ends before visual rotation
        self.rebuild_fringe_mesh();

        // Apply continuous free-angle rotation + inertial swing torque around rug center
        let vis_angle = self.visual_angle();
        if vis_angle.abs() > 1e-4 {
            let (s, c) = vis_angle.sin_cos();
            for v in self.vertices.iter_mut().chain(self.fringe_vertices.iter_mut()) {
                let dx = v.pos[0] - center_x;
                let dy = v.pos[1] - center_y;
                v.pos[0] = center_x + dx * c - dy * s;
                v.pos[1] = center_y + dx * s + dy * c;
                let nx = v.normal[0];
                let ny = v.normal[1];
                v.normal[0] = nx * c - ny * s;
                v.normal[1] = nx * s + ny * c;
            }
        }
    }

    fn lerp_vertex(a: &ClothVertex, b: &ClothVertex, t: f32) -> ClothVertex {
        let inv = 1.0 - t;
        let nx = a.normal[0] * inv + b.normal[0] * t;
        let ny = a.normal[1] * inv + b.normal[1] * t;
        let nz = a.normal[2] * inv + b.normal[2] * t;
        let nlen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
        ClothVertex {
            pos: [
                a.pos[0] * inv + b.pos[0] * t,
                a.pos[1] * inv + b.pos[1] * t,
                a.pos[2] * inv + b.pos[2] * t,
            ],
            normal: [nx / nlen, ny / nlen, nz / nlen],
            uv: [a.uv[0] * inv + b.uv[0] * t, a.uv[1] * inv + b.uv[1] * t],
            shade_ao: a.shade_ao * inv + b.shade_ao * t,
            front_ao: a.front_ao * inv + b.front_ao * t,
        }
    }

    fn sample_short_edge_pair(&self, side: usize, t_along: f32) -> (ClothVertex, ClothVertex) {
        let cols = self.grid_cols();
        let rows = self.grid_rows();
        if self.width >= self.height {
            let rf = t_along.clamp(0.0, 1.0) * (rows - 1) as f32;
            let r0 = (rf.floor() as usize).min(rows - 1);
            let r1 = (r0 + 1).min(rows - 1);
            let frac = rf - r0 as f32;
            let (c_edge, c_inner) = if side == 0 { (0, 1) } else { (cols - 1, cols - 2) };
            let ve = Self::lerp_vertex(&self.vertices[r0 * cols + c_edge], &self.vertices[r1 * cols + c_edge], frac);
            let vi = Self::lerp_vertex(&self.vertices[r0 * cols + c_inner], &self.vertices[r1 * cols + c_inner], frac);
            (ve, vi)
        } else {
            let cf = t_along.clamp(0.0, 1.0) * (cols - 1) as f32;
            let c0 = (cf.floor() as usize).min(cols - 1);
            let c1 = (c0 + 1).min(cols - 1);
            let frac = cf - c0 as f32;
            let (r_edge, r_inner) = if side == 0 { (0, 1) } else { (rows - 1, rows - 2) };
            let ve = Self::lerp_vertex(&self.vertices[r_edge * cols + c0], &self.vertices[r_edge * cols + c1], frac);
            let vi = Self::lerp_vertex(&self.vertices[r_inner * cols + c0], &self.vertices[r_inner * cols + c1], frac);
            (ve, vi)
        }
    }

    fn rebuild_fringe_mesh(&mut self) {
        let fringe_len = (self.width.min(self.height) * 0.015).clamp(5.5, 9.0);
        for side in 0..2 {
            let base = side * FRINGE_RINGS * FRINGE_SAMPLES;
            for i in 0..FRINGE_SAMPLES {
                let u_along = i as f32 / (FRINGE_SAMPLES - 1) as f32;
                let (ve, vi) = self.sample_short_edge_pair(side, u_along);
                let dx = ve.pos[0] - vi.pos[0];
                let dy = ve.pos[1] - vi.pos[1];
                let dz = ve.pos[2] - vi.pos[2];
                let olen = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
                let ox = dx / olen;
                let oy = dy / olen;
                let oz = dz / olen;

                for ring in 0..FRINGE_RINGS {
                    let t = ring as f32 / (FRINGE_RINGS - 1) as f32;
                    let dist = -0.5 + t * (fringe_len + 0.5);
                    let mut px = ve.pos[0] + ox * dist;
                    let mut py = ve.pos[1] + oy * dist;
                    let mut pz = ve.pos[2] + oz * dist;

                    let floor_h = self.floor_z(px, py);
                    let height_above = (pz - floor_h).max(0.0);
                    let droop_scale = if self.is_xpbd() && ve.normal[2] < 0.0 {
                        0.06
                    } else {
                        0.24
                    };
                    let droop_max = if self.is_xpbd() && ve.normal[2] < 0.0 {
                        1.5
                    } else {
                        5.2
                    };
                    let droop_z = (t * t) * (height_above * droop_scale).min(droop_max);
                    pz = (pz - droop_z).max(floor_h);
                    if ve.normal[2] >= 0.0 {
                        pz += (1.0 - t) * 0.12;
                    }

                    // Subtle trailing cotton-tassel lag during heavy carry drag
                    let sway_w = 0.15 * t.powf(1.4);
                    px += self.sway_x * sway_w;
                    py += self.sway_y * sway_w;

                    let nx = ve.normal[0] + ox * (0.08 * t);
                    let ny = ve.normal[1] + oy * (0.08 * t);
                    let nz = ve.normal[2];
                    let nlen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);

                    self.fringe_vertices[base + ring * FRINGE_SAMPLES + i] = ClothVertex {
                        pos: [px, py, pz],
                        normal: [nx / nlen, ny / nlen, nz / nlen],
                        uv: [u_along + (side as f32) * 2.0, t],
                        shade_ao: ve.shade_ao * (1.0 - 0.18 * t),
                        front_ao: ve.front_ao * (1.0 - 0.35 * t),
                    };
                }
            }
        }
    }

    fn rebuild_dust_vertices(&mut self) {
        self.dust_vertices.clear();
        for p in &self.dust {
            let t = (p.life / p.max_life).clamp(0.0, 1.0);
            let fade = ((1.0 - t) * 6.0).min(1.0) * (t * t);
            let alpha = if p.is_wisp { fade * 0.16 } else { fade * 0.68 };
            let kind_seed = if p.is_wisp {
                1.0 + (p.seed % 50.0)
            } else {
                p.seed % 0.45
            };

            let r = p.radius;
            let x0 = p.x - r;
            let y0 = p.y - r;
            let x1 = p.x + r;
            let y1 = p.y + r;

            let v0 = DustVertex { pos: [x0, y0], uv: [-1.0, -1.0], alpha, kind_seed };
            let v1 = DustVertex { pos: [x1, y0], uv: [1.0, -1.0], alpha, kind_seed };
            let v2 = DustVertex { pos: [x0, y1], uv: [-1.0, 1.0], alpha, kind_seed };
            let v3 = DustVertex { pos: [x1, y1], uv: [1.0, 1.0], alpha, kind_seed };

            self.dust_vertices.extend_from_slice(&[v0, v1, v2, v1, v3, v2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xpbd_carry_tracks_hand_bends_edges_then_lands() {
        for hz in [30, 60, 120] {
            let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
            sim.set_animation_mode(AnimationMode::RealisticCloth);
            sim.dust_enabled = false;
            sim.start_xpbd_grab(340.0, 280.0);
            assert!(sim.xpbd.carrying());
            for frame in 1..=hz / 2 {
                let dx = 360.0 * frame as f32 / hz as f32;
                sim.update_xpbd_grab(340.0 + dx, 280.0);
                sim.step(1.0 / hz as f32);
            }
            let corner = sim.vertices[0].pos;
            let grip = sim.vertices[XPBD_ROWS / 2 * XPBD_COLS + XPBD_COLS / 2].pos;
            assert!(grip[2] > 20.0 && grip[2] > corner[2]);
            assert!((grip[0] - 525.0).abs() < 2.0, "grip slipped at {hz}Hz");
            assert!((grip[1] - 0.24 * grip[2] - 280.0).abs() < 2.0);
            assert!(corner[0] < 276.0, "expected corner to trail at {hz}Hz");
            sim.end_xpbd_grab();
            assert!(!sim.is_idle());
            for _ in 0..hz {
                sim.step(1.0 / hz as f32);
            }
            assert!(sim.is_idle());
            assert!((sim.vertices[0].pos[0] - 280.0).abs() < 0.2);
            assert!(sim.vertices.iter().all(|v| v.pos[2] < 2.0));
        }
    }

    #[test]
    fn xpbd_small_rug_regrab_and_window_shift_preserve_carry() {
        let mut sim = ClothSim::new(150.0, 150.0, 240.0, 180.0);
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.start_xpbd_grab(270.0, 240.0);
        sim.update_xpbd_grab(460.0, 280.0);
        sim.step(0.016);
        sim.shift_window_space(190.0, 40.0);
        sim.end_xpbd_grab();
        sim.step(0.016);
        sim.start_xpbd_grab(270.0, 240.0);
        assert!(sim.xpbd.carrying());
        sim.update_xpbd_grab(275.0, 240.0);
        sim.step(0.016);
        assert!((sim.active_center().0 - 275.0).abs() < 15.0);
        sim.end_xpbd_grab();
        sim.flatten();
        assert!(!sim.xpbd.carrying());
        for _ in 0..60 {
            sim.step(0.016);
        }
        sim.start_xpbd_grab(159.0, 154.0);
        assert!(sim.xpbd.is_grabbing && !sim.xpbd.carrying());
    }

    #[test]
    fn xpbd_readback_band_includes_surface_and_shadow_after_move() {
        let mut sim = ClothSim::new(200.0, 200.0, 480.0, 360.0);
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.dust_enabled = false;
        sim.start_xpbd_grab(440.0, 380.0);
        sim.update_xpbd_grab(462.0, 555.0);
        sim.step(0.016);
        let (top, bottom) = sim.active_render_y_band(1000);
        assert!(bottom - top < 600);
        let (_, cy) = sim.active_center();
        for v in sim.vertices.iter().chain(&sim.fringe_vertices) {
            let [_, y, z] = v.pos;
            let visible = y + ((y - cy) * 0.00042 - 0.24) * z;
            assert!(visible >= top as f32 && visible < bottom as f32);
            assert!(y + 5.0 + z * 0.36 < bottom as f32);
        }
    }

    #[test]
    fn xpbd_center_drag_advances_every_display_frame() {
        let mut sim = ClothSim::new(80.0, 74.0, 480.0, 360.0);
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.dust_enabled = false;
        sim.start_xpbd_grab(320.0, 254.0);
        let mut last = sim.vertices[0].pos[0];
        for frame in 1..=32 {
            sim.update_xpbd_grab(320.0 + 3.0 * frame as f32, 254.0);
            sim.step(1.0 / 120.0);
            let x = sim.vertices[0].pos[0];
            if frame > 4 {
                let advance = x - last;
                assert!((1.5..4.5).contains(&advance), "frame {frame} moved {advance}px");
            }
            last = x;
        }
    }

    #[test]
    fn xpbd_short_flick_before_first_frame_is_not_lost() {
        let mut sim = ClothSim::new(80.0, 74.0, 480.0, 360.0);
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.start_xpbd_grab(320.0, 254.0);
        sim.update_xpbd_grab(344.0, 254.0);
        sim.end_xpbd_grab();
        assert!(sim.active_center().0 > 338.0);
        assert!(!sim.xpbd.is_grabbing);
    }

    #[test]
    fn fold_normals_and_ao_are_consistent() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.start_peel(575.0, 105.0);
        sim.update_peel(280.0, 320.0);
        for _ in 0..45 {
            sim.step(0.016);
        }
        sim.end_peel();

        let (active, _, _, _, _, _, _, _) = sim.fold_params();
        assert!(active);
        assert!(sim.vertices.iter().any(|v| v.normal[2] < -0.5));
        assert!(sim.vertices.iter().any(|v| v.normal[2] > 0.5));
        assert!(sim.vertices.iter().all(|v| v.shade_ao >= 0.0 && v.shade_ao <= 1.0));
    }

    #[test]
    fn trial_lift_counting_and_lock() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        // Tiny accidental tap should NOT count as a lift
        sim.start_peel(575.0, 105.0);
        sim.update_peel(565.0, 115.0);
        for _ in 0..10 {
            sim.step(0.016);
        }
        assert!(!sim.lift_just_counted);
        sim.end_peel();
        assert!(!sim.lift_just_completed);

        // Genuine peel (> 0.16 fold_amount) counts once and completes on end_peel
        sim.start_peel(575.0, 105.0);
        sim.update_peel(320.0, 280.0);
        for _ in 0..30 {
            sim.step(0.016);
        }
        assert!(sim.lift_just_counted);
        sim.lift_just_counted = false;
        sim.end_peel();
        assert!(sim.lift_just_completed);

        // When trial_locked = true, further peels are blocked
        sim.trial_locked = true;
        sim.start_peel(575.0, 105.0);
        assert!(!sim.is_dragging);
        assert!(sim.blocked_lift_attempt);
    }

    #[test]
    fn heavy_carry_drag_deforms_normals_and_settles_to_idle() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;
        assert!(sim.is_idle());

        // Grab slightly off-center and drag to the right
        sim.start_carry(300.0, 260.0);
        for _ in 0..20 {
            sim.push_carry_delta(14.0, 4.0);
            sim.step(0.016);
        }

        let [sway_x, sway_y, grab_u, grab_v] = sim.carry_info();
        assert!(sway_x < -2.0, "expected trailing lag opposite +x drag, got {}", sway_x);
        assert!(sway_y < -0.5, "expected trailing lag opposite +y drag, got {}", sway_y);
        assert!((grab_u - (200.0 / 480.0)).abs() < 0.02);
        assert!((grab_v - (160.0 / 360.0)).abs() < 0.02);

        // Verify true 3D finite-difference normals are non-trivial and unit-length
        let mut has_tilted_normal = false;
        for v in &sim.vertices {
            let len = (v.normal[0].powi(2) + v.normal[1].powi(2) + v.normal[2].powi(2)).sqrt();
            assert!((len - 1.0).abs() < 1e-3, "normal not unit length: {}", len);
            assert!(v.normal[2] > 0.0, "carry normal should face upward");
            if v.normal[0].abs() > 0.005 || v.normal[1].abs() > 0.005 {
                has_tilted_normal = true;
            }
        }
        assert!(has_tilted_normal, "expected tilted 3D normals during carry");

        // Release and verify critically-damped settle returns cleanly to idle
        sim.end_carry();
        for _ in 0..180 {
            sim.step(0.016);
        }
        assert!(sim.is_idle(), "expected cloth to settle back to idle after release");
    }

    #[test]
    fn folded_flap_never_clips_through_tall_icon_lumps() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        // Cluster of desktop icons creating tall lumps (up to 18px) under the rug
        sim.set_lumps_from_desktop_icons(&[
            (320.0, 260.0),
            (335.0, 265.0),
            (350.0, 255.0),
        ]);
        // Peel corner over the icon lumps and release so it pins open and flap_lift_z settles
        sim.start_peel(575.0, 455.0);
        sim.update_peel(210.0, 170.0);
        for _ in 0..40 {
            sim.step(0.016);
        }
        sim.end_peel();
        assert!(sim.is_pinned_open);
        for _ in 0..120 {
            sim.step(0.016);
        }
        // Every folded underside vertex (normal.z < -0.5) MUST sit well above floor_z at its XY!
        let mut checked_flap = 0usize;
        for v in &sim.vertices {
            if v.normal[2] < -0.5 {
                let under = sim.floor_z(v.pos[0], v.pos[1]);
                assert!(
                    v.pos[2] >= under + 10.0,
                    "folded flap z={} clipped near lump height under={}",
                    v.pos[2],
                    under
                );
                checked_flap += 1;
            }
        }
        assert!(checked_flap > 200);
    }

    #[test]
    fn free_rotation_and_hover_corner_peek_work_and_settle() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;

        // Hover over top-left corner -> wakes from idle and lifts corner smoothly
        sim.update_hover(120.0, 120.0);
        assert!(!sim.is_idle());
        for _ in 0..80 {
            sim.step(0.016);
        }
        assert!(sim.vertices[0].pos[2] > 7.0, "expected corner hover peek lift");
        assert!(sim.is_idle(), "hover should reach steady idle once lifted");

        // Leave corner -> lowers back to flat and returns to idle
        sim.clear_hover();
        for _ in 0..80 {
            sim.step(0.016);
        }
        assert!(sim.vertices[0].pos[2] < 0.05);
        assert!(sim.is_idle());

        // Continuous free rotation -> rotates mesh and hit-test stays accurate
        sim.adjust_free_angle(0.25);
        for _ in 0..120 {
            sim.step(0.016);
        }
        assert!((sim.visual_angle() - 0.25).abs() < 0.002);
        assert!(sim.is_center_move_zone(340.0, 280.0));
        assert!(sim.is_idle());
    }

    #[test]
    fn closing_open_flap_always_flattens_and_never_switches_sides() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        // Peel bottom-right corner far open (anchor = 580, 460) and pin it
        sim.start_peel(575.0, 455.0);
        sim.update_peel(220.0, 180.0);
        for _ in 0..45 {
            sim.step(0.016);
        }
        sim.end_peel();
        assert!(sim.is_pinned_open);
        let orig_anchor = (sim.anchor_x, sim.anchor_y);

        // Re-grab open flap and pull it only partway toward closed (still >30% open!)
        sim.start_peel(230.0, 190.0);
        sim.update_peel(360.0, 310.0);
        for _ in 0..20 {
            sim.step(0.016);
        }
        sim.end_peel();
        // Must decisively flatten instead of re-pinning!
        assert!(!sim.is_pinned_open);

        // While still visibly mid-animation closing, clicking top-left corner MUST NOT open top-left!
        assert!(sim.is_folding_or_closing());
        sim.start_peel(105.0, 105.0);
        assert!(!sim.is_dragging);
        assert_eq!((sim.anchor_x, sim.anchor_y), orig_anchor);
    }

    #[test]
    fn fringe_mesh_extends_short_edges_and_follows_fold() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        // Flat landscape rug: side 0 extends left (< 100.0), side 1 extends right (> 580.0)
        assert_eq!(sim.fringe_vertices.len(), 2 * FRINGE_RINGS * FRINGE_SAMPLES);
        let tip_left = sim.fringe_vertices[(FRINGE_RINGS - 1) * FRINGE_SAMPLES].pos[0];
        let tip_right = sim.fringe_vertices[FRINGE_RINGS * FRINGE_SAMPLES + (FRINGE_RINGS - 1) * FRINGE_SAMPLES].pos[0];
        assert!(tip_left < 96.0, "expected left fringe tip < 96, got {}", tip_left);
        assert!(tip_right > 584.0, "expected right fringe tip > 584, got {}", tip_right);

        // Portrait orientation (width < height): short ends switch to top & bottom
        sim.resize_bounds(100.0, 100.0, 360.0, 480.0);
        let tip_top_y = sim.fringe_vertices[(FRINGE_RINGS - 1) * FRINGE_SAMPLES].pos[1];
        let tip_bot_y = sim.fringe_vertices[FRINGE_RINGS * FRINGE_SAMPLES + (FRINGE_RINGS - 1) * FRINGE_SAMPLES].pos[1];
        assert!(tip_top_y < 96.0, "expected top fringe tip < 96, got {}", tip_top_y);
        assert!(tip_bot_y > 584.0, "expected bottom fringe tip > 584, got {}", tip_bot_y);

        // Lifting corner lifts attached fringe tips & applies natural gravity droop
        sim.start_peel(455.0, 575.0);
        sim.update_peel(240.0, 260.0);
        for _ in 0..35 {
            sim.step(0.016);
        }
        let max_fringe_z = sim.fringe_vertices.iter().map(|v| v.pos[2]).fold(0.0f32, f32::max);
        assert!(max_fringe_z > 8.0, "expected folded fringe to lift in Z, got {}", max_fringe_z);
    }

    #[test]
    fn xpbd_realistic_cloth_folds_stays_folded_and_stacks_layers() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        assert!(sim.is_xpbd());
        assert_eq!(sim.vertices.len(), XPBD_COLS * XPBD_ROWS);

        // Grab top-right corner and pull diagonally inward over the rug
        sim.start_xpbd_grab(576.0, 104.0);
        assert!(sim.xpbd.is_grabbing);
        for step_i in 1..=35 {
            let t = step_i as f32 / 35.0;
            sim.update_xpbd_grab(576.0 - 260.0 * t, 104.0 + 210.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();

        // Let the folded flap settle by gravity & cloth-on-cloth friction
        for _ in 0..45 {
            sim.step(0.016);
        }

        // Verify fold stays folded open (does NOT snap flat) and shows both front & back normals
        assert!(sim.xpbd.max_fold_ratio() > 0.25, "expected corner fold to stay folded by friction");
        assert!(sim.vertices.iter().any(|v| v.normal[2] < -0.5), "expected underside vertices");
        assert!(sim.vertices.iter().any(|v| v.normal[2] > 0.5), "expected topside vertices");
        assert!(sim.vertices.iter().all(|v| v.pos[0].is_finite() && v.pos[1].is_finite() && v.pos[2].is_finite()));

        // Verify folded underside vertices remain separated above resting flat floor (no clipping)
        let folded_max_z = sim
            .vertices
            .iter()
            .filter(|v| v.normal[2] < -0.5)
            .map(|v| v.pos[2])
            .fold(0.0f32, f32::max);
        assert!(folded_max_z >= 4.0, "expected stacked layer separation z >= 4.0, got {}", folded_max_z);

        // Exposed original top-right corner must now be click-through!
        assert!(!sim.hit_test(578.0, 102.0), "expected exposed top-right corner to be click-through");

        // Flatten brings it back smoothly to a resting flat rectangle
        sim.flatten();
        for _ in 0..60 {
            sim.step(0.016);
        }
        assert!(sim.xpbd.max_fold_ratio() < 0.03, "expected flatten() to restore flat rug");
    }

    #[test]
    fn xpbd_push_edge_inward_creates_3d_wave_arch() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);

        // Grab right side mid-edge and push inward toward center-left
        sim.start_xpbd_grab(576.0, 280.0);
        for step_i in 1..=25 {
            let t = step_i as f32 / 25.0;
            sim.update_xpbd_grab(576.0 - 150.0 * t, 280.0);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..25 {
            sim.step(0.016);
        }

        let peak_z = sim.vertices.iter().map(|v| v.pos[2]).fold(0.0f32, f32::max);
        assert!(peak_z > 8.0, "expected compressed edge to buckle into 3D wave peak, got {}", peak_z);
        assert!(sim.vertices.iter().any(|v| v.shade_ao > 0.08), "expected self-shadow AO under wave/fold");
    }

    #[test]
    fn xpbd_folded_rug_settles_to_idle_without_pulsing() {
        let mut sim = ClothSim::new(160.0, 160.0, 1080.0, 810.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.start_xpbd_grab(168.0, 168.0);
        for k in 1..=30 {
            let t = k as f32 / 30.0;
            sim.update_xpbd_grab(168.0 + 500.0 * t, 168.0 + 400.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..240 {
            sim.step(0.016);
        }
        let before: Vec<f32> = sim.vertices.iter().map(|v| v.pos[2]).collect();
        for _ in 0..30 {
            sim.step(0.016);
        }
        let drift = sim
            .vertices
            .iter()
            .zip(before.iter())
            .map(|(v, z)| (v.pos[2] - z).abs())
            .fold(0.0f32, f32::max);
        assert!(drift < 0.6, "resting folded rug keeps pulsing: max z drift {}", drift);
        assert!(sim.is_idle(), "folded rug never reaches idle");
    }

    #[test]
    fn xpbd_center_drag_profile_ms_per_step() {
        let mut sim = ClothSim::new(160.0, 160.0, 1080.0, 810.0);
        sim.dust_enabled = true;
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        let (cx, cy) = sim.active_center();
        sim.start_xpbd_grab(cx, cy);
        let mut worst = 0.0f64;
        let mut total = 0.0f64;
        let n = 120;
        for k in 0..n {
            let x = cx + (k as f32 * 0.25).sin() * 260.0;
            sim.update_xpbd_grab(x, cy);
            let t = std::time::Instant::now();
            sim.xpbd.step(0.008, &sim.lumps.clone());
            let phys = t.elapsed().as_secs_f64() * 1000.0;
            let t2 = std::time::Instant::now();
            sim.step(0.008);
            let ms = t2.elapsed().as_secs_f64() * 1000.0;
            if k % 20 == 0 {
                eprintln!("k={} physics-only {:.2} ms, full step {:.2} ms", k, phys, ms);
            }
            worst = worst.max(ms);
            total += ms;
        }
        eprintln!("CENTER DRAG step(): avg {:.2} ms, worst {:.2} ms", total / n as f64, worst);
    }

    #[test]
    fn xpbd_center_drag_slides_rug_smoothly_without_stretching() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);

        let (start_cx, start_cy) = sim.active_center();
        sim.start_xpbd_grab(start_cx, start_cy);
        assert!(sim.xpbd.is_grabbing);
        for step_i in 1..=30 {
            let t = step_i as f32 / 30.0;
            sim.update_xpbd_grab(start_cx + 160.0 * t, start_cy + 40.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..25 {
            sim.step(0.016);
        }

        let (end_cx, end_cy) = sim.active_center();
        assert!(
            end_cx - start_cx > 120.0 && end_cy - start_cy > 25.0,
            "expected center drag to slide entire rug cleanly, moved ({}, {})",
            end_cx - start_cx,
            end_cy - start_cy
        );

        // Verify rug kept its dimensions (top-left to top-right width preserved within 5%)
        let tl = sim.vertices[0].pos;
        let tr = sim.vertices[XPBD_COLS - 1].pos;
        let width_now = (tr[0] - tl[0]).hypot(tr[1] - tl[1]);
        assert!(
            (width_now - 480.0).abs() < 24.0,
            "expected rug width preserved (~480), got {}",
            width_now
        );
    }

    #[test]
    fn xpbd_click_or_small_nudge_never_leaves_corner_spike() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);

        // 1. Plain click on bottom-left corner without dragging
        sim.start_xpbd_grab(104.0, 456.0);
        for _ in 0..8 {
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..25 {
            sim.step(0.016);
        }
        let max_z_click = sim.vertices.iter().map(|v| v.pos[2]).fold(0.0f32, f32::max);
        assert!(max_z_click < 2.2, "click left corner dent/spike z={}", max_z_click);
        assert!(sim.xpbd.max_fold_ratio() < 0.02);

        // 2. Small 12px accidental corner nudge + release
        sim.start_xpbd_grab(104.0, 456.0);
        sim.update_xpbd_grab(114.0, 446.0);
        for _ in 0..6 {
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..45 {
            sim.step(0.016);
        }
        let max_z_nudge = sim.vertices.iter().map(|v| v.pos[2]).fold(0.0f32, f32::max);
        assert!(max_z_nudge < 2.2, "small nudge left corner spike z={}", max_z_nudge);
        assert!(sim.xpbd.max_fold_ratio() < 0.02);
    }

    #[test]
    fn xpbd_deep_fold_over_tall_icon_lumps_never_interpenetrates() {
        let mut sim = ClothSim::new(100.0, 100.0, 480.0, 360.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        // Simulate a dense cluster of tall desktop icons directly under the center/right fold path
        sim.set_lumps_from_desktop_icons(&[
            (280.0, 270.0),
            (310.0, 260.0),
            (330.0, 290.0),
            (355.0, 250.0),
            (375.0, 280.0),
            (400.0, 240.0),
        ]);

        // Deeply fold bottom-left corner far up-right across all those tall icon lumps
        sim.start_xpbd_grab(104.0, 456.0);
        for step_i in 1..=45 {
            let t = step_i as f32 / 45.0;
            sim.update_xpbd_grab(104.0 + 380.0 * t, 456.0 - 290.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..45 {
            sim.step(0.016);
        }

        // Verify every folded underside vertex (normal.z < -0.3) stays strictly ABOVE any flat vertex beneath it
        let mut checked = 0usize;
        for (i, vi) in sim.vertices.iter().enumerate() {
            if vi.normal[2] < -0.3 {
                for (j, vj) in sim.vertices.iter().enumerate() {
                    if i != j && vj.normal[2] > 0.3 {
                        let dxy = (vi.pos[0] - vj.pos[0]).hypot(vi.pos[1] - vj.pos[1]);
                        if dxy < 10.0 {
                            let dist3 = (dxy * dxy + (vi.pos[2] - vj.pos[2]).powi(2)).sqrt();
                            assert!(
                                vi.pos[2] >= vj.pos[2] + 4.5 || dist3 >= 7.0,
                                "folded underside z={} punctured by flat lump vertex z={} (dxy={})",
                                vi.pos[2],
                                vj.pos[2],
                                dxy
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 40, "expected overlapped vertices verified, got {}", checked);
    }

    #[test]
    fn xpbd_large_scale_155_multi_fold_never_clips() {
        // Exact user scale 1.55 dimensions: 1080 x 810
        let mut sim = ClothSim::new(100.0, 100.0, 1080.0, 810.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.set_lumps_from_desktop_icons(&[(550.0, 480.0), (620.0, 520.0), (700.0, 460.0)]);

        // 1. Fold bottom-left corner up-right deeply
        sim.start_xpbd_grab(108.0, 902.0);
        for step_i in 1..=35 {
            let t = step_i as f32 / 35.0;
            sim.update_xpbd_grab(108.0 + 520.0 * t, 902.0 - 410.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();

        // 2. Fold top-right corner down-left over the rug too (multi-layer stack!)
        sim.start_xpbd_grab(1172.0, 108.0);
        for step_i in 1..=30 {
            let t = step_i as f32 / 30.0;
            sim.update_xpbd_grab(1172.0 - 460.0 * t, 108.0 + 340.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..45 {
            sim.step(0.016);
        }

        // Verify folds actually STAY folded (not vacuously flat!) and all overlapping layers stay separated
        let folded_verts = sim.vertices.iter().filter(|v| v.normal[2] < -0.35).count();
        assert!(
            folded_verts > 120 && sim.xpbd.max_fold_ratio() > 0.25,
            "expected multi-folds to stay folded at scale 1.55, got folded_verts={} fold_ratio={}",
            folded_verts,
            sim.xpbd.max_fold_ratio()
        );
        let mut checked = 0usize;
        for (i, vi) in sim.vertices.iter().enumerate() {
            if vi.normal[2] < -0.35 {
                for (j, vj) in sim.vertices.iter().enumerate() {
                    if i != j && vj.normal[2] > 0.35 && vj.pos[2] < 22.0 {
                        let dxy = (vi.pos[0] - vj.pos[0]).hypot(vi.pos[1] - vj.pos[1]);
                        if dxy < 14.0 {
                            assert!(
                                (vi.pos[2] - vj.pos[2]).abs() >= 4.0,
                                "layers collided at scale 1.55: z_i={} z_j={} (dxy={})",
                                vi.pos[2],
                                vj.pos[2],
                                dxy
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 40, "expected overlapping folded pairs verified, got {}", checked);
    }

    #[test]
    fn xpbd_extreme_crumple_multi_fold_and_perf_budget() {
        // Exact user scenario: scale 1.55 (1080 x 810), 4 overlapping folds + edge pushing + lumps + idle settle
        let mut sim = ClothSim::new(160.0, 160.0, 1080.0, 810.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.set_lumps_from_desktop_icons(&[
            (620.0, 520.0),
            (680.0, 540.0),
            (740.0, 510.0),
            (660.0, 600.0),
        ]);

        let t0 = std::time::Instant::now();
        let mut step_count = 0usize;

        // 1. Fold bottom-left corner far up-right over lumps
        sim.start_xpbd_grab(168.0, 962.0);
        for k in 1..=32 {
            let t = k as f32 / 32.0;
            sim.update_xpbd_grab(168.0 + 560.0 * t, 962.0 - 440.0 * t);
            sim.step(0.016);
            step_count += 1;
        }
        sim.end_xpbd_grab();

        // 2. Fold top-right corner down-left OVER the bottom-left fold
        sim.start_xpbd_grab(1232.0, 168.0);
        for k in 1..=32 {
            let t = k as f32 / 32.0;
            sim.update_xpbd_grab(1232.0 - 540.0 * t, 168.0 + 410.0 * t);
            sim.step(0.016);
            step_count += 1;
        }
        sim.end_xpbd_grab();

        // 3. Push bottom-right corner inward and scrub back-and-forth
        sim.start_xpbd_grab(1232.0, 962.0);
        for k in 1..=28 {
            let t = k as f32 / 28.0;
            sim.update_xpbd_grab(
                1232.0 - 420.0 * t + (t * 8.0).sin() * 45.0,
                962.0 - 340.0 * t,
            );
            sim.step(0.016);
            step_count += 1;
        }
        sim.end_xpbd_grab();

        // 4. Push top-left corner inward to stack 4th fold on top
        sim.start_xpbd_grab(168.0, 168.0);
        for k in 1..=28 {
            let t = k as f32 / 28.0;
            sim.update_xpbd_grab(168.0 + 380.0 * t, 168.0 + 300.0 * t);
            sim.step(0.016);
            step_count += 1;
        }
        sim.end_xpbd_grab();

        for _ in 0..75 {
            sim.step(0.016);
            step_count += 1;
        }

        let elapsed = t0.elapsed();
        let ms_per_step = elapsed.as_secs_f64() * 1000.0 / step_count as f64;
        eprintln!(
            "XPBD extreme 4-fold 1080x810 ({}x{}): {:.2} ms/step ({} steps in {:.2}s)",
            XPBD_COLS,
            XPBD_ROWS,
            ms_per_step,
            step_count,
            elapsed.as_secs_f64()
        );

        let folded_verts = sim.vertices.iter().filter(|v| v.normal[2] < -0.35).count();
        assert!(
            folded_verts > 150 && sim.xpbd.max_fold_ratio() > 0.25,
            "expected 4-fold 1.55x rug to stay folded, got folded_verts={} fold_ratio={}",
            folded_verts,
            sim.xpbd.max_fold_ratio()
        );

        // Verify zero NaNs, finite coordinates, and no collapsed structural edges
        for v in &sim.vertices {
            assert!(v.pos[0].is_finite() && v.pos[1].is_finite() && v.pos[2].is_finite());
            assert!(v.normal[0].is_finite() && v.normal[1].is_finite() && v.normal[2].is_finite());
        }
        let rest_dx = 1080.0 / (XPBD_COLS - 1) as f32;
        for r in 0..XPBD_ROWS {
            for c in 0..(XPBD_COLS - 1) {
                let a = &sim.vertices[r * XPBD_COLS + c].pos;
                let b = &sim.vertices[r * XPBD_COLS + c + 1].pos;
                let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
                assert!(
                    len > rest_dx * 0.72 && len < rest_dx * 1.28,
                    "edge stretched/crushed at ({},{}): len={} vs rest={}",
                    c, r, len, rest_dx
                );
            }
        }
        let crossings = count_rendered_mesh_self_intersections(&sim);
        assert_eq!(crossings, 0, "expected ZERO rendered triangle-triangle intersections in 4-fold crumple, found {}", crossings);
    }

    /// Exact Möller–Trumbore 3D segment-triangle piercing check across all non-neighboring rendered triangles.
    fn count_rendered_mesh_self_intersections(sim: &ClothSim) -> usize {
        fn seg_pierces_tri(p0: [f32; 3], p1: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
            let dir = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let h = [
                dir[1] * e2[2] - dir[2] * e2[1],
                dir[2] * e2[0] - dir[0] * e2[2],
                dir[0] * e2[1] - dir[1] * e2[0],
            ];
            let det = e1[0] * h[0] + e1[1] * h[1] + e1[2] * h[2];
            if det.abs() < 1e-5 {
                return false;
            }
            let inv_det = 1.0 / det;
            let s = [p0[0] - a[0], p0[1] - a[1], p0[2] - a[2]];
            let u = (s[0] * h[0] + s[1] * h[1] + s[2] * h[2]) * inv_det;
            if !(0.001..=0.999).contains(&u) {
                return false;
            }
            let q = [
                s[1] * e1[2] - s[2] * e1[1],
                s[2] * e1[0] - s[0] * e1[2],
                s[0] * e1[1] - s[1] * e1[0],
            ];
            let v = (dir[0] * q[0] + dir[1] * q[1] + dir[2] * q[2]) * inv_det;
            if v < 0.001 || u + v > 0.999 {
                return false;
            }
            let t = (e2[0] * q[0] + e2[1] * q[1] + e2[2] * q[2]) * inv_det;
            (0.01..=0.99).contains(&t)
        }

        let tris: Vec<[usize; 3]> = sim
            .indices
            .chunks_exact(3)
            .map(|t| [t[0] as usize, t[1] as usize, t[2] as usize])
            .collect();
        let boxes: Vec<([f32; 3], [f32; 3])> = tris
            .iter()
            .map(|&[i0, i1, i2]| {
                let p0 = sim.vertices[i0].pos;
                let p1 = sim.vertices[i1].pos;
                let p2 = sim.vertices[i2].pos;
                (
                    [
                        p0[0].min(p1[0]).min(p2[0]),
                        p0[1].min(p1[1]).min(p2[1]),
                        p0[2].min(p1[2]).min(p2[2]),
                    ],
                    [
                        p0[0].max(p1[0]).max(p2[0]),
                        p0[1].max(p1[1]).max(p2[1]),
                        p0[2].max(p1[2]).max(p2[2]),
                    ],
                )
            })
            .collect();

        let mut count = 0usize;
        for i in 0..tris.len() {
            let [a0, a1, a2] = tris[i];
            let (min_a, max_a) = boxes[i];
            let ca = ((a0 % XPBD_COLS) + (a1 % XPBD_COLS) + (a2 % XPBD_COLS)) as i32;
            let ra = ((a0 / XPBD_COLS) + (a1 / XPBD_COLS) + (a2 / XPBD_COLS)) as i32;
            for j in (i + 1)..tris.len() {
                let (min_b, max_b) = boxes[j];
                if max_a[0] < min_b[0]
                    || min_a[0] > max_b[0]
                    || max_a[1] < min_b[1]
                    || min_a[1] > max_b[1]
                    || max_a[2] < min_b[2]
                    || min_a[2] > max_b[2]
                {
                    continue;
                }
                let [b0, b1, b2] = tris[j];
                if a0 == b0 || a0 == b1 || a0 == b2 || a1 == b0 || a1 == b1 || a1 == b2 || a2 == b0 || a2 == b1 || a2 == b2 {
                    continue;
                }
                let cb = ((b0 % XPBD_COLS) + (b1 % XPBD_COLS) + (b2 % XPBD_COLS)) as i32;
                let rb = ((b0 / XPBD_COLS) + (b1 / XPBD_COLS) + (b2 / XPBD_COLS)) as i32;
                // Exclude immediate 1-ring neighboring quads (centroid sum delta < 6 means < 2 grid hops)
                if (ca - cb).abs() <= 5 && (ra - rb).abs() <= 5 {
                    continue;
                }
                let pa0 = sim.vertices[a0].pos;
                let pa1 = sim.vertices[a1].pos;
                let pa2 = sim.vertices[a2].pos;
                let pb0 = sim.vertices[b0].pos;
                let pb1 = sim.vertices[b1].pos;
                let pb2 = sim.vertices[b2].pos;
                if seg_pierces_tri(pa0, pa1, pb0, pb1, pb2)
                    || seg_pierces_tri(pa1, pa2, pb0, pb1, pb2)
                    || seg_pierces_tri(pa2, pa0, pb0, pb1, pb2)
                    || seg_pierces_tri(pb0, pb1, pa0, pa1, pa2)
                    || seg_pierces_tri(pb1, pb2, pa0, pa1, pa2)
                    || seg_pierces_tri(pb2, pb0, pa0, pa1, pa2)
                {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn xpbd_s_fold_pleat_and_manual_unfold_zero_self_intersections() {
        // Reproduces exact S-pleat + flap-into-flap edge collision + manual outward unfolding at scale 1.55
        let mut sim = ClothSim::new(160.0, 160.0, 1080.0, 810.0);
        sim.dust_enabled = false;
        sim.set_animation_mode(AnimationMode::RealisticCloth);

        let (start_cx, start_cy) = sim.active_center();

        // 1. Fold top-left corner VERY deeply down-right past center of rug
        sim.start_xpbd_grab(168.0, 168.0);
        for k in 1..=36 {
            let t = k as f32 / 36.0;
            sim.update_xpbd_grab(168.0 + 680.0 * t, 168.0 + 520.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..25 {
            sim.step(0.016);
        }
        assert_eq!(count_rendered_mesh_self_intersections(&sim), 0, "intersections after initial deep fold");

        // 2. Grab the already-folded tip and fold it BACK partway over the folded flap (creating a real 3-layer S-pleat!)
        let tip = sim.vertices[0].pos;
        sim.start_xpbd_grab(tip[0], tip[1] - tip[2] * 0.24);
        for k in 1..=24 {
            let t = k as f32 / 24.0;
            sim.update_xpbd_grab(tip[0] - 240.0 * t, tip[1] - 180.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..25 {
            sim.step(0.016);
        }
        // Verify pulling the folded flap outward did NOT rigid-slide the whole rug, and top-left is STILL folded in an S-pleat!
        let (mid_cx, mid_cy) = sim.active_center();
        assert!(
            (mid_cx - start_cx).hypot(mid_cy - start_cy) < 130.0,
            "unfolding/S-folding a flap must not rigid-carry the whole rug! delta=({}, {})",
            mid_cx - start_cx,
            mid_cy - start_cy
        );
        assert!(
            sim.vertices.iter().filter(|v| v.normal[2] < -0.35).count() > 80,
            "expected S-pleat to remain multi-layered"
        );
        assert_eq!(count_rendered_mesh_self_intersections(&sim), 0, "intersections after S-pleat");

        // 3. Fold bottom-left corner straight UP into the S-pleat crease and scrub sideways (colliding two folded flaps edge-on!)
        sim.start_xpbd_grab(168.0, 962.0);
        for k in 1..=34 {
            let t = k as f32 / 34.0;
            let scrub = (t * 10.0).sin() * 60.0;
            sim.update_xpbd_grab(168.0 + 380.0 * t + scrub, 962.0 - 540.0 * t);
            sim.step(0.016);
        }
        sim.end_xpbd_grab();
        for _ in 0..45 {
            sim.step(0.016);
        }
        let crossings = count_rendered_mesh_self_intersections(&sim);
        assert_eq!(
            crossings, 0,
            "expected ZERO rendered triangle-triangle intersections after S-pleat + flap-on-flap collision, found {}",
            crossings
        );
    }

    #[test]
    fn xpbd_scripted_foot_lift_at_scale_155_is_finite_and_visible() {
        let mut sim = ClothSim::new(320.0, 320.0, 1080.0, 810.0);
        sim.set_animation_mode(AnimationMode::RealisticCloth);
        sim.start_scripted_lift(1400.0, 725.0, -1.0, 0.0);
        for i in 0..45 {
            let t = (i as f32 / 44.0).min(1.0);
            sim.update_scripted_lift(52.0 * t, 75.0 * t);
            sim.step(0.016);
        }
        let pos = sim.scripted_lift_screen_pos().expect("active scripted lift pos");
        assert!(pos.0.is_finite() && pos.1.is_finite());
        assert!(sim.vertices.iter().all(|v| v.pos[0].is_finite() && v.pos[1].is_finite() && v.pos[2].is_finite()));
        let max_z = sim.vertices.iter().map(|v| v.pos[2]).fold(0.0f32, f32::max);
        assert!(max_z > 20.0, "expected rug edge visibly lifted, got max_z={max_z}");
        sim.release_scripted_lift();
        for _ in 0..30 {
            sim.step(0.016);
        }
        assert!(sim.vertices.iter().all(|v| v.pos[0].is_finite() && v.pos[1].is_finite() && v.pos[2].is_finite()));
    }
}
