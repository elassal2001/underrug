use crate::desktop_icons::{
    DesktopIconInfo, ICON_VISUAL_CENTER_OFFSET_X, ICON_VISUAL_CENTER_OFFSET_Y,
};
use crate::witch_reactions::{ReactionKind, pick_reaction};

pub const BROOM_COM_INTERVAL_SEC: f32 = 0.04; // 25 Hz max Shell COM updates
pub const MAX_OVERLAY_DUST: usize = 160;

/// Full 14-frame animation library for the realistic Arabic tarha witch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WitchPose {
    Idle = 0,
    Walk1 = 1,
    Walk2 = 2,
    Walk3 = 3,
    Walk4 = 4,
    Sweep1 = 5, // windup back
    Sweep2 = 6, // contact (sweep_a)
    Sweep3 = 7, // full push (sweep_b)
    Sweep4 = 8, // follow-through
    Lift1 = 9,  // half ankle lift
    Lift2 = 10, // shin-high foot lift holding rug edge (lift_rug_foot)
    Under1 = 11, // foot up + broom pulled back
    Under2 = 12, // foot up + broom sweeping low (sweep_under_rug)
    Under3 = 13, // foot up + deep tuck forward
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BroomPhase {
    /// Witch is hidden (broom_enabled == false or rug hidden).
    Hidden,
    /// Witch stands calmly on top of her rug, clickable and ready!
    StandOnRug,
    /// User clicked the witch; desktop stays 100% normal (no circles / no veil)
    /// while waiting for native Windows Explorer icon selection.
    WaitingSelection,
    /// Walking across the desktop off her rug toward the next selected icon.
    WalkToIcon,
    /// Continuously sweeping the icon(s) stroke-by-stroke toward the rug staging pile.
    SweepIconToRug,
    /// Walking neatly into foot-lift position beside the chosen rug edge.
    ApproachRugEdge,
    /// Raising her boot smoothly (`Lift1` -> `Lift2`) while physically lifting the rug edge.
    LiftRugWithFoot,
    /// Holding rug edge open with her boot while sweeping all staged icons underneath.
    SweepUnderRug,
    /// Lowering her boot (`Lift2` -> `Lift1` -> `Idle`) and releasing the rug to slap & settle.
    LowerFootAndDrop,
    /// Walking smoothly all the way back onto her own rug to stand ready again.
    WalkBackToRug,
}

