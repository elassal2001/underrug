#![windows_subsystem = "windows"]

mod billing_ui;
mod broom;
mod cloth;
mod cloth_xpbd;
mod config;
mod glass;
mod desktop_icons;
mod device_security;
mod renderer;
mod settings_ui;
mod sfx;
mod supabase_client;
mod supabase_config;
mod ui_draw;
#[cfg(not(feature = "store-msix"))]
mod updater;
mod wallpaper;
mod hagga_sprite;
mod witch_overlay;
mod witch_reactions;

use std::cell::RefCell;
#[cfg(not(feature = "store-msix"))]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
#[cfg(not(feature = "store-msix"))]
use windows::Win32::UI::Shell::NIM_MODIFY;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GWLP_HWNDPARENT, GetCursorPos, GetSystemMetrics, HMENU, HTCLIENT, HTTRANSPARENT, HWND_BOTTOM,
    IDC_HAND, IDI_APPLICATION, LoadCursorW, LoadIconW, MSG, PM_REMOVE, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WINDOWPOS, WM_APP, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use billing_ui::BillingAction;
use broom::{BroomController, BroomPhase, BroomSfxEvent, BroomStepOutput, RugScreenRect};
use cloth::ClothSim;
use config::{AnimationMode, SavedConfig};
use device_security::{PersistedAuthState, save_persisted_state};
use renderer::{NUM_RUGS, RugRenderer, accent_for_rug};
use settings_ui::{APP_LOGO_BYTES, SettingsAction, SettingsSnapshot};
use sfx::BroomSfx;
use supabase_client::{ApiBridge, ApiEvent, ApiRequest, WM_APP_API_EVENT, is_cached_paid_still_valid};
use supabase_config::{MAX_FREE_BROOM_SWEEPS, MAX_FREE_LIFTS, SupabaseConfig};
use witch_overlay::{WitchInput, WitchOverlay};
#[cfg(not(feature = "store-msix"))]
use updater::{
    UpdateBridge, UpdateEvent, UpdateRequest, UpdateStatus, WM_APP_UPDATE_EVENT,
    apply_update_and_restart, handle_startup_update_args,
};

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_APP_SHOW_SETTINGS: u32 = WM_APP + 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const CENTER_DRAG_DEADZONE_PX: i32 = 4;
const PINNED_FLAP_DRAG_DEADZONE_PX: i32 = 12;
const RIGHT_HOLD_RESIZE_MS: u128 = 140;

struct AppState {
    hwnd: HWND,
    cloth: ClothSim,
    renderer: Option<RugRenderer>,

    // Landscape base rug width (height = width * 0.75)
    base_rug_w: f32,
    scale: f32,
    target_scale: f32,
    scale_vel: f32,
    alloc_scale: f32,

    // Direct drag in center (after small deadzone) -> carry & slide with heavy-wool physics
    pending_center_drag: Option<(i32, i32, f32, f32)>, // (start_screen_x, start_screen_y, client_x, client_y)
    // Click vs drag on a pinned-open folded flap -> click flattens, drag smoothly adjusts/closes flap
    pending_pinned_click: Option<(i32, i32, f32, f32)>,
    tracking_mouse_leave: bool,
    moving_rug: bool,
    last_screen_x: i32,
    last_screen_y: i32,

    // Press-and-hold right click + drag -> animated 1:1 resize bigger & smaller!
    pending_right_hold: Option<(Instant, i32, i32, f32, f32)>,
    resizing_rug: bool,
    resize_origin: (i32, i32, f32, f32), // (start_x, start_y, start_dist, start_scale)

    // Alt + Left-drag -> simultaneous 1:1 resize + free-angle rotation (like Option-drag in video!)
    alt_transforming: bool,
    alt_origin: (f32, f32, f32, f32), // (start_dist, start_scale, start_cursor_angle, start_free_angle)

    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,

    active_rug: usize,
    active_floor: Option<usize>,
    opacity: f32,
    rotation: u8,
    animation_mode: AnimationMode,
    rug_visible: bool,
    config_dirty: bool,
    needs_render: bool,
    should_quit: bool,

    device_id: String,
    shared_auth: Arc<Mutex<PersistedAuthState>>,
    api_bridge: Option<ApiBridge>,
    #[cfg(not(feature = "store-msix"))]
    update_bridge: Option<UpdateBridge>,
    #[cfg(not(feature = "store-msix"))]
    update_status: UpdateStatus,
    #[cfg_attr(feature = "store-msix", allow(dead_code))]
    launched_at_boot: bool,
    #[cfg_attr(feature = "store-msix", allow(dead_code))]
    single_mutex: HANDLE,
    tray_nid: Option<NOTIFYICONDATAW>,
    is_paid: bool,
    is_provisional: bool,
    lifts_used: u32,
    broom_enabled: bool,
    sfx_enabled: bool,
    broom_uses_used: u32,
    broom: BroomController,
    broom_sfx: BroomSfx,
    witch_overlay: WitchOverlay,
    sub_label: String,
}

fn compute_sub_label(is_paid: bool, is_provisional: bool, lifts_used: u32) -> String {
    if is_provisional {
        "⚡ تفعيل مؤقت • غير محدود".to_string()
    } else if is_paid {
        "✓ مدفوع مدى الحياة".to_string()
    } else {
        let rem = MAX_FREE_LIFTS.saturating_sub(lifts_used);
        if rem == 0 {
            format!("🔒 فعّل السجادة (0/{})", MAX_FREE_LIFTS)
        } else {
            format!("الاشتراك • متبقي {} رفعات", rem)
        }
    }
}

impl AppState {
    fn rug_dims_for_scale(&self, sc: f32) -> (f32, f32, f32) {
        let long_side = (self.base_rug_w * sc).clamp(240.0, 1080.0);
        let short_side = long_side * 0.75;
        let (rug_w, rug_h) = if self.rotation % 2 == 1 {
            (short_side, long_side)
        } else {
            (long_side, short_side)
        };
        let pad = (long_side * 0.40).clamp(160.0, 320.0);
        (rug_w, rug_h, pad)
    }

    fn refresh_lumps(&mut self) -> bool {
        let wx = self.win_x as f32;
        let wy = self.win_y as f32;
        let icons: Vec<(f32, f32)> = desktop_icons::read_desktop_icon_positions()
            .into_iter()
            .map(|(ix, iy)| (ix - wx, iy - wy))
            .collect();
        self.cloth.set_lumps_from_desktop_icons(&icons)
    }

    fn resize_window_canvas(&mut self, alloc_sc: f32) {
        let alloc_sc = alloc_sc.clamp(0.55, 1.65);
        let center_x = self.win_x + self.win_w / 2;
        let center_y = self.win_y + self.win_h / 2;

        let (max_w, max_h, pad) = self.rug_dims_for_scale(alloc_sc);
        let new_w = (max_w + pad * 2.0).round() as i32;
        let new_h = (max_h + pad * 2.0).round() as i32;
        let new_x = center_x - new_w / 2;
        let new_y = center_y - new_h / 2;

        self.alloc_scale = alloc_sc;
        let old_win_x = self.win_x;
        let old_win_y = self.win_y;
        self.win_x = new_x;
        self.win_y = new_y;
        self.win_w = new_w;
        self.win_h = new_h;
        // Keep the rug at the exact same on-screen position: window origin moved, so shift local cloth space.
        if self.cloth.is_xpbd() {
            self.cloth
                .shift_window_space((new_x - old_win_x) as f32, (new_y - old_win_y) as f32);
        }

        // Do NOT call SetWindowPos here: UpdateLayeredWindow in renderer.render()
        // atomically commits position, size, and pixels in one DWM frame (zero flash!).
        if let Some(r) = self.renderer.as_mut() {
            r.resize(new_w as u32, new_h as u32);
        }

        let (rug_w, rug_h, _) = self.rug_dims_for_scale(self.scale);
        let left = (new_w as f32 - rug_w) * 0.5;
        let top = (new_h as f32 - rug_h) * 0.5;
        self.cloth.resize_bounds(left, top, rug_w, rug_h);
        self.refresh_lumps();
        self.needs_render = true;
    }

    fn set_target_scale(&mut self, new_target: f32) {
        let clamped = new_target.clamp(0.55, 1.55);
        if (clamped - self.target_scale).abs() < 0.002 {
            return;
        }
        self.target_scale = clamped;
        self.needs_render = true;
    }

    fn step_scale_animation(&mut self, dt: f32) -> bool {
        let needed_alloc = self.scale.max(self.target_scale);
        if needed_alloc > self.alloc_scale + 0.01 {
            self.resize_window_canvas((needed_alloc + 0.22).min(1.65));
        }

        let diff = self.target_scale - self.scale;
        if diff.abs() > 0.001 || self.scale_vel.abs() > 0.002 {
            let dt = dt.clamp(0.002, 0.025);
            let stiffness = 175.0;
            let damping = 18.5;
            let acc = diff * stiffness - self.scale_vel * damping;
            self.scale_vel += acc * dt;
            self.scale = (self.scale + self.scale_vel * dt).clamp(0.48, 1.62);

            if self.scale > self.alloc_scale {
                self.resize_window_canvas((self.scale + 0.06).min(1.65));
            }

            let (rug_w, rug_h, _) = self.rug_dims_for_scale(self.scale);
            let left = (self.win_w as f32 - rug_w) * 0.5;
            let top = (self.win_h as f32 - rug_h) * 0.5;
            self.cloth
                .update_bounds_animated(left, top, rug_w, rug_h, self.scale_vel);
            self.needs_render = true;
            return true;
        }

        if (self.scale - self.target_scale).abs() > 0.0 || self.scale_vel != 0.0 {
            self.scale = self.target_scale;
            self.scale_vel = 0.0;
            let (rug_w, rug_h, _) = self.rug_dims_for_scale(self.scale);
            let left = (self.win_w as f32 - rug_w) * 0.5;
            let top = (self.win_h as f32 - rug_h) * 0.5;
            self.cloth.update_bounds_animated(left, top, rug_w, rug_h, 0.0);
            if !self.resizing_rug && (self.alloc_scale - self.scale).abs() > 0.03 {
                self.resize_window_canvas(self.scale);
            } else {
                self.refresh_lumps();
            }
            if self.config_dirty {
                self.save_current_config();
            }
            self.needs_render = true;
        } else if !self.resizing_rug && (self.alloc_scale - self.scale).abs() > 0.03 {
            self.resize_window_canvas(self.scale);
        }
        false
    }

    fn save_current_config(&mut self) {
        self.config_dirty = false;
        config::save_config(&SavedConfig {
            active_rug: self.active_rug,
            active_floor: self.active_floor,
            scale: self.target_scale,
            opacity: self.opacity,
            dust_enabled: self.cloth.dust_enabled,
            broom_enabled: self.broom_enabled,
            sfx_enabled: self.sfx_enabled,
            witch_pos: self.broom.custom_home_pos,
            witch_facing_right: self.broom.custom_home_facing_right,
            rug_visible: self.rug_visible,
            rotation: self.rotation,
            animation_mode: self.animation_mode,
        });
    }

