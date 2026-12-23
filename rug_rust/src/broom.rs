use crate::desktop_icons::{
    DesktopIconInfo, ICON_VISUAL_CENTER_OFFSET_X, ICON_VISUAL_CENTER_OFFSET_Y,
};
use crate::witch_reactions::{pick_reaction, ReactionKind};

pub const BROOM_COM_INTERVAL_SEC: f32 = 0.025; // 40 Hz max Shell icon-position updates
                                               // Distance per complete left/right cycle in the bundled Walk clip.
const STRIDE_HEIGHTS: f32 = 0.64;
const EDGE_STEP_SECS: f32 = 0.42;
const EDGE_SETTLE_SECS: f32 = 0.10;
const SHOE_CONTACT_SEC: f32 = 0.46;
const LIFT_UP_SEC: f32 = 0.84;
const LIFT_TOTAL_SEC: f32 = 1.00;
pub const MAX_OVERLAY_DUST: usize = 160;

/// Full 14-frame animation library for the realistic Arabic tarha witch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WitchPose {
    Idle = 0,
    Walk1 = 1,
    Walk2 = 2,
    Walk3 = 3,
    Walk4 = 4,
    Sweep1 = 5,  // windup back
    Sweep2 = 6,  // contact (sweep_a)
    Sweep3 = 7,  // full push (sweep_b)
    Sweep4 = 8,  // follow-through
    Lift1 = 9,   // half ankle lift
    Lift2 = 10,  // shin-high foot lift holding rug edge (lift_rug_foot)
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
    // A grounded bristle or an actual collision must start every move.
    pub touched: bool,
    pub entering: bool,
    pub original: (i32, i32),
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
    Step,
    Tap,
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
            let wx = (self.right() + 92.0).clamp(desktop_bounds.0 + 70.0, desktop_bounds.2 - 70.0);
            (wx, wy, false) // face LEFT toward the rug!
        } else {
            let wx = (self.left - 92.0).clamp(desktop_bounds.0 + 70.0, desktop_bounds.2 - 70.0);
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

pub fn stroke_extension(phase: f32) -> f32 {
    let smooth = |v: f32| {
        let v = v.clamp(0., 1.);
        v * v * (3. - 2. * v)
    };
    smooth((phase - 0.16) / 0.50) - smooth((phase - 0.66) / 0.34)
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

#[derive(Clone, Copy)]
struct EdgeStep {
    from: (f32, f32),
    to: (f32, f32),
    elapsed: f32,
    initial_pose: f32,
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
    pub lip: Option<(f32, f32)>,
    pub stride: f32,
    pub step_weight: f32,
    pub step_forward: f32,
    pub pivot: f32,
    pub foot_return: f32,
    edge_step: Option<EdgeStep>,
    lift_started: bool,
    pub view_yaw: Option<f32>,
    view_index: u8,
    pub stroke: f32,
    pub lift_fraction: f32,
    pub sweep_verified: bool,
    // Last sample of the loaded stroke, for continuous collision detection.
    previous_tip: Option<(f32, f32)>,
    stroke_rise: f32,
    last_tap: f32,

    // Dust particles (local to witch window + forwarded GPU requests for rug)
    pub overlay_dust: Vec<OverlayDust>,
    pub rug_dust_queue: Vec<RugDustRequest>,
    pub sfx_events: Vec<BroomSfxEvent>,
    pub floor_friction: f32,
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
            lip: None,
            stride: 0.0,
            step_weight: 0.,
            step_forward: 1.,
            pivot: 0.,
            foot_return: 0.,
            edge_step: None,
            lift_started: false,
            view_yaw: None,
            view_index: 0,
            stroke: 0.0,
            lift_fraction: 0.0,
            sweep_verified: true,
            previous_tip: None,
            stroke_rise: 0.,
            last_tap: -1.0,
            overlay_dust: Vec::with_capacity(MAX_OVERLAY_DUST),
            rug_dust_queue: Vec::new(),
            sfx_events: Vec::new(),
            floor_friction: 5.8,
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

    /// Shift-click steps through the eight photographic angles, then returns to idle.
    pub fn turn_for_inspection(&mut self) {
        if self.phase != BroomPhase::StandOnRug {
            return;
        }
        self.view_index = (self.view_index + 1) % 9;
        self.view_yaw = (self.view_index != 0)
            .then_some((self.view_index as f32 - 1.) * std::f32::consts::FRAC_PI_4 - 0.68);
        self.speech_text = None;
        self.speech_timer = 0.;
        self.idle_chatter_timer = 10.;
    }

    pub fn trigger_poke(&mut self) {
        self.poke_bounce = 1.0;
    }

    pub fn set_hovered(&mut self, hovered: bool) {
        if hovered
            && !self.is_hovered
            && self.phase == BroomPhase::StandOnRug
            && self.speech_timer <= 0.0
        {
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
            || self.pivot > 0.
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
            self.pivot = 0.;
            self.step_weight = 0.;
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
        self.lip = None;
        self.edge_step = None;
        self.lift_started = false;
        self.swept_count_this_session = 0;
        self.lift_fraction = 0.;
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
        let padding = 56.0f32.min(rug.height * 0.4);
        let clamped_y = sy.clamp(rug.top + padding, rug.bottom() - padding);
        let spot = if (sx <= rug_cx && rug.left - desktop_bounds.0 >= 92.0)
            || desktop_bounds.2 - rug.right() < 92.0
                && rug.left - desktop_bounds.0 > desktop_bounds.2 - rug.right()
        {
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
                let cols = (((inner_r - inner_l) / 66.).floor() as usize + 1).min(selected.len());
                let rows = selected.len().div_ceil(cols);
                let row = idx / cols;
                let col = idx % cols;
                let spacing = ((inner_b - inner_t) / rows.saturating_sub(1).max(1) as f32).min(72.);
                let first_y = (spot.edge_y - (rows - 1) as f32 * spacing * 0.5).clamp(
                    inner_t,
                    (inner_b - (rows - 1) as f32 * spacing).max(inner_t),
                );
                let slot_x = if spot.facing_right { inner_l } else { inner_r }
                    + spot.inward_dx * (col as f32 * 66.);
                let slot_y = first_y + row as f32 * spacing;
                let mass = 0.86 + ((idx as f32 * 1.618).fract()) * 0.36;
                TrackedIcon {
                    parsing_name: ic.parsing_name.clone(),
                    display_name: ic.display_name.clone(),
                    x: ic.x,
                    y: ic.y,
                    vx: 0.0,
                    vy: 0.0,
                    mass,
                    touched: false,
                    entering: false,
                    original: (ic.raw_x, ic.raw_y),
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
        self.edge_step = None;
        self.active_icon_idx = self.pick_next_unstaged_icon(spot);
        self.waiting_selected_count = 0;
        self.phase_timer = 0.0;
        self.cycle_phase = 0.0;
        self.com_accum = 0.0;
        self.dust_accum = 0.0;
        self.lift_z_current = 0.0;
        self.inward_pull_current = 0.0;
        self.drop_triggered = false;
        self.lip = None;
        self.previous_tip = None;
        self.stroke_rise = 0.;
        self.sweep_verified = true;
        self.lift_fraction = 0.0;
        self.stroke = 0.0;
        self.swept_count_this_session = 0;

        if self.active_icon_idx.is_some() {
            self.phase = BroomPhase::WalkToIcon;
            self.say(ReactionKind::WalkToIcon, 3.2);
            if selected.len() >= 5 {
                self.speech_text = Some("هو إنت فاتح مخزن هنا ولا إيه؟");
            } else if (sx - self.witch_x).hypot(sy - self.witch_y) > 950. {
                self.speech_text = Some("استنى أروح أجيب الهانم دي");
            }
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

    pub fn direction(&self) -> f32 {
        if self.facing_right {
            1.
        } else {
            -1.
        }
    }

    /// The shared brush contact point for rendering, dust, and icon collision.
    pub fn broom_tip_pos(&self) -> (f32, f32) {
        self.broom_tip_at(self.stroke)
    }

    fn broom_tip_at(&self, phase: f32) -> (f32, f32) {
        let under = self.phase == BroomPhase::SweepUnderRug;
        let (start, reach, rise) = if under {
            (-0.14, 0.89, 0.)
        } else {
            let steer = (self.stroke_rise.abs() / 0.46).min(1.);
            let reach = 0.43 - 0.25 * steer;
            (0.13 + (0.43 - reach) * 0.39, reach, self.stroke_rise)
        };
        let progress = stroke_extension(phase);
        let recovery = ((phase - 0.66) / 0.34).clamp(0., 1.);
        let x = start + reach * progress;
        let y = -0.04 + rise * (progress - 0.38) - 0.078 * (recovery * std::f32::consts::PI).sin();
        (
            self.witch_x + self.direction() * x * self.sprite_height_px,
            self.witch_y + y * self.sprite_height_px,
        )
    }

    fn advance_stroke(&mut self, dt: f32, under: bool) -> Option<((f32, f32), (f32, f32))> {
        let old = self.stroke;
        self.stroke = (old + dt / if under { 0.86 } else { 0.62 }).fract();
        let tip = self.broom_tip_pos();
        let prev = self.previous_tip.replace(tip).unwrap_or(tip);
        let p = self.stroke;
        self.set_pose(if under {
            if p < 0.22 || p > 0.87 {
                WitchPose::Under1
            } else if p < 0.46 {
                WitchPose::Under2
            } else {
                WitchPose::Under3
            }
        } else if p < 0.25 {
            WitchPose::Sweep1
        } else if p < 0.45 {
            WitchPose::Sweep2
        } else if p < 0.69 {
            WitchPose::Sweep3
        } else {
            WitchPose::Sweep4
        });
        if old < 0.23 && p >= 0.23 {
            self.sfx_events.push(BroomSfxEvent::Swish);
        }
        // Sample the last grounded point even if a slow frame spans the
        // start of recovery. The airborne return has no collision segment.
        (p >= 0.16 && old < 0.66 && p > old).then(|| (prev, self.broom_tip_at(p.min(0.66))))
    }

    fn contact(a: (f32, f32), b: (f32, f32), ic: &TrackedIcon, height: f32) -> bool {
        // Continuous intersection with the visible icon expanded by the
        // photographed bristle tips. The handle never participates.
        let (rx, ry) = (23. + 0.055 * height, 24. + 0.026 * height);
        let (dx, dy) = ((b.0 - a.0) / rx, (b.1 - a.1) / ry);
        let from = ((ic.x - a.0) / rx, (ic.y - a.1) / ry);
        let along = from.0 * dx + from.1 * dy;
        let u = (along / (dx * dx + dy * dy).max(0.0001)).clamp(0., 1.);
        let (x, y) = (from.0 - u * dx, from.1 - u * dy);
        along > -0.006 && x * x + y * y <= 1.
    }

    fn contact_effects(&mut self, dust: bool, x: f32, y: f32, dx: f32, dy: f32) {
        if self.anim_time - self.last_tap > 0.34 {
            self.last_tap = self.anim_time;
            self.sfx_events.push(BroomSfxEvent::Tap);
        }
        if dust && self.dust_accum > 0.08 {
            self.dust_accum = 0.;
            self.spawn_overlay_dust(x, y, dx, dy, 0.85);
            self.rug_dust_queue.push(RugDustRequest {
                screen_x: x,
                screen_y: y,
                dir_x: dx,
                dir_y: dy,
                intensity: 0.65,
            });
        }
    }

    fn approach(&self, ic: &TrackedIcon, spot: TargetSpot) -> (f32, f32, bool) {
        let dx = spot.edge_x - spot.inward_dx * 48. - ic.x;
        let right = if dx.abs() < 8. {
            spot.facing_right
        } else {
            dx > 0.
        };
        let dir = if right { 1. } else { -1. };
        let reach = 0.31 * self.sprite_height_px;
        let stand_x =
            (ic.x - dir * reach).clamp(self.desktop_bounds.0 + 8., self.desktop_bounds.2 - 8.);
        (stand_x, ic.y + 0.04 * self.sprite_height_px, right)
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

    // One odometer drives both the walking clip and the legs under a sweep.
    // Advancing by actual travel keeps the support foot planted at varying FPS.
    fn travel(&mut self, dx: f32, dy: f32, dt: f32) {
        self.witch_x += dx;
        self.witch_y += dy;
        let distance = dx.hypot(dy);
        let old = self.stride;
        self.stride = (old + distance / (self.sprite_height_px * STRIDE_HEIGHTS)).fract();
        if self.stride < old || (old < 0.5 && self.stride >= 0.5) {
            self.sfx_events.push(BroomSfxEvent::Step);
        }
        let weight = (distance / (dt * self.sprite_height_px * 0.38)).min(1.);
        self.step_weight += (weight - self.step_weight) * (dt * 12.).min(1.);
        if distance > 0.01 {
            self.step_forward = self.direction() * dx / distance;
        }
    }

    fn face(&mut self, right: bool) {
        if self.facing_right != right {
            self.pivot = 1.;
            self.facing_right = right;
        }
    }

    fn walk_toward(&mut self, tx: f32, ty: f32, speed_px_s: f32, dt: f32) -> bool {
        let dx = tx - self.witch_x;
        let dy = ty - self.witch_y;
        let dist = dx.hypot(dy);
        if dx.abs() > 8.0 && dist > 24. {
            self.face(dx > 0.);
        }
        if self.pivot > 0. {
            self.set_pose(WitchPose::Idle);
            self.bob_y = 0.;
            return false;
        }
        let step = (speed_px_s * dt).min(dist);
        let fraction = step / dist.max(0.0001);
        self.travel(dx * fraction, dy * fraction, dt);
        if step >= dist {
            self.bob_y = 0.;
            return true;
        }
        self.cycle_phase = 4. * self.stride;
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

    /// The last authored step starts before the walk comes to a stop.
    pub fn edge_step_progress(&self) -> Option<f32> {
        if self.phase != BroomPhase::ApproachRugEdge {
            return None;
        }
        self.edge_step.map(|step| {
            let progress = (step.elapsed / EDGE_STEP_SECS).min(1.);
            step.initial_pose + (1. - step.initial_pose) * progress
        })
    }

    pub fn lift_pose_progress(&self) -> f32 {
        match self.phase {
            BroomPhase::LiftRugWithFoot => (self.phase_timer / LIFT_TOTAL_SEC).clamp(0., 1.),
            BroomPhase::LowerFootAndDrop => {
                if self.drop_triggered {
                    (SHOE_CONTACT_SEC / LIFT_TOTAL_SEC) * (1. - self.foot_return)
                } else {
                    (SHOE_CONTACT_SEC + (LIFT_UP_SEC - SHOE_CONTACT_SEC) * self.lift_fraction)
                        / LIFT_TOTAL_SEC
                }
            }
            _ => 0.,
        }
    }

    pub fn toe_contact_weight(&self) -> f32 {
        if self.phase == BroomPhase::LiftRugWithFoot {
            let u = ((self.phase_timer - 0.32) / (SHOE_CONTACT_SEC - 0.32)).clamp(0., 1.);
            return u * u * (3. - 2. * u);
        }
        if self.lip.is_some() {
            1.
        } else {
            0.
        }
    }

    fn finish_edge_step(&mut self, spot: TargetSpot, dt: f32) -> bool {
        let target = (
            spot.edge_x - spot.inward_dx * 0.29 * self.sprite_height_px,
            spot.edge_y + 0.04 * self.sprite_height_px,
        );
        if self.edge_step.is_none() {
            let distance = (target.0 - self.witch_x).hypot(target.1 - self.witch_y);
            if distance > 0.23 * self.sprite_height_px {
                self.walk_toward(target.0, target.1, 245., dt);
                return false;
            }
            self.face(spot.facing_right);
            if self.pivot > 0. {
                self.set_pose(WitchPose::Idle);
                return false;
            }
            self.edge_step = Some(EdgeStep {
                from: (self.witch_x, self.witch_y),
                to: target,
                elapsed: 0.,
                initial_pose: if distance < 0.04 * self.sprite_height_px {
                    0.65
                } else {
                    0.
                },
            });
        }
        if let Some(step) = &mut self.edge_step {
            let old = step.elapsed;
            step.elapsed += dt;
            let t = (step.elapsed / EDGE_STEP_SECS).min(1.);
            // Velocity eases off as the leading shoe accepts her weight.
            let progress = t * (2. - t);
            self.witch_x = step.from.0 + (step.to.0 - step.from.0) * progress;
            self.witch_y = step.from.1 + (step.to.1 - step.from.1) * progress;
            self.bob_y = 0.;
            if old < EDGE_STEP_SECS * 0.75 && step.elapsed >= EDGE_STEP_SECS * 0.75 {
                self.sfx_events.push(BroomSfxEvent::Step);
            }
            return step.elapsed >= EDGE_STEP_SECS + EDGE_SETTLE_SECS;
        }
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
        self.foot_return = 0.;
        self.pivot = (self.pivot - dt / 0.32).max(0.);
        if self.pivot > 0.
            || !matches!(
                self.phase,
                BroomPhase::WalkBackToRug
                    | BroomPhase::WalkToIcon
                    | BroomPhase::ApproachRugEdge
                    | BroomPhase::SweepIconToRug
            )
        {
            self.step_weight *= (-16. * dt).exp();
        }
        if self.phase != BroomPhase::StandOnRug || self.is_user_dragging {
            self.view_yaw = None;
            self.view_index = 0;
        }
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
            let drag = if p.is_wisp {
                (-3.0 * dt).exp()
            } else {
                (-1.9 * dt).exp()
            };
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
            if ic.swept_under || ic.staged {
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
        // Impulses only pass through pairs approaching each other. Resting
        // icons, even overlapping ones, stay put until something hits them.
        for i in 0..n_icons {
            let (left, right) = self.icons.split_at_mut(i + 1);
            let a = &mut left[i];
            if a.staged {
                continue;
            }
            for b in right.iter_mut().filter(|b| !b.staged) {
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let d = dx.hypot(dy);
                if !(0.01..46.).contains(&d) {
                    continue;
                }
                let (nx, ny) = (dx / d, dy / d);
                let speed = (a.vx - b.vx) * nx + (a.vy - b.vy) * ny;
                if speed <= 0. {
                    continue;
                }
                let impulse = 1.22 * speed / (1. / a.mass + 1. / b.mass);
                a.vx -= nx * impulse / a.mass;
                a.vy -= ny * impulse / a.mass;
                b.vx += nx * impulse / b.mass;
                b.vy += ny * impulse / b.mass;
                a.touched = true;
                b.touched = true;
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
                let (stand_x, stand_y, right) = self.approach(ic, spot);
                if self.walk_toward(stand_x, stand_y, 310.0, dt) {
                    self.face(right);
                    self.stroke = 0.;
                    self.previous_tip = None;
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

                let ic = &self.icons[idx];
                let (tx, ty, right) = self.approach(ic, spot);
                let (dx, dy) = (stage_x - ic.x, stage_y - ic.y);
                let dist = dx.hypot(dy);
                // Keep the recovery stride behind the icon. Lock the side
                // during contact to prevent a 180-degree flip mid-stroke.
                if self.stroke < 0.16 || self.stroke > 0.7 {
                    if self.facing_right != right && dist > 30. {
                        self.phase = BroomPhase::WalkToIcon;
                        return (output, Vec::new());
                    }
                }
                if self.pivot > 0. {
                    self.set_pose(WitchPose::Idle);
                    return (output, Vec::new());
                }
                // Aim the brush itself before contact. On a diagonal push the
                // straw and the icon both travel along the same diagonal.
                if self.stroke < 0.12 || self.stroke > 0.90 {
                    let aim = (dy / (dx.abs() * 0.72 + 46.) * 0.36).clamp(-0.46, 0.46);
                    self.stroke_rise += (aim - self.stroke_rise) * (dt * 20.).min(1.);
                }
                let (mx, my) = (tx - self.witch_x, ty - self.witch_y);
                let max_step = self.sprite_height_px * 0.91 * dt;
                let follow = (1. - (-9. * dt).exp()).min(max_step / mx.hypot(my).max(0.01));
                self.travel(mx * follow, my * follow, dt);
                self.bob_y = 0.;
                if let Some((a, b)) = self.advance_stroke(dt, false) {
                    let velocity = ((b.0 - a.0) / dt, (b.1 - a.1) / dt);
                    let speed = velocity.0.hypot(velocity.1);
                    let heading = (velocity.0 / speed.max(1.), velocity.1 / speed.max(1.));
                    let mut struck = false;
                    for ic in &mut self.icons {
                        if speed < 18.
                            || ic.staged
                            || !Self::contact(a, b, ic, self.sprite_height_px)
                        {
                            continue;
                        }
                        let distance = (stage_x - ic.x).hypot(stage_y - ic.y);
                        let push = (speed * 0.91 / ic.mass)
                            .min(540.)
                            .min(distance * self.floor_friction * 1.10 + 16.);
                        let closing = push - ic.vx * heading.0 - ic.vy * heading.1;
                        if closing > 0. {
                            ic.vx += closing * heading.0;
                            ic.vy += closing * heading.1;
                            struck = true;
                        }
                        ic.touched = true;
                    }
                    if struck {
                        self.contact_effects(dust_enabled, b.0, b.1, heading.0, heading.1);
                    }
                }
                if dist <= 20. && self.icons[idx].touched {
                    for ic in &mut self.icons {
                        if ic.touched && (ic.x - stage_x).hypot(ic.y - stage_y) <= 20. {
                            ic.staged = true;
                            ic.vx = 0.;
                            ic.vy = 0.;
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
                if self.finish_edge_step(spot, dt) {
                    self.edge_step = None;
                    self.phase = BroomPhase::LiftRugWithFoot;
                    self.phase_timer = 0.;
                    self.lift_fraction = 0.;
                    self.lift_started = false;
                    self.lift_z_current = 0.;
                    self.inward_pull_current = 0.;
                    self.lip = None;
                    self.set_pose(WitchPose::Lift1);
                }
            }

            BroomPhase::LiftRugWithFoot => {
                let Some(spot) = self.target_spot else {
                    self.cancel_to_rug(rug);
                    return (BroomStepOutput::None, Vec::new());
                };
                self.bob_y = 0.;
                let elapsed = self.phase_timer;
                // All reaching poses occur with a stationary rug. Engage
                // the cloth only after the toe reaches the edge.
                let mouth = foot_world_pos.unwrap_or((spot.edge_x, spot.edge_y));
                if self.toe_contact_weight() > 0. {
                    self.lip = Some(mouth);
                }
                if elapsed < SHOE_CONTACT_SEC {
                    return (output, Vec::new());
                }
                if !self.lift_started {
                    self.lift_started = true;
                    self.dust_accum = 0.;
                    self.sfx_events.push(BroomSfxEvent::FootLift);
                    self.say(ReactionKind::LiftRug, 2.8);
                    return (BroomStepOutput::StartLift(spot), Vec::new());
                }

                let u =
                    ((elapsed - SHOE_CONTACT_SEC) / (LIFT_UP_SEC - SHOE_CONTACT_SEC)).clamp(0., 1.);
                let ease = u * u * (3. - 2. * u);
                self.lift_fraction = ease;
                self.lift_z_current = (44. * self.rug_scale.sqrt()).clamp(32., 58.) * ease;
                self.inward_pull_current = 0.13 * self.sprite_height_px * ease;
                if u > 0.44 {
                    self.set_pose(WitchPose::Lift2);
                }
                if dust_enabled && self.dust_accum > 0.105 && u < 0.78 {
                    self.dust_accum = 0.;
                    self.spawn_overlay_dust(mouth.0, mouth.1, -spot.inward_dx, -0.35, 0.55);
                }
                output = BroomStepOutput::UpdateLift {
                    lift_z: self.lift_z_current,
                    inward_pull_px: self.inward_pull_current,
                };
                if elapsed >= LIFT_TOTAL_SEC {
                    self.phase = BroomPhase::SweepUnderRug;
                    self.phase_timer = 0.;
                    self.cycle_phase = 0.;
                    self.stroke = 0.;
                    self.previous_tip = None;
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
                let mouth = foot_world_pos.unwrap_or((spot.edge_x, spot.edge_y));
                self.lip = Some(mouth);
                let wobble = (self.phase_timer * 9.).sin() * 1.6;
                output = BroomStepOutput::UpdateLift {
                    lift_z: self.lift_z_current + wobble,
                    inward_pull_px: self.inward_pull_current + wobble * 0.6,
                };
                let grounded_segment = self.advance_stroke(dt, true);
                if let Some((a, b)) = grounded_segment {
                    let mut contact = false;
                    if self.lift_z_current > 24. && foot_world_pos.is_some() {
                        for ic in &mut self.icons {
                            if !ic.entering && Self::contact(a, b, ic, self.sprite_height_px) {
                                ic.entering = true;
                                contact = true;
                            }
                        }
                    }
                    if contact {
                        self.contact_effects(dust_enabled, b.0, b.1, spot.inward_dx, 0.);
                    }
                }
                let tip = grounded_segment.map(|(_, tip)| tip);
                for ic in &mut self.icons {
                    if !ic.entering || ic.swept_under {
                        continue;
                    }
                    // Guide each arriving icon through the open lip. It can
                    // fan out to a free slot only after the cloth covers it.
                    let depth = (ic.x - spot.edge_x) * spot.inward_dx;
                    let gate = ((mouth.0 - spot.edge_x) * spot.inward_dx)
                        .clamp(0., self.sprite_height_px * 0.23);
                    let covered =
                        depth > gate + 8. || depth > (ic.tuck_slot_x - spot.edge_x).abs() - 2.;
                    let goal = if covered {
                        (ic.tuck_slot_x, ic.tuck_slot_y)
                    } else if let Some(tip) = tip {
                        let progress = ((tip.0 - spot.edge_x) * spot.inward_dx + 18.)
                            .min((ic.tuck_slot_x - spot.edge_x).abs());
                        (
                            spot.edge_x + spot.inward_dx * progress.max(depth),
                            ic.y + (tip.1 - ic.y).clamp(-12., 12.) * 0.18,
                        )
                    } else {
                        continue;
                    };
                    let (dx, dy) = (goal.0 - ic.x, goal.1 - ic.y);
                    let d = dx.hypot(dy).max(0.01);
                    let k = (dt * 520. / ic.mass / d).min(1.);
                    ic.x += dx * k;
                    ic.y += dy * k;
                    ic.dirty_com = true;
                    if covered && d <= 1. {
                        ic.swept_under = true;
                    }
                }
                if self.icons.iter().all(|ic| ic.swept_under) && self.stroke > 0.83 {
                    self.swept_count_this_session = self.icons.len();
                    self.phase = BroomPhase::LowerFootAndDrop;
                    self.phase_timer = 0.;
                    self.drop_triggered = false;
                } else if self.phase_timer > 5. {
                    // A lost lift must never force icons into hidden slots.
                    self.sweep_verified = false;
                    self.phase = BroomPhase::LowerFootAndDrop;
                    self.phase_timer = 0.;
                }
            }

            BroomPhase::LowerFootAndDrop => {
                let t = (self.phase_timer / 0.56).clamp(0.0, 1.0);
                // Smooth reverse lowering animation: Lift2 -> Lift1 -> Idle
                if t < 0.35 {
                    self.set_pose(WitchPose::Lift2);
                } else if t < 0.94 {
                    self.set_pose(WitchPose::Lift1);
                } else {
                    self.set_pose(WitchPose::Idle);
                }
                // The toe stays at the edge until release, then clears
                // the rug in a short arc before her turn back home.
                let retreat = ((t - 0.45) / 0.47).clamp(0., 1.);
                self.foot_return = retreat * retreat * (3. - 2. * retreat);
                let release = (t / 0.45).min(1.);
                self.lift_fraction = 1. - release * release * (3. - 2. * release);
                if let Some((x, y)) = foot_world_pos {
                    if !self.drop_triggered {
                        self.lip = Some((x, y));
                        output = BroomStepOutput::UpdateLift {
                            lift_z: self.lift_z_current * self.lift_fraction,
                            inward_pull_px: self.inward_pull_current * self.lift_fraction,
                        };
                    }
                }
                if !self.drop_triggered && t >= 0.45 {
                    self.lip = None;
                    self.drop_triggered = true;
                    if let Some(spot) = self.target_spot {
                        if dust_enabled {
                            self.spawn_overlay_dust(
                                spot.edge_x,
                                spot.edge_y,
                                -spot.inward_dx,
                                -0.4,
                                1.4,
                            );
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
                    self.face(face_r);
                    self.set_pose(WitchPose::Idle);
                    self.phase = BroomPhase::StandOnRug;
                    self.phase_timer = 0.0;
                    if !self.sweep_verified {
                        self.say(ReactionKind::Cancel, 4.);
                        self.speech_text = Some("ويندوز ما ثبّتش الأيقونات، راجع ترتيبها");
                        self.sweep_verified = true;
                    } else if swept > 0 {
                        self.say(ReactionKind::Completed, 4.6);
                        self.poke_bounce = 1.0;
                        output = BroomStepOutput::SweepCompleted { swept_count: swept };
                    }
                }
            }
        }

        // Batch Explorer Shell COM icon position updates <= 40 Hz (flush immediately on drop!)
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

    #[test]
    fn shift_click_rotates_eight_views_then_resets() {
        let mut c = BroomController::new();
        c.phase = BroomPhase::StandOnRug;
        for i in 0..8 {
            c.turn_for_inspection();
            assert_eq!(
                c.view_yaw,
                Some(i as f32 * std::f32::consts::FRAC_PI_4 - 0.68)
            );
        }
        c.turn_for_inspection();
        assert!(c.view_yaw.is_none());
    }

    #[test]
    fn sweeping_advances_steps_by_travel_and_pauses_for_turns() {
        let rug = RugScreenRect {
            left: 800.,
            top: 100.,
            width: 400.,
            height: 450.,
        };
        let mut c = BroomController::new();
        let bounds = (0., 0., 1920., 1080.);
        c.set_saved_home(Some((110., 360.)), true);
        c.set_enabled_on_rug(true, rug, bounds, 1.);
        c.start_sweep_selected(&[sample_icon("book", 205., 355.)], rug, bounds, 1.);
        let mut sweeping_distance = 0.;
        let mut turning = false;
        let dt = 1. / 60.;
        for _ in 0..1200 {
            let (x, y, phase, stride) = (c.witch_x, c.witch_y, c.phase, c.stride);
            c.step(dt, rug, Some((830., 350.)), false);
            let distance = (c.witch_x - x).hypot(c.witch_y - y);
            if phase == BroomPhase::SweepIconToRug {
                assert!(distance <= 0.91 * c.sprite_height_px * dt + 0.001);
                let predicted = (stride + distance / (STRIDE_HEIGHTS * c.sprite_height_px)).fract();
                assert!((c.stride - predicted).abs() < 0.00001);
                sweeping_distance += distance;
            }
            if phase == BroomPhase::WalkBackToRug && c.pivot > 0. && c.phase == phase {
                assert_eq!(distance, 0.);
                turning = true;
            }
            if c.phase == BroomPhase::StandOnRug {
                break;
            }
        }
        assert!(sweeping_distance > c.sprite_height_px);
        assert!(turning);
    }

    #[test]
    fn final_step_settles_before_the_rug_lift_begins() {
        let rug = RugScreenRect {
            left: 800.,
            top: 100.,
            width: 400.,
            height: 450.,
        };
        let mut c = BroomController::new();
        c.start_sweep_selected(
            &[sample_icon("book", 240., 355.)],
            rug,
            (0., 0., 1920., 1080.),
            1.,
        );
        let spot = c.target_spot.unwrap();
        let stop = (
            spot.edge_x - 0.29 * c.sprite_height_px,
            spot.edge_y + 0.04 * c.sprite_height_px,
        );
        c.phase = BroomPhase::ApproachRugEdge;
        c.facing_right = true;
        c.witch_x = stop.0 - 40.;
        c.witch_y = stop.1;
        let mut settled_frames = 0;
        let mut observed_final_step = false;
        for _ in 0..100 {
            let (event, _) = c.step(0.02, rug, None, false);
            if c.edge_step_progress().is_some() {
                observed_final_step = true;
            }
            if c.witch_x == stop.0 && c.witch_y == stop.1 {
                settled_frames += 1;
            }
            if matches!(event, BroomStepOutput::StartLift(_)) {
                assert!(observed_final_step);
                assert!(settled_frames >= 20);
                return;
            }
            assert!(matches!(event, BroomStepOutput::None));
        }
        panic!("shoe never reached the rug");
    }

    #[test]
    fn shoe_reaches_the_edge_before_the_lift_and_returns_with_the_cloth() {
        let rug = RugScreenRect {
            left: 800.,
            top: 100.,
            width: 400.,
            height: 450.,
        };
        let mut c = BroomController::new();
        c.start_sweep_selected(
            &[sample_icon("book", 205., 355.)],
            rug,
            (0., 0., 1920., 1080.),
            1.,
        );
        c.phase = BroomPhase::LiftRugWithFoot;
        c.witch_x = rug.left - 0.29 * c.sprite_height_px;
        let step = |c: &mut BroomController| c.step(0.02, rug, Some((800., 355.)), false).0;
        while c.phase_timer + 0.02 < SHOE_CONTACT_SEC {
            assert!(matches!(step(&mut c), BroomStepOutput::None));
            assert_eq!(c.lift_z_current, 0.);
        }
        assert!(matches!(step(&mut c), BroomStepOutput::StartLift(_)));
        assert_eq!(c.lift_z_current, 0.);
        assert_eq!(c.toe_contact_weight(), 1.);
        while c.phase == BroomPhase::LiftRugWithFoot {
            assert!(matches!(step(&mut c), BroomStepOutput::UpdateLift { .. }));
        }
        assert_eq!(c.lip, Some((800., 355.)));
        c.phase = BroomPhase::LowerFootAndDrop;
        let mut height = c.lift_z_current;
        for _ in 0..16 {
            match step(&mut c) {
                BroomStepOutput::UpdateLift { lift_z, .. } => {
                    assert!(lift_z < height);
                    height = lift_z;
                }
                BroomStepOutput::ReleaseLift { .. } => {
                    assert!(height < 2.);
                    assert!(c.lip.is_none());
                    return;
                }
                _ => panic!("lost contact before release"),
            }
        }
        panic!("no release");
    }

    #[test]
    fn grounded_bristles_only_move_icons_on_their_path() {
        let rug = RugScreenRect {
            left: 600.,
            top: 300.,
            width: 520.,
            height: 380.,
        };
        let mut c = BroomController::new();
        let bounds = (0., 0., 1920., 1080.);
        c.start_sweep_selected(
            &[sample_icon("A", 180., 420.), sample_icon("B", 180., 510.)],
            rug,
            bounds,
            1.,
        );
        c.phase = BroomPhase::SweepIconToRug;
        c.active_icon_idx = Some(0);
        (c.witch_x, c.witch_y, c.facing_right) = c.approach(&c.icons[0], c.target_spot.unwrap());
        for _ in 0..5 {
            assert!(c.step(0.016, rug, None, false).1.is_empty());
            assert!(!c.icons[0].touched);
        }
        for _ in 0..13 {
            c.step(0.016, rug, None, false);
        }
        assert!(c.icons[0].x > 180.);
        assert!(!c.icons[1].touched);
        assert_eq!((c.icons[1].x, c.icons[1].y), (180., 510.));
    }

    #[test]
    fn returning_brush_leaves_an_icon_in_its_path_untouched() {
        let rug = RugScreenRect {
            left: 600.,
            top: 300.,
            width: 520.,
            height: 380.,
        };
        let mut controller = BroomController::new();
        let bounds = (0., 0., 1920., 1080.);
        controller.start_sweep_selected(&[sample_icon("Return path", 220., 420.)], rug, bounds, 1.);
        controller.phase = BroomPhase::SweepIconToRug;
        controller.active_icon_idx = Some(0);
        controller.stroke = 0.68;
        (
            controller.witch_x,
            controller.witch_y,
            controller.facing_right,
        ) = controller.approach(&controller.icons[0], controller.target_spot.unwrap());
        for _ in 0..12 {
            controller.step(0.012, rug, None, false);
            assert_eq!(controller.icons[0].x, 220.);
            assert!(!controller.icons[0].touched);
        }
    }

    #[test]
    fn missing_cloth_does_not_force_icons_into_slots() {
        let rug = RugScreenRect {
            left: 600.,
            top: 300.,
            width: 520.,
            height: 380.,
        };
        let mut c = BroomController::new();
        c.start_sweep_selected(
            &[sample_icon("A", 550., 420.)],
            rug,
            (0., 0., 1920., 1080.),
            1.,
        );
        let mut released = false;
        for _ in 0..900 {
            let (event, _) = c.step(0.02, rug, None, false);
            if matches!(event, BroomStepOutput::ReleaseLift { .. }) {
                assert!(!c.sweep_verified);
                assert!(!c.icons[0].entering && c.icons[0].x < rug.left);
                released = true;
                break;
            }
        }
        assert!(released);
    }

    #[test]
    fn sweeps_both_sides_with_varying_frame_rates_and_floor_drag() {
        for dir in [-1., 1.] {
            for scale in [0.55, 1., 1.55] {
                for dt in [0.008, 0.016, 0.033] {
                    let bounds = (-1920., 0., 1920., 1080.);
                    let rug = RugScreenRect {
                        left: -260.,
                        top: 300.,
                        width: 520.,
                        height: 380.,
                    };
                    let mut c = BroomController::new();
                    c.set_enabled_on_rug(true, rug, bounds, scale);
                    c.set_floor_friction_from_floor(Some(if dir > 0. { 7 } else { 2 }));
                    let icons = [
                        sample_icon("edge", dir * 1880., 40.),
                        sample_icon("near", dir * 320., 507.),
                        sample_icon("far", dir * 900., 950.),
                        sample_icon("above", dir * 305., 190.),
                    ];
                    c.start_sweep_selected(&icons, rug, bounds, scale);
                    let mut done = false;
                    for _ in 0..(60. / dt) as usize {
                        let mouth = c
                            .target_spot
                            .map(|s| (s.edge_x + s.inward_dx * 42., s.edge_y - 4.));
                        let (event, _) = c.step(dt, rug, mouth, false);
                        if matches!(event, BroomStepOutput::ReleaseLift { .. }) {
                            assert!(
                                c.sweep_verified,
                                "{dir} {scale} {dt} failed to cover {:?}",
                                c.icons
                            );
                        }
                        if let BroomStepOutput::SweepCompleted { swept_count } = event {
                            assert_eq!(swept_count, icons.len());
                            done = true;
                            break;
                        }
                    }
                    assert!(done, "{dir} {scale} {dt} {:?} {:?}", c.phase, c.icons);
                }
            }
        }
    }
}