#[derive(Clone, Debug)]
pub struct TrackedIcon {
    pub parsing_name: String,
    #[allow(dead_code)]
    pub display_name: String,
    pub x: f32, // screen visual center X
    pub y: f32, // screen visual center Y
    pub vx: f32,
    pub vy: f32,
    pub mass: f32,
    pub last_sent_x: i32,
    pub last_sent_y: i32,
    /// Icon has been swept into the staging pile right outside the rug edge.
    pub staged: bool,
    /// Icon has been swept completely underneath the rug.
    pub swept_under: bool,
    pub dirty_com: bool,
    pub tuck_slot_x: f32,
    pub tuck_slot_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BroomSfxEvent {
    Swish,
    FootLift,
    RugThump,
}

#[derive(Clone, Copy, Debug)]
pub struct RugScreenRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl RugScreenRect {
    pub fn right(&self) -> f32 {
        self.left + self.width
    }
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
    pub fn center_x(&self) -> f32 {
        self.left + self.width * 0.5
    }
    pub fn center_y(&self) -> f32 {
        self.top + self.height * 0.5
    }
    /// Default resting spot RIGHT BESIDE the rug (parquet floor next to the right or left edge).
    pub fn default_witch_beside_rug(
        &self,
        desktop_bounds: (f32, f32, f32, f32),
    ) -> (f32, f32, bool) {
        let right_space = desktop_bounds.2 - self.right();
        let left_space = self.left - desktop_bounds.0;
        let wy = (self.center_y() + self.height * 0.14)
            .clamp(desktop_bounds.1 + 140.0, desktop_bounds.3 - 30.0);
        if right_space >= 150.0 || right_space >= left_space {
            let wx = (self.right() + 92.0)
                .clamp(desktop_bounds.0 + 70.0, desktop_bounds.2 - 70.0);
            (wx, wy, false) // face LEFT toward the rug!
        } else {
            let wx = (self.left - 92.0)
                .clamp(desktop_bounds.0 + 70.0, desktop_bounds.2 - 70.0);
            (wx, wy, true) // face RIGHT toward the rug!
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TargetSpot {
    pub edge_x: f32,
    pub edge_y: f32,
    pub inward_dx: f32,
    pub inward_dy: f32,
    pub facing_right: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct OverlayDust {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub radius: f32,
    pub grow_rate: f32,
    pub life: f32,
    pub max_life: f32,
    pub is_wisp: bool,
    pub seed: f32,
}

#[derive(Clone, Debug)]
pub struct RugDustRequest {
    pub screen_x: f32,
    pub screen_y: f32,
    pub dir_x: f32,
    pub dir_y: f32,
    pub intensity: f32,
}

#[derive(Clone, Debug)]
pub enum BroomStepOutput {
    None,
    StartLift(TargetSpot),
    UpdateLift {
        lift_z: f32,
        inward_pull_px: f32,
    },
    ReleaseLift {
        settle_wave: f32,
        refresh_lumps: bool,
    },
    SweepCompleted {
        swept_count: usize,
    },
}

struct Rng(u32);
impl Rng {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32) / (u32::MAX as f32)
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

pub struct BroomController {
    pub phase: BroomPhase,
    pub icons: Vec<TrackedIcon>,
    pub active_icon_idx: Option<usize>,
    pub target_spot: Option<TargetSpot>,

    // Witch state (screen coords of standing foot sole center)
    pub witch_x: f32,
    pub witch_y: f32,
    pub facing_right: bool,
    pub pose: WitchPose,
    pub prev_pose: WitchPose,
    pub pose_blend: f32, // 0..1 smooth cross-fade hint
    pub bob_y: f32,      // subtle vertical gait/breathing bounce in px
    pub anim_time: f32,
    pub sprite_height_px: f32,
    pub waiting_selected_count: usize,

    // Internal animation timers
    phase_timer: f32,
    cycle_phase: f32,
    com_accum: f32,
    dust_accum: f32,
    pub lift_z_current: f32,
    pub inward_pull_current: f32,
    pub drop_triggered: bool,
    pub swept_count_this_session: usize,
    sweep_under_progress: f32,

    // Per-pose exact boot-toe offsets (measured from matted PNGs; units = fraction of sprite height)
    pub lift2_foot_offset: (f32, f32),
    pub under_foot_offset: (f32, f32),

    // Dust particles (local to witch window + forwarded GPU requests for rug)
    pub overlay_dust: Vec<OverlayDust>,
    pub rug_dust_queue: Vec<RugDustRequest>,
    pub sfx_events: Vec<BroomSfxEvent>,
    pub floor_friction: f32,
    last_sweep_frame: usize,
    rng: Rng,

    // Independent desktop home position (does NOT move when the user drags/moves the rug!)
    pub custom_home_pos: Option<(f32, f32)>,
    pub custom_home_facing_right: bool,
    pub is_user_dragging: bool,

    // Interactive Egyptian speech bubble & playful click bounce
    pub speech_text: Option<&'static str>,
    pub speech_timer: f32,
    pub speech_max_timer: f32,
    pub idle_chatter_timer: f32,
    pub poke_bounce: f32,
    pub is_hovered: bool,
    reaction_cursors: [usize; 10],
    drag_announced: bool,

    pub desktop_bounds: (f32, f32, f32, f32),
    pub rug_scale: f32,
}

impl Default for BroomController {
    fn default() -> Self {
        Self::new()
    }
}

impl BroomController {
    pub fn new() -> Self {
        Self {
            phase: BroomPhase::Hidden,
            icons: Vec::new(),
            active_icon_idx: None,
            target_spot: None,
            witch_x: 640.0,
            witch_y: 420.0,
            facing_right: true,
            pose: WitchPose::Idle,
            prev_pose: WitchPose::Idle,
            pose_blend: 1.0,
            bob_y: 0.0,
            anim_time: 0.0,
            sprite_height_px: 230.0,
            waiting_selected_count: 0,
            phase_timer: 0.0,
            cycle_phase: 0.0,
            com_accum: 0.0,
            dust_accum: 0.0,
            lift_z_current: 0.0,
            inward_pull_current: 0.0,
            drop_triggered: false,
            swept_count_this_session: 0,
            sweep_under_progress: 0.0,
            lift2_foot_offset: (0.336, -0.138),
            under_foot_offset: (0.396, -0.126),
            overlay_dust: Vec::with_capacity(MAX_OVERLAY_DUST),
            rug_dust_queue: Vec::new(),
            sfx_events: Vec::new(),
            floor_friction: 5.8,
            last_sweep_frame: 99,
            rng: Rng(0x7B12_C49D),
            custom_home_pos: None,
            custom_home_facing_right: false,
            is_user_dragging: false,
            speech_text: None,
            speech_timer: 0.0,
            speech_max_timer: 3.6,
            idle_chatter_timer: 6.5,
            poke_bounce: 0.0,
            is_hovered: false,
            reaction_cursors: [0; 10],
            drag_announced: false,
            desktop_bounds: (0.0, 0.0, 1920.0, 1080.0),
            rug_scale: 1.0,
        }
    }

    pub fn say(&mut self, kind: ReactionKind, duration: f32) {
        let idx = kind as usize;
        let line = pick_reaction(kind, &mut self.reaction_cursors[idx]);
        self.speech_text = Some(line);
        self.speech_timer = duration;
        self.speech_max_timer = duration;
        self.idle_chatter_timer = 14.0 + self.rng.range(0.0, 10.0);
    }

    pub fn trigger_poke(&mut self) {
        self.poke_bounce = 1.0;
    }

    pub fn set_hovered(&mut self, hovered: bool) {
        if hovered && !self.is_hovered && self.phase == BroomPhase::StandOnRug && self.speech_timer <= 0.0 {
            self.say(ReactionKind::Idle, 3.2);
            self.poke_bounce = self.poke_bounce.max(0.45);
        }
        self.is_hovered = hovered;
    }

    /// Returns `(full_text, alpha, elapsed_sec, remaining_sec)` for smooth glass pop-in,
    /// typewriter reveal, shimmer sweep, and gentle fade-out animations.
    pub fn active_speech_animated(&self) -> Option<(&'static str, f32, f32, f32)> {
        if self.speech_timer > 0.0 {
            let text = self.speech_text?;
            let rem = self.speech_timer;
            let elapsed = (self.speech_max_timer - rem).max(0.0);
            let fade_in = (elapsed / 0.22).clamp(0.0, 1.0);
            let fade_out = (rem / 0.45).clamp(0.0, 1.0);
            let ease_in = 1.0 - (1.0 - fade_in).powi(3);
            let ease_out = fade_out * fade_out;
            Some((text, ease_in * ease_out, elapsed, rem))
        } else {
            None
        }
    }

    pub fn set_floor_friction_from_floor(&mut self, active_floor: Option<usize>) {
        self.floor_friction = match active_floor {
            Some(idx) if idx >= 5 => 4.5, // Ceramic tiles: slicker glide
            Some(_) => 6.6,               // Parquet wood: warm tactile drag
            None => 5.8,                  // Default balanced floor friction
        };
    }

    pub fn set_saved_home(&mut self, pos: Option<(f32, f32)>, facing_right: bool) {
        self.custom_home_pos = pos;
        self.custom_home_facing_right = facing_right;
    }

    pub fn take_sfx_events(&mut self) -> Vec<BroomSfxEvent> {
        std::mem::take(&mut self.sfx_events)
    }

    pub fn home_pos_for_rug(&self, rug: RugScreenRect) -> (f32, f32, bool) {
        if let Some((wx, wy)) = self.custom_home_pos {
            let wx = wx.clamp(self.desktop_bounds.0 + 56.0, self.desktop_bounds.2 - 56.0);
            let wy = wy.clamp(self.desktop_bounds.1 + 120.0, self.desktop_bounds.3 - 20.0);
            (wx, wy, self.custom_home_facing_right)
        } else {
            rug.default_witch_beside_rug(self.desktop_bounds)
        }
    }

    pub fn drag_to(&mut self, sx: f32, sy: f32, rug: RugScreenRect) {
        if self.is_sweeping() {
            return;
        }
        let wx = sx.clamp(self.desktop_bounds.0 + 56.0, self.desktop_bounds.2 - 56.0);
        let wy = (sy + 100.0).clamp(self.desktop_bounds.1 + 120.0, self.desktop_bounds.3 - 20.0);
        self.witch_x = wx;
        self.witch_y = wy;
        // Face toward the rug naturally while placing her
        self.facing_right = wx <= rug.center_x();
        self.custom_home_pos = Some((wx, wy));
        self.custom_home_facing_right = self.facing_right;
        self.is_user_dragging = true;
        if !self.drag_announced {
            self.drag_announced = true;
            self.say(ReactionKind::Drag, 2.8);
            self.poke_bounce = 0.65;
        }
    }

    pub fn end_drag(&mut self) {
        if self.is_user_dragging {
            self.say(ReactionKind::Drop, 2.6);
            self.poke_bounce = 0.85;
        }
        self.is_user_dragging = false;
        self.drag_announced = false;
    }

    pub fn is_visible(&self) -> bool {
        self.phase != BroomPhase::Hidden
    }

    pub fn is_sweeping(&self) -> bool {
        matches!(
            self.phase,
            BroomPhase::WalkToIcon
                | BroomPhase::SweepIconToRug
                | BroomPhase::ApproachRugEdge
                | BroomPhase::LiftRugWithFoot
                | BroomPhase::SweepUnderRug
                | BroomPhase::LowerFootAndDrop
                | BroomPhase::WalkBackToRug
        )
    }

    pub fn is_animating(&self) -> bool {
        self.is_sweeping()
            || !self.overlay_dust.is_empty()
            || self.phase == BroomPhase::WaitingSelection
            || self.pose_blend < 0.99
            || self.speech_timer > 0.0
            || self.poke_bounce > 0.01
    }

    pub fn set_enabled_on_rug(
        &mut self,
        enabled: bool,
        rug: RugScreenRect,
        desktop_bounds: (f32, f32, f32, f32),
        rug_scale: f32,
    ) {
        self.desktop_bounds = desktop_bounds;
        self.rug_scale = rug_scale.clamp(0.55, 1.55);
        self.sprite_height_px = (224.0 * self.rug_scale.powf(0.24)).clamp(185.0, 260.0);
        if !enabled {
            self.phase = BroomPhase::Hidden;
            self.icons.clear();
            self.active_icon_idx = None;
            self.target_spot = None;
            self.overlay_dust.clear();
            self.waiting_selected_count = 0;
            return;
        }
        if self.phase == BroomPhase::Hidden {
            let (hx, hy, face_r) = self.home_pos_for_rug(rug);
            self.witch_x = hx;
            self.witch_y = hy;
            self.facing_right = face_r;
            // Lock her initial desktop spot so moving the rug later NEVER drags her along!
            if self.custom_home_pos.is_none() {
                self.custom_home_pos = Some((hx, hy));
                self.custom_home_facing_right = face_r;
            }
            self.set_pose(WitchPose::Idle);
            self.phase = BroomPhase::StandOnRug;
            self.say(ReactionKind::Idle, 3.8);
        }
    }

    /// The witch stays anchored at her own desktop position and does NOT move with the rug.
    pub fn sync_home_with_rug(&mut self, _rug: RugScreenRect, rug_scale: f32) {
        self.rug_scale = rug_scale.clamp(0.55, 1.55);
        self.sprite_height_px = (224.0 * self.rug_scale.powf(0.24)).clamp(185.0, 260.0);
    }

    pub fn enter_waiting_selection(&mut self, preselected_count: usize) {
        if self.phase == BroomPhase::Hidden {
            return;
        }
        self.phase = BroomPhase::WaitingSelection;
        self.phase_timer = 0.0;
        self.waiting_selected_count = preselected_count;
        self.set_pose(WitchPose::Idle);
        self.poke_bounce = 1.0;
        self.say(ReactionKind::ClickWait, 5.2);
    }

    pub fn cancel_to_rug(&mut self, rug: RugScreenRect) {
        if self.phase == BroomPhase::Hidden {
            return;
        }
        let was_sweeping = self.is_sweeping();
        self.icons.clear();
        self.active_icon_idx = None;
        self.target_spot = None;
        self.waiting_selected_count = 0;
        self.lift_z_current = 0.0;
        self.inward_pull_current = 0.0;
        let (hx, hy, face_r) = self.home_pos_for_rug(rug);
        if was_sweeping {
            // Walk smoothly back beside her rug instead of teleporting!
            let _ = (hx, hy, face_r);
            self.phase = BroomPhase::WalkBackToRug;
            self.phase_timer = 0.0;
            self.say(ReactionKind::Cancel, 3.0);
        } else {
            self.witch_x = hx;
            self.witch_y = hy;
            self.facing_right = face_r;
            self.phase = BroomPhase::StandOnRug;
            self.set_pose(WitchPose::Idle);
            self.say(ReactionKind::Cancel, 2.6);
        }
    }

    pub fn start_sweep_selected(
        &mut self,
        selected: &[DesktopIconInfo],
        rug: RugScreenRect,
        desktop_bounds: (f32, f32, f32, f32),
        rug_scale: f32,
    ) -> bool {
        if selected.is_empty() {
            return false;
        }
        self.desktop_bounds = desktop_bounds;
        self.rug_scale = rug_scale.clamp(0.55, 1.55);
        self.sprite_height_px = (224.0 * self.rug_scale.powf(0.24)).clamp(185.0, 260.0);

        // Choose nearest horizontal rug edge (left or right) to centroid of selected icons
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        for ic in selected {
            sx += ic.x;
            sy += ic.y;
        }
        sx /= selected.len() as f32;
        sy /= selected.len() as f32;

        let rug_cx = rug.center_x();
        let clamped_y = sy.clamp(rug.top + 56.0, rug.bottom() - 56.0);
        let spot = if sx <= rug_cx {
            TargetSpot {
                edge_x: rug.left,
                edge_y: clamped_y,
                inward_dx: 1.0,
                inward_dy: 0.0,
                facing_right: true,
            }
        } else {
            TargetSpot {
                edge_x: rug.right(),
                edge_y: clamped_y,
                inward_dx: -1.0,
                inward_dy: 0.0,
                facing_right: false,
            }
        };

        let pad_x = 64.0f32.min(rug.width * 0.22);
        let pad_y = 62.0f32.min(rug.height * 0.22);
        let inner_l = rug.left + pad_x;
        let inner_r = rug.right() - pad_x;
        let inner_t = rug.top + pad_y;
        let inner_b = rug.bottom() - pad_y;

        self.icons = selected
            .iter()
            .enumerate()
            .map(|(idx, ic)| {
                let row = (idx / 4) as f32;
                let col = (idx % 4) as f32;
                let slot_x = (spot.edge_x + spot.inward_dx * (112.0 + col * 60.0))
                    .clamp(inner_l, inner_r);
                let slot_y = (spot.edge_y + (row - 0.5) * 58.0 + ((idx as f32 * 1.9).sin() * 14.0))
                    .clamp(inner_t, inner_b);
                let mass = 0.86 + ((idx as f32 * 1.618).fract()) * 0.36;
                TrackedIcon {
                    parsing_name: ic.parsing_name.clone(),
                    display_name: ic.display_name.clone(),
                    x: ic.x,
                    y: ic.y,
                    vx: 0.0,
                    vy: 0.0,
                    mass,
                    last_sent_x: ic.raw_x,
                    last_sent_y: ic.raw_y,
                    staged: false,
                    swept_under: false,
                    dirty_com: false,
                    tuck_slot_x: slot_x,
                    tuck_slot_y: slot_y,
                }
            })
            .collect();

        self.target_spot = Some(spot);
        self.active_icon_idx = self.pick_next_unstaged_icon(spot);
        self.waiting_selected_count = 0;
        self.phase_timer = 0.0;
        self.cycle_phase = 0.0;
        self.last_sweep_frame = 99;
        self.com_accum = 0.0;
        self.dust_accum = 0.0;
        self.lift_z_current = 0.0;
        self.inward_pull_current = 0.0;
        self.drop_triggered = false;
        self.sweep_under_progress = 0.0;
        self.swept_count_this_session = 0;

        if self.active_icon_idx.is_some() {
            self.phase = BroomPhase::WalkToIcon;
            self.say(ReactionKind::WalkToIcon, 3.2);
        } else {
            self.phase = BroomPhase::ApproachRugEdge;
            self.say(ReactionKind::LiftRug, 2.8);
        }
        self.poke_bounce = 0.85;
        true
    }

    fn set_pose(&mut self, next: WitchPose) {
        if self.pose != next {
            self.prev_pose = self.pose;
            self.pose = next;
            self.pose_blend = 0.0;
        }
    }

    /// Picks the farthest unstaged icon from the rug staging edge so she sweeps inward cleanly.
    fn pick_next_unstaged_icon(&self, spot: TargetSpot) -> Option<usize> {
        let stage_x = spot.edge_x - spot.inward_dx * 48.0;
        let stage_y = spot.edge_y - spot.inward_dy * 40.0;
        let mut best: Option<(usize, f32)> = None;
        for (i, ic) in self.icons.iter().enumerate() {
            if ic.staged || ic.swept_under {
                continue;
            }
            let d = (ic.x - stage_x).hypot(ic.y - stage_y);
            if best.is_none_or(|(_, bd)| d > bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    pub fn broom_tip_pos(&self) -> (f32, f32) {
        let dir = if self.facing_right { 1.0 } else { -1.0 };
        let h = self.sprite_height_px;
        let reach = match self.pose {
            WitchPose::Sweep1 => 0.14 * h,
            WitchPose::Sweep2 => 0.27 * h,
            WitchPose::Sweep3 => 0.36 * h,
            WitchPose::Sweep4 => 0.41 * h,
            WitchPose::Under1 => 0.28 * h,
            WitchPose::Under2 => 0.39 * h,
            WitchPose::Under3 => 0.45 * h,
            _ => 0.22 * h,
        };
        (self.witch_x + dir * reach, self.witch_y - 0.03 * h)
    }

    pub fn foot_lift_offset(&self) -> (f32, f32) {
        let dir = if self.facing_right { 1.0 } else { -1.0 };
        let h = self.sprite_height_px;
        let (dx, dy) = match self.pose {
            WitchPose::Under1 | WitchPose::Under2 | WitchPose::Under3 => self.under_foot_offset,
            _ => self.lift2_foot_offset,
        };
        (dir * dx * h, dy * h)
    }

    pub fn spawn_overlay_dust(&mut self, x: f32, y: f32, dir_x: f32, dir_y: f32, intensity: f32) {
        let len = dir_x.hypot(dir_y);
        let (nx, ny) = if len > 1e-4 {
            (dir_x / len, dir_y / len)
        } else {
            (0.0, -1.0)
        };
        let scale = intensity.clamp(0.4, 2.0);
        let count = (5.0 * scale).round() as usize;
        for _ in 0..count {
            if self.overlay_dust.len() >= MAX_OVERLAY_DUST {
                self.overlay_dust.remove(0);
            }
            let is_wisp = self.rng.next_f32() < 0.40;
            let ang = self.rng.range(0.0, std::f32::consts::TAU);
            let spd = if is_wisp {
                self.rng.range(16.0, 44.0) * scale
            } else {
                self.rng.range(24.0, 74.0) * scale
            };
            let max_life = if is_wisp {
                self.rng.range(0.48, 0.95)
            } else {
                self.rng.range(0.55, 1.25)
            };
            self.overlay_dust.push(OverlayDust {
                x: x + self.rng.range(-16.0, 16.0),
                y: y + self.rng.range(-10.0, 10.0),
                vx: ang.cos() * spd + nx * 88.0 * scale,
                vy: ang.sin() * spd + ny * 48.0 * scale - 10.0,
                radius: if is_wisp {
                    self.rng.range(9.0, 18.0) * scale
                } else {
                    self.rng.range(1.2, 2.6)
                },
                grow_rate: if is_wisp { 18.0 } else { 0.25 },
                life: max_life,
                max_life,
                is_wisp,
                seed: self.rng.range(0.0, 100.0),
            });
        }
    }

    fn walk_toward(&mut self, tx: f32, ty: f32, speed_px_s: f32, dt: f32) -> bool {
        let dx = tx - self.witch_x;
        let dy = ty - self.witch_y;
        let dist = dx.hypot(dy);
        if dx.abs() > 3.0 {
            self.facing_right = dx > 0.0;
        }
        if dist <= speed_px_s * dt + 4.0 {
            self.witch_x = tx;
            self.witch_y = ty;
            self.bob_y = 0.0;
            return true;
        }
        self.witch_x += (dx / dist) * speed_px_s * dt;
        self.witch_y += (dy / dist) * speed_px_s * dt;

        // Smooth 4-frame biomechanical walk cycle (Contact R -> Passing R -> Contact L -> Passing L)
        self.cycle_phase += dt * 7.8;
        let frame = (self.cycle_phase as usize) % 4;
        let p = match frame {
            0 => WitchPose::Walk1,
            1 => WitchPose::Walk2,
            2 => WitchPose::Walk3,
            _ => WitchPose::Walk4,
        };
        self.set_pose(p);
        // Subtle vertical bob higher on passing frames, grounded on contact frames
        self.bob_y = -((self.cycle_phase * std::f32::consts::PI).sin().abs()) * 4.2;
        false
    }

    pub fn step(
        &mut self,
        raw_dt: f32,
        rug: RugScreenRect,
        foot_world_pos: Option<(f32, f32)>,
        dust_enabled: bool,
    ) -> (BroomStepOutput, Vec<(String, i32, i32)>) {
        let dt = raw_dt.clamp(0.002, 0.035);
        self.anim_time += dt;
        self.phase_timer += dt;
        self.com_accum += dt;
        self.dust_accum += dt;
        self.pose_blend = (self.pose_blend + dt * 14.0).min(1.0);
        if self.speech_timer > 0.0 {
            self.speech_timer = (self.speech_timer - dt).max(0.0);
        }
        if self.poke_bounce > 0.0 {
            self.poke_bounce = (self.poke_bounce - dt * 3.8).max(0.0);
        }

        // Update local dust
        let t_now = self.anim_time;
        self.overlay_dust.retain_mut(|p| {
            p.life -= dt;
            if p.life <= 0.0 {
                return false;
            }
            let turb_x = (t_now * 2.9 + p.seed).sin() * 12.0;
            let turb_y = (t_now * 2.2 + p.seed * 1.4).cos() * 9.0;
            p.x += (p.vx + turb_x) * dt;
            p.y += (p.vy + turb_y) * dt;
            let drag = if p.is_wisp { (-3.0 * dt).exp() } else { (-1.9 * dt).exp() };
            p.vx *= drag;
            p.vy = p.vy * drag - 5.0 * dt;
            p.radius += p.grow_rate * dt;
            true
        });

        // Update icon velocity / floor-friction physics & soft icon-to-icon elastic separation
        let friction_decay = (-self.floor_friction * dt).exp();
        let n_icons = self.icons.len();
        for i in 0..n_icons {
            let ic = &mut self.icons[i];
            if ic.swept_under {
                ic.vx = 0.0;
                ic.vy = 0.0;
                continue;
            }
            let spd = ic.vx.hypot(ic.vy);
            if spd > 1.5 {
                let prev_x = ic.x;
                let prev_y = ic.y;
                ic.x = (ic.x + ic.vx * dt)
                    .clamp(self.desktop_bounds.0 + 36.0, self.desktop_bounds.2 - 36.0);
                ic.y = (ic.y + ic.vy * dt)
                    .clamp(self.desktop_bounds.1 + 36.0, self.desktop_bounds.3 - 36.0);
                if (ic.x - prev_x).abs() > 0.05 || (ic.y - prev_y).abs() > 0.05 {
                    ic.dirty_com = true;
                }
                ic.vx *= friction_decay;
                ic.vy *= friction_decay;
                if dust_enabled && spd > 140.0 && self.rng.next_f32() < 0.22 {
                    let (vx, vy, ix, iy) = (ic.vx, ic.vy, ic.x, ic.y);
                    self.spawn_overlay_dust(ix, iy, -vx * 0.2, -vy * 0.2 - 12.0, 0.45);
                }
            } else {
                ic.vx = 0.0;
                ic.vy = 0.0;
            }
        }
        // Soft separation so swept icons form a natural loose pile instead of stacking in 1 pixel
        let min_sep = 46.0f32;
        for i in 0..n_icons {
            if self.icons[i].swept_under {
                continue;
            }
            for j in (i + 1)..n_icons {
                if self.icons[j].swept_under {
                    continue;
                }
                let dx = self.icons[j].x - self.icons[i].x;
                let dy = self.icons[j].y - self.icons[i].y;
                let d = dx.hypot(dy);
                if d > 0.01 && d < min_sep {
                    let push = (min_sep - d) * 0.14;
                    let nx = dx / d;
                    let ny = dy / d;
                    self.icons[i].x -= nx * push;
                    self.icons[i].y -= ny * push;
                    self.icons[j].x += nx * push;
                    self.icons[j].y += ny * push;
                    self.icons[i].dirty_com = true;
                    self.icons[j].dirty_com = true;
                }
            }
        }

        let mut output = BroomStepOutput::None;

        match self.phase {
            BroomPhase::Hidden => {}

            BroomPhase::StandOnRug => {
                self.set_pose(WitchPose::Idle);
                // Gentle calm breathing motion + playful bounce on click/hover
                let hop = (self.poke_bounce * std::f32::consts::PI).sin().abs() * 14.0;
                self.bob_y = (self.anim_time * 1.9).sin() * 1.5 - hop;
                if self.speech_timer <= 0.0 {
                    self.idle_chatter_timer -= dt;
                    if self.idle_chatter_timer <= 0.0 {
                        self.say(ReactionKind::Idle, 3.8);
                    }
                }
            }

            BroomPhase::WaitingSelection => {
                self.set_pose(WitchPose::Idle);
                let hop = (self.poke_bounce * std::f32::consts::PI).sin().abs() * 12.0;
                self.bob_y = (self.anim_time * 2.5).sin() * 1.8 - hop;
            }

            BroomPhase::WalkToIcon => {
                let Some(spot) = self.target_spot else {
                    self.cancel_to_rug(rug);
                    return (BroomStepOutput::None, Vec::new());
                };
                if self.active_icon_idx.is_none() {
                    self.active_icon_idx = self.pick_next_unstaged_icon(spot);
                }
                let Some(idx) = self.active_icon_idx else {
                    self.phase = BroomPhase::ApproachRugEdge;
                    self.phase_timer = 0.0;
                    return (BroomStepOutput::None, Vec::new());
                };
                let ic = &self.icons[idx];
                // Stand behind the icon relative to the rug edge so we sweep it TOWARD the rug!
                let stand_dir_x = if spot.inward_dx > 0.0 { -1.0 } else { 1.0 };
                let stand_x = (ic.x + stand_dir_x * (0.28 * self.sprite_height_px))
                    .clamp(self.desktop_bounds.0 + 48.0, self.desktop_bounds.2 - 48.0);
                let stand_y = (ic.y + 8.0)
                    .clamp(self.desktop_bounds.1 + 120.0, self.desktop_bounds.3 - 14.0);

                if self.walk_toward(stand_x, stand_y, 310.0, dt) {
                    self.facing_right = spot.facing_right;
                    self.phase = BroomPhase::SweepIconToRug;
                    self.phase_timer = 0.0;
                    self.cycle_phase = 0.0;
                    self.say(ReactionKind::Sweep, 3.4);
                }
            }

            BroomPhase::SweepIconToRug => {
                let Some(spot) = self.target_spot else {
                    self.cancel_to_rug(rug);
                    return (BroomStepOutput::None, Vec::new());
                };
                let Some(idx) = self.active_icon_idx else {
                    self.phase = BroomPhase::ApproachRugEdge;
                    self.phase_timer = 0.0;
                    return (BroomStepOutput::None, Vec::new());
                };

                let stage_x = spot.edge_x - spot.inward_dx * 48.0;
                let stage_y = spot.edge_y - spot.inward_dy * 38.0;

                // Full 4-frame sweeping stroke cycle (Windup -> Contact -> Full Push -> Follow-through)
                self.cycle_phase += dt * 7.2;
                let frame = (self.cycle_phase as usize) % 4;
                let p = match frame {
                    0 => WitchPose::Sweep1,
                    1 => WitchPose::Sweep2,
                    2 => WitchPose::Sweep3,
                    _ => WitchPose::Sweep4,
                };
                self.set_pose(p);
                let is_pushing_frame = matches!(frame, 1 | 2);
                if frame != self.last_sweep_frame {
                    self.last_sweep_frame = frame;
                    if frame == 1 {
                        self.sfx_events.push(BroomSfxEvent::Swish);
                    }
                }
                self.bob_y = if is_pushing_frame { 2.5 } else { 0.0 };

                let ic_x = self.icons[idx].x;
                let ic_y = self.icons[idx].y;
                let to_stage_x = stage_x - ic_x;
                let to_stage_y = stage_y - ic_y;
                let dist = to_stage_x.hypot(to_stage_y);

                let (nx, ny) = if dist > 1e-4 {
                    (to_stage_x / dist, to_stage_y / dist)
                } else {
                    (spot.inward_dx, spot.inward_dy)
                };
                if nx.abs() > 0.08 {
                    self.facing_right = nx > 0.0;
                }

                // Impulse-based push on bristle contact frames (Sweep2 -> Sweep3) with floor friction glide!
                let mut touched_any = false;
                if is_pushing_frame {
                    let impulse_mag = if frame == 2 { 520.0 } else { 320.0 };
                    for (i, ic) in self.icons.iter_mut().enumerate() {
                        if ic.staged || ic.swept_under {
                            continue;
                        }
                        let d_active = (ic.x - ic_x).hypot(ic.y - ic_y);
                        if i == idx || d_active < 104.0 {
                            let inv_m = 1.0 / ic.mass;
                            let scatter = self.rng.range(-0.11, 0.11);
                            let dir_x = nx - ny * scatter;
                            let dir_y = ny + nx * scatter;
                            let push_scale = if i == idx { 1.0 } else { 0.88 };
                            let target_vx = dir_x * impulse_mag * push_scale * inv_m;
                            let target_vy = dir_y * impulse_mag * push_scale * inv_m;
                            let blend = (10.5 * dt).min(1.0);
                            ic.vx += (target_vx - ic.vx) * blend;
                            ic.vy += (target_vy - ic.vy) * blend;
                            touched_any = true;
                        }
                    }
                }

                // Keep witch striding right behind the active icon
                let back_dir = if self.facing_right { -1.0 } else { 1.0 };
                let target_wx = (ic_x + back_dir * (0.31 * self.sprite_height_px))
                    .clamp(self.desktop_bounds.0 + 48.0, self.desktop_bounds.2 - 48.0);
                let target_wy = (ic_y + 8.0)
                    .clamp(self.desktop_bounds.1 + 120.0, self.desktop_bounds.3 - 14.0);
                let follow = 1.0 - (-9.5 * dt).exp();
                self.witch_x += (target_wx - self.witch_x) * follow;
                self.witch_y += (target_wy - self.witch_y) * follow;

                if dust_enabled && touched_any && is_pushing_frame && self.dust_accum > 0.06 {
                    self.dust_accum = 0.0;
                    let (tx, ty) = self.broom_tip_pos();
                    self.spawn_overlay_dust(tx, ty, nx, ny, 1.15);
                    self.rug_dust_queue.push(RugDustRequest {
                        screen_x: tx,
                        screen_y: ty,
                        dir_x: nx,
                        dir_y: ny,
                        intensity: 0.95,
                    });
                }

                // Arrived at staging pile outside the rug edge?
                if dist <= 26.0 {
                    for ic in &mut self.icons {
                        if !ic.staged && !ic.swept_under && (ic.x - stage_x).hypot(ic.y - stage_y) < 92.0 {
                            ic.staged = true;
                            ic.dirty_com = true;
                        }
                    }
                    // Continue sweeping ALL remaining selected icons before lifting the rug!
                    self.active_icon_idx = self.pick_next_unstaged_icon(spot);
                    if self.active_icon_idx.is_some() {
                        self.phase = BroomPhase::WalkToIcon;
                    } else {
                        self.phase = BroomPhase::ApproachRugEdge;
                    }
                    self.phase_timer = 0.0;
                    self.cycle_phase = 0.0;
                }
            }

            BroomPhase::ApproachRugEdge => {
                let Some(spot) = self.target_spot else {
                    self.cancel_to_rug(rug);
                    return (BroomStepOutput::None, Vec::new());
                };
                let (fx, fy) = (
                    if spot.facing_right { 1.0 } else { -1.0 }
                        * self.lift2_foot_offset.0
                        * self.sprite_height_px,
                    self.lift2_foot_offset.1 * self.sprite_height_px,
                );
                let stand_x = spot.edge_x - fx;
                let stand_y = spot.edge_y - fy;
                if self.walk_toward(stand_x, stand_y, 260.0, dt) {
                    self.facing_right = spot.facing_right;
                    self.phase = BroomPhase::LiftRugWithFoot;
                    self.phase_timer = 0.0;
                    self.lift_z_current = 0.0;
                    self.inward_pull_current = 0.0;
                    self.set_pose(WitchPose::Lift1);
                    self.sfx_events.push(BroomSfxEvent::FootLift);
                    self.say(ReactionKind::LiftRug, 2.8);
                    output = BroomStepOutput::StartLift(spot);
                }
            }

            BroomPhase::LiftRugWithFoot => {
                let Some(spot) = self.target_spot else {
                    self.cancel_to_rug(rug);
                    return (BroomStepOutput::None, Vec::new());
                };
                self.facing_right = spot.facing_right;
                let dur = 0.62;
                let t = (self.phase_timer / dur).clamp(0.0, 1.0);
                // Smooth Lift1 -> Lift2 foot-raising sequence
                if t < 0.42 {
                    self.set_pose(WitchPose::Lift1);
                } else {
                    self.set_pose(WitchPose::Lift2);
                }
                self.bob_y = 0.0;
                let ease = 1.0 - (1.0 - t).powi(3);
                let max_z = (44.0 * self.rug_scale.sqrt()).clamp(32.0, 58.0);
                let max_pull = (60.0 * self.rug_scale).clamp(40.0, 90.0);
                self.lift_z_current = max_z * ease;
                self.inward_pull_current = max_pull * ease;

                // Lock boot 1:1 to live lifted rug lip
                let (ax, ay) = foot_world_pos.unwrap_or((spot.edge_x, spot.edge_y));
                let (fx, fy) = self.foot_lift_offset();
                let snap = 1.0 - (-16.0 * dt).exp();
                self.witch_x += (ax - fx - self.witch_x) * snap;
                self.witch_y += (ay - fy - self.witch_y) * snap;

                if dust_enabled && self.dust_accum > 0.09 {
                    self.dust_accum = 0.0;
                    self.spawn_overlay_dust(ax, ay, -spot.inward_dx, -0.35, 0.78);
                    self.rug_dust_queue.push(RugDustRequest {
                        screen_x: ax,
                        screen_y: ay,
                        dir_x: -spot.inward_dx,
                        dir_y: -0.2,
                        intensity: 0.9,
                    });
                }

                output = BroomStepOutput::UpdateLift {
                    lift_z: self.lift_z_current,
                    inward_pull_px: self.inward_pull_current,
                };

                if t >= 1.0 {
                    self.phase = BroomPhase::SweepUnderRug;
                    self.phase_timer = 0.0;
                    self.cycle_phase = 0.0;
                    self.sweep_under_progress = 0.0;
                    self.set_pose(WitchPose::Under1);
                    self.say(ReactionKind::SweepUnder, 3.4);
                }
            }

            BroomPhase::SweepUnderRug => {
                let Some(spot) = self.target_spot else {
                    self.cancel_to_rug(rug);
                    return (BroomStepOutput::None, Vec::new());
                };
                self.facing_right = spot.facing_right;
                // Smooth 3-frame under-rug sweeping cycle while balanced on one leg holding the rug!
                self.cycle_phase += dt * 6.5;
                let frame = (self.cycle_phase as usize) % 3;
                if frame != self.last_sweep_frame {
                    self.last_sweep_frame = frame;
                    if frame == 1 {
                        self.sfx_events.push(BroomSfxEvent::Swish);
                    }
                }
                let p = match frame {
                    0 => WitchPose::Under1,
                    1 => WitchPose::Under2,
                    _ => WitchPose::Under3,
                };
                self.set_pose(p);

                // Keep boot pinned 1:1 to live lifted rug lip
                let (ax, ay) = foot_world_pos.unwrap_or((spot.edge_x, spot.edge_y));
                let (fx, fy) = self.foot_lift_offset();
                self.witch_x = ax - fx;
                self.witch_y = ay - fy;

                let wobble = (self.cycle_phase * 2.0).sin() * 2.5;
                output = BroomStepOutput::UpdateLift {
                    lift_z: self.lift_z_current + wobble,
                    inward_pull_px: self.inward_pull_current + wobble * 0.7,
                };

                self.sweep_under_progress =
                    (self.sweep_under_progress + dt * 0.72).clamp(0.0, 1.0);
                let prog = self.sweep_under_progress;

                let mut remaining = 0usize;
                for ic in &mut self.icons {
                    if ic.swept_under {
                        continue;
                    }
                    let rate = 1.0 - (-(4.4 + prog * 9.5) * dt).exp();
                    ic.x += (ic.tuck_slot_x - ic.x) * rate;
                    ic.y += (ic.tuck_slot_y - ic.y) * rate;
                    ic.dirty_com = true;

                    let dist_slot = (ic.x - ic.tuck_slot_x).hypot(ic.y - ic.tuck_slot_y);
                    if prog >= 0.96 || dist_slot < 16.0 {
                        ic.x = ic.tuck_slot_x;
                        ic.y = ic.tuck_slot_y;
                        ic.swept_under = true;
                        ic.dirty_com = true;
                    } else {
                        remaining += 1;
                    }
                }

                if dust_enabled && self.dust_accum > 0.055 {
                    self.dust_accum = 0.0;
                    self.spawn_overlay_dust(ax, ay, -spot.inward_dx * 0.7, -0.35, 1.05);
                    self.rug_dust_queue.push(RugDustRequest {
                        screen_x: ax,
                        screen_y: ay,
                        dir_x: spot.inward_dx,
                        dir_y: spot.inward_dy,
                        intensity: 1.4,
                    });
                }

                if remaining == 0 || prog >= 1.0 {
                    for ic in &mut self.icons {
                        if !ic.swept_under {
                            ic.x = ic.tuck_slot_x;
                            ic.y = ic.tuck_slot_y;
                            ic.swept_under = true;
                            ic.dirty_com = true;
                        }
                    }
                    self.swept_count_this_session = self.icons.len();
                    self.phase = BroomPhase::LowerFootAndDrop;
                    self.phase_timer = 0.0;
                    self.drop_triggered = false;
                }
            }

            BroomPhase::LowerFootAndDrop => {
                let t = (self.phase_timer / 0.56).clamp(0.0, 1.0);
                // Smooth reverse lowering animation: Lift2 -> Lift1 -> Idle
                if t < 0.35 {
                    self.set_pose(WitchPose::Lift2);
                } else if t < 0.72 {
                    self.set_pose(WitchPose::Lift1);
                } else {
                    self.set_pose(WitchPose::Idle);
                }
                if !self.drop_triggered && t >= 0.30 {
                    self.drop_triggered = true;
                    if let Some(spot) = self.target_spot {
                        if dust_enabled {
                            self.spawn_overlay_dust(spot.edge_x, spot.edge_y, -spot.inward_dx, -0.4, 1.4);
                            self.rug_dust_queue.push(RugDustRequest {
                                screen_x: spot.edge_x,
                                screen_y: spot.edge_y,
                                dir_x: -spot.inward_dx,
                                dir_y: -0.25,
                                intensity: 1.65,
                            });
                        }
                    }
                    self.sfx_events.push(BroomSfxEvent::RugThump);
                    output = BroomStepOutput::ReleaseLift {
                        settle_wave: 0.70,
                        refresh_lumps: true,
                    };
                }
                if t >= 1.0 {
                    self.phase = BroomPhase::WalkBackToRug;
                    self.phase_timer = 0.0;
                    self.cycle_phase = 0.0;
                }
            }

            BroomPhase::WalkBackToRug => {
                let (hx, hy, face_r) = self.home_pos_for_rug(rug);
                if self.walk_toward(hx, hy, 250.0, dt) {
                    let swept = self.swept_count_this_session;
                    self.swept_count_this_session = 0;
                    self.icons.clear();
                    self.active_icon_idx = None;
                    self.target_spot = None;
                    self.facing_right = face_r;
                    self.set_pose(WitchPose::Idle);
                    self.phase = BroomPhase::StandOnRug;
                    self.phase_timer = 0.0;
                    if swept > 0 {
                        self.say(ReactionKind::Completed, 4.6);
                        self.poke_bounce = 1.0;
                        output = BroomStepOutput::SweepCompleted { swept_count: swept };
                    }
                }
            }
        }

        // Batch Explorer Shell COM icon position updates <= 25 Hz (flush immediately on drop!)
        let mut moves = Vec::new();
        let force_flush = matches!(
            output,
            BroomStepOutput::ReleaseLift { .. } | BroomStepOutput::SweepCompleted { .. }
        );
        if force_flush || self.com_accum >= BROOM_COM_INTERVAL_SEC {
            self.com_accum = 0.0;
            for ic in &mut self.icons {
                if !ic.dirty_com {
                    continue;
                }
                let rx = (ic.x - ICON_VISUAL_CENTER_OFFSET_X).round() as i32;
                let ry = (ic.y - ICON_VISUAL_CENTER_OFFSET_Y).round() as i32;
                if force_flush || rx != ic.last_sent_x || ry != ic.last_sent_y {
                    ic.last_sent_x = rx;
                    ic.last_sent_y = ry;
                    ic.dirty_com = false;
                    moves.push((ic.parsing_name.clone(), rx, ry));
                }
            }
        }

        (output, moves)
    }

    pub fn take_rug_dust_requests(&mut self) -> Vec<RugDustRequest> {
        std::mem::take(&mut self.rug_dust_queue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_icon(name: &str, x: f32, y: f32) -> DesktopIconInfo {
        DesktopIconInfo {
            parsing_name: name.to_string(),
            display_name: name.to_string(),
            raw_x: (x - ICON_VISUAL_CENTER_OFFSET_X) as i32,
            raw_y: (y - ICON_VISUAL_CENTER_OFFSET_Y) as i32,
            x,
            y,
        }
    }

    #[test]
    fn autonomous_loop_sweeps_multiple_icons_lifts_rug_and_returns_home() {
        let mut ctrl = BroomController::new();
        let rug = RugScreenRect {
            left: 600.0,
            top: 300.0,
            width: 520.0,
            height: 380.0,
        };
        ctrl.set_enabled_on_rug(true, rug, (0.0, 0.0, 1920.0, 1080.0), 1.0);
        assert_eq!(ctrl.phase, BroomPhase::StandOnRug);

        let icons = vec![
            sample_icon("a.txt", 140.0, 260.0),
            sample_icon("b.txt", 260.0, 620.0),
        ];
        assert!(ctrl.start_sweep_selected(&icons, rug, (0.0, 0.0, 1920.0, 1080.0), 1.0));
        assert_eq!(ctrl.phase, BroomPhase::WalkToIcon);

        let mut saw_lift = false;
        let mut saw_release = false;
        let mut completed = None;
        for _ in 0..800 {
            let (out, _) = ctrl.step(0.02, rug, Some((rug.left, 440.0)), true);
            match out {
                BroomStepOutput::StartLift(_) => saw_lift = true,
                BroomStepOutput::ReleaseLift { refresh_lumps, .. } => {
                    assert!(refresh_lumps);
                    saw_release = true;
                }
                BroomStepOutput::SweepCompleted { swept_count } => {
                    completed = Some(swept_count);
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_lift);
        assert!(saw_release);
        assert_eq!(completed, Some(2));
        assert_eq!(ctrl.phase, BroomPhase::StandOnRug);
        let (hx, hy, _) = ctrl.home_pos_for_rug(rug);
        assert!((ctrl.witch_x - hx).hypot(ctrl.witch_y - hy) < 6.0);
    }
}