    fn rug_screen_rect(&self) -> RugScreenRect {
        if self.cloth.is_xpbd() {
            let (min_x, min_y, max_x, max_y) = self.cloth.xpbd.bounding_box();
            RugScreenRect {
                left: self.win_x as f32 + min_x,
                top: self.win_y as f32 + min_y,
                width: (max_x - min_x).max(60.0),
                height: (max_y - min_y).max(60.0),
            }
        } else {
            RugScreenRect {
                left: self.win_x as f32 + self.cloth.left,
                top: self.win_y as f32 + self.cloth.top,
                width: self.cloth.width.max(60.0),
                height: self.cloth.height.max(60.0),
            }
        }
    }

    fn cancel_broom_session(&mut self) {
        self.cloth.release_scripted_lift();
        if self.broom.is_sweeping() {
            let rollback: Vec<_> = self.broom.icons.iter().filter(|ic| ic.touched)
                .map(|ic| (ic.parsing_name.clone(),ic.original.0,ic.original.1)).collect();
            desktop_icons::move_desktop_icons_by_name(&rollback);
            self.refresh_lumps();
        }
        desktop_icons::end_temp_disable_snap();
        if self.broom_enabled && self.rug_visible {
            let rug_rect = self.rug_screen_rect();
            self.broom.cancel_to_rug(rug_rect);
            self.witch_overlay.show_above_rug(self.hwnd);
        } else {
            let rug_rect = self.rug_screen_rect();
            self.broom
                .set_enabled_on_rug(false, rug_rect, self.witch_overlay.desktop_bounds(), self.scale);
            self.witch_overlay.hide();
        }
        self.needs_render = true;
    }

    fn try_launch_broom_sweep(&mut self, enter_wait_if_empty: bool) -> Option<(u32, [u8; 3])> {
        if self.broom.is_sweeping() { return None; }
        if !self.is_paid && self.broom_uses_used >= MAX_FREE_BROOM_SWEEPS {
            return Some((self.lifts_used, accent_for_rug(self.active_rug)));
        }

        let rug_rect = self.rug_screen_rect();
        let bounds = self.witch_overlay.desktop_bounds();
        self.broom_enabled = true;
        self.rug_visible = true;
        self.broom
            .set_enabled_on_rug(true, rug_rect, bounds, self.scale);
        self.witch_overlay.show_above_rug(self.hwnd);

        let selected = desktop_icons::read_selected_desktop_icons();
        if selected.is_empty() {
            if enter_wait_if_empty {
                self.broom.enter_waiting_selection(0);
                self.witch_overlay
                    .render(&self.broom, self.hwnd, accent_for_rug(self.active_rug), 0.016);
            }
            return None;
        }

        if !desktop_icons::ensure_icons_backup() {
            self.broom.enter_waiting_selection(selected.len());
            self.broom.speech_text = Some("تعذّر حفظ أماكن الأيقونات، جرّب تاني");
            return None;
        }

        // Check Windows Auto-Arrange flag before moving real icons
        if let Some(flags) = desktop_icons::get_desktop_folder_flags() {
            if desktop_icons::is_auto_arrange_enabled(flags) {
                let body = wide(
                    "الترتيب التلقائي لأيقونات سطح المكتب مفعّل حالياً في ويندوز، وهو يمنع كنس الأيقونات تحت السجادة.\n\nهل تسمح بإيقافه مؤقتاً؟\n(يمكنك استرجاع أماكن الأيقونات والترتيب الأصلي في أي وقت عبر زر «استرجاع الأيقونات» في الإعدادات.)",
                );
                let caption = wide("الحجه والمكنسة — تحت السجادة");
                let choice = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                        HWND::default(),
                        PCWSTR(body.as_ptr()),
                        PCWSTR(caption.as_ptr()),
                        windows::Win32::UI::WindowsAndMessaging::MB_YESNO
                            | windows::Win32::UI::WindowsAndMessaging::MB_ICONQUESTION,
                    )
                };
                if choice != windows::Win32::UI::WindowsAndMessaging::IDYES {
                    return None;
                }
                let mask = windows::Win32::UI::Shell::FWF_AUTOARRANGE.0 as u32;
                if !desktop_icons::set_desktop_folder_flags(mask, 0) {
                    let err_msg = wide("تعذّر إيقاف الترتيب التلقائي تلقائياً. يرجى إلغاء تفعيله يدوياً من كليك يمين على سطح المكتب ← View ← Auto arrange icons.");
                    let _ = unsafe {
                        windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                            HWND::default(),
                            PCWSTR(err_msg.as_ptr()),
                            PCWSTR(caption.as_ptr()),
                            windows::Win32::UI::WindowsAndMessaging::MB_OK
                                | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
                        )
                    };
                    return None;
                }
            }
        }

        let _ = desktop_icons::begin_temp_disable_snap();
        self.cloth.flatten();
        self.save_current_config();
        let _ = self
            .broom
            .start_sweep_selected(&selected, rug_rect, bounds, self.scale);
        self.witch_overlay
            .render(&self.broom, self.hwnd, accent_for_rug(self.active_rug), 0.016);
        self.needs_render = true;
        None
    }

    fn recenter_xpbd_window_if_needed(&mut self) {
        if !self.cloth.is_xpbd() {
            return;
        }
        let (min_x, min_y, max_x, max_y) = self.cloth.xpbd.bounding_box();
        let req_w = ((max_x - min_x) + 160.0).ceil() as i32;
        let req_h = ((max_y - min_y) + 160.0).ceil() as i32;
        if req_w > self.win_w || req_h > self.win_h {
            let new_w = self.win_w.max(req_w);
            let new_h = self.win_h.max(req_h);
            let grow_dx = (new_w - self.win_w) / 2;
            let grow_dy = (new_h - self.win_h) / 2;
            self.win_x -= grow_dx;
            self.win_y -= grow_dy;
            self.win_w = new_w;
            self.win_h = new_h;
            self.cloth.shift_window_space(-grow_dx as f32, -grow_dy as f32);
            if let Some(r) = self.renderer.as_mut() {
                r.resize(new_w as u32, new_h as u32);
            }
            self.needs_render = true;
        }

        let (min_x, min_y, max_x, max_y) = self.cloth.xpbd.bounding_box();
        let bbox_cx = (min_x + max_x) * 0.5;
        let bbox_cy = (min_y + max_y) * 0.5;
        let near_edge = min_x < 72.0
            || min_y < 72.0
            || max_x > (self.win_w as f32 - 72.0)
            || max_y > (self.win_h as f32 - 72.0);
        // Only shift the OS layered window when the rug actually nears the window border (e.g. center slide),
        // NEVER on every 4px centroid shift while folding corners!
        if near_edge {
            let dx = (bbox_cx - self.win_w as f32 * 0.5).round() as i32;
            let dy = (bbox_cy - self.win_h as f32 * 0.5).round() as i32;
            if dx != 0 || dy != 0 {
                self.win_x += dx;
                self.win_y += dy;
                self.cloth.shift_window_space(dx as f32, dy as f32);
                self.needs_render = true;
            }
        }
    }

    fn center_rug(&mut self) -> (HWND, i32, i32) {
        unsafe {
            let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
            let screen_h = GetSystemMetrics(SM_CYSCREEN).max(600);
            if self.cloth.is_xpbd() {
                let (cx, cy) = self.cloth.active_center();
                let dx = cx - self.win_w as f32 * 0.5;
                let dy = cy - self.win_h as f32 * 0.5;
                self.cloth.shift_window_space(dx, dy);
            }
            self.win_x = (screen_w - self.win_w) / 2;
            self.win_y = ((screen_h - self.win_h) as f32 * 0.45) as i32;
        }
        self.refresh_lumps();
        self.cloth.trigger_settle_wave(0.45);
        self.needs_render = true;
        (self.hwnd, self.win_x, self.win_y)
    }
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn loword_i16(l: isize) -> f32 {
    (l as i16) as f32
}

