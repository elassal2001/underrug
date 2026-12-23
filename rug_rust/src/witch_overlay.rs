use std::cell::RefCell;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_RTLREADING,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, HBITMAP, HDC, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_HWNDPARENT, GetCursorPos,
    GetSystemMetrics, HMENU, IDC_HAND, LoadCursorW, RegisterClassExW, SM_CXSCREEN,
    SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursor,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::broom::{BroomController, BroomPhase, WitchPose};
use crate::ui_draw::{active_font_family, rgb, sd_round_rect, smoothstep, wide};
use crate::witch_3d::Witch3dRenderer;

// 8 high-resolution matted photorealistic earthy Arabic tarha witch keyframes (~590 KB total)
pub const SPRITE_IDLE_BYTES: &[u8] = include_bytes!("../assets/witch/idle.png");
pub const SPRITE_WALK_1_BYTES: &[u8] = include_bytes!("../assets/witch/walk_1.png");
pub const SPRITE_WALK_A_BYTES: &[u8] = include_bytes!("../assets/witch/walk_a.png");
pub const SPRITE_WALK_B_BYTES: &[u8] = include_bytes!("../assets/witch/walk_b.png");
pub const SPRITE_SWEEP_A_BYTES: &[u8] = include_bytes!("../assets/witch/sweep_a.png");
pub const SPRITE_SWEEP_B_BYTES: &[u8] = include_bytes!("../assets/witch/sweep_b.png");
pub const SPRITE_LIFT_FOOT_BYTES: &[u8] = include_bytes!("../assets/witch/lift_rug_foot.png");
pub const SPRITE_SWEEP_UNDER_BYTES: &[u8] = include_bytes!("../assets/witch/sweep_under_rug.png");

const IDX_IDLE: usize = 0;
const IDX_WALK_1: usize = 1;
const IDX_WALK_A: usize = 2;
const IDX_WALK_B: usize = 3;
const IDX_SWEEP_A: usize = 4;
const IDX_SWEEP_B: usize = 5;
const IDX_LIFT_FOOT: usize = 6;
const IDX_SWEEP_UNDER: usize = 7;

// Compact layered window strictly around the witch + local broom dust + frosted-glass speech bubble
// (~20x smaller than full-screen -> silky smooth 60 FPS and 100% click-through outside her!)
const OVERLAY_W: i32 = 540;
const OVERLAY_H: i32 = 420;
const WITCH_ANCHOR_X: f32 = 270.0;
const WITCH_ANCHOR_Y: f32 = 364.0;

const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy)]
pub enum WitchInput {
    Hover(bool),
    ClickWitch,
    DragMove { sx: f32, sy: f32 },
    DragEnd,
    ClickActionPill,
    ClickCancelPill,
    RightClick,
    KeyEscape,
    KeyEnter,
}

#[derive(Clone)]
struct SpriteFrame {
    width: i32,
    height: i32,
    bgra: Vec<u8>, // premultiplied BGRA
    anchor_x: f32, // torso horizontal center (0..1)
    anchor_y: f32, // standing foot sole baseline (0..1)
}

#[derive(Clone, Copy)]
struct PoseVisual {
    sprite_idx: usize,
    /// Optional secondary frame blended gently over primary for buttery transitions.
    blend_idx: Option<usize>,
    blend_w: f32,
    /// Subtle torso rotation in radians (positive = leans right in facing-right space).
    tilt_rad: f32,
    /// Horizontal forward lunge in pixels (facing-right space).
    lunge_x: f32,
    /// Vertical lift offset in pixels (negative = up).
    lunge_y: f32,
}

fn visual_for_pose(pose: WitchPose) -> PoseVisual {
    match pose {
        WitchPose::Idle => PoseVisual {
            sprite_idx: IDX_IDLE,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.0,
            lunge_x: 0.0,
            lunge_y: 0.0,
        },
        WitchPose::Walk1 => PoseVisual {
            sprite_idx: IDX_WALK_1,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.042,
            lunge_x: 2.0,
            lunge_y: 0.0,
        },
        WitchPose::Walk2 => PoseVisual {
            sprite_idx: IDX_WALK_A,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.020,
            lunge_x: 0.0,
            lunge_y: -3.0,
        },
        WitchPose::Walk3 => PoseVisual {
            sprite_idx: IDX_WALK_B,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.052,
            lunge_x: 4.0,
            lunge_y: 0.0,
        },
        WitchPose::Walk4 => PoseVisual {
            sprite_idx: IDX_IDLE,
            blend_idx: Some(IDX_WALK_1),
            blend_w: 0.38,
            tilt_rad: 0.028,
            lunge_x: 1.0,
            lunge_y: -4.0,
        },
        WitchPose::Sweep1 => PoseVisual {
            sprite_idx: IDX_SWEEP_A,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: -0.078,
            lunge_x: -7.0,
            lunge_y: 0.0,
        },
        WitchPose::Sweep2 => PoseVisual {
            sprite_idx: IDX_SWEEP_A,
            blend_idx: Some(IDX_SWEEP_B),
            blend_w: 0.25,
            tilt_rad: 0.012,
            lunge_x: 2.0,
            lunge_y: 1.5,
        },
        WitchPose::Sweep3 => PoseVisual {
            sprite_idx: IDX_SWEEP_B,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.046,
            lunge_x: 8.0,
            lunge_y: 2.0,
        },
        WitchPose::Sweep4 => PoseVisual {
            sprite_idx: IDX_SWEEP_B,
            blend_idx: Some(IDX_SWEEP_A),
            blend_w: 0.22,
            tilt_rad: 0.092,
            lunge_x: 14.0,
            lunge_y: -3.0,
        },
        WitchPose::Lift1 => PoseVisual {
            sprite_idx: IDX_IDLE,
            blend_idx: Some(IDX_LIFT_FOOT),
            blend_w: 0.56,
            tilt_rad: -0.032,
            lunge_x: -1.0,
            lunge_y: 0.0,
        },
        WitchPose::Lift2 => PoseVisual {
            sprite_idx: IDX_LIFT_FOOT,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.0,
            lunge_x: 0.0,
            lunge_y: 0.0,
        },
        WitchPose::Under1 => PoseVisual {
            sprite_idx: IDX_LIFT_FOOT,
            blend_idx: Some(IDX_SWEEP_UNDER),
            blend_w: 0.42,
            tilt_rad: 0.068,
            lunge_x: 3.0,
            lunge_y: 0.0,
        },
        WitchPose::Under2 => PoseVisual {
            sprite_idx: IDX_SWEEP_UNDER,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.015,
            lunge_x: 0.0,
            lunge_y: 0.0,
        },
        WitchPose::Under3 => PoseVisual {
            sprite_idx: IDX_SWEEP_UNDER,
            blend_idx: None,
            blend_w: 0.0,
            tilt_rad: 0.075,
            lunge_x: 10.0,
            lunge_y: 2.0,
        },
    }
}

