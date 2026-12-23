use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DT_CENTER, DT_RIGHT, DT_RTLREADING, DT_SINGLELINE,
    DT_VCENTER, DeleteDC, DeleteObject, EndPaint, HBITMAP, HDC, InvalidateRect, PAINTSTRUCT,
    SRCCOPY, SelectObject,
};
#[cfg(not(feature = "store-msix"))]
use windows::Win32::Graphics::Gdi::{DT_END_ELLIPSIS, DT_WORDBREAK};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, HMENU, HTCAPTION, IDC_ARROW,
    IDC_HAND, IsIconic, KillTimer, LoadCursorW, LoadIconW, RegisterClassExW, SM_CXSCREEN,
    SM_CYSCREEN, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SendMessageW,
    SetCursor, SetForegroundWindow, SetTimer, ShowWindow, WM_CLOSE, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW,
    WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

use crate::config::AnimationMode;
use crate::renderer::{NUM_RUGS, RUG_TEXTURES, accent_for_rug};
use crate::ui_draw::{
    GEMINI_BLUE, GEMINI_BLUE_BORDER, GEMINI_BLUE_HOV, GEMINI_BLUE_SOFT, GEMINI_BORDER, GEMINI_INK,
    GEMINI_INK_BODY, GEMINI_INK_MUTED, GEMINI_SURFACE, GEMINI_SURFACE_HOV, GEMINI_WHITE,
    RgbaImage, blit_rounded_image_wh, c_ref, decode_image_bgra, draw_aa_circle_wh,
    draw_aa_progress_ring_wh, draw_aa_round_rect_wh, draw_aa_slider_rtl_wh, draw_aa_toggle_wh,
    draw_bento_card, draw_label, draw_window_border, fill_light_bento_background, pt_in_rect, wide,
};
#[cfg(not(feature = "store-msix"))]
use crate::updater::{APP_VERSION, UpdateStatus};
use crate::wallpaper::{FLOOR_TEXTURES, NUM_FLOORS};

const RUG_NAMES: [&str; NUM_RUGS] = ["رخامي عصري", "بيج مودرن", "هندسي مودرن", "فارسي كلاسيك"];
const RUG_TAGS: [&str; NUM_RUGS] = [
    "كلاسيك فخم • تفاصيل حادة",
    "دافئ هادئ • أقواس ناعمة",
    "معماري جريء • خطوط دقيقة",
    "نسيج يدوي • شراشيب قطن",
];

const FLOOR_NAMES: [&str; NUM_FLOORS] = [
    "أوك فاتح",
    "باركيه عسلي",
    "باركيه كراميل",
    "باركيه مشرق",
    "باركيه كلاسيك",
    "سيراميك بيج",
    "بلاط رخام",
    "تيرازو مودرن",
    "سيراميك شطرنج",
    "سيراميك مزجج",
];

const FLOOR_TAB_LABELS: [&str; 2] = ["باركيه (5)", "سيراميك (5)"];
const NAV_TAB_LABELS: [&str; 3] = ["السجاد", "الأرضيات", "المكنسة والإعدادات"];

pub const APP_LOGO_BYTES: &[u8] = include_bytes!("../assets/app_logo.png");
const WIN_W: i32 = 740;
const WIN_H: i32 = 688;
const TIMER_HOLD_RESIZE: usize = 1;