fn hiword_i16(l: isize) -> f32 {
    ((l >> 16) as i16) as f32
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wnd_proc_inner(hwnd, msg, wparam, lparam)
    }));
    match res {
        Ok(lres) => lres,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn wnd_proc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGING => {
            let wp = &mut *(lparam.0 as *mut WINDOWPOS);
            wp.hwndInsertAfter = HWND_BOTTOM;
            return LRESULT(0);
        }

        WM_NCHITTEST => {
            let mut pt = POINT {
                x: loword_i16(lparam.0) as i32,
                y: hiword_i16(lparam.0) as i32,
            };
            let _ = ScreenToClient(hwnd, &mut pt);
            let hit = APP.with(|a| {
                a.try_borrow()
                    .ok()
                    .and_then(|g| {
                        g.as_ref().map(|s| {
                            s.cloth.is_dragging
                                || s.cloth.xpbd.is_grabbing
                                || s.moving_rug
                                || s.resizing_rug
                                || s.alt_transforming
                                || s.pending_center_drag.is_some()
                                || s.pending_pinned_click.is_some()
                                || s.pending_right_hold.is_some()
                                || s.cloth.hit_test(pt.x as f32, pt.y as f32)
                        })
                    })
                    .unwrap_or(false)
            });
            return LRESULT(if hit { HTCLIENT as isize } else { HTTRANSPARENT as isize });
        }

        WM_LBUTTONDOWN => {
            let x = loword_i16(lparam.0);
            let y = hiword_i16(lparam.0);
            let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
            SetCapture(hwnd);
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    if alt_down && !state.cloth.is_pinned_open {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let (rcx, rcy) = state.cloth.active_center();
                        let cx = state.win_x as f32 + rcx;
                        let cy = state.win_y as f32 + rcy;
                        let dist = ((pt.x as f32 - cx).powi(2) + (pt.y as f32 - cy).powi(2)).sqrt();
                        let ang = (pt.y as f32 - cy).atan2(pt.x as f32 - cx);
                        state.alt_transforming = true;
                        state.alt_origin = (dist, state.target_scale, ang, state.cloth.visual_angle());
                        state.cloth.clear_hover();
                        state.needs_render = true;
                    } else if state.cloth.is_xpbd() {
                        state.cloth.start_xpbd_grab(x, y);
                        state.needs_render = true;
                    } else if state.cloth.is_pinned_open {
                        // Only allow drag-adjusting if user grabs right near the folded flap tip;
                        // clicking anywhere else flattens immediately on the spot!
                        if state.cloth.is_near_pinned_flap_tip(x, y) {
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            state.pending_pinned_click = Some((pt.x, pt.y, x, y));
                        } else {
                            state.cloth.flatten();
                            state.needs_render = true;
                        }
                    } else if state.cloth.is_center_move_zone(x, y) {
                        if state.cloth.is_folding_or_closing() {
                            state.cloth.flatten();
                        }
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        state.pending_center_drag = Some((pt.x, pt.y, x, y));
                    } else if state.cloth.is_folding_or_closing() {
                        // Never snap anchor to a different side while still unfolding!
                        state.cloth.flatten();
                        state.needs_render = true;
                    } else {
                        state.cloth.start_peel(x, y);
                        state.needs_render = true;
                    }
                }
            });
            return LRESULT(0);
        }

        WM_RBUTTONDOWN => {
            SetCapture(hwnd);
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let cx = state.win_x as f32 + state.win_w as f32 * 0.5;
                    let cy = state.win_y as f32 + state.win_h as f32 * 0.5;
                    let dist = ((pt.x as f32 - cx).powi(2) + (pt.y as f32 - cy).powi(2)).sqrt();
                    state.pending_right_hold =
                        Some((Instant::now(), pt.x, pt.y, dist, state.target_scale));
                }
            });
            return LRESULT(0);
        }

        WM_MOUSEMOVE => {
            let x = loword_i16(lparam.0);
            let y = hiword_i16(lparam.0);
            let mut move_pos: Option<(i32, i32)> = None;
            let mut synced_scale = None;
            let mut need_track_leave = false;
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    if !state.tracking_mouse_leave {
                        state.tracking_mouse_leave = true;
                        need_track_leave = true;
                    }

                    if let Some((start_sx, start_sy, _, _)) = state.pending_pinned_click {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        if (pt.x - start_sx).abs() >= PINNED_FLAP_DRAG_DEADZONE_PX
                            || (pt.y - start_sy).abs() >= PINNED_FLAP_DRAG_DEADZONE_PX
                        {
                            state.pending_pinned_click = None;
                            state.cloth.start_peel(x, y);
                            state.needs_render = true;
                        }
                    }

                    if let Some((start_sx, start_sy, client_x, client_y)) = state.pending_center_drag {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        if (pt.x - start_sx).abs() >= CENTER_DRAG_DEADZONE_PX
                            || (pt.y - start_sy).abs() >= CENTER_DRAG_DEADZONE_PX
                        {
                            state.pending_center_drag = None;
                            state.moving_rug = true;
                            state.last_screen_x = start_sx;
                            state.last_screen_y = start_sy;
                            state.cloth.start_carry(client_x, client_y);
                            state.needs_render = true;
                        }
                    }

                    if let Some((since, sx, sy, sdist, sscale)) = state.pending_right_hold {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        if since.elapsed().as_millis() >= RIGHT_HOLD_RESIZE_MS
                            || (pt.x - sx).abs() > 4
                            || (pt.y - sy).abs() > 4
                        {
                            state.pending_right_hold = None;
                            state.resizing_rug = true;
                            state.resize_origin = (sx, sy, sdist, sscale);
                        }
                    }

                    if state.alt_transforming {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let (sdist, sscale, sang, sfree) = state.alt_origin;
                        let (rcx, rcy) = state.cloth.active_center();
                        let cx = state.win_x as f32 + rcx;
                        let cy = state.win_y as f32 + rcy;
                        let curr_dist =
                            ((pt.x as f32 - cx).powi(2) + (pt.y as f32 - cy).powi(2)).sqrt();
                        let new_target = sscale + (curr_dist - sdist) / (state.base_rug_w * 0.42);
                        state.set_target_scale(new_target);
                        if curr_dist >= 24.0 && sdist >= 24.0 {
                            let curr_ang = (pt.y as f32 - cy).atan2(pt.x as f32 - cx);
                            let mut d_ang = curr_ang - sang;
                            while d_ang > std::f32::consts::PI {
                                d_ang -= std::f32::consts::TAU;
                            }
                            while d_ang < -std::f32::consts::PI {
                                d_ang += std::f32::consts::TAU;
                            }
                            state.cloth.set_target_free_angle(sfree + d_ang);
                        }
                        state.config_dirty = true;
                        synced_scale = Some(state.target_scale);
                        state.needs_render = true;
                    } else if state.resizing_rug {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let (_sx, _sy, sdist, sscale) = state.resize_origin;
                        let (rcx, rcy) = state.cloth.active_center();
                        let cx = state.win_x as f32 + rcx;
                        let cy = state.win_y as f32 + rcy;
                        let curr_dist =
                            ((pt.x as f32 - cx).powi(2) + (pt.y as f32 - cy).powi(2)).sqrt();
                        let new_target = sscale + (curr_dist - sdist) / (state.base_rug_w * 0.42);
                        state.set_target_scale(new_target);
                        state.config_dirty = true;
                        synced_scale = Some(state.target_scale);
                    } else if state.cloth.is_xpbd() && state.cloth.xpbd.is_grabbing {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let lx = pt.x as f32 - state.win_x as f32;
                        let ly = pt.y as f32 - state.win_y as f32;
                        state.cloth.update_xpbd_grab(lx, ly);
                        state.needs_render = true;
                    } else if state.moving_rug {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let dx = pt.x - state.last_screen_x;
                        let dy = pt.y - state.last_screen_y;
                        state.last_screen_x = pt.x;
                        state.last_screen_y = pt.y;
                        state.win_x += dx;
                        state.win_y += dy;
                        state.cloth.push_carry_delta(dx as f32, dy as f32);
                        state.needs_render = true;
                        move_pos = Some((state.win_x, state.win_y));
                    } else if state.cloth.is_dragging {
                        state.cloth.update_peel(x, y);
                        state.needs_render = true;
                    } else if !state.cloth.is_xpbd()
                        && state.pending_center_drag.is_none()
                        && state.pending_pinned_click.is_none()
                        && state.pending_right_hold.is_none()
                    {
                        state.cloth.update_hover(x, y);
                    }
                }
            });
            if need_track_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if let Some((nx, ny)) = move_pos {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    nx,
                    ny,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
                APP.with(|a| {
                    if let Ok(mut g) = a.try_borrow_mut() {
                        if let Some(state) = g.as_mut() {
                            let rug_rect = state.rug_screen_rect();
                            state.broom.sync_home_with_rug(rug_rect, state.scale);
                            if state.broom.is_visible() {
                                state.witch_overlay.keep_z_above_rug(hwnd);
                                state.witch_overlay.render(
                                    &state.broom,
                                    hwnd,
                                    accent_for_rug(state.active_rug),
                                    0.016,
                                );
                            }
                        }
                    }
                });
            }
            if let Some(sc) = synced_scale {
                settings_ui::sync_settings_scale(sc);
            }
            return LRESULT(0);
        }

        WM_MOUSELEAVE => {
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    state.tracking_mouse_leave = false;
                    state.cloth.clear_hover();
                }
            });
            return LRESULT(0);
        }

        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    state.pending_center_drag = None;
                    if state.alt_transforming {
                        state.alt_transforming = false;
                        state.save_current_config();
                        state.refresh_lumps();
                        state.needs_render = true;
                    } else if state.pending_pinned_click.take().is_some() {
                        state.cloth.flatten();
                        state.needs_render = true;
                    } else if state.cloth.is_xpbd() && state.cloth.xpbd.is_grabbing {
                        state.cloth.end_xpbd_grab();
                        state.refresh_lumps();
                        state.needs_render = true;
                    } else if state.moving_rug {
                        state.moving_rug = false;
                        state.cloth.end_carry();
                        state.refresh_lumps();
                        state.needs_render = true;
                    } else if state.cloth.is_dragging {
                        state.cloth.end_peel();
                        state.needs_render = true;
                    }
                }
            });
            return LRESULT(0);
        }

        WM_RBUTTONUP => {
            let _ = ReleaseCapture();
            let mut open_settings = false;
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    state.pending_right_hold = None;
                    if state.resizing_rug {
                        state.resizing_rug = false;
                        state.save_current_config();
                        state.needs_render = true;
                    } else {
                        open_settings = true;
                    }
                }
            });
            if open_settings {
                settings_ui::show_settings_window();
            }
            return LRESULT(0);
        }

        // Smooth animated resize (Ctrl + Wheel or Wheel while holding) & free rotation (Shift/Alt + Wheel)
        WM_MOUSEWHEEL => {
            let ctrl_down = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            let shift_down = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
            let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
            let mut handled = false;
            let mut synced_scale = None;
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    let delta = ((wparam.0 >> 16) as i16) as f32 / 120.0;
                    if shift_down || alt_down {
                        state.cloth.adjust_free_angle(delta * 0.105);
                        state.needs_render = true;
                        handled = true;
                    } else {
                        let holding = state.moving_rug
                            || state.pending_center_drag.is_some()
                            || state.resizing_rug;
                        if ctrl_down || holding {
                            state.set_target_scale(state.target_scale + delta * 0.09);
                            state.config_dirty = true;
                            synced_scale = Some(state.target_scale);
                            handled = true;
                        }
                    }
                }
            });
            if let Some(sc) = synced_scale {
                settings_ui::sync_settings_scale(sc);
            }
            if handled {
                return LRESULT(0);
            }
        }

        WM_LBUTTONDBLCLK => {
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    state.cloth.flatten();
                    state.cloth.reset_free_angle();
                    state.needs_render = true;
                }
            });
            return LRESULT(0);
        }

        WM_TRAY_ICON => {
            if lparam.0 as u32 == WM_RBUTTONUP || lparam.0 as u32 == WM_LBUTTONUP {
                settings_ui::show_settings_window();
            }
            return LRESULT(0);
        }

        WM_APP_API_EVENT => {
            process_api_events();
            return LRESULT(0);
        }

        #[cfg(not(feature = "store-msix"))]
        WM_APP_UPDATE_EVENT => {
            process_update_events();
            return LRESULT(0);
        }

        WM_APP_SHOW_SETTINGS => {
            settings_ui::show_settings_window();
            return LRESULT(0);
        }

        WM_DESTROY => {
            APP.with(|a| {
                if let Ok(mut guard) = a.try_borrow_mut() {
                    if let Some(state) = guard.as_mut() {
                        state.should_quit = true;
                    }
                }
            });
            PostQuitMessage(0);
            return LRESULT(0);
        }

        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn add_tray_icon(hwnd: HWND, hinstance: windows::Win32::Foundation::HMODULE) -> NOTIFYICONDATAW {
    let custom_icon = LoadIconW(hinstance, PCWSTR(1usize as *const u16))
        .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: custom_icon,
        ..Default::default()
    };
    let tip = "تحت السجادة — اضغط لفتح الإعدادات";
    for (i, ch) in tip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = ch;
    }
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    nid
}