#[derive(Clone, Copy)]
struct PillRects {
    action_pill: Option<RECT>,
    cancel_btn: Option<RECT>,
}

#[derive(Clone, Copy)]
struct DragState {
    active: bool,
    moved: bool,
    start_sx: i32,
    start_sy: i32,
    tracking_leave: bool,
}

thread_local! {
    static INPUT_QUEUE: RefCell<Vec<WitchInput>> = const { RefCell::new(Vec::new()) };
    static PILL_RECTS: RefCell<PillRects> = const {
        RefCell::new(PillRects {
            action_pill: None,
            cancel_btn: None,
        })
    };
    static DRAG_STATE: RefCell<DragState> = const {
        RefCell::new(DragState {
            active: false,
            moved: false,
            start_sx: 0,
            start_sy: 0,
            tracking_leave: false,
        })
    };
}

fn pt_in_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

unsafe extern "system" fn witch_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as i16) as i32;
            let y = ((lparam.0 >> 16) as i16) as i32;
            let rects = PILL_RECTS.with(|p| *p.borrow());
            if rects.cancel_btn.is_some_and(|r| pt_in_rect(r, x, y)) {
                INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::ClickCancelPill));
            } else if rects.action_pill.is_some_and(|r| pt_in_rect(r, x, y)) {
                INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::ClickActionPill));
            } else {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                DRAG_STATE.with(|d| {
                    let mut st = d.borrow_mut();
                    st.active = true;
                    st.moved = false;
                    st.start_sx = pt.x;
                    st.start_sy = pt.y;
                });
                SetCapture(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                SetCursor(cur);
            }
            let mut drag_pt: Option<(f32, f32)> = None;
            let mut need_track = false;
            DRAG_STATE.with(|d| {
                let mut st = d.borrow_mut();
                if !st.tracking_leave {
                    st.tracking_leave = true;
                    need_track = true;
                }
                if st.active {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let dist = ((pt.x - st.start_sx).pow(2) + (pt.y - st.start_sy).pow(2)) as f32;
                    if st.moved || dist >= 36.0 {
                        st.moved = true;
                        drag_pt = Some((pt.x as f32, pt.y as f32));
                    }
                }
            });
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme).is_ok() {
                    INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::Hover(true)));
                } else {
                    DRAG_STATE.with(|d| d.borrow_mut().tracking_leave = false);
                }
            }
            if let Some((sx, sy)) = drag_pt {
                INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::DragMove { sx, sy }));
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            DRAG_STATE.with(|d| d.borrow_mut().tracking_leave = false);
            INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::Hover(false)));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let mut was_active = false;
            let mut was_moved = false;
            DRAG_STATE.with(|d| {
                let mut st = d.borrow_mut();
                if st.active {
                    was_active = true;
                    was_moved = st.moved;
                    st.active = false;
                    st.moved = false;
                }
            });
            if was_active {
                let _ = ReleaseCapture();
                if was_moved {
                    INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::DragEnd));
                } else {
                    INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::ClickWitch));
                }
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::RightClick));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::KeyEscape));
                return LRESULT(0);
            } else if vk == VK_RETURN.0 {
                INPUT_QUEUE.with(|q| q.borrow_mut().push(WitchInput::KeyEnter));
                return LRESULT(0);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn decode_sprite_premul(bytes: &[u8], anchor_x: f32, anchor_y: f32) -> SpriteFrame {
    let img = image::load_from_memory(bytes)
        .expect("decode witch sprite")
        .to_rgba8();
    let (w, h) = img.dimensions();
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for (i, px) in img.pixels().enumerate() {
        let a = px[3] as f32 / 255.0;
        bgra[i * 4] = (px[2] as f32 * a).round() as u8;
        bgra[i * 4 + 1] = (px[1] as f32 * a).round() as u8;
        bgra[i * 4 + 2] = (px[0] as f32 * a).round() as u8;
        bgra[i * 4 + 3] = px[3];
    }
    SpriteFrame {
        width: w as i32,
        height: h as i32,
        bgra,
        anchor_x,
        anchor_y,
    }
}

pub struct WitchOverlay {
    hwnd: HWND,
    visible: bool,
    frost: crate::glass::Frost,
    mem_dc: HDC,
    dib_bitmap: HBITMAP,
    dib_bits: *mut u8,
    buf_len: usize,
    // Dedicated scratch DIB strictly for alpha-safe ClearType text masks (ZERO black boxes!)
    text_dc: HDC,
    text_bmp: HBITMAP,
    text_bits: *mut u8,
    sprites: Vec<SpriteFrame>,
    /// Optional real-time 3D GLB renderer (auto-activated when `witch.glb` is present on disk!).
    witch_3d: Option<Witch3dRenderer>,
    /// True 3D turntable yaw angle in radians (`0.0` = facing right, `PI` = facing left).
    visual_yaw: f32,
    hem_sway: f32,
    prev_witch_x: f32,
}

// 2x supersampled scratch buffer for Retina-sharp Arabic text inside frosted-glass bubbles!
const TEXT_SS: i32 = 2;
const TEXT_SCRATCH_W: i32 = 520 * TEXT_SS;
const TEXT_SCRATCH_H: i32 = 56 * TEXT_SS;

impl WitchOverlay {
    /// Creates the compact witch overlay OWNED directly by `rug_hwnd`!
    /// Win32 strictly guarantees an owned window ALWAYS stays immediately above its owner
    /// (so the rug can NEVER cover the witch!) while staying behind regular user windows
    /// (since `rug_hwnd` stays at `HWND_BOTTOM`), and NEVER minimizes on `Win+D`.
    pub fn new(rug_owner_hwnd: HWND) -> Self {
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap();
            let cls = wide("UnderTheRugWitchOverlayClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(witch_wnd_proc),
                hInstance: hinstance.into(),
                hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let title = wide("Under the Rug — Witch");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                400,
                300,
                OVERLAY_W,
                OVERLAY_H,
                HWND::default(),
                HMENU::default(),
                hinstance,
                None,
            )
            .expect("Failed to create witch overlay window");

            if !rug_owner_hwnd.0.is_null() {
                let _ = SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, rug_owner_hwnd.0 as isize);
            }
            let _ = ShowWindow(hwnd, SW_HIDE);

            let dc = CreateCompatibleDC(HDC::default());
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: OVERLAY_W,
                    biHeight: -OVERLAY_H,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("CreateDIBSection witch overlay failed");
            SelectObject(dc, bmp);

            let text_dc = CreateCompatibleDC(HDC::default());
            let tbmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: TEXT_SCRATCH_W,
                    biHeight: -TEXT_SCRATCH_H,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut tbits: *mut std::ffi::c_void = std::ptr::null_mut();
            let text_bmp = CreateDIBSection(text_dc, &tbmi, DIB_RGB_COLORS, &mut tbits, None, 0)
                .expect("CreateDIBSection text scratch failed");
            SelectObject(text_dc, text_bmp);

            let sprites = vec![
                decode_sprite_premul(SPRITE_IDLE_BYTES, 0.572, 0.979),
                decode_sprite_premul(SPRITE_WALK_1_BYTES, 0.506, 0.979),
                decode_sprite_premul(SPRITE_WALK_A_BYTES, 0.515, 0.979),
                decode_sprite_premul(SPRITE_WALK_B_BYTES, 0.467, 0.979),
                decode_sprite_premul(SPRITE_SWEEP_A_BYTES, 0.301, 0.979),
                decode_sprite_premul(SPRITE_SWEEP_B_BYTES, 0.317, 0.979),
                decode_sprite_premul(SPRITE_LIFT_FOOT_BYTES, 0.416, 0.979),
                decode_sprite_premul(SPRITE_SWEEP_UNDER_BYTES, 0.298, 0.979),
            ];

            let witch_3d = Witch3dRenderer::try_load(OVERLAY_W as u32, OVERLAY_H as u32);

            Self {
                hwnd,
                visible: false,
                frost: Default::default(),
                mem_dc: dc,
                dib_bitmap: bmp,
                dib_bits: bits as *mut u8,
                buf_len: (OVERLAY_W as usize) * (OVERLAY_H as usize) * 4,
                text_dc,
                text_bmp,
                text_bits: tbits as *mut u8,
                sprites,
                witch_3d,
                visual_yaw: 0.0,
                hem_sway: 0.0,
                prev_witch_x: 0.0,
            }
        }
    }

    pub fn desktop_bounds(&self) -> (f32, f32, f32, f32) {
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN)
                .max(GetSystemMetrics(SM_CXSCREEN))
                .max(800);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN)
                .max(GetSystemMetrics(SM_CYSCREEN))
                .max(600);
            (vx as f32, vy as f32, (vx + vw) as f32, (vy + vh) as f32)
        }
    }

    pub fn show_above_rug(&mut self, rug_hwnd: HWND) {
        unsafe {
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
            self.keep_z_above_rug(rug_hwnd);
        }
    }

    /// Because `self.hwnd` is owned by `rug_hwnd`, placing it above `rug_hwnd` keeps it
    /// strictly above the rug and strictly below all foreground desktop apps (zero `HWND_BOTTOM` fight!).
    pub fn keep_z_above_rug(&self, rug_hwnd: HWND) {
        if !self.visible {
            return;
        }
        unsafe {
            if !rug_hwnd.0.is_null() {
                let _ = SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, rug_hwnd.0 as isize);
            }
            let _ = SetWindowPos(
                self.hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        PILL_RECTS.with(|p| {
            *p.borrow_mut() = PillRects {
                action_pill: None,
                cancel_btn: None,
            }
        });
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn poll_inputs(&self) -> Vec<WitchInput> {
        INPUT_QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()))
    }

    pub fn render(&mut self, ctrl: &BroomController, rug_hwnd: HWND, accent: [u8; 3], dt: f32) {
        if !ctrl.is_visible() {
            self.hide();
            return;
        }
        if !self.visible {
            self.show_above_rug(rug_hwnd);
        }

        let dt_c = dt.clamp(0.002, 0.05);
        let win_x = (ctrl.witch_x - WITCH_ANCHOR_X).round() as i32;
        let win_y = (ctrl.witch_y - WITCH_ANCHOR_Y).round() as i32;
        let w = OVERLAY_W;
        let h = OVERLAY_H;

        let buf = unsafe { std::slice::from_raw_parts_mut(self.dib_bits, self.buf_len) };

        let vis = visual_for_pose(ctrl.pose);
        let target_yaw = if ctrl.facing_right {
            0.0
        } else {
            std::f32::consts::PI
        };
        let yaw_rate = 1.0 - (-12.5 * dt_c).exp();
        let target_yaw=ctrl.view_yaw.unwrap_or(target_yaw);
        let delta=target_yaw-self.visual_yaw;
        self.visual_yaw+=delta.sin().atan2(delta.cos())*yaw_rate;
        if ctrl.view_yaw.is_none() {
            self.visual_yaw=target_yaw+(self.visual_yaw-target_yaw).sin().atan2((self.visual_yaw-target_yaw).cos());
        }

        // Track horizontal velocity for subtle secondary dress-hem inertia
        let vx = if self.prev_witch_x.abs() > 0.1 {
            ((ctrl.witch_x - self.prev_witch_x) / dt_c).clamp(-600.0, 600.0)
        } else {
            0.0
        };
        self.prev_witch_x = ctrl.witch_x;
        let target_hem = (-vx * 0.00018).clamp(-0.075, 0.075);
        self.hem_sway += (target_hem - self.hem_sway) * (1.0 - (-12.0 * dt_c).exp());

        if let Some(w3d) = self.witch_3d.as_mut() {
            // TRUE REAL-TIME 3D GLB PATH: real 360-degree mesh rotation, skeletal animations & cast shadow!
            let tilt_3d = vis.tilt_rad * if ctrl.facing_right { -1.0 } else { 1.0 };
            w3d.render_into_bgra(
                buf,
                ctrl,
                self.visual_yaw,
                tilt_3d,
                ctrl.bob_y + vis.lunge_y,
                ctrl.sprite_height_px,
                dt_c,
            );
        } else {
            // 2D FALLBACK PATH (until `witch.glb` is placed):
            // Clean un-warped horizontal flip (NO fake sideways squash/perspective distortion!)
            buf.fill(0);
            let flip_x = !ctrl.facing_right;
            let dir = if flip_x { -1.0 } else { 1.0 };

            let is_lifting = matches!(
                ctrl.phase,
                BroomPhase::LiftRugWithFoot | BroomPhase::SweepUnderRug
            );
            let shadow_rx = if is_lifting { 64.0 } else { 52.0 };
            let shadow_ry = if is_lifting { 16.0 } else { 13.0 };
            draw_premul_soft_ellipse(
                buf,
                w,
                h,
                WITCH_ANCHOR_X + 10.0 + dir * 4.0,
                WITCH_ANCHOR_Y + 3.0,
                shadow_rx,
                shadow_ry,
                0.34,
            );

            let ax = WITCH_ANCHOR_X + vis.lunge_x * dir;
            let ay = WITCH_ANCHOR_Y + ctrl.bob_y + vis.lunge_y;
            let tilt = vis.tilt_rad * dir;

            let primary_alpha = match vis.blend_idx {
                Some(_) => 1.0 - vis.blend_w * 0.55,
                None => 1.0,
            };
            blit_premul_sprite_3d(
                buf,
                w,
                h,
                &self.sprites[vis.sprite_idx],
                ax,
                ay,
                ctrl.sprite_height_px,
                flip_x,
                1.0,
                0.0,
                tilt,
                self.hem_sway,
                1.0,
                primary_alpha,
            );
            if let Some(b_idx) = vis.blend_idx {
                blit_premul_sprite_3d(
                    buf,
                    w,
                    h,
                    &self.sprites[b_idx],
                    ax,
                    ay,
                    ctrl.sprite_height_px,
                    flip_x,
                    1.0,
                    0.0,
                    tilt,
                    self.hem_sway,
                    1.0,
                    vis.blend_w,
                );
            }
        }

        // 3. Local soft dust plumes flying directly off her straw broom bristles
        for p in &ctrl.overlay_dust {
            let ox = p.x - win_x as f32;
            let oy = p.y - win_y as f32;
            if ox < -40.0 || ox > w as f32 + 40.0 || oy < -40.0 || oy > h as f32 + 40.0 {
                continue;
            }
            let life_t = (p.life / p.max_life).clamp(0.0, 1.0);
            let fade = smoothstep(0.0, 0.20, 1.0 - life_t) * life_t;
            if p.is_wisp {
                draw_premul_soft_circle(buf, w, h, ox, oy, p.radius, [212, 196, 174], fade * 0.30);
            } else {
                draw_premul_soft_circle(buf, w, h, ox, oy, p.radius, [238, 224, 198], fade * 0.62);
            }
        }

        // 4. True Frosted-Glass Speech Bubble + Typewriter/Pop-In/Float/Shimmer Animations
        //    (100% premultiplied alpha -> ZERO black rectangle, crystal-clear glass over desktop!)
        let mut pill_rects = PillRects {
            action_pill: None,
            cancel_btn: None,
        };
        let is_waiting = ctrl.phase == BroomPhase::WaitingSelection;
        // Keep the glass and its controls on the same monitor as the character.
        let mut area = RECT {left:0,top:0,right:w,bottom:h};
        unsafe {
            use windows::Win32::Graphics::Gdi::{GetMonitorInfoW,MonitorFromPoint,MONITORINFO,MONITOR_DEFAULTTONEAREST};
            let monitor=MonitorFromPoint(POINT{x:ctrl.witch_x as i32,y:ctrl.witch_y as i32},MONITOR_DEFAULTTONEAREST);
            let mut info=MONITORINFO {cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default()};
            if GetMonitorInfoW(monitor,&mut info).as_bool() {
                area.left=(info.rcWork.left-win_x).max(0);
                area.right=(info.rcWork.right-win_x).min(w);
                area.top=(info.rcWork.top-win_y).max(0);
                area.bottom=(info.rcWork.bottom-win_y).min(h);
            }
        }
        let left_for=|width:i32| {
            let lo=(area.left+5).min(w-width-4).max(0);
            ((w-width)/2).clamp(lo,(area.right-width-5).max(lo))
        };
        let top_for=|y:i32|y.max(area.top+5).min(h-112);

        if let Some((full_speech, alpha, elapsed, rem)) = ctrl.active_speech_animated() {
            if alpha > 0.02 {
                // Smooth spring pop-in + gentle breathing hover + float-up fade-out
                let pop_t = (elapsed / 0.34).clamp(0.0, 1.0);
                let pop_inv = 1.0 - pop_t;
                let spring_y = (pop_inv * pop_inv * 12.0)
                    - ((pop_t * std::f32::consts::PI).sin() * pop_inv * 2.5);
                let exit_t = ((0.45 - rem) / 0.45).clamp(0.0, 1.0);
                let float_y = (ctrl.anim_time * 2.3).sin() * 1.8 - exit_t * exit_t * 7.0;

                // Shape the entire RTL string on every frame. Fade words
                // in together to avoid changing Arabic letter connections.
                let text_alpha=alpha*smoothstep(0.03,0.24,elapsed);

                // Measure FULL text width at crisp 17px Medium so capsule stays steady & spacious
                let measured_w = unsafe { measure_text_px(self.text_dc, full_speech, 17, 500) };
                let bubble_w = (measured_w + 64).clamp(190, OVERLAY_W - 24);
                let bubble_h = 46;
                let bx0 = left_for(bubble_w);
                let base_y = if is_waiting { 6.0 } else { (WITCH_ANCHOR_Y-ctrl.sprite_height_px-76.).max(6.) };
                let by0 = top_for((base_y + spring_y + float_y).round() as i32);
                let bubble_r = RECT {
                    left: bx0,
                    top: by0,
                    right: bx0 + bubble_w,
                    bottom: by0 + bubble_h,
                };

                // Reuse the text DIB before shaping. SRCCOPY intentionally
                // omits CAPTUREBLT so our layered overlay is not requested.
                // The only sampled rectangle is the visible speech bubble.
                let frosted=unsafe {
                    use windows::Win32::Graphics::Gdi::{GetDC,ReleaseDC,BitBlt,GdiFlush,SRCCOPY};
                    let screen=GetDC(HWND::default());
                    if screen.0.is_null() {false} else {
                        let ok=BitBlt(self.text_dc,0,0,bubble_w,bubble_h,screen,win_x+bx0,win_y+by0,SRCCOPY).is_ok();
                        let _=ReleaseDC(HWND::default(),screen);
                        if ok && GdiFlush().as_bool() {
                            let pixels=std::slice::from_raw_parts_mut(self.text_bits,(TEXT_SCRATCH_W*bubble_h*4) as usize);
                            self.frost.sample(pixels,TEXT_SCRATCH_W as usize,bubble_w as usize,bubble_h as usize);
                            pixels.fill(0);
                            true
                        } else {false}
                    }
                };
                if frosted {
                    let radius=bubble_h as f32*0.5;
                    let cx=bubble_w as f32*0.5;
                    for y in 0..bubble_h {
                        for x in 0..bubble_w {
                            let d=sd_round_rect(x as f32+0.5-cx,y as f32+0.5-radius,cx,radius,radius);
                            if d>0. {continue}
                            let [r,g,b]=self.frost.refract(x as f32+0.5,y as f32+0.5);
                            let idx=(((by0+y)*w+bx0+x)*4) as usize;
                            blend_premul(buf,idx,r,g,b,alpha*0.94*smoothstep(0.,-1.,d));
                        }
                    }
                }
                // Shimmer sweep fraction (0..1.4 once after appearing)
                let shimmer_t = ((elapsed - 0.14) / 0.72).clamp(-0.5, 1.5);
                draw_premul_glass_rect(
                    buf,
                    w,
                    h,
                    bubble_r,
                    23.0,
                    [252, 253, 255],
                    [236, 243, 254],
                    (if frosted {0.57} else {0.86}) * alpha,
                    0.95 * alpha,
                    [66, 133, 244],
                    0.30 * alpha,
                    0.16 * alpha,
                    Some(shimmer_t),
                );

                // Smooth premultiplied glass pointer tail (zero hard seam!)
                let tail_cx = (w / 2).clamp(bubble_r.left+23,bubble_r.right-23) as f32;
                for dy in 0..8 {
                    let half = 7.5 - dy as f32 * 0.92;
                    let ty = bubble_r.bottom - 1 + dy;
                    if ty < 0 || ty >= h {
                        continue;
                    }
                    let y_fade = (1.0 - dy as f32 / 8.5).clamp(0.0, 1.0);
                    for ix in (tail_cx - half - 1.5).floor() as i32..=(tail_cx + half + 1.5).ceil() as i32 {
                        if ix < 0 || ix >= w {
                            continue;
                        }
                        let dist = (ix as f32 + 0.5 - tail_cx).abs();
                        if dist <= half + 1.0 {
                            let cov = smoothstep(half + 1.0, half - 0.4, dist);
                            let idx = ((ty * w + ix) * 4) as usize;
                            let is_rim = dist > half - 0.9;
                            if is_rim && dy > 0 {
                                blend_premul(buf, idx, 66.0, 133.0, 244.0, cov * 0.28 * alpha);
                            } else {
                                blend_premul(buf, idx, 242.0, 247.0, 255.0, cov * (0.82 + y_fade * 0.05) * alpha);
                            }
                        }
                    }
                }

                // Pulsing Gemini Blue spark dot + subtle halo on the right side (RTL lead)
                let pulse = 0.72 + 0.28 * (ctrl.anim_time * 4.2).sin();
                let dot_x = (bubble_r.right - 22) as f32;
                let dot_y = (bubble_r.top + bubble_h / 2) as f32;
                draw_premul_soft_circle(buf, w, h, dot_x, dot_y, 9.5, [66, 133, 244], 0.22 * pulse * alpha);
                draw_premul_soft_circle(buf, w, h, dot_x, dot_y, 4.8, [66, 133, 244], 0.98 * alpha);
                draw_premul_soft_circle(buf, w, h, dot_x - 1.1, dot_y - 1.1, 1.6, [255, 255, 255], 0.88 * alpha);

                // 2x supersampled alpha-safe crisp Arabic text (razor-sharp dots & loops!)
                let text_r = RECT {
                    left: bubble_r.left + 18,
                    top: bubble_r.top,
                    right: bubble_r.right - 36,
                    bottom: bubble_r.bottom,
                };
                unsafe {
                    blit_premul_text_mask(
                        self.text_dc,
                        self.text_bits,
                        buf,
                        w,
                        h,
                        full_speech,
                        text_r,
                        17,
                        500,
                        [12, 15, 22],
                        text_alpha,
                    );
                }
            }
        }

        if is_waiting {
            let has_sel = ctrl.waiting_selected_count > 0;
            let pill_w = if has_sel { 228 } else { 306 };
            let pill_h = 38;
            let px0 = left_for(pill_w);
            let py0 = top_for(6)+62;
            let pill_r = RECT {
                left: px0,
                top: py0,
                right: px0 + pill_w,
                bottom: py0 + pill_h,
            };
            let cancel_r = RECT {
                left: pill_r.left + 4,
                top: pill_r.top + 4,
                right: pill_r.left + 32,
                bottom: pill_r.bottom - 4,
            };
            // Smoked translucent Gemini Ink glass pill (ZERO opaque black box!)
            draw_premul_glass_rect(
                buf,
                w,
                h,
                pill_r,
                19.0,
                [24, 29, 42],
                [16, 19, 28],
                0.80,
                0.28,
                [255, 255, 255],
                0.22,
                0.18,
                None,
            );
            draw_premul_glass_rect(
                buf,
                w,
                h,
                cancel_r,
                15.0,
                [255, 255, 255],
                [235, 240, 248],
                0.16,
                0.24,
                [255, 255, 255],
                0.18,
                0.0,
                None,
            );
            let label = if has_sel {
                format!("اكنس ({}) الآن", ctrl.waiting_selected_count)
            } else {
                "حدّد الأيقونات عادي ثم اضغط عليّ".to_string()
            };
            let inner_pill = RECT {
                left: cancel_r.right + 6,
                top: pill_r.top + 4,
                right: pill_r.right - 4,
                bottom: pill_r.bottom - 4,
            };
            if has_sel {
                draw_premul_glass_rect(
                    buf,
                    w,
                    h,
                    inner_pill,
                    15.0,
                    [86, 152, 252],
                    [52, 114, 232],
                    0.92,
                    0.40,
                    [255, 255, 255],
                    0.28,
                    0.0,
                    None,
                );
            }
            unsafe {
                blit_premul_text_mask(
                    self.text_dc,
                    self.text_bits,
                    buf,
                    w,
                    h,
                    &label,
                    inner_pill,
                    12,
                    700,
                    [255, 255, 255],
                    1.0,
                );
                blit_premul_text_mask(
                    self.text_dc,
                    self.text_bits,
                    buf,
                    w,
                    h,
                    "✕",
                    cancel_r,
                    11,
                    700,
                    [240, 245, 255],
                    0.95,
                );
            }
            pill_rects.action_pill = Some(pill_r);
            pill_rects.cancel_btn = Some(cancel_r);
        }
        PILL_RECTS.with(|p| *p.borrow_mut() = pill_rects);
        let _ = accent;

        unsafe {
            let dst_pt = POINT { x: win_x, y: win_y };
            let src_pt = POINT { x: 0, y: 0 };
            let win_size = SIZE { cx: w, cy: h };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                HDC::default(),
                Some(&dst_pt),
                Some(&win_size),
                self.mem_dc,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for WitchOverlay {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.text_bmp);
            let _ = DeleteDC(self.text_dc);
            let _ = DeleteObject(self.dib_bitmap);
            let _ = DeleteDC(self.mem_dc);
            if !self.hwnd.0.is_null() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 100% premultiplied-alpha frosted-glass capsule with Gaussian shadow, vertical specular sheen,
/// inner liquid-glass rim highlight, optional diagonal shimmer glint, and zero opaque black boxes!
#[allow(clippy::too_many_arguments)]
fn draw_premul_glass_rect(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    r: RECT,
    radius: f32,
    top_rgb: [u8; 3],
    bot_rgb: [u8; 3],
    body_alpha: f32,
    top_sheen_alpha: f32,
    border_rgb: [u8; 3],
    border_alpha: f32,
    shadow_alpha: f32,
    shimmer_t: Option<f32>,
) {
    let cx = (r.left + r.right) as f32 * 0.5;
    let cy = (r.top + r.bottom) as f32 * 0.5;
    let hw = (r.right - r.left) as f32 * 0.5;
    let hh = (r.bottom - r.top) as f32 * 0.5;
    let sigma = 6.5f32;
    let pad = if shadow_alpha > 0.002 {
        (sigma * 3.0).ceil() as i32 + 5
    } else {
        3
    };
    let s2 = 2.0 * sigma * sigma;

    let x0 = (r.left - pad).max(0);
    let y0 = (r.top - pad).max(0);
    let x1 = (r.right + pad).min(win_w - 1);
    let y1 = (r.bottom + pad).min(win_h - 1);
    let w_span = (r.right - r.left).max(1) as f32;
    let h_span = (r.bottom - r.top).max(1) as f32;

    for y in y0..=y1 {
        let vt = ((y - r.top) as f32 / h_span).clamp(0.0, 1.0);
        // Subtle specular sheen concentrated in the upper 45% of the glass
        let sheen = (1.0 - vt * 2.1).clamp(0.0, 1.0);
        let sheen_e = sheen * sheen * top_sheen_alpha;
        let fr = top_rgb[0] as f32 + (bot_rgb[0] as f32 - top_rgb[0] as f32) * vt;
        let fg = top_rgb[1] as f32 + (bot_rgb[1] as f32 - top_rgb[1] as f32) * vt;
        let fb = top_rgb[2] as f32 + (bot_rgb[2] as f32 - top_rgb[2] as f32) * vt;

        for x in x0..=x1 {
            let idx = ((y * win_w + x) * 4) as usize;
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            if shadow_alpha > 0.002 {
                let sd = sd_round_rect(px - cx, py - (cy + 3.0), hw, hh, radius);
                if sd >= 0.0 {
                    let sc = (-(sd * sd) / s2).exp() * shadow_alpha;
                    if sc > 0.003 {
                        blend_premul(buf, idx, 18.0, 21.0, 30.0, sc);
                    }
                }
            }

            let d = sd_round_rect(px - cx, py - cy, hw, hh, radius);
            if d < 1.0 {
                let fill_cov = smoothstep(0.65, -0.65, d);
                // Glass body tint
                let mut a_eff = body_alpha * fill_cov;
                let mut cr = fr;
                let mut cg = fg;
                let mut cb = fb;

                // Diagonal shimmer light glint gliding across the glass once
                if let Some(st) = shimmer_t {
                    if st > -0.25 && st < 1.25 {
                        let ut = ((x - r.left) as f32 / w_span) + (vt - 0.5) * 0.28;
                        let gd = (ut - st).abs();
                        if gd < 0.16 {
                            let glint = (1.0 - gd / 0.16).powi(2) * 0.34;
                            cr = cr + (255.0 - cr) * glint;
                            cg = cg + (255.0 - cg) * glint;
                            cb = cb + (255.0 - cb) * glint;
                            a_eff = (a_eff + glint * 0.45).min(0.96);
                        }
                    }
                }

                // Bright liquid-glass upper highlight + inner rim glow
                let inner_rim = if d > -2.3 && d < -0.5 {
                    smoothstep(-2.3, -1.2, d) * (1.0 - vt * 0.55) * 0.55
                } else {
                    0.0
                };
                let spec = (sheen_e * 0.22 + inner_rim).clamp(0.0, 0.72);
                cr = cr + (255.0 - cr) * spec;
                cg = cg + (255.0 - cg) * spec;
                cb = cb + (255.0 - cb) * spec;
                blend_premul(buf, idx, cr, cg, cb, a_eff);

                // Outer delicate border ring
                if border_alpha > 0.004 {
                    let inner_cov = smoothstep(0.65, -0.65, d + 1.15);
                    let edge_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                    if edge_cov > 0.002 {
                        blend_premul(
                            buf,
                            idx,
                            border_rgb[0] as f32,
                            border_rgb[1] as f32,
                            border_rgb[2] as f32,
                            edge_cov * border_alpha,
                        );
                    }
                }
            }
        }
    }
}

unsafe fn measure_text_px(hdc: HDC, text: &str, size: i32, weight: i32) -> i32 {
    let face = wide(active_font_family(hdc));
    let font = windows::Win32::Graphics::Gdi::CreateFontW(
        -size,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        PCWSTR(face.as_ptr()),
    );
    let old_f = SelectObject(hdc, font);
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 32 };
    let mut wtext = wide(text);
    let wlen = wtext.len() - 1;
    let _ = DrawTextW(
        hdc,
        &mut wtext[..wlen],
        &mut rc,
        windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(
            (DT_CALCRECT | DT_SINGLELINE | DT_RTLREADING).0,
        ),
    );
    SelectObject(hdc, old_f);
    let _ = DeleteObject(font);
    rc.right - rc.left
}

/// Renders crisp 2x supersampled Arabic text into a white-on-black scratch mask,
/// downsamples with a 2x2 box filter + gamma contrast boost, and composites cleanly onto
/// the frosted-glass buffer without EVER corrupting glass alpha!
#[allow(clippy::too_many_arguments)]
unsafe fn blit_premul_text_mask(
    text_dc: HDC,
    text_bits: *mut u8,
    dst_buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    text: &str,
    dst_r: RECT,
    size: i32,
    weight: i32,
    ink_rgb: [u8; 3],
    opacity: f32,
) {
    let dw = (dst_r.right - dst_r.left).clamp(1, TEXT_SCRATCH_W / TEXT_SS);
    let dh = (dst_r.bottom - dst_r.top).clamp(1, TEXT_SCRATCH_H / TEXT_SS);
    let sw = dw * TEXT_SS;
    let sh = dh * TEXT_SS;
    let scratch_slice =
        std::slice::from_raw_parts_mut(text_bits, (TEXT_SCRATCH_W * TEXT_SCRATCH_H * 4) as usize);
    // Only clear the active top-left slice rows for speed!
    for row in 0..sh {
        let start = (row * TEXT_SCRATCH_W * 4) as usize;
        let end = start + (sw * 4) as usize;
        scratch_slice[start..end].fill(0);
    }

    let face = wide(active_font_family(text_dc));
    let font = windows::Win32::Graphics::Gdi::CreateFontW(
        -(size * TEXT_SS),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        4, // ANTIALIASED_QUALITY at 2x resolution -> silky clean grayscale coverage!
        0,
        PCWSTR(face.as_ptr()),
    );
    let old_f = SelectObject(text_dc, font);
    SetBkMode(text_dc, TRANSPARENT);
    SetTextColor(text_dc, rgb(255, 255, 255));
    let mut local_r = RECT { left: 0, top: 0, right: sw, bottom: sh };
    let mut wtext = wide(text);
    let wlen = wtext.len() - 1;
    let _ = DrawTextW(
        text_dc,
        &mut wtext[..wlen],
        &mut local_r,
        windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        ),
    );
    SelectObject(text_dc, old_f);
    let _ = DeleteObject(font);

    let _ = windows::Win32::Graphics::Gdi::GdiFlush();
    let ir = ink_rgb[0] as f32;
    let ig = ink_rgb[1] as f32;
    let ib = ink_rgb[2] as f32;
    let stride = (TEXT_SCRATCH_W * 4) as usize;
    for y in 0..dh {
        let dy = dst_r.top + y;
        if dy < 0 || dy >= win_h {
            continue;
        }
        let sy0 = (y * TEXT_SS) as usize;
        let sy1 = sy0 + 1;
        for x in 0..dw {
            let dx = dst_r.left + x;
            if dx < 0 || dx >= win_w {
                continue;
            }
            let sx0 = (x * TEXT_SS) as usize;
            let sx1 = sx0 + 1;
            let i00 = sy0 * stride + sx0 * 4;
            let i10 = sy0 * stride + sx1 * 4;
            let i01 = sy1 * stride + sx0 * 4;
            let i11 = sy1 * stride + sx1 * 4;
            // Average 2x2 green channel (identical to R/B in grayscale AA mask)
            let raw = (scratch_slice[i00 + 1] as f32
                + scratch_slice[i10 + 1] as f32
                + scratch_slice[i01 + 1] as f32
                + scratch_slice[i11 + 1] as f32)
                / (4.0 * 255.0);
            if raw > 0.01 {
                // Slight gamma boost keeps 1px Arabic dots & delicate curves sharp and dark!
                let cov = raw.powf(0.72).clamp(0.0, 1.0);
                let di = ((dy * win_w + dx) * 4) as usize;
                blend_premul(dst_buf, di, ir, ig, ib, cov * opacity);
            }
        }
    }
}