#[inline]
fn rr(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

pub struct SettingsSnapshot {
    pub active_rug: usize,
    pub active_floor: Option<usize>,
    pub has_wallpaper_backup: bool,
    pub scale: f32,        // 0.55 .. 1.55
    pub opacity: f32,      // 0.65 .. 1.00
    pub dust_enabled: bool,
    pub broom_enabled: bool,
    pub broom_uses_used: u32,
    pub has_icons_backup: bool,
    pub rug_visible: bool,
    pub autostart: bool,
    pub rotation: u8,      // 0..=3 (0°, 90°, 180°, 270°)
    pub animation_mode: AnimationMode,
    pub is_paid: bool,
    pub sub_label: String,
    #[cfg(not(feature = "store-msix"))]
    pub update_status: UpdateStatus,
}

#[derive(Clone, Copy)]
pub enum SettingsAction {
    SelectRug(usize),
    ApplyFloorWallpaper(usize),
    RestoreWallpaper,
    SetScale(f32),
    SetOpacity(f32),
    SetDust(bool),
    SetBroom(bool),
    StartBroomSweep,
    RestoreIcons,
    SetVisible(bool),
    SetAutostart(bool),
    SetAnimationMode(AnimationMode),
    #[cfg(not(feature = "store-msix"))]
    CheckUpdates,
    #[cfg(not(feature = "store-msix"))]
    StartUpdateDownload,
    #[cfg(not(feature = "store-msix"))]
    CancelUpdateDownload,
    #[cfg(not(feature = "store-msix"))]
    InstallReadyUpdate,
    ShowRugAndClose,
    CenterRug,
    Flatten,
    RotateRug,
    OpenBilling,
    QuitApp,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    Close,
    Minimize,
    NavTab(usize),
    BillingPill,
    Card(usize),
    FloorTab(usize),
    RestoreWallpaperBtn,
    FloorCard(usize),
    Minus,
    Plus,
    DustRow,
    VisibleRow,
    AutostartRow,
    RotateRow,
    AnimModeRealistic,
    AnimModeClassic,
    BroomRow,
    StartBroomBtn,
    RestoreIconsBtn,
    QuickBroomBtn,
    #[cfg(not(feature = "store-msix"))]
    UpdateActionBtn,
    #[cfg(not(feature = "store-msix"))]
    UpdateNotesBtn,
    #[cfg(not(feature = "store-msix"))]
    NotesModalActionBtn,
    #[cfg(not(feature = "store-msix"))]
    NotesModalCloseBtn,
    ShowRugBtn,
    CenterBtn,
    FlattenBtn,
    QuitBtn,
    PrivacyLink,
}

struct SettingsState {
    hwnd: HWND,
    snapshot: SettingsSnapshot,
    active_nav_tab: usize,   // 0 = السجاد, 1 = الأرضيات, 2 = المكنسة والإعدادات
    active_floor_tab: usize, // 0 = باركيه (0..5), 1 = سيراميك (5..10)
    thumbs: Vec<RgbaImage>,
    floor_thumbs: Vec<RgbaImage>,
    logo: RgbaImage,
    mem_dc: HDC,
    dib_bitmap: HBITMAP,
    dib_bits: *mut u8,
    dragging_slider: Option<u8>,
    holding_resize: Option<i8>,
    hover: HoverTarget,
    tracking_leave: bool,
    #[cfg(not(feature = "store-msix"))]
    show_update_notes: bool,
    callback: Rc<dyn Fn(SettingsAction)>,
}

thread_local! {
    static SETTINGS: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
}

// ---- Strict 8px Grid Layout Geometry (740 x 688, ZERO overlaps) ----
fn close_btn_rect() -> RECT {
    rr(24, 19, 58, 53)
}

fn minimize_btn_rect() -> RECT {
    rr(66, 19, 100, 53)
}

fn nav_bar_rect() -> RECT {
    rr(186, 15, 554, 57)
}

fn nav_tab_rect(tab: usize) -> RECT {
    match tab {
        0 => rr(436, 19, 549, 53),
        1 => rr(322, 19, 432, 53),
        _ => rr(191, 19, 318, 53),
    }
}

fn billing_pill_rect() -> RECT {
    rr(24, 73, 232, 107)
}

// 3 KPI Cards (height 122px: 3 crisp non-overlapping rows)
fn kpi_card_size() -> RECT {
    rr(496, 126, 716, 248)
}

fn kpi_card_opacity() -> RECT {
    rr(260, 126, 480, 248)
}

fn kpi_card_broom() -> RECT {
    rr(24, 126, 244, 248)
}

fn minus_btn_rect() -> RECT {
    rr(512, 214, 552, 240)
}

fn plus_btn_rect() -> RECT {
    rr(560, 214, 600, 240)
}

fn quick_broom_btn_rect() -> RECT {
    rr(40, 212, 228, 240)
}

// Tab 0: Rugs Grid + Stacked RTL Sliders
fn rugs_panel_rect() -> RECT {
    rr(24, 262, 716, 468)
}

fn rug_card_rect(index: usize) -> RECT {
    let card_w = 156;
    let gap = 12;
    let total_w = card_w * NUM_RUGS as i32 + gap * (NUM_RUGS as i32 - 1); // 660
    let start_x = (WIN_W - total_w) / 2; // 40
    let visual_col = (NUM_RUGS as i32 - 1) - index as i32;
    let x = start_x + visual_col * (card_w + gap);
    rr(x, 310, x + card_w, 452)
}

fn sliders_panel_rect() -> RECT {
    rr(24, 482, 716, 604)
}

fn scale_slider_rect() -> RECT {
    rr(48, 514, 692, 536)
}

fn opacity_slider_rect() -> RECT {
    rr(48, 574, 692, 596)
}

// Tab 1: Floors Wallpapers Panel
fn floors_panel_rect() -> RECT {
    rr(24, 262, 716, 604)
}

fn floor_nav_pill_rect() -> RECT {
    rr(382, 280, 582, 316)
}

fn floor_tab_rect(tab: usize) -> RECT {
    if tab == 0 {
        rr(484, 284, 578, 312)
    } else {
        rr(386, 284, 480, 312)
    }
}

fn restore_wallpaper_btn_rect() -> RECT {
    rr(44, 280, 198, 316)
}

fn floor_card_rect(slot: usize) -> RECT {
    let card_w = 122;
    let gap = 12;
    let total_w = card_w * 5 + gap * 4; // 658
    let start_x = (WIN_W - total_w) / 2; // 41
    let visual_col = 4 - slot as i32;
    let x = start_x + visual_col * (card_w + gap);
    rr(x, 340, x + card_w, 514)
}

// Tab 2: Broom + Toggles + Updates
fn broom_panel_rect() -> RECT {
    rr(24, 262, 716, 340)
}

fn broom_toggle_rect() -> RECT {
    rr(364, 290, 408, 312)
}

fn start_broom_btn_rect() -> RECT {
    rr(202, 284, 350, 318)
}

fn restore_icons_btn_rect() -> RECT {
    rr(44, 284, 190, 318)
}

fn toggles_panel_rect() -> RECT {
    rr(24, 354, 716, 534)
}

fn dust_row_rect() -> RECT {
    rr(30, 358, 710, 392)
}

fn visible_row_rect() -> RECT {
    rr(30, 393, 710, 427)
}

fn autostart_row_rect() -> RECT {
    rr(30, 428, 710, 462)
}

fn rotate_row_rect() -> RECT {
    rr(30, 463, 710, 497)
}

fn anim_mode_row_rect() -> RECT {
    rr(30, 498, 710, 530)
}

fn dust_toggle_rect() -> RECT {
    rr(44, 364, 88, 386)
}

fn visible_toggle_rect() -> RECT {
    rr(44, 399, 88, 421)
}

fn autostart_toggle_rect() -> RECT {
    rr(44, 434, 88, 456)
}

fn rotate_pill_rect() -> RECT {
    rr(44, 466, 168, 494)
}

fn anim_mode_pill_rect() -> RECT {
    rr(44, 499, 288, 529)
}

fn anim_mode_realistic_rect() -> RECT {
    rr(168, 502, 284, 526)
}

fn anim_mode_classic_rect() -> RECT {
    rr(48, 502, 164, 526)
}

#[cfg(not(feature = "store-msix"))]
fn update_panel_rect() -> RECT {
    rr(24, 548, 716, 604)
}

#[cfg(not(feature = "store-msix"))]
fn update_action_btn_rect() -> RECT {
    rr(42, 560, 198, 592)
}

#[cfg(not(feature = "store-msix"))]
fn update_notes_btn_rect() -> RECT {
    rr(206, 560, 294, 592)
}

#[cfg(not(feature = "store-msix"))]
fn notes_modal_rect() -> RECT {
    rr(110, 148, WIN_W - 110, 520)
}

#[cfg(not(feature = "store-msix"))]
fn notes_modal_action_rect() -> RECT {
    rr(136, 462, 360, 502)
}

#[cfg(not(feature = "store-msix"))]
fn notes_modal_close_rect() -> RECT {
    rr(376, 462, 604, 502)
}

// Persistent Bottom Action Bar
fn quit_btn_rect() -> RECT {
    rr(24, 620, 174, 660)
}

fn flatten_btn_rect() -> RECT {
    rr(188, 620, 336, 660)
}

fn center_btn_rect() -> RECT {
    rr(350, 620, 498, 660)
}

fn show_rug_btn_rect() -> RECT {
    rr(512, 620, 716, 660)
}

fn privacy_link_rect() -> RECT {
    rr(290, 664, 450, 684)
}

#[cfg(not(feature = "store-msix"))]
fn has_update_notes(status: &UpdateStatus) -> bool {
    matches!(status, UpdateStatus::Available(m) if !m.notes_ar.is_empty())
}

fn hit_test_hover(
    x: i32,
    y: i32,
    active_nav_tab: usize,
    can_restore: bool,
    can_restore_icons: bool,
    #[cfg(not(feature = "store-msix"))] show_notes_btn: bool,
    #[cfg(not(feature = "store-msix"))] show_notes_modal: bool,
) -> HoverTarget {
    #[cfg(not(feature = "store-msix"))]
    if show_notes_modal {
        if pt_in_rect(notes_modal_action_rect(), x, y) {
            return HoverTarget::NotesModalActionBtn;
        }
        if pt_in_rect(notes_modal_close_rect(), x, y) {
            return HoverTarget::NotesModalCloseBtn;
        }
        return HoverTarget::None;
    }

    if pt_in_rect(close_btn_rect(), x, y) {
        return HoverTarget::Close;
    }
    if pt_in_rect(minimize_btn_rect(), x, y) {
        return HoverTarget::Minimize;
    }
    for t in 0..3 {
        if pt_in_rect(nav_tab_rect(t), x, y) {
            return HoverTarget::NavTab(t);
        }
    }
    if pt_in_rect(billing_pill_rect(), x, y) {
        return HoverTarget::BillingPill;
    }
    if pt_in_rect(minus_btn_rect(), x, y) {
        return HoverTarget::Minus;
    }
    if pt_in_rect(plus_btn_rect(), x, y) {
        return HoverTarget::Plus;
    }
    if pt_in_rect(quick_broom_btn_rect(), x, y) {
        return HoverTarget::QuickBroomBtn;
    }

    match active_nav_tab {
        0 => {
            for i in 0..NUM_RUGS {
                if pt_in_rect(rug_card_rect(i), x, y) {
                    return HoverTarget::Card(i);
                }
            }
        }
        1 => {
            for t in 0..2 {
                if pt_in_rect(floor_tab_rect(t), x, y) {
                    return HoverTarget::FloorTab(t);
                }
            }
            if can_restore && pt_in_rect(restore_wallpaper_btn_rect(), x, y) {
                return HoverTarget::RestoreWallpaperBtn;
            }
            for slot in 0..5 {
                if pt_in_rect(floor_card_rect(slot), x, y) {
                    return HoverTarget::FloorCard(slot);
                }
            }
        }
        _ => {
            if pt_in_rect(start_broom_btn_rect(), x, y) {
                return HoverTarget::StartBroomBtn;
            }
            if can_restore_icons && pt_in_rect(restore_icons_btn_rect(), x, y) {
                return HoverTarget::RestoreIconsBtn;
            }
            if pt_in_rect(broom_panel_rect(), x, y) {
                return HoverTarget::BroomRow;
            }
            if pt_in_rect(dust_row_rect(), x, y) {
                return HoverTarget::DustRow;
            }
            if pt_in_rect(visible_row_rect(), x, y) {
                return HoverTarget::VisibleRow;
            }
            if pt_in_rect(autostart_row_rect(), x, y) {
                return HoverTarget::AutostartRow;
            }
            if pt_in_rect(rotate_row_rect(), x, y) {
                return HoverTarget::RotateRow;
            }
            if pt_in_rect(anim_mode_realistic_rect(), x, y) {
                return HoverTarget::AnimModeRealistic;
            }
            if pt_in_rect(anim_mode_classic_rect(), x, y) {
                return HoverTarget::AnimModeClassic;
            }
            #[cfg(not(feature = "store-msix"))]
            if pt_in_rect(update_action_btn_rect(), x, y) {
                return HoverTarget::UpdateActionBtn;
            }
            #[cfg(not(feature = "store-msix"))]
            if show_notes_btn && pt_in_rect(update_notes_btn_rect(), x, y) {
                return HoverTarget::UpdateNotesBtn;
            }
        }
    }

    if pt_in_rect(show_rug_btn_rect(), x, y) {
        return HoverTarget::ShowRugBtn;
    }
    if pt_in_rect(center_btn_rect(), x, y) {
        return HoverTarget::CenterBtn;
    }
    if pt_in_rect(flatten_btn_rect(), x, y) {
        return HoverTarget::FlattenBtn;
    }
    if pt_in_rect(quit_btn_rect(), x, y) {
        return HoverTarget::QuitBtn;
    }
    if pt_in_rect(privacy_link_rect(), x, y) {
        return HoverTarget::PrivacyLink;
    }
    HoverTarget::None
}

unsafe fn draw_round(
    buf: &mut [u8],
    r: RECT,
    radius: f32,
    fill: [u8; 3],
    border: Option<([u8; 3], f32)>,
    shadow: Option<([u8; 3], f32, f32)>,
) {
    draw_aa_round_rect_wh(buf, WIN_W, WIN_H, r, radius, fill, fill, border, shadow);
}

unsafe fn draw_circle(
    buf: &mut [u8],
    cx: f32,
    cy: f32,
    radius: f32,
    fill: [u8; 3],
    border: Option<([u8; 3], f32)>,
    shadow_alpha: f32,
) {
    draw_aa_circle_wh(buf, WIN_W, WIN_H, cx, cy, radius, fill, border, shadow_alpha);
}

unsafe fn paint_settings(hwnd: HWND, state: &SettingsState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let accent_arr = accent_for_rug(state.snapshot.active_rug);
    let buf = std::slice::from_raw_parts_mut(state.dib_bits, (WIN_W * WIN_H * 4) as usize);
    let mdc = state.mem_dc;

    // 1. Clean 3-color Gemini light background
    fill_light_bento_background(buf, WIN_W, WIN_H, accent_arr);

    // 2. Top Bar: Padded circular logo (right), Ink capsule nav w/ Gemini Blue active pill (center), Min/Close (left)
    draw_circle(buf, 698.0, 36.0, 19.0, GEMINI_WHITE, Some((GEMINI_BORDER, 1.0)), 0.05);
    blit_rounded_image_wh(buf, WIN_W, WIN_H, rr(685, 23, 711, 49), 6.0, &state.logo);

    draw_round(
        buf,
        nav_bar_rect(),
        21.0,
        GEMINI_INK,
        None,
        Some((GEMINI_INK, 0.08, 7.0)),
    );
    for t in 0..3 {
        let tr = nav_tab_rect(t);
        let active = state.active_nav_tab == t;
        let hovered = state.hover == HoverTarget::NavTab(t);
        if active {
            draw_round(buf, tr, 17.0, GEMINI_BLUE, None, None);
        } else if hovered {
            draw_round(buf, tr, 17.0, [34, 40, 56], None, None);
        }
        draw_label(
            mdc,
            NAV_TAB_LABELS[t],
            tr,
            12,
            if active { 700 } else { 500 },
            if active { c_ref(GEMINI_WHITE) } else { c_ref([184, 192, 210]) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    // Minimal circular Close & Minimize buttons
    let cb = close_btn_rect();
    let ch = state.hover == HoverTarget::Close;
    draw_circle(
        buf,
        (cb.left + cb.right) as f32 * 0.5,
        (cb.top + cb.bottom) as f32 * 0.5,
        17.0,
        if ch { GEMINI_BLUE_SOFT } else { GEMINI_WHITE },
        Some((if ch { GEMINI_BLUE_BORDER } else { GEMINI_BORDER }, 1.0)),
        0.04,
    );
    draw_label(
        mdc,
        "✕",
        cb,
        11,
        700,
        if ch { c_ref(GEMINI_BLUE) } else { c_ref(GEMINI_INK) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );

    let mb = minimize_btn_rect();
    let mh = state.hover == HoverTarget::Minimize;
    draw_circle(
        buf,
        (mb.left + mb.right) as f32 * 0.5,
        (mb.top + mb.bottom) as f32 * 0.5,
        17.0,
        if mh { GEMINI_SURFACE_HOV } else { GEMINI_WHITE },
        Some((GEMINI_BORDER, 1.0)),
        0.04,
    );
    draw_round(
        buf,
        rr(mb.left + 11, (mb.top + mb.bottom) / 2 - 1, mb.right - 11, (mb.top + mb.bottom) / 2 + 1),
        1.0,
        GEMINI_INK,
        None,
        None,
    );

    // 3. Greeting row (RTL) + Subscription pill (strictly 3 colors)
    draw_label(
        mdc,
        "أهلاً بك، تحت السجادة!",
        rr(250, 66, 716, 96),
        22,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "اختار شكل سجادتك والأرضية وسيب المكنسة تروّقلك الدنيا",
        rr(250, 94, 716, 114),
        11,
        400,
        c_ref(GEMINI_INK_MUTED),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let bp = billing_pill_rect();
    let bp_h = state.hover == HoverTarget::BillingPill;
    draw_round(
        buf,
        bp,
        17.0,
        if state.snapshot.is_paid {
            GEMINI_BLUE_SOFT
        } else if bp_h {
            GEMINI_SURFACE_HOV
        } else {
            GEMINI_WHITE
        },
        Some((if state.snapshot.is_paid { GEMINI_BLUE_BORDER } else { GEMINI_BORDER }, 1.0)),
        Some((GEMINI_INK, 0.035, 6.0)),
    );
    draw_circle(
        buf,
        (bp.right - 16) as f32,
        (bp.top + bp.bottom) as f32 * 0.5,
        4.0,
        if state.snapshot.is_paid { GEMINI_BLUE } else { GEMINI_INK_MUTED },
        None,
        0.0,
    );
    draw_label(
        mdc,
        &format!("‹  {}", state.snapshot.sub_label),
        rr(bp.left + 8, bp.top, bp.right - 26, bp.bottom),
        11,
        700,
        if state.snapshot.is_paid { c_ref(GEMINI_BLUE) } else { c_ref(GEMINI_INK) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // 4. KPI Card 1 (Right): حجم السجادة — 3 strictly separated rows
    let cs = kpi_card_size();
    draw_bento_card(buf, WIN_W, WIN_H, cs, 20.0, None);
    draw_circle(buf, (cs.left + 26) as f32, (cs.top + 25) as f32, 13.0, GEMINI_BLUE_SOFT, None, 0.0);
    draw_label(
        mdc,
        "⤢",
        rr(cs.left + 13, cs.top + 12, cs.left + 39, cs.top + 38),
        12,
        700,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "حجم السجادة",
        rr(cs.left + 44, cs.top + 12, cs.right - 16, cs.top + 38),
        12,
        600,
        c_ref(GEMINI_INK_MUTED),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let pct_size = (state.snapshot.scale * 100.0).round() as i32;
    let size_frac = ((state.snapshot.scale - 0.55) / (1.55 - 0.55)).clamp(0.0, 1.0);
    draw_aa_progress_ring_wh(
        buf,
        WIN_W,
        WIN_H,
        (cs.left + 32) as f32,
        (cs.top + 62) as f32,
        15.0,
        4.0,
        size_frac,
        GEMINI_SURFACE,
        GEMINI_BLUE,
    );
    draw_label(
        mdc,
        &format!("{pct_size}%"),
        rr(cs.left + 60, cs.top + 42, cs.right - 16, cs.top + 82),
        26,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
    );
    let mb_sz = minus_btn_rect();
    let pb_sz = plus_btn_rect();
    let m_act = state.holding_resize == Some(-1) || state.hover == HoverTarget::Minus;
    let p_act = state.holding_resize == Some(1) || state.hover == HoverTarget::Plus;
    draw_round(
        buf,
        mb_sz,
        13.0,
        if m_act { GEMINI_BLUE } else { GEMINI_SURFACE },
        Some((if m_act { GEMINI_BLUE } else { GEMINI_BORDER }, 1.0)),
        None,
    );
    draw_round(
        buf,
        pb_sz,
        13.0,
        if p_act { GEMINI_BLUE } else { GEMINI_SURFACE },
        Some((if p_act { GEMINI_BLUE } else { GEMINI_BORDER }, 1.0)),
        None,
    );
    draw_label(
        mdc,
        "−",
        mb_sz,
        15,
        700,
        if m_act { c_ref(GEMINI_WHITE) } else { c_ref(GEMINI_INK) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "+",
        pb_sz,
        15,
        700,
        if p_act { c_ref(GEMINI_WHITE) } else { c_ref(GEMINI_INK) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "اضغط مطوّلاً",
        rr(606, 214, cs.right - 16, 240),
        10,
        500,
        c_ref(GEMINI_INK_MUTED),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // KPI Card 2 (Center): الشفافية والاتجاه — 3 strictly separated rows
    let co = kpi_card_opacity();
    draw_bento_card(buf, WIN_W, WIN_H, co, 20.0, None);
    draw_circle(buf, (co.left + 26) as f32, (co.top + 25) as f32, 13.0, GEMINI_BLUE_SOFT, None, 0.0);
    draw_label(
        mdc,
        "◐",
        rr(co.left + 13, co.top + 12, co.left + 39, co.top + 38),
        12,
        700,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "الشفافية والاتجاه",
        rr(co.left + 44, co.top + 12, co.right - 16, co.top + 38),
        12,
        600,
        c_ref(GEMINI_INK_MUTED),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let pct_op = (state.snapshot.opacity * 100.0).round() as i32;
    draw_label(
        mdc,
        &format!("{pct_op}%"),
        rr(co.left + 16, co.top + 42, co.right - 16, co.top + 82),
        26,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
    );
    let aspect_label = if state.snapshot.rotation % 2 == 1 {
        "بالطول 3:4"
    } else {
        "بالعرض 4:3"
    };
    let ap = rr(co.left + 16, 214, co.left + 100, 238);
    draw_round(buf, ap, 12.0, GEMINI_INK, None, None);
    draw_label(
        mdc,
        aspect_label,
        ap,
        10,
        700,
        c_ref(GEMINI_WHITE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let op_frac = ((state.snapshot.opacity - 0.65) / (1.0 - 0.65)).clamp(0.0, 1.0);
    let mini_track = rr(co.left + 112, 222, co.right - 16, 230);
    draw_round(buf, mini_track, 4.0, GEMINI_SURFACE, None, None);
    let mw = ((mini_track.right - mini_track.left) as f32 * op_frac).round() as i32;
    if mw > 6 {
        draw_round(
            buf,
            rr(mini_track.right - mw, mini_track.top, mini_track.right, mini_track.bottom),
            4.0,
            GEMINI_BLUE,
            None,
            None,
        );
    }

    // KPI Card 3 (Left): المكنسة السحرية — 3 strictly separated rows
    let cbr = kpi_card_broom();
    draw_bento_card(buf, WIN_W, WIN_H, cbr, 20.0, None);
    draw_circle(buf, (cbr.left + 26) as f32, (cbr.top + 25) as f32, 13.0, GEMINI_BLUE_SOFT, None, 0.0);
    draw_label(
        mdc,
        "✦",
        rr(cbr.left + 13, cbr.top + 12, cbr.left + 39, cbr.top + 38),
        12,
        700,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "المكنسة السحرية",
        rr(cbr.left + 44, cbr.top + 12, cbr.right - 16, cbr.top + 38),
        12,
        600,
        c_ref(GEMINI_INK_MUTED),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let broom_locked = !state.snapshot.is_paid
        && state.snapshot.broom_uses_used >= crate::supabase_config::MAX_FREE_BROOM_SWEEPS;
    let broom_num = if state.snapshot.is_paid {
        "∞".to_string()
    } else {
        let rem = crate::supabase_config::MAX_FREE_BROOM_SWEEPS
            .saturating_sub(state.snapshot.broom_uses_used);
        format!("{rem}/{}", crate::supabase_config::MAX_FREE_BROOM_SWEEPS)
    };
    let status_pill = rr(cbr.left + 16, cbr.top + 50, cbr.left + 90, cbr.top + 74);
    let (sp_bg, sp_fg, sp_txt) = if broom_locked {
        (GEMINI_SURFACE, GEMINI_INK_MUTED, "انتهت")
    } else if state.snapshot.broom_enabled {
        (GEMINI_BLUE_SOFT, GEMINI_BLUE, "شغالة")
    } else {
        (GEMINI_SURFACE, GEMINI_INK, "جاهزة")
    };
    draw_round(buf, status_pill, 12.0, sp_bg, None, None);
    draw_label(
        mdc,
        sp_txt,
        status_pill,
        10,
        700,
        c_ref(sp_fg),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        &broom_num,
        rr(cbr.left + 98, cbr.top + 42, cbr.right - 16, cbr.top + 82),
        26,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
    );
    let qbr = quick_broom_btn_rect();
    let qbr_h = state.hover == HoverTarget::QuickBroomBtn;
    draw_round(
        buf,
        qbr,
        14.0,
        if broom_locked {
            GEMINI_SURFACE
        } else if qbr_h {
            GEMINI_BLUE_HOV
        } else {
            GEMINI_BLUE
        },
        if broom_locked { Some((GEMINI_BORDER, 1.0)) } else { None },
        None,
    );
    draw_label(
        mdc,
        if broom_locked { "فعّل المكنسة" } else { "اكنس الآن" },
        qbr,
        11,
        700,
        if broom_locked { c_ref(GEMINI_INK) } else { c_ref(GEMINI_WHITE) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // 5. Active Tab Panel
    match state.active_nav_tab {
        0 => paint_rugs_tab(buf, mdc, state),
        1 => paint_floors_tab(buf, mdc, state),
        _ => paint_settings_tab(buf, mdc, state),
    }

    // 6. Persistent Bottom Action Bar (strictly 3 colors)
    let qb = quit_btn_rect();
    let qh = state.hover == HoverTarget::QuitBtn;
    draw_round(
        buf,
        qb,
        20.0,
        if qh { GEMINI_SURFACE_HOV } else { GEMINI_SURFACE },
        Some((GEMINI_BORDER, 1.0)),
        None,
    );
    draw_label(
        mdc,
        "إغلاق التطبيق",
        qb,
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let fb = flatten_btn_rect();
    let fh = state.hover == HoverTarget::FlattenBtn;
    draw_round(
        buf,
        fb,
        20.0,
        if fh { GEMINI_SURFACE_HOV } else { GEMINI_WHITE },
        Some((GEMINI_BORDER, 1.0)),
        Some((GEMINI_INK, 0.035, 6.0)),
    );
    draw_label(
        mdc,
        "افرد السجادة",
        fb,
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let ctb = center_btn_rect();
    let cth = state.hover == HoverTarget::CenterBtn;
    draw_round(
        buf,
        ctb,
        20.0,
        if cth { GEMINI_SURFACE_HOV } else { GEMINI_WHITE },
        Some((GEMINI_BORDER, 1.0)),
        Some((GEMINI_INK, 0.035, 6.0)),
    );
    draw_label(
        mdc,
        "توسيط السجادة",
        ctb,
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let sb = show_rug_btn_rect();
    let sh = state.hover == HoverTarget::ShowRugBtn;
    draw_round(
        buf,
        sb,
        20.0,
        if sh { GEMINI_BLUE_HOV } else { GEMINI_BLUE },
        None,
        Some((GEMINI_BLUE, if sh { 0.22 } else { 0.16 }, 8.0)),
    );
    draw_label(
        mdc,
        "عرض السجادة",
        sb,
        13,
        700,
        c_ref(GEMINI_WHITE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    draw_label(
        mdc,
        "سياسة الخصوصية",
        privacy_link_rect(),
        10,
        500,
        if state.hover == HoverTarget::PrivacyLink {
            c_ref(GEMINI_BLUE)
        } else {
            c_ref(GEMINI_INK_MUTED)
        },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // 7. Update Notes Modal
    #[cfg(not(feature = "store-msix"))]
    if state.show_update_notes {
        if let UpdateStatus::Available(m) = &state.snapshot.update_status {
            for px in buf.chunks_exact_mut(4) {
                px[0] = ((px[0] as u16 * 170) >> 8) as u8;
                px[1] = ((px[1] as u16 * 170) >> 8) as u8;
                px[2] = ((px[2] as u16 * 170) >> 8) as u8;
            }
            let mr = notes_modal_rect();
            draw_bento_card(buf, WIN_W, WIN_H, mr, 22.0, Some((GEMINI_BORDER, 1.0)));
            let ma = notes_modal_action_rect();
            let mah = state.hover == HoverTarget::NotesModalActionBtn;
            draw_round(
                buf,
                ma,
                20.0,
                if mah { GEMINI_BLUE_HOV } else { GEMINI_BLUE },
                None,
                None,
            );
            let mc = notes_modal_close_rect();
            let mch = state.hover == HoverTarget::NotesModalCloseBtn;
            draw_round(
                buf,
                mc,
                20.0,
                if mch { GEMINI_SURFACE_HOV } else { GEMINI_SURFACE },
                Some((GEMINI_BORDER, 1.0)),
                None,
            );
            draw_label(
                mdc,
                &format!("ما الجديد في الإصدار v{}", m.version),
                rr(mr.left + 24, mr.top + 18, mr.right - 24, mr.top + 50),
                17,
                700,
                c_ref(GEMINI_INK),
                (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
            draw_label(
                mdc,
                &m.notes_ar,
                rr(mr.left + 26, mr.top + 60, mr.right - 26, ma.top - 16),
                13,
                400,
                c_ref(GEMINI_INK_BODY),
                (DT_RIGHT | DT_WORDBREAK | DT_RTLREADING).0,
            );
            draw_label(
                mdc,
                "تحديث وإعادة التشغيل",
                ma,
                13,
                700,
                c_ref(GEMINI_WHITE),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
            draw_label(
                mdc,
                "لاحقاً",
                mc,
                13,
                600,
                c_ref(GEMINI_INK),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
        }
    }

    draw_window_border(buf, WIN_W, WIN_H, GEMINI_BORDER);
    let _ = BitBlt(hdc, 0, 0, WIN_W, WIN_H, mdc, 0, 0, SRCCOPY);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn paint_rugs_tab(buf: &mut [u8], mdc: HDC, state: &SettingsState) {
    let pr = rugs_panel_rect();
    draw_bento_card(buf, WIN_W, WIN_H, pr, 22.0, None);
    draw_label(
        mdc,
        "تصاميم السجادة",
        rr(pr.left + 128, pr.top + 12, pr.right - 24, pr.top + 42),
        15,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let badge = rr(pr.left + 24, pr.top + 16, pr.left + 114, pr.top + 40);
    draw_round(buf, badge, 12.0, GEMINI_SURFACE, None, None);
    draw_label(
        mdc,
        "4 تصاميم",
        badge,
        10,
        600,
        c_ref(GEMINI_INK_MUTED),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    for (i, thumb) in state.thumbs.iter().enumerate() {
        let card = rug_card_rect(i);
        let selected = i == state.snapshot.active_rug;
        let hovered = state.hover == HoverTarget::Card(i);
        draw_round(
            buf,
            card,
            16.0,
            if selected { GEMINI_WHITE } else if hovered { GEMINI_SURFACE } else { [250, 252, 255] },
            Some((
                if selected { GEMINI_BLUE } else if hovered { GEMINI_BLUE_BORDER } else { GEMINI_BORDER },
                if selected { 2.0 } else { 1.0 },
            )),
            if selected { Some((GEMINI_BLUE, 0.10, 7.0)) } else { None },
        );
        let img_r = rr(card.left + 8, card.top + 8, card.right - 8, card.top + 92);
        blit_rounded_image_wh(buf, WIN_W, WIN_H, img_r, 11.0, thumb);
        if selected {
            draw_circle(
                buf,
                (img_r.right - 14) as f32,
                (img_r.top + 14) as f32,
                10.0,
                GEMINI_BLUE,
                Some((GEMINI_WHITE, 1.5)),
                0.10,
            );
            draw_label(
                mdc,
                "✓",
                rr(img_r.right - 24, img_r.top + 4, img_r.right - 4, img_r.top + 24),
                10,
                700,
                c_ref(GEMINI_WHITE),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }
        draw_label(
            mdc,
            RUG_NAMES[i],
            rr(card.left + 8, card.top + 96, card.right - 8, card.top + 118),
            12,
            700,
            c_ref(GEMINI_INK),
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_label(
            mdc,
            RUG_TAGS[i],
            rr(card.left + 6, card.top + 116, card.right - 6, card.bottom - 6),
            10,
            400,
            if selected { c_ref(GEMINI_BLUE) } else { c_ref(GEMINI_INK_MUTED) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    // Sliders Card — 2-row stack per slider (ZERO text clipping or knob overlap!)
    let sl = sliders_panel_rect();
    draw_bento_card(buf, WIN_W, WIN_H, sl, 22.0, None);

    let t_scale = (state.snapshot.scale - 0.55) / (1.55 - 0.55);
    let pct_s = (state.snapshot.scale * 100.0).round() as i32;
    let s_badge = rr(48, 492, 102, 512);
    draw_round(buf, s_badge, 10.0, GEMINI_BLUE_SOFT, None, None);
    draw_label(
        mdc,
        &format!("{pct_s}%"),
        s_badge,
        10,
        700,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "حجم السجادة — اسحب من اليمين لليسار للضبط الدقيق",
        rr(116, 490, 692, 512),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_aa_slider_rtl_wh(buf, WIN_W, WIN_H, scale_slider_rect(), t_scale, GEMINI_BLUE);

    draw_round(buf, rr(48, 543, 692, 544), 0.0, GEMINI_BORDER, None, None);

    let t_op = (state.snapshot.opacity - 0.65) / (1.0 - 0.65);
    let pct_o = (state.snapshot.opacity * 100.0).round() as i32;
    let o_badge = rr(48, 552, 102, 572);
    draw_round(buf, o_badge, 10.0, GEMINI_BLUE_SOFT, None, None);
    draw_label(
        mdc,
        &format!("{pct_o}%"),
        o_badge,
        10,
        700,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        "شفافية السجادة",
        rr(116, 550, 692, 572),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_aa_slider_rtl_wh(buf, WIN_W, WIN_H, opacity_slider_rect(), t_op, GEMINI_BLUE);
}

unsafe fn paint_floors_tab(buf: &mut [u8], mdc: HDC, state: &SettingsState) {
    let pr = floors_panel_rect();
    draw_bento_card(buf, WIN_W, WIN_H, pr, 22.0, None);
    draw_label(
        mdc,
        "خلفية ويندوز",
        rr(594, 280, pr.right - 24, 316),
        16,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    draw_round(buf, floor_nav_pill_rect(), 18.0, GEMINI_INK, None, None);
    for t in 0..2 {
        let tr = floor_tab_rect(t);
        let active = t == state.active_floor_tab;
        if active {
            draw_round(buf, tr, 14.0, GEMINI_BLUE, None, None);
        }
        draw_label(
            mdc,
            FLOOR_TAB_LABELS[t],
            tr,
            11,
            if active { 700 } else { 500 },
            if active { c_ref(GEMINI_WHITE) } else { c_ref([184, 192, 210]) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    let can_restore = state.snapshot.active_floor.is_some() || state.snapshot.has_wallpaper_backup;
    let rwb = restore_wallpaper_btn_rect();
    let rwh = state.hover == HoverTarget::RestoreWallpaperBtn;
    draw_round(
        buf,
        rwb,
        18.0,
        if !can_restore {
            GEMINI_SURFACE
        } else if rwh {
            GEMINI_BLUE_SOFT
        } else {
            GEMINI_WHITE
        },
        Some((if can_restore && rwh { GEMINI_BLUE_BORDER } else { GEMINI_BORDER }, 1.0)),
        None,
    );
    draw_label(
        mdc,
        "↺  استرجاع الأصلية",
        rwb,
        11,
        600,
        if can_restore { c_ref(GEMINI_INK) } else { c_ref(GEMINI_INK_MUTED) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let floor_base = state.active_floor_tab * 5;
    for slot in 0..5 {
        let floor_idx = floor_base + slot;
        let thumb = &state.floor_thumbs[floor_idx];
        let card = floor_card_rect(slot);
        let selected = state.snapshot.active_floor == Some(floor_idx);
        let hovered = state.hover == HoverTarget::FloorCard(slot);
        draw_round(
            buf,
            card,
            16.0,
            if selected { GEMINI_WHITE } else if hovered { GEMINI_SURFACE } else { [250, 252, 255] },
            Some((
                if selected { GEMINI_BLUE } else if hovered { GEMINI_BLUE_BORDER } else { GEMINI_BORDER },
                if selected { 2.0 } else { 1.0 },
            )),
            if selected { Some((GEMINI_BLUE, 0.10, 7.0)) } else { None },
        );
        let img_r = rr(card.left + 8, card.top + 8, card.right - 8, card.top + 136);
        blit_rounded_image_wh(buf, WIN_W, WIN_H, img_r, 11.0, thumb);
        if selected {
            draw_circle(
                buf,
                (img_r.right - 13) as f32,
                (img_r.top + 13) as f32,
                9.5,
                GEMINI_BLUE,
                Some((GEMINI_WHITE, 1.5)),
                0.10,
            );
            draw_label(
                mdc,
                "✓",
                rr(img_r.right - 22, img_r.top + 4, img_r.right - 4, img_r.top + 22),
                10,
                700,
                c_ref(GEMINI_WHITE),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }
        draw_label(
            mdc,
            FLOOR_NAMES[floor_idx],
            rr(card.left + 4, card.top + 140, card.right - 4, card.bottom - 6),
            11,
            if selected { 700 } else { 600 },
            c_ref(GEMINI_INK),
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    let tip_bar = rr(pr.left + 20, 534, pr.right - 20, 582);
    draw_round(buf, tip_bar, 14.0, GEMINI_BLUE_SOFT, None, None);
    let active_txt = match state.snapshot.active_floor {
        Some(idx) if idx < NUM_FLOORS => format!("الأرضية الحالية: {} • اضغط على أي صورة للتبديل الفوري", FLOOR_NAMES[idx]),
        _ => "الأرضية الحالية: خلفية ويندوز الأصلية • اختار باركيه أو سيراميك لتناسب سجادتك!".to_string(),
    };
    draw_label(
        mdc,
        &active_txt,
        tip_bar,
        12,
        600,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
}

unsafe fn paint_settings_tab(buf: &mut [u8], mdc: HDC, state: &SettingsState) {
    // 1. Broom & Witch Card
    let bp = broom_panel_rect();
    let br_hover = matches!(
        state.hover,
        HoverTarget::BroomRow | HoverTarget::StartBroomBtn | HoverTarget::RestoreIconsBtn
    );
    draw_bento_card(
        buf,
        WIN_W,
        WIN_H,
        bp,
        20.0,
        if br_hover { Some((GEMINI_BLUE_BORDER, 1.0)) } else { None },
    );
    draw_label(
        mdc,
        "الساحرة والمكنسة (50 تفاعل مصري)",
        rr(416, bp.top + 14, bp.right - 22, bp.top + 42),
        14,
        700,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "اضغط عليها أو اسحبها على الديسكتوب وهترد عليك وتكنس الأيقونات تحت السجادة",
        rr(416, bp.top + 40, bp.right - 22, bp.top + 64),
        10,
        400,
        c_ref(GEMINI_INK_MUTED),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_aa_toggle_wh(buf, WIN_W, WIN_H, broom_toggle_rect(), state.snapshot.broom_enabled);

    let broom_locked = !state.snapshot.is_paid
        && state.snapshot.broom_uses_used >= crate::supabase_config::MAX_FREE_BROOM_SWEEPS;
    let sbr = start_broom_btn_rect();
    let sb_h = state.hover == HoverTarget::StartBroomBtn;
    draw_round(
        buf,
        sbr,
        17.0,
        if broom_locked {
            GEMINI_SURFACE
        } else if sb_h {
            GEMINI_BLUE_HOV
        } else {
            GEMINI_BLUE
        },
        if broom_locked { Some((GEMINI_BORDER, 1.0)) } else { None },
        None,
    );
    draw_label(
        mdc,
        if broom_locked { "فعّل المكنسة" } else { "اكنس المحدّد" },
        sbr,
        11,
        700,
        if broom_locked { c_ref(GEMINI_INK) } else { c_ref(GEMINI_WHITE) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let rir = restore_icons_btn_rect();
    let ri_h = state.hover == HoverTarget::RestoreIconsBtn;
    let can_ri = state.snapshot.has_icons_backup;
    draw_round(
        buf,
        rir,
        17.0,
        if !can_ri {
            GEMINI_SURFACE
        } else if ri_h {
            GEMINI_BLUE_SOFT
        } else {
            GEMINI_WHITE
        },
        Some((if can_ri && ri_h { GEMINI_BLUE_BORDER } else { GEMINI_BORDER }, 1.0)),
        None,
    );
    draw_label(
        mdc,
        "استرجاع الأيقونات",
        rir,
        11,
        600,
        if can_ri { c_ref(GEMINI_INK) } else { c_ref(GEMINI_INK_MUTED) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // 2. Clean Toggles Card
    let tp = toggles_panel_rect();
    draw_bento_card(buf, WIN_W, WIN_H, tp, 20.0, None);

    match state.hover {
        HoverTarget::DustRow => draw_round(buf, dust_row_rect(), 10.0, GEMINI_SURFACE, None, None),
        HoverTarget::VisibleRow => draw_round(buf, visible_row_rect(), 6.0, GEMINI_SURFACE, None, None),
        HoverTarget::AutostartRow => draw_round(buf, autostart_row_rect(), 6.0, GEMINI_SURFACE, None, None),
        HoverTarget::RotateRow => draw_round(buf, rotate_row_rect(), 6.0, GEMINI_SURFACE, None, None),
        HoverTarget::AnimModeRealistic | HoverTarget::AnimModeClassic => {
            draw_round(buf, anim_mode_row_rect(), 10.0, GEMINI_SURFACE, None, None)
        }
        _ => {}
    }
    for div_y in [392, 427, 462, 497] {
        draw_round(buf, rr(tp.left + 20, div_y, tp.right - 20, div_y + 1), 0.0, GEMINI_BORDER, None, None);
    }

    draw_aa_toggle_wh(buf, WIN_W, WIN_H, dust_toggle_rect(), state.snapshot.dust_enabled);
    draw_aa_toggle_wh(buf, WIN_W, WIN_H, visible_toggle_rect(), state.snapshot.rug_visible);
    draw_aa_toggle_wh(buf, WIN_W, WIN_H, autostart_toggle_rect(), state.snapshot.autostart);

    draw_label(
        mdc,
        "تأثير التراب عند الرفع والنقل",
        rr(110, 358, tp.right - 24, 392),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "إظهار السجادة على الديسكتوب",
        rr(110, 393, tp.right - 24, 427),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "الفتح تلقائياً عند إعادة تشغيل الجهاز",
        rr(110, 428, tp.right - 24, 462),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "تدوير السجادة (90° كل ضغطة)",
        rr(180, 463, tp.right - 24, 497),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let rot_text = match state.snapshot.rotation % 4 {
        0 => "↻  0° أفقي",
        1 => "↻  90° عمودي",
        2 => "↻  180° أفقي",
        _ => "↻  270° عمودي",
    };
    let rpill = rotate_pill_rect();
    draw_round(buf, rpill, 14.0, GEMINI_BLUE_SOFT, Some((GEMINI_BLUE_BORDER, 1.0)), None);
    draw_label(
        mdc,
        rot_text,
        rpill,
        11,
        700,
        c_ref(GEMINI_BLUE),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    draw_label(
        mdc,
        if cfg!(feature = "physics-preview") { "حركة السجادة V2" } else { "نمط حركة السجادة" },
        rr(304, 498, tp.right - 24, 530),
        12,
        600,
        c_ref(GEMINI_INK),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_round(buf, anim_mode_pill_rect(), 15.0, GEMINI_INK, None, None);
    let is_real = state.snapshot.animation_mode == AnimationMode::RealisticCloth;
    for (r_btn, active, label) in [
        (anim_mode_realistic_rect(), is_real, "واقعي"),
        (anim_mode_classic_rect(), !is_real, "كلاسيكي"),
    ] {
        if active {
            draw_round(buf, r_btn, 12.0, GEMINI_BLUE, None, None);
        }
        draw_label(
            mdc,
            label,
            r_btn,
            11,
            if active { 700 } else { 500 },
            if active { c_ref(GEMINI_WHITE) } else { c_ref([184, 192, 210]) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    // 3. Updates Card (non-MSIX builds)
    #[cfg(not(feature = "store-msix"))]
    {
        let ur = update_panel_rect();
        draw_bento_card(buf, WIN_W, WIN_H, ur, 18.0, None);
        let uab = update_action_btn_rect();
        let uab_h = state.hover == HoverTarget::UpdateActionBtn;
        let is_cta = matches!(
            state.snapshot.update_status,
            UpdateStatus::Available(_) | UpdateStatus::ReadyToInstall { .. }
        );
        draw_round(
            buf,
            uab,
            16.0,
            if is_cta {
                if uab_h { GEMINI_BLUE_HOV } else { GEMINI_BLUE }
            } else if uab_h {
                GEMINI_SURFACE_HOV
            } else {
                GEMINI_SURFACE
            },
            if is_cta { None } else { Some((GEMINI_BORDER, 1.0)) },
            None,
        );
        if let UpdateStatus::Downloading { downloaded, total, .. } = &state.snapshot.update_status {
            let frac = if *total > 0 {
                (*downloaded as f32 / *total as f32).clamp(0.05, 1.0)
            } else {
                0.2
            };
            let fw = ((uab.right - uab.left - 4) as f32 * frac).round() as i32;
            draw_round(
                buf,
                rr((uab.right - 2 - fw).max(uab.left + 2), uab.top + 2, uab.right - 2, uab.bottom - 2),
                14.0,
                GEMINI_BLUE_SOFT,
                None,
                None,
            );
        }

        let (up_title, up_sub, up_btn_txt, up_sub_col) = match &state.snapshot.update_status {
            UpdateStatus::Idle => (
                format!("تحديثات التطبيق (v{APP_VERSION})"),
                "اضغط لفحص توفر إصدار أحدث".to_string(),
                "فحص التحديثات".to_string(),
                c_ref(GEMINI_INK_MUTED),
            ),
            UpdateStatus::Checking => (
                format!("تحديثات التطبيق (v{APP_VERSION})"),
                "جاري الاتصال بخادم التحديثات...".to_string(),
                "جاري الفحص...".to_string(),
                c_ref(GEMINI_BLUE),
            ),
            UpdateStatus::UpToDate => (
                format!("تحديثات التطبيق (v{APP_VERSION})"),
                "أنت تستخدم أحدث إصدار حالياً ✓".to_string(),
                "فحص التحديثات".to_string(),
                c_ref(GEMINI_BLUE),
            ),
            UpdateStatus::Available(m) => (
                format!(
                    "يتوفر تحديث جديد v{}{}",
                    m.version,
                    if m.is_mandatory { " • إجباري" } else { "" }
                ),
                format!("الحجم {:.1} MB • جاهز للتنزيل", m.file_size as f64 / (1024.0 * 1024.0)),
                "تحديث الآن".to_string(),
                c_ref(GEMINI_BLUE),
            ),
            UpdateStatus::Downloading { version, downloaded, total } => {
                let pct = if *total > 0 {
                    ((*downloaded as f64 / *total as f64) * 100.0).round() as u64
                } else {
                    0
                };
                (
                    format!("جاري تنزيل التحديث v{version}..."),
                    format!(
                        "{:.1} / {:.1} MB ({pct}%)",
                        *downloaded as f64 / (1024.0 * 1024.0),
                        *total as f64 / (1024.0 * 1024.0)
                    ),
                    format!("إلغاء ({pct}%)"),
                    c_ref(GEMINI_BLUE),
                )
            }
            UpdateStatus::ReadyToInstall { version, .. } => (
                format!("التحديث v{version} جاهز للتثبيت ✓"),
                "سيتم إعادة التشغيل تلقائياً بعد التحديث".to_string(),
                "تثبيت الآن".to_string(),
                c_ref(GEMINI_BLUE),
            ),
            UpdateStatus::Installing => (
                format!("جاري تثبيت التحديث... (v{APP_VERSION})"),
                "لا تغلق النافذة، لحظات ويعمل التطبيق".to_string(),
                "جاري التثبيت...".to_string(),
                c_ref(GEMINI_BLUE),
            ),
            UpdateStatus::Error(err) => (
                format!("تحديثات التطبيق (v{APP_VERSION})"),
                err.clone(),
                "إعادة المحاولة".to_string(),
                c_ref(GEMINI_INK),
            ),
        };
        let text_left = if has_update_notes(&state.snapshot.update_status) { 304 } else { 210 };
        draw_label(
            mdc,
            &up_title,
            rr(text_left, ur.top + 6, ur.right - 22, ur.top + 28),
            12,
            700,
            c_ref(GEMINI_INK),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_label(
            mdc,
            &up_sub,
            rr(text_left, ur.top + 28, ur.right - 22, ur.bottom - 6),
            10,
            500,
            up_sub_col,
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING | DT_END_ELLIPSIS).0,
        );
        draw_label(
            mdc,
            &up_btn_txt,
            uab,
            11,
            700,
            if is_cta { c_ref(GEMINI_WHITE) } else { c_ref(GEMINI_INK) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        if has_update_notes(&state.snapshot.update_status) {
            let unb = update_notes_btn_rect();
            let unb_h = state.hover == HoverTarget::UpdateNotesBtn;
            draw_round(
                buf,
                unb,
                16.0,
                if unb_h { GEMINI_BLUE_SOFT } else { GEMINI_WHITE },
                Some((if unb_h { GEMINI_BLUE_BORDER } else { GEMINI_BORDER }, 1.0)),
                None,
            );
            draw_label(
                mdc,
                "ما الجديد؟",
                unb,
                11,
                600,
                c_ref(GEMINI_INK),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
        }
    }
}

/// True RTL slider value calculation (RIGHT edge = 0.0, LEFT edge = 1.0)
fn update_slider_from_x(state: &mut SettingsState, slider_id: u8, x: i32) -> SettingsAction {
    if slider_id == 0 {
        let r = scale_slider_rect();
        let t = ((r.right - x) as f32 / (r.right - r.left) as f32).clamp(0.0, 1.0);
        let scale = 0.55 + t * (1.55 - 0.55);
        state.snapshot.scale = scale;
        SettingsAction::SetScale(scale)
    } else {
        let r = opacity_slider_rect();
        let t = ((r.right - x) as f32 / (r.right - r.left) as f32).clamp(0.0, 1.0);
        let op = 0.65 + t * (1.0 - 0.65);
        state.snapshot.opacity = op;
        SettingsAction::SetOpacity(op)
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        settings_wnd_proc_inner(hwnd, msg, wparam, lparam)
    }));
    match res {
        Ok(lres) => lres,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn settings_wnd_proc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt).is_ok() {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                let (hover, on_slider) = SETTINGS.with(|s| {
                    if let Ok(guard) = s.try_borrow() {
                        if let Some(state) = guard.as_ref() {
                            let can_restore = state.snapshot.active_floor.is_some()
                                || state.snapshot.has_wallpaper_backup;
                            let h = hit_test_hover(
                                pt.x,
                                pt.y,
                                state.active_nav_tab,
                                can_restore,
                                state.snapshot.has_icons_backup,
                                #[cfg(not(feature = "store-msix"))]
                                has_update_notes(&state.snapshot.update_status),
                                #[cfg(not(feature = "store-msix"))]
                                state.show_update_notes,
                            );
                            let sl = state.active_nav_tab == 0
                                && (pt_in_rect(scale_slider_rect(), pt.x, pt.y)
                                    || pt_in_rect(opacity_slider_rect(), pt.x, pt.y));
                            return (h, sl);
                        }
                    }
                    (HoverTarget::None, false)
                });
                let cur = LoadCursorW(
                    None,
                    if hover != HoverTarget::None || on_slider {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    },
                )
                .unwrap_or_default();
                SetCursor(cur);
                return LRESULT(1);
            }
        }
        WM_PAINT => {
            SETTINGS.with(|s| {
                if let Ok(guard) = s.try_borrow() {
                    if let Some(state) = guard.as_ref() {
                        paint_settings(hwnd, state);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as i16) as i32;
            let y = ((lparam.0 >> 16) as i16) as i32;

            if pt_in_rect(close_btn_rect(), x, y) {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return LRESULT(0);
            }
            if pt_in_rect(minimize_btn_rect(), x, y) {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                return LRESULT(0);
            }

            let mut switched_tab = false;
            SETTINGS.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    for t in 0..3 {
                        if pt_in_rect(nav_tab_rect(t), x, y) {
                            state.active_nav_tab = t;
                            state.hover = HoverTarget::NavTab(t);
                            switched_tab = true;
                            break;
                        }
                    }
                }
            });
            if switched_tab {
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }

            if pt_in_rect(billing_pill_rect(), x, y) {
                let pending = SETTINGS.with(|s| {
                    s.try_borrow().ok().and_then(|g| {
                        g.as_ref()
                            .map(|st| (Rc::clone(&st.callback), SettingsAction::OpenBilling))
                    })
                });
                if let Some((cb, act)) = pending {
                    cb(act);
                }
                return LRESULT(0);
            }

            if y < 62 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                return LRESULT(0);
            }

            let mut repaint = false;
            let mut hide_after = false;
            let mut need_capture = false;
            let mut need_resize_timer = false;
            let mut open_privacy = false;
            let mut pending_action: Option<(Rc<dyn Fn(SettingsAction)>, SettingsAction)> = None;

            SETTINGS.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    #[cfg(not(feature = "store-msix"))]
                    if state.show_update_notes {
                        if pt_in_rect(notes_modal_action_rect(), x, y) {
                            state.show_update_notes = false;
                            pending_action = Some((Rc::clone(&state.callback), SettingsAction::StartUpdateDownload));
                            repaint = true;
                            return;
                        }
                        if pt_in_rect(notes_modal_close_rect(), x, y) || !pt_in_rect(notes_modal_rect(), x, y) {
                            state.show_update_notes = false;
                            repaint = true;
                            return;
                        }
                        return;
                    }

                    if pt_in_rect(minus_btn_rect(), x, y) {
                        state.holding_resize = Some(-1);
                        need_capture = true;
                        let next = (state.snapshot.scale - 0.05).clamp(0.55, 1.55);
                        state.snapshot.scale = next;
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetScale(next)));
                        need_resize_timer = true;
                        repaint = true;
                        return;
                    }
                    if pt_in_rect(plus_btn_rect(), x, y) {
                        state.holding_resize = Some(1);
                        need_capture = true;
                        let next = (state.snapshot.scale + 0.05).clamp(0.55, 1.55);
                        state.snapshot.scale = next;
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetScale(next)));
                        need_resize_timer = true;
                        repaint = true;
                        return;
                    }
                    if pt_in_rect(quick_broom_btn_rect(), x, y) {
                        let locked = !state.snapshot.is_paid
                            && state.snapshot.broom_uses_used
                                >= crate::supabase_config::MAX_FREE_BROOM_SWEEPS;
                        if !locked {
                            state.snapshot.broom_enabled = true;
                            hide_after = true;
                        }
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::StartBroomSweep));
                        repaint = true;
                        return;
                    }

                    match state.active_nav_tab {
                        0 => {
                            for i in 0..NUM_RUGS {
                                if pt_in_rect(rug_card_rect(i), x, y) {
                                    state.snapshot.active_rug = i;
                                    pending_action = Some((Rc::clone(&state.callback), SettingsAction::SelectRug(i)));
                                    repaint = true;
                                    return;
                                }
                            }
                            if pt_in_rect(scale_slider_rect(), x, y) {
                                state.dragging_slider = Some(0);
                                need_capture = true;
                                let act = update_slider_from_x(state, 0, x);
                                pending_action = Some((Rc::clone(&state.callback), act));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(opacity_slider_rect(), x, y) {
                                state.dragging_slider = Some(1);
                                need_capture = true;
                                let act = update_slider_from_x(state, 1, x);
                                pending_action = Some((Rc::clone(&state.callback), act));
                                repaint = true;
                                return;
                            }
                        }
                        1 => {
                            for t in 0..2 {
                                if pt_in_rect(floor_tab_rect(t), x, y) {
                                    state.active_floor_tab = t;
                                    repaint = true;
                                    return;
                                }
                            }
                            let can_restore = state.snapshot.active_floor.is_some()
                                || state.snapshot.has_wallpaper_backup;
                            if can_restore && pt_in_rect(restore_wallpaper_btn_rect(), x, y) {
                                state.snapshot.active_floor = None;
                                state.snapshot.has_wallpaper_backup = false;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::RestoreWallpaper));
                                repaint = true;
                                return;
                            }
                            for slot in 0..5 {
                                if pt_in_rect(floor_card_rect(slot), x, y) {
                                    let floor_idx = state.active_floor_tab * 5 + slot;
                                    state.snapshot.active_floor = Some(floor_idx);
                                    state.snapshot.has_wallpaper_backup = true;
                                    pending_action = Some((Rc::clone(&state.callback), SettingsAction::ApplyFloorWallpaper(floor_idx)));
                                    repaint = true;
                                    return;
                                }
                            }
                        }
                        _ => {
                            if pt_in_rect(start_broom_btn_rect(), x, y) {
                                let locked = !state.snapshot.is_paid
                                    && state.snapshot.broom_uses_used
                                        >= crate::supabase_config::MAX_FREE_BROOM_SWEEPS;
                                if !locked {
                                    state.snapshot.broom_enabled = true;
                                    hide_after = true;
                                }
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::StartBroomSweep));
                                repaint = true;
                                return;
                            }
                            if state.snapshot.has_icons_backup && pt_in_rect(restore_icons_btn_rect(), x, y) {
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::RestoreIcons));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(broom_panel_rect(), x, y) {
                                state.snapshot.broom_enabled = !state.snapshot.broom_enabled;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetBroom(state.snapshot.broom_enabled)));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(dust_row_rect(), x, y) {
                                state.snapshot.dust_enabled = !state.snapshot.dust_enabled;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetDust(state.snapshot.dust_enabled)));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(visible_row_rect(), x, y) {
                                state.snapshot.rug_visible = !state.snapshot.rug_visible;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetVisible(state.snapshot.rug_visible)));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(autostart_row_rect(), x, y) {
                                state.snapshot.autostart = !state.snapshot.autostart;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetAutostart(state.snapshot.autostart)));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(rotate_row_rect(), x, y) {
                                state.snapshot.rotation = (state.snapshot.rotation + 1) % 4;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::RotateRug));
                                repaint = true;
                                return;
                            }
                            if pt_in_rect(anim_mode_realistic_rect(), x, y) {
                                if state.snapshot.animation_mode != AnimationMode::RealisticCloth {
                                    state.snapshot.animation_mode = AnimationMode::RealisticCloth;
                                    pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetAnimationMode(AnimationMode::RealisticCloth)));
                                    repaint = true;
                                }
                                return;
                            }
                            if pt_in_rect(anim_mode_classic_rect(), x, y) {
                                if state.snapshot.animation_mode != AnimationMode::Classic {
                                    state.snapshot.animation_mode = AnimationMode::Classic;
                                    pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetAnimationMode(AnimationMode::Classic)));
                                    repaint = true;
                                }
                                return;
                            }
                            #[cfg(not(feature = "store-msix"))]
                            if pt_in_rect(update_action_btn_rect(), x, y) {
                                match &state.snapshot.update_status {
                                    UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Error(_) => {
                                        state.snapshot.update_status = UpdateStatus::Checking;
                                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::CheckUpdates));
                                    }
                                    UpdateStatus::Available(_) => {
                                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::StartUpdateDownload));
                                    }
                                    UpdateStatus::Downloading { .. } => {
                                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::CancelUpdateDownload));
                                    }
                                    UpdateStatus::ReadyToInstall { .. } => {
                                        state.snapshot.update_status = UpdateStatus::Installing;
                                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::InstallReadyUpdate));
                                    }
                                    UpdateStatus::Checking | UpdateStatus::Installing => {}
                                }
                                repaint = true;
                                return;
                            }
                            #[cfg(not(feature = "store-msix"))]
                            if has_update_notes(&state.snapshot.update_status) && pt_in_rect(update_notes_btn_rect(), x, y) {
                                state.show_update_notes = true;
                                repaint = true;
                                return;
                            }
                        }
                    }

                    if pt_in_rect(show_rug_btn_rect(), x, y) {
                        state.snapshot.rug_visible = true;
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::ShowRugAndClose));
                        hide_after = true;
                        repaint = true;
                        return;
                    }
                    if pt_in_rect(center_btn_rect(), x, y) {
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::CenterRug));
                        return;
                    }
                    if pt_in_rect(flatten_btn_rect(), x, y) {
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::Flatten));
                        return;
                    }
                    if pt_in_rect(quit_btn_rect(), x, y) {
                        pending_action = Some((Rc::clone(&state.callback), SettingsAction::QuitApp));
                        hide_after = true;
                        return;
                    }
                    if pt_in_rect(privacy_link_rect(), x, y) {
                        open_privacy = true;
                        return;
                    }
                }
            });

            if need_capture {
                SetCapture(hwnd);
            }
            if need_resize_timer {
                let _ = SetTimer(hwnd, TIMER_HOLD_RESIZE, 45, None);
            }
            if open_privacy {
                let wverb = wide("open");
                let wurl = wide(crate::supabase_config::PRIVACY_POLICY_URL);
                let _ = ShellExecuteW(
                    hwnd,
                    PCWSTR(wverb.as_ptr()),
                    PCWSTR(wurl.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            }
            if let Some((cb, act)) = pending_action {
                cb(act);
            }
            if repaint {
                let _ = InvalidateRect(hwnd, None, false);
            }
            if hide_after {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_HOLD_RESIZE {
                let mut repaint = false;
                let mut pending_action: Option<(Rc<dyn Fn(SettingsAction)>, SettingsAction)> = None;
                SETTINGS.with(|s| {
                    if let Some(state) = s.borrow_mut().as_mut() {
                        if let Some(dir) = state.holding_resize {
                            let next =
                                (state.snapshot.scale + (dir as f32) * 0.032).clamp(0.55, 1.55);
                            if (next - state.snapshot.scale).abs() > 0.0005 {
                                state.snapshot.scale = next;
                                pending_action = Some((Rc::clone(&state.callback), SettingsAction::SetScale(next)));
                                repaint = true;
                            }
                        }
                    }
                });
                if let Some((cb, act)) = pending_action {
                    cb(act);
                }
                if repaint {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 as i16) as i32;
            let y = ((lparam.0 >> 16) as i16) as i32;
            let mut repaint = false;
            let mut need_track_leave = false;
            let mut pending_action: Option<(Rc<dyn Fn(SettingsAction)>, SettingsAction)> = None;
            SETTINGS.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    if !state.tracking_leave {
                        state.tracking_leave = true;
                        need_track_leave = true;
                    }
                    if let Some(sid) = state.dragging_slider {
                        let act = update_slider_from_x(state, sid, x);
                        pending_action = Some((Rc::clone(&state.callback), act));
                        repaint = true;
                    } else {
                        let can_restore = state.snapshot.active_floor.is_some()
                            || state.snapshot.has_wallpaper_backup;
                        let new_hover = hit_test_hover(
                            x,
                            y,
                            state.active_nav_tab,
                            can_restore,
                            state.snapshot.has_icons_backup,
                            #[cfg(not(feature = "store-msix"))]
                            has_update_notes(&state.snapshot.update_status),
                            #[cfg(not(feature = "store-msix"))]
                            state.show_update_notes,
                        );
                        if new_hover != state.hover {
                            state.hover = new_hover;
                            repaint = true;
                        }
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
                if TrackMouseEvent(&mut tme).is_err() {
                    SETTINGS.with(|s| {
                        if let Ok(mut g) = s.try_borrow_mut() {
                            if let Some(state) = g.as_mut() {
                                state.tracking_leave = false;
                            }
                        }
                    });
                }
            }
            if let Some((cb, act)) = pending_action {
                cb(act);
            }
            if repaint {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            let mut repaint = false;
            SETTINGS.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    state.tracking_leave = false;
                    if state.hover != HoverTarget::None {
                        state.hover = HoverTarget::None;
                        repaint = true;
                    }
                }
            });
            if repaint {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let _ = KillTimer(hwnd, TIMER_HOLD_RESIZE);
            let mut repaint = false;
            SETTINGS.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    state.dragging_slider = None;
                    if state.holding_resize.is_some() {
                        state.holding_resize = None;
                        repaint = true;
                    }
                }
            });
            if repaint {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn init_settings_window(
    initial: SettingsSnapshot,
    callback: impl Fn(SettingsAction) + 'static,
) {
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap();
        let cls = wide("UnderTheRugSettingsWnd");
        let app_icon = LoadIconW(hinstance, PCWSTR(1usize as *const u16)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinstance.into(),
            hIcon: app_icon,
            hIconSm: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let wx = (sx - WIN_W) / 2;
        let wy = (sy - WIN_H) / 2;

        let title = wide("تحت السجادة — الإعدادات");
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            wx,
            wy,
            WIN_W,
            WIN_H,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        )
        .expect("Create settings window failed");

        let light: i32 = 0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &light as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            std::mem::size_of_val(&corner) as u32,
        );

        let mem_dc = CreateCompatibleDC(HDC::default());
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIN_W,
                biHeight: -WIN_H,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib_bitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .expect("Settings DIB failed");
        SelectObject(mem_dc, dib_bitmap);

        let thumbs: Vec<RgbaImage> = RUG_TEXTURES
            .iter()
            .map(|bytes| decode_image_bgra(bytes, 140, 84, true))
            .collect();
        let floor_thumbs: Vec<RgbaImage> = FLOOR_TEXTURES
            .iter()
            .map(|bytes| decode_image_bgra(bytes, 106, 128, false))
            .collect();
        let logo = decode_image_bgra(APP_LOGO_BYTES, 26, 26, false);
        let active_floor_tab = match initial.active_floor {
            Some(f) if f >= 5 => 1,
            _ => 0,
        };

        SETTINGS.with(|s| {
            *s.borrow_mut() = Some(SettingsState {
                hwnd,
                snapshot: initial,
                active_nav_tab: 0,
                active_floor_tab,
                thumbs,
                floor_thumbs,
                logo,
                mem_dc,
                dib_bitmap,
                dib_bits: bits as *mut u8,
                dragging_slider: None,
                holding_resize: None,
                hover: HoverTarget::None,
                tracking_leave: false,
                #[cfg(not(feature = "store-msix"))]
                show_update_notes: false,
                callback: Rc::new(callback),
            });
        });
    }
}

pub fn show_settings_window() {
    let target = SETTINGS.with(|s| s.borrow().as_ref().map(|state| state.hwnd));
    if let Some(hwnd) = target {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

#[allow(dead_code)]
pub fn hide_settings_window() {
    SETTINGS.with(|s| {
        if let Some(state) = s.borrow().as_ref() {
            unsafe {
                let _ = ShowWindow(state.hwnd, SW_HIDE);
            }
        }
    });
}

pub fn sync_settings_scale(scale: f32) {
    SETTINGS.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            if state.dragging_slider == Some(0) || state.holding_resize.is_some() {
                return;
            }
            if (state.snapshot.scale - scale).abs() > 0.004 {
                state.snapshot.scale = scale;
                unsafe {
                    let _ = InvalidateRect(state.hwnd, None, false);
                }
            }
        }
    });
}

pub fn sync_settings_subscription(is_paid: bool, sub_label: String) {
    SETTINGS.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            if state.snapshot.is_paid != is_paid || state.snapshot.sub_label != sub_label {
                state.snapshot.is_paid = is_paid;
                state.snapshot.sub_label = sub_label;
                unsafe {
                    let _ = InvalidateRect(state.hwnd, None, false);
                }
            }
        }
    });
}

pub fn sync_settings_broom(
    broom_enabled: bool,
    broom_uses_used: u32,
    is_paid: bool,
    has_icons_backup: bool,
) {
    SETTINGS.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            if state.snapshot.broom_enabled != broom_enabled
                || state.snapshot.broom_uses_used != broom_uses_used
                || state.snapshot.is_paid != is_paid
                || state.snapshot.has_icons_backup != has_icons_backup
            {
                state.snapshot.broom_enabled = broom_enabled;
                state.snapshot.broom_uses_used = broom_uses_used;
                state.snapshot.is_paid = is_paid;
                state.snapshot.has_icons_backup = has_icons_backup;
                unsafe {
                    let _ = InvalidateRect(state.hwnd, None, false);
                }
            }
        }
    });
}

#[cfg(not(feature = "store-msix"))]
pub fn sync_settings_update(status: UpdateStatus) {
    SETTINGS.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            if !has_update_notes(&status) {
                state.show_update_notes = false;
            }
            if state.snapshot.update_status != status {
                state.snapshot.update_status = status;
                unsafe {
                    let _ = InvalidateRect(state.hwnd, None, false);
                }
            }
        }
    });
}

pub fn cleanup_settings_resources() {
    SETTINGS.with(|s| {
        if let Some(state) = s.borrow_mut().take() {
            unsafe {
                let _ = ShowWindow(state.hwnd, SW_HIDE);
                let _ = DestroyWindow(state.hwnd);
                let _ = DeleteObject(state.dib_bitmap);
                let _ = DeleteDC(state.mem_dc);
            }
        }
    });
}