fn handle_billing_action(action: BillingAction) {
    APP.with(|a| {
        if let Some(state) = a.borrow().as_ref() {
            if let Some(api) = state.api_bridge.as_ref() {
                match action {
                    BillingAction::SignIn { email, password } => {
                        api.send(ApiRequest::SignIn { email, password });
                    }
                    BillingAction::SignUp {
                        email,
                        password,
                        full_name,
                    } => {
                        api.send(ApiRequest::SignUp {
                            email,
                            password,
                            full_name,
                        });
                    }
                    BillingAction::SignOut => {
                        api.send(ApiRequest::SignOut);
                    }
                    BillingAction::RefreshStatus => {
                        api.send(ApiRequest::SyncEntitlement { silent: true });
                        api.send(ApiRequest::CheckManualRegion);
                    }
                    BillingAction::CreatePolarCheckout => {
                        api.send(ApiRequest::CreatePolarCheckout);
                    }
                    BillingAction::SubmitManualPayment {
                        payment_method,
                        sender_identifier,
                        receipt_base64,
                    } => {
                        api.send(ApiRequest::SubmitManualPayment {
                            payment_method,
                            sender_identifier,
                            receipt_base64,
                        });
                    }
                }
            }
        }
    });
}

#[cfg(not(feature = "store-msix"))]
fn update_tray_tooltip(nid: &mut NOTIFYICONDATAW, tip_text: &str) {
    nid.szTip.fill(0);
    for (i, ch) in tip_text.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = ch;
    }
    nid.uFlags = NIF_TIP;
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, nid);
    }
}

#[cfg(not(feature = "store-msix"))]
fn trigger_staged_update_install(staged_path: PathBuf) {
    let mut ctx: Option<(HWND, bool, HANDLE, Option<NOTIFYICONDATAW>)> = None;
    APP.with(|a| {
        if let Some(state) = a.borrow_mut().as_mut() {
            state.save_current_config();
            state.update_status = UpdateStatus::Installing;
            ctx = Some((
                state.hwnd,
                state.launched_at_boot,
                state.single_mutex,
                state.tray_nid,
            ));
        }
    });
    settings_ui::sync_settings_update(UpdateStatus::Installing);

    let Some((hwnd, launched_at_boot, mutex_handle, tray_nid)) = ctx else {
        return;
    };

    let res = apply_update_and_restart(hwnd, &staged_path, launched_at_boot, || {
        unsafe {
            if let Some(nid) = tray_nid.as_ref() {
                let _ = Shell_NotifyIconW(NIM_DELETE, nid);
            }
            if !mutex_handle.is_invalid() {
                let _ = CloseHandle(mutex_handle);
            }
        }
        APP.with(|a| {
            if let Some(state) = a.borrow_mut().as_mut() {
                state.single_mutex = HANDLE::default();
                state.tray_nid = None;
                state.should_quit = true;
            }
        });
    });

    match res {
        Ok(()) => unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            PostQuitMessage(0);
        },
        Err(err) => {
            let fallback = UpdateStatus::Error(err);
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    state.update_status = fallback.clone();
                }
            });
            settings_ui::sync_settings_update(fallback);
        }
    }
}

#[cfg(not(feature = "store-msix"))]
fn process_update_events() {
    let mut events = Vec::new();
    APP.with(|a| {
        if let Some(state) = a.borrow().as_ref() {
            if let Some(ub) = state.update_bridge.as_ref() {
                events = ub.poll_events();
            }
        }
    });

    for ev in events {
        let mut sync_status: Option<UpdateStatus> = None;
        let mut open_settings_mandatory = false;
        let mut install_ready: Option<PathBuf> = None;

        APP.with(|a| {
            if let Some(state) = a.borrow_mut().as_mut() {
                match ev {
                    UpdateEvent::CheckCompleted {
                        silent,
                        available,
                        error,
                    } => {
                        if let Some(m) = available {
                            if let Some(nid) = state.tray_nid.as_mut() {
                                update_tray_tooltip(
                                    nid,
                                    &format!("تحت السجادة — يتوفر تحديث جديد v{}", m.version),
                                );
                            }
                            let busy = state.cloth.is_dragging
                                || state.cloth.xpbd.is_grabbing
                                || state.moving_rug
                                || state.resizing_rug
                                || state.alt_transforming;
                            if m.is_mandatory && !busy {
                                open_settings_mandatory = true;
                            }
                            state.update_status = UpdateStatus::Available(m);
                            sync_status = Some(state.update_status.clone());
                        } else if let Some(err) = error {
                            if !silent {
                                state.update_status = UpdateStatus::Error(err);
                                sync_status = Some(state.update_status.clone());
                            } else if matches!(state.update_status, UpdateStatus::Checking) {
                                state.update_status = UpdateStatus::Idle;
                                sync_status = Some(UpdateStatus::Idle);
                            }
                        } else {
                            if let Some(nid) = state.tray_nid.as_mut() {
                                update_tray_tooltip(nid, "تحت السجادة — اضغط لفتح الإعدادات");
                            }
                            state.update_status = UpdateStatus::UpToDate;
                            sync_status = Some(UpdateStatus::UpToDate);
                        }
                    }
                    UpdateEvent::DownloadProgress {
                        version,
                        downloaded,
                        total,
                    } => {
                        state.update_status = UpdateStatus::Downloading {
                            version,
                            downloaded,
                            total,
                        };
                        sync_status = Some(state.update_status.clone());
                    }
                    UpdateEvent::DownloadFinished {
                        version,
                        staged_path,
                        is_mandatory,
                    } => {
                        state.update_status = UpdateStatus::ReadyToInstall {
                            version,
                            staged_path: staged_path.clone(),
                            is_mandatory,
                        };
                        sync_status = Some(state.update_status.clone());
                        install_ready = Some(staged_path);
                    }
                    UpdateEvent::DownloadFailed { error } => {
                        state.update_status = UpdateStatus::Error(error);
                        sync_status = Some(state.update_status.clone());
                    }
                }
            }
        });

        if let Some(st) = sync_status {
            settings_ui::sync_settings_update(st);
        }
        if open_settings_mandatory {
            settings_ui::show_settings_window();
        }
        if let Some(staged) = install_ready {
            trigger_staged_update_install(staged);
        }
    }
}