#[inline]
fn blend_premul(buf: &mut [u8], idx: usize, sr: f32, sg: f32, sb: f32, sa: f32) {
    if sa <= 0.002 {
        return;
    }
    let inv = 1.0 - sa;
    let db = buf[idx] as f32;
    let dg = buf[idx + 1] as f32;
    let dr = buf[idx + 2] as f32;
    let da = buf[idx + 3] as f32 / 255.0;
    buf[idx] = (sb * sa + db * inv).clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (sg * sa + dg * inv).clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (sr * sa + dr * inv).clamp(0.0, 255.0) as u8;
    buf[idx + 3] = ((sa + da * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
}

#[allow(clippy::too_many_arguments)]
fn draw_premul_soft_circle(
    buf: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    radius: f32,
    rgb_c: [u8; 3],
    alpha: f32,
) {
    let pad = (radius + 2.0).ceil() as i32;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(w - 1);
    let y1 = (cy.ceil() as i32 + pad).min(h - 1);
    let inv_r2 = 1.0 / (radius * radius).max(0.5);
    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let r2 = (dx * dx + dy * dy) * inv_r2;
            if r2 < 1.0 {
                let soft = (1.0 - r2).powi(2) * alpha;
                let idx = ((y * w + x) * 4) as usize;
                blend_premul(buf, idx, rgb_c[0] as f32, rgb_c[1] as f32, rgb_c[2] as f32, soft);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_premul_soft_ellipse(
    buf: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    alpha: f32,
) {
    let x0 = (cx - rx).floor().max(0.0) as i32;
    let y0 = (cy - ry).floor().max(0.0) as i32;
    let x1 = (cx + rx).ceil().min((w - 1) as f32) as i32;
    let y1 = (cy + ry).ceil().min((h - 1) as f32) as i32;
    let inv_rx2 = 1.0 / (rx * rx).max(1.0);
    let inv_ry2 = 1.0 / (ry * ry).max(1.0);
    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let d2 = dx * dx * inv_rx2 + dy * dy * inv_ry2;
            if d2 < 1.0 {
                let a = (1.0 - d2).powi(2) * alpha;
                let idx = ((y * w + x) * 4) as usize;
                blend_premul(buf, idx, 0.0, 0.0, 0.0, a);
            }
        }
    }
}

/// 3D perspective yaw-projected premultiplied sprite blit with:
/// - True depth foreshortening during 3D turns (`sin_yaw`)
/// - Secondary cloth-hem inertia shear on the lower dress/apron (`hem_sway`)
/// - Subtle dynamic top-left studio shading modulation (`turn_shade`)
/// - Torso pivot rotation around her standing foot sole & smooth cross-fade opacity
#[allow(clippy::too_many_arguments)]
fn blit_premul_sprite_3d(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    sprite: &SpriteFrame,
    anchor_x: f32,
    anchor_y: f32,
    target_h: f32,
    flip_x: bool,
    squash_x: f32,
    sin_yaw: f32,
    tilt_rad: f32,
    hem_sway: f32,
    turn_shade: f32,
    opacity: f32,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.01 {
        return;
    }
    let scale_y = target_h / sprite.height.max(1) as f32;
    let scale_x = scale_y * squash_x.clamp(0.15, 1.0);
    let inv_sx = 1.0 / scale_x;
    let inv_sy = 1.0 / scale_y;
    let (sn, cs) = (-tilt_rad).sin_cos();

    let src_ax = sprite.anchor_x * sprite.width as f32;
    let src_ay = sprite.anchor_y * sprite.height as f32;
    let max_rad = (sprite.width as f32 * scale_x).hypot(target_h) + 18.0;

    let x0 = (anchor_x - max_rad).floor().max(0.0) as i32;
    let x1 = (anchor_x + max_rad).ceil().min((win_w - 1) as f32) as i32;
    let y0 = (anchor_y - max_rad).floor().max(0.0) as i32;
    let y1 = (anchor_y + 24.0).ceil().min((win_h - 1) as f32) as i32;
    let sw_max = sprite.width - 1;
    let sh_max = sprite.height - 1;

    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - anchor_y;
        // 0 near head, 1 near dress hem/feet for subtle secondary cloth lag
        let v_frac = (1.0 + dy / target_h).clamp(0.0, 1.0);
        let hem_shift = hem_sway * v_frac * v_frac * target_h;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - anchor_x - hem_shift;
            // Inverse rotate around standing foot sole
            let rx = dx * cs - dy * sn;
            let ry = dx * sn + dy * cs;

            // Perspective 3D yaw foreshortening: nearer side grows subtly larger during turning!
            let persp = (1.0 + (rx * sin_yaw * 0.0024)).clamp(0.76, 1.32);
            let px = rx / persp;
            let py = ry / persp;

            let local_x = if flip_x { -px } else { px } * inv_sx + src_ax;
            let local_y = py * inv_sy + src_ay;

            if local_x < 0.0 || local_x >= sw_max as f32 || local_y < 0.0 || local_y >= sh_max as f32 {
                continue;
            }

            let sx0 = local_x.floor() as i32;
            let sy0 = local_y.floor() as i32;
            let wx = local_x - sx0 as f32;
            let wy = local_y - sy0 as f32;

            let i00 = ((sy0 * sprite.width + sx0) * 4) as usize;
            let i10 = i00 + 4;
            let i01 = i00 + (sprite.width * 4) as usize;
            let i11 = i01 + 4;

            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;

            let sa = (sprite.bgra[i00 + 3] as f32 * w00
                + sprite.bgra[i10 + 3] as f32 * w10
                + sprite.bgra[i01 + 3] as f32 * w01
                + sprite.bgra[i11 + 3] as f32 * w11)
                * opacity;
            if sa <= 1.0 {
                continue;
            }
            // Directional shading modulation across the 3D turn + subtle top-left rim sheen
            let rim = 1.0 + (-rx / 120.0).clamp(-0.06, 0.08) * (1.0 - squash_x * 0.6);
            let shade = (turn_shade * rim).clamp(0.76, 1.12);

            let sb = (sprite.bgra[i00] as f32 * w00
                + sprite.bgra[i10] as f32 * w10
                + sprite.bgra[i01] as f32 * w01
                + sprite.bgra[i11] as f32 * w11)
                * opacity
                * shade;
            let sg = (sprite.bgra[i00 + 1] as f32 * w00
                + sprite.bgra[i10 + 1] as f32 * w10
                + sprite.bgra[i01 + 1] as f32 * w01
                + sprite.bgra[i11 + 1] as f32 * w11)
                * opacity
                * shade;
            let sr = (sprite.bgra[i00 + 2] as f32 * w00
                + sprite.bgra[i10 + 2] as f32 * w10
                + sprite.bgra[i01 + 2] as f32 * w01
                + sprite.bgra[i11 + 2] as f32 * w11)
                * opacity
                * shade;

            let inv = 1.0 - sa / 255.0;
            let didx = ((y * win_w + x) * 4) as usize;
            buf[didx] = (sb + buf[didx] as f32 * inv).clamp(0.0, 255.0) as u8;
            buf[didx + 1] = (sg + buf[didx + 1] as f32 * inv).clamp(0.0, 255.0) as u8;
            buf[didx + 2] = (sr + buf[didx + 2] as f32 * inv).clamp(0.0, 255.0) as u8;
            buf[didx + 3] = (sa + buf[didx + 3] as f32 * inv).clamp(0.0, 255.0) as u8;
        }
    }
}