fn process_api_events() {
    let mut events = Vec::new();
    APP.with(|a| {
        if let Some(state) = a.borrow().as_ref() {
            if let Some(api) = state.api_bridge.as_ref() {
                events = api.poll_events();
            }
        }
    });

    for ev in events {
        match ev {
            ApiEvent::StatusSynced {
                authenticated,
                entitlement,
                ..
            } => {
                let mut sub_update: Option<(bool, String, u32)> = None;
                let mut check_region = false;
                APP.with(|a| {
                    if let Some(state) = a.borrow_mut().as_mut() {
                        if let Some(ent) = &entitlement {
                            let paid = ent.is_unlimited && !ent.device_mismatch;
                            state.is_paid = paid;
                            state.is_provisional = paid && ent.is_provisional;
                            state.cloth.trial_locked = !paid && state.lifts_used >= MAX_FREE_LIFTS;
                            if let Some(r) = state.renderer.as_mut() {
                                if r.is_paid != paid {
                                    r.is_paid = paid;
                                    state.needs_render = true;
                                }
                            }
                            state.sub_label = compute_sub_label(
                                state.is_paid,
                                state.is_provisional,
                                state.lifts_used,
                            );
                            sub_update = Some((
                                state.is_paid,
                                state.sub_label.clone(),
                                state.lifts_used,
                            ));
                            check_region = !paid;
                        } else if !authenticated {
                            state.is_paid = false;
                            state.is_provisional = false;
                            state.cloth.trial_locked = state.lifts_used >= MAX_FREE_LIFTS;
                            if let Some(r) = state.renderer.as_mut() {
                                if r.is_paid {
                                    r.is_paid = false;
                                    state.needs_render = true;
                                }
                            }
                            state.sub_label = compute_sub_label(false, false, state.lifts_used);
                            sub_update = Some((false, state.sub_label.clone(), state.lifts_used));
                        }
                        if check_region {
                            if let Some(api) = state.api_bridge.as_ref() {
                                api.send(ApiRequest::CheckManualRegion);
                            }
                        }
                    }
                });
                if let Some((paid, lbl, _)) = sub_update {
                    settings_ui::sync_settings_subscription(paid, lbl);
                    APP.with(|a| {
                        if let Some(state) = a.borrow().as_ref() {
                            settings_ui::sync_settings_broom(
                                state.broom_enabled,
                                state.broom_uses_used,
                                paid,
                                desktop_icons::has_icons_backup(),
                            );
                        }
                    });
                }
                billing_ui::on_entitlement_synced(authenticated, entitlement);
            }
            ApiEvent::AuthSucceeded {
                needs_confirmation,
                message,
                entitlement,
            } => {
                let mut saved_emails = Vec::new();
                let mut sub_update: Option<(bool, String)> = None;
                APP.with(|a| {
                    if let Some(state) = a.borrow_mut().as_mut() {
                        saved_emails = state.shared_auth.lock().unwrap().saved_emails.clone();
                        if let Some(ent) = &entitlement {
                            let paid = ent.is_unlimited && !ent.device_mismatch;
                            state.is_paid = paid;
                            state.is_provisional = paid && ent.is_provisional;
                            state.cloth.trial_locked = !paid && state.lifts_used >= MAX_FREE_LIFTS;
                            if let Some(r) = state.renderer.as_mut() {
                                r.is_paid = paid;
                            }
                            state.needs_render = true;
                            state.sub_label = compute_sub_label(
                                state.is_paid,
                                state.is_provisional,
                                state.lifts_used,
                            );
                            sub_update = Some((state.is_paid, state.sub_label.clone()));
                            if let Some(api) = state.api_bridge.as_ref() {
                                api.send(ApiRequest::AuthorizeLift { increment: false });
                                api.send(ApiRequest::AuthorizeBroom { increment: false });
                                if !paid {
                                    api.send(ApiRequest::CheckManualRegion);
                                }
                            }
                        }
                    }
                });
                if let Some((paid, lbl)) = sub_update {
                    settings_ui::sync_settings_subscription(paid, lbl);
                    APP.with(|a| {
                        if let Some(state) = a.borrow().as_ref() {
                            settings_ui::sync_settings_broom(
                                state.broom_enabled,
                                state.broom_uses_used,
                                paid,
                                desktop_icons::has_icons_backup(),
                            );
                        }
                    });
                }
                billing_ui::on_auth_result(
                    true,
                    needs_confirmation,
                    message,
                    entitlement,
                    saved_emails,
                );
            }
            ApiEvent::AuthFailed { error } => {
                let saved_emails = APP
                    .with(|a| {
                        a.borrow()
                            .as_ref()
                            .map(|s| s.shared_auth.lock().unwrap().saved_emails.clone())
                            .unwrap_or_default()
                    });
                billing_ui::on_auth_result(false, false, Some(error), None, saved_emails);
            }
            ApiEvent::SignedOut => {
                let mut sub_update = None;
                APP.with(|a| {
                    if let Some(state) = a.borrow_mut().as_mut() {
                        state.is_paid = false;
                        state.is_provisional = false;
                        state.cloth.trial_locked = state.lifts_used >= MAX_FREE_LIFTS;
                        if let Some(r) = state.renderer.as_mut() {
                            r.is_paid = false;
                        }
                        state.needs_render = true;
                        state.sub_label = compute_sub_label(false, false, state.lifts_used);
                        sub_update = Some((false, state.sub_label.clone()));
                    }
                });
                if let Some((paid, lbl)) = sub_update {
                    settings_ui::sync_settings_subscription(paid, lbl);
                }
                billing_ui::on_entitlement_synced(false, None);
            }
            ApiEvent::LiftAuthorized {
                allowed,
                is_unlimited,
                lifts_used,
                device_mismatch,
                ..
            } => {
                let mut sub_update = None;
                let mut show_billing_info = None;
                APP.with(|a| {
                    if let Some(state) = a.borrow_mut().as_mut() {
                        let paid = is_unlimited && !device_mismatch;
                        state.is_paid = paid;
                        if !paid {
                            state.lifts_used = state.lifts_used.max(lifts_used).min(MAX_FREE_LIFTS);
                        }
                        state.cloth.trial_locked = !paid && (!allowed || state.lifts_used >= MAX_FREE_LIFTS);
                        if state.cloth.trial_locked
                            && (state.cloth.is_dragging
                                || state.cloth.is_pinned_open
                                || state.cloth.xpbd.is_grabbing)
                        {
                            state.cloth.flatten();
                        }
                        if let Some(r) = state.renderer.as_mut() {
                            if r.is_paid != paid {
                                r.is_paid = paid;
                            }
                        }
                        state.needs_render = true;
                        state.sub_label = compute_sub_label(
                            state.is_paid,
                            state.is_provisional,
                            state.lifts_used,
                        );
                        sub_update = Some((state.is_paid, state.sub_label.clone(), state.lifts_used));
                        if !allowed && !paid {
                            show_billing_info = Some((state.lifts_used, accent_for_rug(state.active_rug)));
                        }
                    }
                });
                if let Some((paid, lbl, lu)) = sub_update {
                    settings_ui::sync_settings_subscription(paid, lbl);
                    billing_ui::set_billing_lifts(lu);
                }
                if let Some((lu, acc)) = show_billing_info {
                    billing_ui::show_billing_window(lu, acc);
                }
            }
            ApiEvent::BroomAuthorized {
                allowed,
                is_unlimited,
                broom_uses_used,
                device_mismatch,
                ..
            } => {
                let mut broom_ui = None;
                let mut open_billing = None;
                APP.with(|a| {
                    if let Some(state) = a.borrow_mut().as_mut() {
                        let paid = is_unlimited && !device_mismatch;
                        state.is_paid = paid;
                        if !paid {
                            state.broom_uses_used = state
                                .broom_uses_used
                                .max(broom_uses_used)
                                .min(MAX_FREE_BROOM_SWEEPS);
                        }
                        if let Some(r) = state.renderer.as_mut() {
                            r.is_paid = paid;
                        }
                        if !allowed && !paid {
                            state.cancel_broom_session();
                            open_billing = Some((state.lifts_used, accent_for_rug(state.active_rug)));
                        }
                        broom_ui = Some((
                            state.broom_enabled,
                            state.broom_uses_used,
                            state.is_paid,
                            desktop_icons::has_icons_backup(),
                        ));
                    }
                });
                if let Some((en, bu, paid, bak)) = broom_ui {
                    settings_ui::sync_settings_broom(en, bu, paid, bak);
                }
                if let Some((lu, acc)) = open_billing {
                    billing_ui::show_billing_window(lu, acc);
                }
            }
            ApiEvent::ManualRegionLoaded { region } => {
                billing_ui::on_region_loaded(region);
            }
            ApiEvent::CheckoutCreated { checkout_url } => {
                billing_ui::on_checkout_result(true, checkout_url);
            }
            ApiEvent::CheckoutFailed {
                unauthenticated,
                error,
            } => {
                if unauthenticated {
                    APP.with(|a| {
                        if let Some(state) = a.borrow_mut().as_mut() {
                            state.is_paid = false;
                            state.is_provisional = false;
                            state.cloth.trial_locked = state.lifts_used >= MAX_FREE_LIFTS;
                            if let Some(r) = state.renderer.as_mut() {
                                r.is_paid = false;
                            }
                            state.needs_render = true;
                        }
                    });
                    billing_ui::on_entitlement_synced(false, None);
                }
                billing_ui::on_checkout_result(false, error);
            }
            ApiEvent::ManualPaymentSubmitted {
                provisional_granted,
                message,
                entitlement,
            } => {
                let mut sub_update = None;
                if let Some(ent) = &entitlement {
                    APP.with(|a| {
                        if let Some(state) = a.borrow_mut().as_mut() {
                            let paid = ent.is_unlimited && !ent.device_mismatch;
                            state.is_paid = paid;
                            state.is_provisional = paid && ent.is_provisional;
                            state.cloth.trial_locked = !paid && state.lifts_used >= MAX_FREE_LIFTS;
                            if let Some(r) = state.renderer.as_mut() {
                                r.is_paid = paid;
                            }
                            state.needs_render = true;
                            state.sub_label = compute_sub_label(
                                state.is_paid,
                                state.is_provisional,
                                state.lifts_used,
                            );
                            sub_update = Some((state.is_paid, state.sub_label.clone()));
                        }
                    });
                }
                if let Some((paid, lbl)) = sub_update {
                    settings_ui::sync_settings_subscription(paid, lbl);
                }
                billing_ui::on_entitlement_synced(true, entitlement);
                billing_ui::on_manual_payment_result(
                    true,
                    provisional_granted,
                    false,
                    false,
                    0,
                    message,
                );
            }
            ApiEvent::ManualPaymentFailed {
                unauthenticated,
                banned,
                rate_limited,
                retry_after_minutes,
                device_mismatch,
                error,
            } => {
                if unauthenticated {
                    APP.with(|a| {
                        if let Some(state) = a.borrow_mut().as_mut() {
                            state.is_paid = false;
                            state.is_provisional = false;
                            state.cloth.trial_locked = state.lifts_used >= MAX_FREE_LIFTS;
                            if let Some(r) = state.renderer.as_mut() {
                                r.is_paid = false;
                            }
                            state.needs_render = true;
                        }
                    });
                    billing_ui::on_entitlement_synced(false, None);
                } else if device_mismatch {
                    APP.with(|a| {
                        if let Some(state) = a.borrow().as_ref() {
                            if let Some(api) = state.api_bridge.as_ref() {
                                api.send(ApiRequest::SyncEntitlement { silent: true });
                            }
                        }
                    });
                }
                billing_ui::on_manual_payment_result(
                    false,
                    false,
                    banned,
                    rate_limited,
                    retry_after_minutes,
                    error,
                );
            }
        }
    }
}

fn handle_settings_action(action: SettingsAction) {
    let mut open_billing: Option<(u32, [u8; 3])> = None;
    let mut new_accent: Option<[u8; 3]> = None;
    #[cfg(not(feature = "store-msix"))]
    let mut sync_update: Option<UpdateStatus> = None;
    #[cfg(not(feature = "store-msix"))]
    let mut install_staged: Option<PathBuf> = None;
    let mut show_rug_win: Option<(HWND, bool, i32, i32, i32, i32)> = None;
    let mut center_rug_win: Option<(HWND, i32, i32)> = None;
    let mut quit_rug_win: Option<HWND> = None;

    APP.with(|a| {
        if let Some(state) = a.borrow_mut().as_mut() {
            match action {
                SettingsAction::SelectRug(idx) => {
                    state.active_rug = idx.min(NUM_RUGS - 1);
                    if let Some(r) = state.renderer.as_mut() {
                        r.active_rug = state.active_rug;
                    }
                    state.save_current_config();
                    state.needs_render = true;
                    new_accent = Some(accent_for_rug(state.active_rug));
                }
                SettingsAction::ApplyFloorWallpaper(idx) => {
                    let floor_idx = idx.min(wallpaper::NUM_FLOORS - 1);
                    state.active_floor = Some(floor_idx);
                    state.broom.set_floor_friction_from_floor(state.active_floor);
                    state.save_current_config();
                    if let Some(r) = state.renderer.as_ref() {
                        let (sw, sh) = unsafe {
                            (
                                GetSystemMetrics(SM_CXSCREEN).max(1280) as u32,
                                GetSystemMetrics(SM_CYSCREEN).max(720) as u32,
                            )
                        };
                        let rgba = r.render_floor_wallpaper(floor_idx, sw, sh);
                        std::thread::spawn(move || {
                            let _ = wallpaper::save_and_apply_rendered_wallpaper(rgba, sw, sh);
                        });
                    }
                }
                SettingsAction::RestoreWallpaper => {
                    state.active_floor = None;
                    state.broom.set_floor_friction_from_floor(None);
                    state.save_current_config();
                    std::thread::spawn(|| {
                        let _ = wallpaper::restore_original_wallpaper();
                    });
                }
                SettingsAction::SetScale(sc) => {
                    state.set_target_scale(sc);
                    state.config_dirty = true;
                }
                SettingsAction::SetOpacity(op) => {
                    let clamped = op.clamp(0.65, 1.0);
                    state.opacity = clamped;
                    if let Some(r) = state.renderer.as_mut() {
                        r.opacity = clamped;
                    }
                    state.save_current_config();
                    state.needs_render = true;
                }
                SettingsAction::SetDust(en) => {
                    state.cloth.dust_enabled = en;
                    state.save_current_config();
                }
                SettingsAction::SetBroom(en) => {
                    state.broom_enabled = en;
                    let rug_rect = state.rug_screen_rect();
                    let bounds = state.witch_overlay.desktop_bounds();
                    if en {
                        if state.rug_visible {
                            state
                                .broom
                                .set_enabled_on_rug(true, rug_rect, bounds, state.scale);
                            state.witch_overlay.show_above_rug(state.hwnd);
                            state.witch_overlay.render(
                                &state.broom,
                                state.hwnd,
                                accent_for_rug(state.active_rug),
                                0.016,
                            );
                        }
                    } else {
                        state.cancel_broom_session();
                    }
                    state.save_current_config();
                    state.needs_render = true;
                }
                SettingsAction::StartBroomSweep => {
                    if let Some(bill) = state.try_launch_broom_sweep(true) {
                        open_billing = Some(bill);
                        return;
                    }
                    show_rug_win = Some((
                        state.hwnd,
                        true,
                        state.win_x,
                        state.win_y,
                        state.win_w,
                        state.win_h,
                    ));
                    state.needs_render = true;
                }
                SettingsAction::RestoreIcons => {
                    state.cloth.release_scripted_lift();
                    desktop_icons::end_temp_disable_snap();
                    let _ = desktop_icons::restore_icons_from_backup();
                    state.refresh_lumps();
                    if state.broom_enabled && state.rug_visible {
                        let rug_rect = state.rug_screen_rect();
                        state.broom.cancel_to_rug(rug_rect);
                        state.witch_overlay.render(
                            &state.broom,
                            state.hwnd,
                            accent_for_rug(state.active_rug),
                            0.016,
                        );
                    }
                    state.needs_render = true;
                    settings_ui::sync_settings_broom(
                        state.broom_enabled,
                        state.broom_uses_used,
                        state.is_paid,
                        desktop_icons::has_icons_backup(),
                    );
                }
                SettingsAction::SetVisible(vis) => {
                    state.rug_visible = vis;
                    let rug_rect = state.rug_screen_rect();
                    let bounds = state.witch_overlay.desktop_bounds();
                    if !vis {
                        state.cancel_broom_session();
                    } else if state.broom_enabled {
                        state
                            .broom
                            .set_enabled_on_rug(true, rug_rect, bounds, state.scale);
                        state.witch_overlay.show_above_rug(state.hwnd);
                        state.witch_overlay.render(
                            &state.broom,
                            state.hwnd,
                            accent_for_rug(state.active_rug),
                            0.016,
                        );
                    }
                    state.save_current_config();
                    show_rug_win = Some((
                        state.hwnd,
                        vis,
                        state.win_x,
                        state.win_y,
                        state.win_w,
                        state.win_h,
                    ));
                    if vis {
                        state.needs_render = true;
                    }
                }
                SettingsAction::SetAutostart(en) => {
                    let _ = config::set_autostart_enabled(en);
                }
                SettingsAction::SetAnimationMode(mode) => {
                    state.animation_mode = mode;
                    state.cloth.set_animation_mode(mode);
                    state.refresh_lumps();
                    state.save_current_config();
                    state.needs_render = true;
                }
                #[cfg(not(feature = "store-msix"))]
                SettingsAction::CheckUpdates => {
                    state.update_status = UpdateStatus::Checking;
                    sync_update = Some(UpdateStatus::Checking);
                    if let Some(ub) = state.update_bridge.as_ref() {
                        ub.send(UpdateRequest::CheckNow { silent: false });
                    }
                }
                #[cfg(not(feature = "store-msix"))]
                SettingsAction::StartUpdateDownload => {
                    if let UpdateStatus::Available(manifest) = state.update_status.clone() {
                        let st = UpdateStatus::Downloading {
                            version: manifest.version.clone(),
                            downloaded: 0,
                            total: manifest.file_size,
                        };
                        state.update_status = st.clone();
                        sync_update = Some(st);
                        if let Some(ub) = state.update_bridge.as_ref() {
                            ub.send(UpdateRequest::StartDownload(manifest));
                        }
                    }
                }
                #[cfg(not(feature = "store-msix"))]
                SettingsAction::CancelUpdateDownload => {
                    if let Some(ub) = state.update_bridge.as_ref() {
                        ub.send(UpdateRequest::CancelDownload);
                    }
                    state.update_status = UpdateStatus::Idle;
                    sync_update = Some(UpdateStatus::Idle);
                }
                #[cfg(not(feature = "store-msix"))]
                SettingsAction::InstallReadyUpdate => {
                    if let UpdateStatus::ReadyToInstall { staged_path, .. } = &state.update_status {
                        install_staged = Some(staged_path.clone());
                    }
                }
                SettingsAction::ShowRugAndClose => {
                    state.rug_visible = true;
                    state.save_current_config();
                    show_rug_win = Some((
                        state.hwnd,
                        true,
                        state.win_x,
                        state.win_y,
                        state.win_w,
                        state.win_h,
                    ));
                    if state.broom_enabled {
                        let rug_rect = state.rug_screen_rect();
                        let bounds = state.witch_overlay.desktop_bounds();
                        state
                            .broom
                            .set_enabled_on_rug(true, rug_rect, bounds, state.scale);
                        state.witch_overlay.show_above_rug(state.hwnd);
                    }
                    state.cloth.flatten();
                    state.cloth.trigger_settle_wave(0.65);
                    state.needs_render = true;
                }
                SettingsAction::CenterRug => {
                    center_rug_win = Some(state.center_rug());
                }
                SettingsAction::Flatten => {
                    state.cancel_broom_session();
                    state.cloth.flatten();
                    state.needs_render = true;
                }
                SettingsAction::RotateRug => {
                    state.cancel_broom_session();
                    state.rotation = (state.rotation + 1) % 4;
                    if let Some(r) = state.renderer.as_mut() {
                        r.rotation = state.rotation;
                    }
                    state.resize_window_canvas(state.scale);
                    state.cloth.trigger_settle_wave(0.55);
                    state.save_current_config();
                    state.needs_render = true;
                }
                SettingsAction::OpenBilling => {
                    open_billing = Some((state.lifts_used, accent_for_rug(state.active_rug)));
                    if let Some(api) = state.api_bridge.as_ref() {
                        let has_tok = !state.shared_auth.lock().unwrap().access_token.is_empty();
                        if has_tok {
                            api.send(ApiRequest::SyncEntitlement { silent: true });
                            api.send(ApiRequest::CheckManualRegion);
                        }
                    }
                }
                SettingsAction::QuitApp => {
                    state.cancel_broom_session();
                    state.save_current_config();
                    state.should_quit = true;
                    quit_rug_win = Some(state.hwnd);
                }
            }
        }
    });

    if let Some((hwnd, vis, wx, wy, ww, wh)) = show_rug_win {
        unsafe {
            let _ = ShowWindow(hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
            if vis {
                let _ = SetWindowPos(hwnd, HWND_BOTTOM, wx, wy, ww, wh, SWP_NOACTIVATE);
            }
        }
        if vis {
            APP.with(|a| {
                if let Ok(mut g) = a.try_borrow_mut() {
                    if let Some(state) = g.as_mut() {
                        if state.broom_enabled {
                            state.witch_overlay.show_above_rug(hwnd);
                            state.witch_overlay.render(
                                &state.broom,
                                hwnd,
                                accent_for_rug(state.active_rug),
                                0.016,
                            );
                        }
                    }
                }
            });
        }
    }
    if let Some((hwnd, wx, wy)) = center_rug_win {
        unsafe {
            let _ = SetWindowPos(hwnd, HWND_BOTTOM, wx, wy, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
        APP.with(|a| {
            if let Ok(mut g) = a.try_borrow_mut() {
                if let Some(state) = g.as_mut() {
                    if state.broom_enabled {
                        let rug_rect = state.rug_screen_rect();
                        state.broom.sync_home_with_rug(rug_rect, state.scale);
                        state.witch_overlay.keep_z_above_rug(hwnd);
                        state.witch_overlay.render(
                            &state.broom,
                            hwnd,
                            accent_for_rug(state.active_rug),
                            0.016,
                        );
                    }
                }
            }
        });
    }
    if let Some(hwnd) = quit_rug_win {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            PostQuitMessage(0);
        }
    }

    #[cfg(not(feature = "store-msix"))]
    if let Some(st) = sync_update {
        settings_ui::sync_settings_update(st);
    }
    #[cfg(not(feature = "store-msix"))]
    if let Some(staged) = install_staged {
        trigger_staged_update_install(staged);
    }
    if let Some(acc) = new_accent {
        billing_ui::set_billing_accent(acc);
    }
    if let Some((lu, acc)) = open_billing {
        billing_ui::show_billing_window(lu, acc);
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let dir = std::path::PathBuf::from(appdata).join("UnderTheRug");
            let _ = std::fs::create_dir_all(&dir);
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let bt = std::backtrace::Backtrace::force_capture();
            let msg = format!("[{secs}] {info}\n{bt}\n---\n");
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("crash.log"))
            {
                let _ = f.write_all(msg.as_bytes());
            }
        }
    }));

    #[cfg(not(feature = "store-msix"))]
    if handle_startup_update_args() {
        return;
    }

    unsafe {
        let mutex_name = wide("Local\\UnderTheRugDesktopSingletonMutex");
        let is_post_update = std::env::args().any(|a| a == "--finish-update");
        let retries = if is_post_update { 20 } else { 1 };
        let mut single_instance_mutex = HANDLE::default();
        for attempt in 0..retries {
            let h = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()))
                .unwrap_or_default();
            if GetLastError() != ERROR_ALREADY_EXISTS {
                single_instance_mutex = h;
                break;
            }
            if !h.is_invalid() {
                let _ = CloseHandle(h);
            }
            if attempt + 1 < retries {
                std::thread::sleep(std::time::Duration::from_millis(100));
            } else {
                let class_name = wide("UnderTheRugDesktopClass");
                if let Ok(existing_hwnd) = FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR::null()) {
                    if !existing_hwnd.0.is_null() {
                        let _ = PostMessageW(existing_hwnd, WM_APP_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
                    }
                }
                return;
            }
        }

        let cfg = config::load_config();
        let autostart = config::is_autostart_enabled();
        let launched_at_boot = std::env::args().any(|a| a == "--startup");

        let hinstance = GetModuleHandleW(None).unwrap();
        let class_name = wide("UnderTheRugDesktopClass");

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: windows::Win32::UI::WindowsAndMessaging::CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(600);

        // Landscape ("بالعرض") base rug dimensions: width > height (4:3), or swapped when rotated 90°/270°
        let max_base_w = (screen_h as f32 * 0.62) / 0.75;
        let base_rug_w = (screen_w as f32 * 0.36).min(max_base_w).clamp(420.0, 680.0);
        let long_side = (base_rug_w * cfg.scale).clamp(240.0, 1080.0);
        let short_side = long_side * 0.75;
        let (rug_w, rug_h) = if cfg.rotation % 2 == 1 {
            (short_side, long_side)
        } else {
            (long_side, short_side)
        };
        let pad = (long_side * 0.40).clamp(160.0, 320.0);
        let win_w = (rug_w + pad * 2.0).round() as i32;
        let win_h = (rug_h + pad * 2.0).round() as i32;
        let win_x = (screen_w - win_w) / 2;
        let win_y = ((screen_h - win_h) as f32 * 0.45) as i32;

        let title = wide("Under the Rug");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            win_w,
            win_h,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        )
        .expect("Failed to create desktop overlay window");

        // Own by Progman so Win+D / Show Desktop NEVER minimizes or hides the rug!
        let progman_cls = wide("Progman");
        let progman_hwnd = FindWindowW(PCWSTR(progman_cls.as_ptr()), PCWSTR::null())
            .ok()
            .filter(|h| !h.0.is_null());
        if let Some(progman) = progman_hwnd {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, progman.0 as isize);
        }

        // Crash recovery: if a previous run exited mid-sweep with Snap-to-Grid disabled, restore it cleanly
        // (while leaving Auto-Arrange off if icons remain hidden under the rug).
        desktop_icons::end_temp_disable_snap();

        // On normal launch, wait until the user clicks "عرض السجادة" after configuring Settings.
        // On boot (--startup), show the rug directly with saved settings.
        let initial_visible = launched_at_boot && cfg.rug_visible;
        if initial_visible {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(hwnd, HWND_BOTTOM, win_x, win_y, win_w, win_h, SWP_NOACTIVATE);
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }

        let mut cloth = ClothSim::new(pad, pad, rug_w, rug_h);
        cloth.dust_enabled = cfg.dust_enabled;
        cloth.set_animation_mode(cfg.animation_mode);
        let icons: Vec<(f32, f32)> = desktop_icons::read_desktop_icon_positions()
            .into_iter()
            .map(|(x, y)| (x - win_x as f32, y - win_y as f32))
            .collect();
        cloth.set_lumps_from_desktop_icons(&icons);

        let sb_cfg = SupabaseConfig::load();
        let device_id = device_security::get_hardware_device_id();
        let persisted = device_security::load_persisted_state(&device_id);
        let initial_paid = is_cached_paid_still_valid(&persisted);
        let initial_provisional = initial_paid && persisted.is_provisional_cached;
        let initial_lifts = persisted.lifts_used.min(MAX_FREE_LIFTS);
        let initial_broom_uses = persisted.broom_uses_used.min(MAX_FREE_BROOM_SWEEPS);
        let initial_saved_emails = persisted.saved_emails.clone();
        let has_saved_session = !persisted.access_token.is_empty();
        let shared_auth = Arc::new(Mutex::new(persisted));
        let witch_overlay = WitchOverlay::new(hwnd);
        let mut initial_broom = BroomController::new();
        initial_broom.set_floor_friction_from_floor(cfg.active_floor);
        initial_broom.set_saved_home(cfg.witch_pos, cfg.witch_facing_right);

        cloth.trial_locked = !initial_paid && initial_lifts >= MAX_FREE_LIFTS;

        let mut renderer = RugRenderer::new(hwnd, win_w as u32, win_h as u32, &cloth);
        renderer.active_rug = cfg.active_rug;
        renderer.opacity = cfg.opacity;
        renderer.rotation = cfg.rotation % 4;
        renderer.is_paid = initial_paid;

        let api_bridge = ApiBridge::spawn(
            hwnd,
            sb_cfg.clone(),
            device_id.clone(),
            Arc::clone(&shared_auth),
        );
        #[cfg(not(feature = "store-msix"))]
        let update_bridge = UpdateBridge::spawn(hwnd, sb_cfg, device_id.clone());
        if has_saved_session {
            api_bridge.send(ApiRequest::SyncEntitlement { silent: true });
            api_bridge.send(ApiRequest::CheckManualRegion);
        }

        let initial_sub_label = compute_sub_label(initial_paid, initial_provisional, initial_lifts);

        APP.with(|a| {
            *a.borrow_mut() = Some(AppState {
                hwnd,
                cloth,
                renderer: Some(renderer),
                base_rug_w,
                scale: cfg.scale,
                target_scale: cfg.scale,
                scale_vel: 0.0,
                alloc_scale: cfg.scale,
                pending_center_drag: None,
                pending_pinned_click: None,
                tracking_mouse_leave: false,
                moving_rug: false,
                last_screen_x: 0,
                last_screen_y: 0,
                pending_right_hold: None,
                resizing_rug: false,
                resize_origin: (0, 0, 0.0, cfg.scale),
                alt_transforming: false,
                alt_origin: (0.0, cfg.scale, 0.0, 0.0),
                win_x,
                win_y,
                win_w,
                win_h,
                active_rug: cfg.active_rug,
                active_floor: cfg.active_floor,
                opacity: cfg.opacity,
                rotation: cfg.rotation % 4,
                animation_mode: cfg.animation_mode,
                rug_visible: initial_visible,
                config_dirty: false,
                needs_render: true,
                should_quit: false,
                device_id,
                shared_auth,
                api_bridge: Some(api_bridge),
                #[cfg(not(feature = "store-msix"))]
                update_bridge: Some(update_bridge),
                #[cfg(not(feature = "store-msix"))]
                update_status: UpdateStatus::Idle,
                launched_at_boot,
                single_mutex: single_instance_mutex,
                tray_nid: None,
                is_paid: initial_paid,
                is_provisional: initial_provisional,
                lifts_used: initial_lifts,
                broom_enabled: cfg.broom_enabled,
                sfx_enabled: cfg.sfx_enabled,
                broom_uses_used: initial_broom_uses,
                broom: initial_broom,
                broom_sfx: BroomSfx::new(),
                witch_overlay,
                sub_label: initial_sub_label.clone(),
            });
        });

        settings_ui::init_settings_window(
            SettingsSnapshot {
                active_rug: cfg.active_rug,
                active_floor: cfg.active_floor,
                has_wallpaper_backup: wallpaper::has_wallpaper_backup(),
                scale: cfg.scale,
                opacity: cfg.opacity,
                dust_enabled: cfg.dust_enabled,
                broom_enabled: cfg.broom_enabled,
                broom_uses_used: initial_broom_uses,
                has_icons_backup: desktop_icons::has_icons_backup(),
                rug_visible: initial_visible,
                autostart,
                rotation: cfg.rotation % 4,
                animation_mode: cfg.animation_mode,
                is_paid: initial_paid,
                sub_label: initial_sub_label,
                #[cfg(not(feature = "store-msix"))]
                update_status: UpdateStatus::Idle,
            },
            handle_settings_action,
        );

        billing_ui::init_billing_window(
            APP_LOGO_BYTES,
            initial_saved_emails,
            initial_lifts,
            accent_for_rug(cfg.active_rug),
            handle_billing_action,
        );

        let tray = add_tray_icon(hwnd, hinstance);
        APP.with(|a| {
            if let Some(state) = a.borrow_mut().as_mut() {
                state.tray_nid = Some(tray);
            }
        });

        // If broom is enabled and rug starts visible (e.g. --startup), show her right on her rug!
        if cfg.broom_enabled && initial_visible {
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    let rug_rect = state.rug_screen_rect();
                    let bounds = state.witch_overlay.desktop_bounds();
                    state
                        .broom
                        .set_enabled_on_rug(true, rug_rect, bounds, state.scale);
                    state.witch_overlay.show_above_rug(state.hwnd);
                    state.witch_overlay.render(
                        &state.broom,
                        state.hwnd,
                        accent_for_rug(state.active_rug),
                        0.016,
                    );
                }
            });
        }

        // Open Settings immediately on launch so user can choose right away!
        if !launched_at_boot {
            settings_ui::show_settings_window();
        }

        let mut msg = MSG::default();
        #[cfg(not(feature = "store-msix"))]
        let startup_time = Instant::now();
        #[cfg(not(feature = "store-msix"))]
        let mut initial_update_checked = false;
        #[cfg(not(feature = "store-msix"))]
        let mut last_update_check = Instant::now();
        let mut last_frame = Instant::now();
        let mut last_icon_refresh = Instant::now();
        let mut last_selection_poll = Instant::now();
        let mut last_entitlement_refresh = Instant::now();

        'main_loop: loop {
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'main_loop;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let now = Instant::now();
            let dt = (now - last_frame).as_secs_f32();
            last_frame = now;

            let refresh_icons = now.duration_since(last_icon_refresh).as_secs() >= 3;
            if refresh_icons {
                last_icon_refresh = now;
            }
            let poll_selection_tick = now.duration_since(last_selection_poll).as_millis() >= 280;
            if poll_selection_tick {
                last_selection_poll = now;
            }
            let sync_entitlement_tick = now.duration_since(last_entitlement_refresh).as_secs() >= 180;
            if sync_entitlement_tick {
                last_entitlement_refresh = now;
            }
            #[cfg(not(feature = "store-msix"))]
            let due_initial_update =
                !initial_update_checked && startup_time.elapsed().as_secs() >= 20;
            #[cfg(not(feature = "store-msix"))]
            let due_periodic_update = now.duration_since(last_update_check).as_secs() >= 43_200;
            #[cfg(not(feature = "store-msix"))]
            let check_update_tick = due_initial_update || due_periodic_update;
            #[cfg(not(feature = "store-msix"))]
            if check_update_tick {
                initial_update_checked = true;
                last_update_check = now;
            }

            let mut quit = false;
            let mut is_idle = false;
            let mut synced_scale = None;
            let mut open_billing_popup: Option<(u32, [u8; 3])> = None;
            let mut updated_sub_ui: Option<(bool, String, u32)> = None;
            let mut updated_broom_ui: Option<(bool, u32, bool, bool)> = None;
            let mut pending_icon_moves: Vec<(String, i32, i32)> = Vec::new();
            APP.with(|a| {
                if let Some(state) = a.borrow_mut().as_mut() {
                    if state.should_quit {
                        quit = true;
                        return;
                    }

                    // Route direct clicks & drag-to-reposition on the witch beside her rug
                    let witch_inputs = state.witch_overlay.poll_inputs();
                    for ev in witch_inputs {
                        match ev {
                            WitchInput::Hover(hovered) => {
                                state.broom.set_hovered(hovered);
                                state.needs_render = true;
                            }
                            WitchInput::DragMove { sx, sy } => {
                                let rug_rect = state.rug_screen_rect();
                                state.broom.drag_to(sx, sy, rug_rect);
                                state.witch_overlay.render(
                                    &state.broom,
                                    state.hwnd,
                                    accent_for_rug(state.active_rug),
                                    dt,
                                );
                            }
                            WitchInput::DragEnd => {
                                state.broom.end_drag();
                                state.save_current_config();
                            }
                            WitchInput::ClickWitch if state.broom.phase==BroomPhase::StandOnRug
                                && (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000)!=0 => {
                                state.broom.turn_for_inspection();
                            }
                            WitchInput::ClickWitch | WitchInput::ClickActionPill | WitchInput::KeyEnter => {
                                state.broom.trigger_poke();
                                match state.broom.phase {
                                    BroomPhase::StandOnRug | BroomPhase::WaitingSelection => {
                                        if let Some(bill) = state.try_launch_broom_sweep(true) {
                                            open_billing_popup = Some(bill);
                                        }
                                    }
                                    p if matches!(
                                        p,
                                        BroomPhase::WalkToIcon
                                            | BroomPhase::SweepIconToRug
                                            | BroomPhase::ApproachRugEdge
                                            | BroomPhase::LiftRugWithFoot
                                            | BroomPhase::SweepUnderRug
                                            | BroomPhase::LowerFootAndDrop
                                    ) => {
                                        // Clicking her mid-sweep cancels gracefully and walks her back beside the rug
                                        state.cancel_broom_session();
                                    }
                                    _ => {}
                                }
                            }
                            WitchInput::ClickCancelPill | WitchInput::RightClick | WitchInput::KeyEscape => {
                                state.cancel_broom_session();
                            }
                        }
                    }

                    // While armed waiting for native Windows Explorer icon selection, poll count live
                    if poll_selection_tick && state.broom.phase == BroomPhase::WaitingSelection {
                        state.broom.waiting_selected_count =
                            desktop_icons::read_selected_desktop_icons().len();
                    }

                    #[cfg(not(feature = "store-msix"))]
                    if check_update_tick
                        && !state.cloth.is_dragging
                        && !state.cloth.xpbd.is_grabbing
                        && !state.moving_rug
                        && !state.resizing_rug
                    {
                        if matches!(state.update_status, UpdateStatus::Idle | UpdateStatus::UpToDate) {
                            if let Some(ub) = state.update_bridge.as_ref() {
                                ub.send(UpdateRequest::CheckNow { silent: true });
                            }
                        }
                    }

                    if sync_entitlement_tick {
                        let has_tok = !state.shared_auth.lock().unwrap().access_token.is_empty();
                        if has_tok {
                            if let Some(api) = state.api_bridge.as_ref() {
                                api.send(ApiRequest::SyncEntitlement { silent: true });
                            }
                        }
                    }

                    // Activate right-hold resize mode if held >= RIGHT_HOLD_RESIZE_MS
                    if let Some((since, sx, sy, sdist, sscale)) = state.pending_right_hold {
                        if since.elapsed().as_millis() >= RIGHT_HOLD_RESIZE_MS {
                            state.pending_right_hold = None;
                            state.resizing_rug = true;
                            state.resize_origin = (sx, sy, sdist, sscale);
                        }
                    }

                    let scale_animating = state.step_scale_animation(dt);
                    if scale_animating {
                        synced_scale = Some(state.scale.clamp(0.55, 1.55));
                    }

                    if refresh_icons
                        && !state.cloth.is_dragging
                        && !state.cloth.xpbd.is_grabbing
                        && !state.moving_rug
                        && !state.resizing_rug
                        && !scale_animating
                    {
                        if state.refresh_lumps() {
                            state.needs_render = true;
                        }
                    }

                    let witch_visible = state.broom.is_visible();
                    if witch_visible {
                        let rug_rect = state.rug_screen_rect();
                        state.broom.sync_home_with_rug(rug_rect, state.scale);
                        let foot_world = state
                            .cloth
                            .scripted_lift_screen_pos()
                            .map(|(lx, ly)| (state.win_x as f32 + lx, state.win_y as f32 + ly));
                        let (out, moves) = state.broom.step(
                            dt,
                            rug_rect,
                            foot_world,
                            state.cloth.dust_enabled,
                        );
                        if !moves.is_empty() {
                            pending_icon_moves = moves;
                        }
                        for rd in state.broom.take_rug_dust_requests() {
                            state.cloth.spawn_sweep_dust(
                                rd.screen_x - state.win_x as f32,
                                rd.screen_y - state.win_y as f32,
                                rd.dir_x,
                                rd.dir_y,
                                rd.intensity,
                            );
                        }
                        if state.sfx_enabled {
                            for sfx in state.broom.take_sfx_events() {
                                match sfx {
                                    BroomSfxEvent::Swish => state.broom_sfx.play_swish(state.broom.floor_friction),
                                    BroomSfxEvent::Step => state.broom_sfx.play_step(),
                                    BroomSfxEvent::Tap => state.broom_sfx.play_tap(),
                                    BroomSfxEvent::FootLift => state.broom_sfx.play_foot_lift(),
                                    BroomSfxEvent::RugThump => state.broom_sfx.play_rug_thump(),
                                }
                            }
                        } else {
                            let _ = state.broom.take_sfx_events();
                        }
                        match out {
                            BroomStepOutput::StartLift(spot) => {
                                state.cloth.start_scripted_lift(
                                    spot.edge_x - state.win_x as f32,
                                    spot.edge_y - state.win_y as f32,
                                    spot.inward_dx,
                                    spot.inward_dy,
                                );
                                state.needs_render = true;
                            }
                            BroomStepOutput::UpdateLift {
                                lift_z,
                                inward_pull_px,
                            } => {
                                state.cloth.update_scripted_lift(lift_z, inward_pull_px);
                                state.needs_render = true;
                            }
                            BroomStepOutput::ReleaseLift {
                                settle_wave,
                                refresh_lumps,
                            } => {
                                state.cloth.release_scripted_lift();
                                state.cloth.trigger_settle_wave(settle_wave);
                                if refresh_lumps {
                                    if !pending_icon_moves.is_empty() {
                                        let flush = std::mem::take(&mut pending_icon_moves);
                                        let _ = desktop_icons::move_desktop_icons_by_name(&flush);
                                    }
                                    // Check Explorer's positions after restoring grid alignment.
                                    desktop_icons::end_temp_disable_snap();
                                    let actual = desktop_icons::read_desktop_icons();
                                    let rug = state.rug_screen_rect();
                                    state.broom.sweep_verified &= state.broom.icons.iter().all(|ic| {
                                        actual.iter().any(|a| a.parsing_name == ic.parsing_name
                                            && a.x > rug.left && a.x < rug.right()
                                            && a.y > rug.top && a.y < rug.bottom())
                                    });
                                    state.refresh_lumps();
                                }
                                state.needs_render = true;
                            }
                            BroomStepOutput::SweepCompleted { swept_count } => {
                                desktop_icons::end_temp_disable_snap();
                                state.refresh_lumps();
                                if swept_count > 0 && !state.is_paid {
                                    state.broom_uses_used =
                                        (state.broom_uses_used + 1).min(MAX_FREE_BROOM_SWEEPS);
                                    {
                                        let mut guard = state.shared_auth.lock().unwrap();
                                        guard.broom_uses_used = guard
                                            .broom_uses_used
                                            .max(state.broom_uses_used)
                                            .min(MAX_FREE_BROOM_SWEEPS);
                                        save_persisted_state(&state.device_id, &guard);
                                    }
                                    let has_tok =
                                        !state.shared_auth.lock().unwrap().access_token.is_empty();
                                    if has_tok {
                                        if let Some(api) = state.api_bridge.as_ref() {
                                            api.send(ApiRequest::AuthorizeBroom { increment: true });
                                        }
                                    }
                                }
                                updated_broom_ui = Some((
                                    state.broom_enabled,
                                    state.broom_uses_used,
                                    state.is_paid,
                                    desktop_icons::has_icons_backup(),
                                ));
                                state.needs_render = true;
                            }
                            BroomStepOutput::None => {}
                        }
                        if state.broom.is_visible() {
                            state.witch_overlay.render(
                                &state.broom,
                                state.hwnd,
                                accent_for_rug(state.active_rug),
                                dt,
                            );
                        }
                    }

                    let animating =
                        !state.cloth.is_idle() || scale_animating || state.broom.is_animating();
                    if animating {
                        state.cloth.step(dt);
                        state.recenter_xpbd_window_if_needed();
                        state.needs_render = true;
                    }

                    // Trial lift counting & paywall trigger after 3 lifts
                    if state.cloth.lift_just_counted {
                        state.cloth.lift_just_counted = false;
                        if !state.is_paid {
                            state.lifts_used = (state.lifts_used + 1).min(MAX_FREE_LIFTS);
                            {
                                let mut guard = state.shared_auth.lock().unwrap();
                                guard.lifts_used = guard.lifts_used.max(state.lifts_used).min(MAX_FREE_LIFTS);
                                save_persisted_state(&state.device_id, &guard);
                            }
                            let has_tok = !state.shared_auth.lock().unwrap().access_token.is_empty();
                            if has_tok {
                                if let Some(api) = state.api_bridge.as_ref() {
                                    api.send(ApiRequest::AuthorizeLift { increment: true });
                                }
                            }
                            state.sub_label = compute_sub_label(
                                state.is_paid,
                                state.is_provisional,
                                state.lifts_used,
                            );
                            updated_sub_ui = Some((
                                state.is_paid,
                                state.sub_label.clone(),
                                state.lifts_used,
                            ));
                        }
                    }

                    if state.cloth.lift_just_completed {
                        state.cloth.lift_just_completed = false;
                        if !state.is_paid && state.lifts_used >= MAX_FREE_LIFTS {
                            state.cloth.trial_locked = true;
                            state.cloth.flatten();
                            state.needs_render = true;
                            open_billing_popup = Some((state.lifts_used, accent_for_rug(state.active_rug)));
                        }
                    }

                    if state.cloth.blocked_lift_attempt {
                        state.cloth.blocked_lift_attempt = false;
                        open_billing_popup = Some((state.lifts_used, accent_for_rug(state.active_rug)));
                    }

                    if state.needs_render {
                        if let Some(renderer) = state.renderer.as_mut() {
                            renderer.render(&state.cloth, state.win_x, state.win_y);
                        }
                        state.needs_render = false;
                    }
                    is_idle = !animating
                        && !state.broom.is_sweeping()
                        && !state.moving_rug
                        && !state.resizing_rug
                        && !state.alt_transforming
                        && state.pending_center_drag.is_none()
                        && state.pending_pinned_click.is_none()
                        && state.pending_right_hold.is_none();
                }
            });

            if !pending_icon_moves.is_empty() {
                let _ = desktop_icons::move_desktop_icons_by_name(&pending_icon_moves);
            }
            if let Some((en, bu, paid, bak)) = updated_broom_ui {
                settings_ui::sync_settings_broom(en, bu, paid, bak);
            }

            if let Some(sc) = synced_scale {
                settings_ui::sync_settings_scale(sc);
            }
            if let Some((paid, lbl, lu)) = updated_sub_ui {
                settings_ui::sync_settings_subscription(paid, lbl);
                billing_ui::set_billing_lifts(lu);
            }
            if let Some((lu, acc)) = open_billing_popup {
                billing_ui::show_billing_window(lu, acc);
            }

            if quit {
                break 'main_loop;
            }
            let target_frame = if is_idle {
                std::time::Duration::from_millis(16)
            } else {
                std::time::Duration::from_millis(8)
            };
            let elapsed = now.elapsed();
            if elapsed < target_frame {
                std::thread::sleep(target_frame - elapsed);
            }
        }

        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray);
        billing_ui::cleanup_billing_resources();
        settings_ui::cleanup_settings_resources();
        // Drop GPU/wgpu and GDI resources explicitly inside main() before Windows
        // TLS shutdown (`LdrShutdownProcess`) runs under the loader lock.
        APP.with(|a| {
            drop(a.borrow_mut().take());
        });
        let _ = DestroyWindow(hwnd);
    }
}
