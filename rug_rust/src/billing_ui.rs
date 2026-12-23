use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_RIGHT, DT_RTLREADING,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, EndPaint, HBITMAP, HBRUSH,
    HDC, HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkColor, SetTextColor,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, GetWindowTextLengthW,
    GetWindowTextW, HMENU, HTCAPTION, IDC_ARROW, IDC_HAND, IsIconic, KillTimer, LoadCursorW,
    LoadIconW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SW_SHOWNORMAL, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos,
    SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_CTLCOLOREDIT,
    WM_DROPFILES, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCLBUTTONDOWN,
    WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_CHILD, WS_EX_APPWINDOW,
    WS_EX_LEFT, WS_EX_RIGHT, WS_EX_RTLREADING, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
};

use crate::device_security::is_local_egypt_environment;
use crate::supabase_client::{EntitlementInfo, ManualRegionInfo, encode_receipt_image};
use crate::supabase_config::{
    EG_TRANSFER_NUMBER, MAX_FREE_LIFTS, PLAN_PRICE_EGP, PLAN_PRICE_USD, TELEGRAM_SUPPORT_HANDLE,
};
use crate::ui_draw::{
    RgbaImage, blit_rounded_image_wh, draw_aa_circle_wh, draw_aa_round_rect_wh, draw_label,
    draw_window_border, fill_dark_background, pt_in_rect, rgb, wide,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WIN_W: i32 = 480;
const WIN_H: i32 = 640;

const TIMER_POLL_UPGRADE: usize = 10;
const TIMER_TOAST: usize = 11;

const ES_LEFT: u32 = 0x0000;
const ES_RIGHT: u32 = 0x0002;
const ES_MULTILINE: u32 = 0x0004;
const ES_PASSWORD: u32 = 0x0020;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_WANTRETURN: u32 = 0x1000;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const WHATSAPP_SUPPORT_URL: &str =
    "https://wa.me/201065221624?text=%D9%85%D8%B1%D8%AD%D8%A8%D8%A7%D9%8B%D8%8C%20%D8%A3%D9%88%D8%AF%20%D8%A7%D9%84%D8%AA%D9%88%D8%A7%D8%B5%D9%84%20%D9%85%D8%B9%D9%83";

#[derive(Clone, Copy, PartialEq, Eq)]
enum BillingView {
    Auth,
    Payment,
    FreeRequest,
    PaidSuccess,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthMode {
    SignIn,
    SignUp,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PayTab {
    Egypt,
    International,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManualMethod {
    InstaPay,
    VodafoneCash,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    Close,
    Minimize,
    AuthTabSignIn,
    AuthTabSignUp,
    AuthSubmit,
    AuthSupportLink,
    SavedEmail(usize),
    LogoutBtn,
    PayTabEgypt,
    PayTabIntl,
    CopyNumberBtn,
    MethodInstaPay,
    MethodVodafone,
    FreeReqTrigger,
    EgNext1,
    EgPrev2,
    EgNext2,
    EgPrev3,
    EgStepJump(u8),
    IntlStepJump(u8),
    PasteBtn,
    UploadBox,
    EgSubmit,
    IntlNext1,
    IntlPrev2,
    IntlConfirm,
    FreeCancel,
    FreeNext1,
    FreePrev2,
    FreeSend,
    BannedContact,
    RefreshStatusBtn,
    PaidCloseBtn,
    SupportFooter,
}

pub enum BillingAction {
    SignIn {
        email: String,
        password: String,
    },
    SignUp {
        email: String,
        password: String,
        full_name: String,
    },
    SignOut,
    RefreshStatus,
    CreatePolarCheckout,
    SubmitManualPayment {
        payment_method: String,
        sender_identifier: String,
        receipt_base64: String,
    },
}

struct BillingState {
    hwnd: HWND,
    mem_dc: HDC,
    dib_bitmap: HBITMAP,
    dib_bits: *mut u8,
    edit_font: HFONT,
    edit_bg_brush: HBRUSH,
    logo: RgbaImage,

    // Native Win32 EDIT controls
    name_edit: HWND,
    email_edit: HWND,
    pass_edit: HWND,
    sender_edit: HWND,
    reason_edit: HWND,

    view: BillingView,
    auth_mode: AuthMode,
    pay_tab: PayTab,
    eg_step: u8,
    intl_step: u8,
    free_step: u8,
    manual_method: ManualMethod,

    accent: [u8; 3],
    lifts_used: u32,
    saved_emails: Vec<String>,
    entitlement: Option<EntitlementInfo>,
    region: ManualRegionInfo,

    auth_busy: bool,
    auth_msg: Option<(String, bool)>, // (text, is_error)
    pay_busy: bool,
    pay_msg: Option<(String, bool)>,
    awaiting_checkout: bool,
    poll_ticks: u32,
    toast_msg: Option<String>,

    receipt_base64: String,
    receipt_label: String,
    receipt_preview: Option<RgbaImage>,

    hover: HoverTarget,
    tracking_leave: bool,
    callback: Box<dyn Fn(BillingAction)>,
}

thread_local! {
    static BILLING: RefCell<Option<BillingState>> = const { RefCell::new(None) };
}

fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

fn close_rect() -> RECT {
    r(16, 16, 48, 48)
}

fn minimize_rect() -> RECT {
    r(54, 16, 86, 48)
}

fn auth_tab_signin_rect() -> RECT {
    r(242, 140, 440, 174)
}

fn auth_tab_signup_rect() -> RECT {
    r(40, 140, 238, 174)
}

fn saved_email_chip_rect(idx: usize) -> RECT {
    if idx == 0 {
        r(244, 248, 444, 272)
    } else {
        r(36, 248, 236, 272)
    }
}

fn auth_submit_rect(mode: AuthMode) -> RECT {
    if mode == AuthMode::SignUp {
        r(36, 434, 444, 476)
    } else {
        r(36, 402, 444, 444)
    }
}

fn auth_support_rect(mode: AuthMode) -> RECT {
    if mode == AuthMode::SignUp {
        r(36, 488, 444, 524)
    } else {
        r(36, 458, 444, 494)
    }
}

fn logout_btn_rect() -> RECT {
    r(26, 80, 88, 106)
}

fn pay_tab_egypt_rect() -> RECT {
    r(242, 206, 452, 240)
}

fn pay_tab_intl_rect() -> RECT {
    r(28, 206, 238, 240)
}

fn pay_top_y(is_egypt: bool) -> i32 {
    if is_egypt { 250 } else { 208 }
}

fn copy_num_rect(top_y: i32) -> RECT {
    r(38, top_y + 92, 122, top_y + 124)
}

fn method_instapay_rect(top_y: i32) -> RECT {
    r(244, top_y + 150, 456, top_y + 186)
}

fn method_vodafone_rect(top_y: i32) -> RECT {
    r(24, top_y + 150, 234, top_y + 186)
}

fn free_req_trigger_rect(top_y: i32) -> RECT {
    r(24, top_y + 202, 224, top_y + 252)
}

fn eg_next1_rect(top_y: i32) -> RECT {
    r(236, top_y + 202, 456, top_y + 252)
}

fn eg_prev2_rect(top_y: i32) -> RECT {
    r(24, top_y + 160, 128, top_y + 204)
}

fn eg_next2_rect(top_y: i32) -> RECT {
    r(140, top_y + 160, 456, top_y + 204)
}

fn paste_btn_rect(top_y: i32) -> RECT {
    r(24, top_y + 42, 114, top_y + 68)
}

fn upload_box_rect(top_y: i32) -> RECT {
    r(24, top_y + 74, 456, top_y + 196)
}

fn eg_prev3_rect(top_y: i32) -> RECT {
    r(24, top_y + 244, 128, top_y + 288)
}

fn eg_submit_rect(top_y: i32) -> RECT {
    r(140, top_y + 244, 456, top_y + 288)
}

fn intl_next1_rect(top_y: i32) -> RECT {
    r(24, top_y + 202, 456, top_y + 248)
}

fn intl_prev2_rect(top_y: i32) -> RECT {
    r(24, top_y + 162, 128, top_y + 208)
}

fn intl_confirm_rect(top_y: i32) -> RECT {
    r(140, top_y + 162, 456, top_y + 208)
}

fn banned_contact_rect(top_y: i32) -> RECT {
    r(48, top_y + 116, 432, top_y + 158)
}

fn refresh_status_rect(top_y: i32) -> RECT {
    r(140, top_y + 120, 340, top_y + 160)
}

fn free_cancel_rect() -> RECT {
    r(40, 212, 146, 254)
}

fn free_next1_rect() -> RECT {
    r(158, 212, 440, 254)
}

fn free_prev2_rect() -> RECT {
    r(40, 286, 146, 328)
}

fn free_send_rect() -> RECT {
    r(158, 286, 440, 328)
}

fn paid_close_rect() -> RECT {
    r(44, 366, 436, 412)
}

fn support_footer_rect() -> RECT {
    r(64, WIN_H - 42, WIN_W - 64, WIN_H - 12)
}

fn open_external_url(hwnd: HWND, url: &str) {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return;
    }
    let wverb = wide("open");
    let wurl = wide(trimmed);
    unsafe {
        let _ = ShellExecuteW(
            hwnd,
            PCWSTR(wverb.as_ptr()),
            PCWSTR(wurl.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn copy_text_to_clipboard(hwnd: HWND, text: &str) -> bool {
    let wtext = wide(text);
    let bytes_len = wtext.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wtext.as_ptr(), ptr, wtext.len());
        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

fn read_clipboard_image_bytes(hwnd: HWND) -> Option<(Vec<u8>, String)> {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let mut result: Option<(Vec<u8>, String)> = None;

        if IsClipboardFormatAvailable(CF_DIB).is_ok() {
            if let Ok(h) = GetClipboardData(CF_DIB) {
                let hglob = HGLOBAL(h.0);
                let sz = GlobalSize(hglob);
                if sz >= std::mem::size_of::<BITMAPINFOHEADER>() {
                    let ptr = GlobalLock(hglob) as *const u8;
                    if !ptr.is_null() {
                        let dib = std::slice::from_raw_parts(ptr, sz);
                        let hdr = &*(ptr as *const BITMAPINFOHEADER);
                        let hdr_size = hdr.biSize as usize;
                        let color_used = if hdr.biClrUsed > 0 {
                            hdr.biClrUsed as usize
                        } else if hdr.biBitCount <= 8 {
                            1usize << hdr.biBitCount
                        } else if hdr.biCompression == 3 {
                            // BI_BITFIELDS has 3 DWORD masks
                            3
                        } else {
                            0
                        };
                        let pixel_offset = 14 + hdr_size + color_used * 4;
                        let total_size = 14 + dib.len();
                        let mut bmp = Vec::with_capacity(total_size);
                        bmp.extend_from_slice(b"BM");
                        bmp.extend_from_slice(&(total_size as u32).to_le_bytes());
                        bmp.extend_from_slice(&0u16.to_le_bytes());
                        bmp.extend_from_slice(&0u16.to_le_bytes());
                        bmp.extend_from_slice(&(pixel_offset as u32).to_le_bytes());
                        bmp.extend_from_slice(dib);
                        let _ = GlobalUnlock(hglob);
                        result = Some((bmp, "صورة ملصوقة من الحافظة".to_string()));
                    }
                }
            }
        } else if IsClipboardFormatAvailable(CF_HDROP).is_ok() {
            if let Ok(h) = GetClipboardData(CF_HDROP) {
                let hdrop = HDROP(h.0);
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
                if count > 0 {
                    let mut buf = vec![0u16; 520];
                    let len = DragQueryFileW(hdrop, 0, Some(&mut buf));
                    if len > 0 {
                        let path_str = String::from_utf16_lossy(&buf[..len as usize]);
                        if let Ok(bytes) = std::fs::read(&path_str) {
                            let name = Path::new(&path_str)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("receipt.jpg")
                                .to_string();
                            result = Some((bytes, name));
                        }
                    }
                }
            }
        }

        let _ = CloseClipboard();
        result
    }
}

fn open_receipt_file_dialog(hwnd: HWND) -> Option<(Vec<u8>, String)> {
    let filter: Vec<u16> = "Images (*.jpg;*.jpeg;*.png;*.webp)\0*.jpg;*.jpeg;*.png;*.webp\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut file_buf = vec![0u16; 520];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            let path_str = String::from_utf16_lossy(&file_buf[..end]);
            let bytes = std::fs::read(&path_str).ok()?;
            let name = Path::new(&path_str)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("receipt.jpg")
                .to_string();
            return Some((bytes, name));
        }
    }
    None
}

fn percent_encode_utf8(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            b'\n' => out.push_str("%0A"),
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

fn read_edit_text(edit: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(edit);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 2];
        let got = GetWindowTextW(edit, &mut buf);
        String::from_utf16_lossy(&buf[..got as usize]).trim().to_string()
    }
}

fn set_edit_text(edit: HWND, val: &str) {
    let w = wide(val);
    unsafe {
        let _ = SetWindowTextW(edit, PCWSTR(w.as_ptr()));
    }
}

unsafe fn position_edit(edit: HWND, rect: RECT, show: bool) {
    if show {
        let _ = SetWindowPos(
            edit,
            HWND::default(),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
        );
        let _ = ShowWindow(edit, SW_SHOW);
    } else {
        let _ = ShowWindow(edit, SW_HIDE);
    }
}

#[derive(Clone, Copy)]
struct EditLayout {
    edits: [HWND; 5],
    show: [bool; 5],
    rects: [RECT; 5],
}

fn compute_edit_layout(st: &BillingState) -> EditLayout {
    let is_auth = st.view == BillingView::Auth;
    let show_name = is_auth && st.auth_mode == AuthMode::SignUp;
    let show_email = is_auth;
    let show_pass = is_auth;

    let mismatch = st
        .entitlement
        .as_ref()
        .map(|e| e.device_mismatch)
        .unwrap_or(false);
    let can_show_eg_form = st.view == BillingView::Payment
        && !mismatch
        && st.pay_tab == PayTab::Egypt
        && !st.region.is_banned
        && !st.region.has_pending
        && !st.region.rate_limited;
    let show_sender = can_show_eg_form && st.eg_step == 2;
    let show_reason = st.view == BillingView::FreeRequest && st.free_step == 2;

    let top_y = pay_top_y(st.region.is_egypt);

    let email_box = if st.auth_mode == AuthMode::SignUp {
        r(46, 281, 434, 303)
    } else {
        r(46, 215, 434, 237)
    };
    let pass_box = if st.auth_mode == AuthMode::SignUp {
        r(46, 347, 434, 369)
    } else {
        r(46, 309, 434, 331)
    };

    EditLayout {
        edits: [
            st.name_edit,
            st.email_edit,
            st.pass_edit,
            st.sender_edit,
            st.reason_edit,
        ],
        show: [show_name, show_email, show_pass, show_sender, show_reason],
        rects: [
            r(46, 215, 434, 237),
            email_box,
            pass_box,
            r(36, top_y + 115, 444, top_y + 137),
            r(48, 152, 432, 266),
        ],
    }
}

unsafe fn apply_edit_layout(layout: EditLayout) {
    for i in 0..5 {
        position_edit(layout.edits[i], layout.rects[i], layout.show[i]);
    }
}

unsafe fn sync_edit_controls(st: &BillingState) {
    apply_edit_layout(compute_edit_layout(st));
}

fn apply_selected_receipt(st: &mut BillingState, raw_bytes: &[u8], name: &str) {
    match encode_receipt_image(raw_bytes) {
        Ok((data_url, tw, th, bgra)) => {
            st.receipt_base64 = data_url;
            st.receipt_label = name.to_string();
            st.receipt_preview = Some(RgbaImage {
                width: tw as i32,
                height: th as i32,
                bgra,
            });
            st.pay_msg = None;
        }
        Err(err) => {
            st.receipt_base64.clear();
            st.receipt_preview = None;
            st.receipt_label = "اضغط لاختيار صورة الإيصال (JPG / PNG / WebP)".to_string();
            st.pay_msg = Some((err, true));
        }
    }
}

fn hit_test(st: &BillingState, x: i32, y: i32) -> HoverTarget {
    if pt_in_rect(close_rect(), x, y) {
        return HoverTarget::Close;
    }
    if pt_in_rect(minimize_rect(), x, y) {
        return HoverTarget::Minimize;
    }
    if pt_in_rect(support_footer_rect(), x, y) {
        return HoverTarget::SupportFooter;
    }

    match st.view {
        BillingView::Auth => {
            if pt_in_rect(auth_tab_signin_rect(), x, y) {
                return HoverTarget::AuthTabSignIn;
            }
            if pt_in_rect(auth_tab_signup_rect(), x, y) {
                return HoverTarget::AuthTabSignUp;
            }
            if st.auth_mode == AuthMode::SignIn {
                for i in 0..st.saved_emails.len().min(2) {
                    if pt_in_rect(saved_email_chip_rect(i), x, y) {
                        return HoverTarget::SavedEmail(i);
                    }
                }
            }
            if pt_in_rect(auth_submit_rect(st.auth_mode), x, y) {
                return HoverTarget::AuthSubmit;
            }
            if pt_in_rect(auth_support_rect(st.auth_mode), x, y) {
                return HoverTarget::AuthSupportLink;
            }
        }
        BillingView::Payment => {
            if pt_in_rect(logout_btn_rect(), x, y) {
                return HoverTarget::LogoutBtn;
            }
            let mismatch = st
                .entitlement
                .as_ref()
                .map(|e| e.device_mismatch)
                .unwrap_or(false);
            if mismatch {
                return HoverTarget::None;
            }
            if st.region.is_egypt {
                if pt_in_rect(pay_tab_egypt_rect(), x, y) {
                    return HoverTarget::PayTabEgypt;
                }
                if pt_in_rect(pay_tab_intl_rect(), x, y) {
                    return HoverTarget::PayTabIntl;
                }
            }
            let top_y = pay_top_y(st.region.is_egypt);
            if st.pay_tab == PayTab::Egypt {
                if st.region.is_banned {
                    if pt_in_rect(banned_contact_rect(top_y), x, y) {
                        return HoverTarget::BannedContact;
                    }
                } else if st.region.has_pending || st.region.rate_limited {
                    if pt_in_rect(refresh_status_rect(top_y), x, y) {
                        return HoverTarget::RefreshStatusBtn;
                    }
                } else {
                    let eg_pills = [
                        (r(318, top_y, 456, top_y + 28), 1u8),
                        (r(171, top_y, 309, top_y + 28), 2u8),
                        (r(24, top_y, 162, top_y + 28), 3u8),
                    ];
                    for (pr, idx) in eg_pills {
                        if idx < st.eg_step && pt_in_rect(pr, x, y) {
                            return HoverTarget::EgStepJump(idx);
                        }
                    }
                    match st.eg_step {
                        1 => {
                            if pt_in_rect(copy_num_rect(top_y), x, y) {
                                return HoverTarget::CopyNumberBtn;
                            }
                            if pt_in_rect(method_instapay_rect(top_y), x, y) {
                                return HoverTarget::MethodInstaPay;
                            }
                            if pt_in_rect(method_vodafone_rect(top_y), x, y) {
                                return HoverTarget::MethodVodafone;
                            }
                            if pt_in_rect(free_req_trigger_rect(top_y), x, y) {
                                return HoverTarget::FreeReqTrigger;
                            }
                            if pt_in_rect(eg_next1_rect(top_y), x, y) {
                                return HoverTarget::EgNext1;
                            }
                        }
                        2 => {
                            if pt_in_rect(eg_prev2_rect(top_y), x, y) {
                                return HoverTarget::EgPrev2;
                            }
                            if pt_in_rect(eg_next2_rect(top_y), x, y) {
                                return HoverTarget::EgNext2;
                            }
                        }
                        _ => {
                            if pt_in_rect(paste_btn_rect(top_y), x, y) {
                                return HoverTarget::PasteBtn;
                            }
                            if pt_in_rect(upload_box_rect(top_y), x, y) {
                                return HoverTarget::UploadBox;
                            }
                            if pt_in_rect(eg_prev3_rect(top_y), x, y) {
                                return HoverTarget::EgPrev3;
                            }
                            if pt_in_rect(eg_submit_rect(top_y), x, y) {
                                return HoverTarget::EgSubmit;
                            }
                        }
                    }
                }
            } else {
                if st.intl_step > 1 && pt_in_rect(r(244, top_y, 456, top_y + 28), x, y) {
                    return HoverTarget::IntlStepJump(1);
                }
                match st.intl_step {
                    1 => {
                        if pt_in_rect(intl_next1_rect(top_y), x, y) {
                            return HoverTarget::IntlNext1;
                        }
                    }
                    _ => {
                        if pt_in_rect(intl_prev2_rect(top_y), x, y) {
                            return HoverTarget::IntlPrev2;
                        }
                        if pt_in_rect(intl_confirm_rect(top_y), x, y) {
                            return HoverTarget::IntlConfirm;
                        }
                    }
                }
            }
        }
        BillingView::FreeRequest => {
            if st.free_step == 1 {
                if pt_in_rect(free_cancel_rect(), x, y) {
                    return HoverTarget::FreeCancel;
                }
                if pt_in_rect(free_next1_rect(), x, y) {
                    return HoverTarget::FreeNext1;
                }
            } else {
                if pt_in_rect(free_prev2_rect(), x, y) {
                    return HoverTarget::FreePrev2;
                }
                if pt_in_rect(free_send_rect(), x, y) {
                    return HoverTarget::FreeSend;
                }
            }
        }
        BillingView::PaidSuccess => {
            if pt_in_rect(logout_btn_rect(), x, y) {
                return HoverTarget::LogoutBtn;
            }
            if pt_in_rect(paid_close_rect(), x, y) {
                return HoverTarget::PaidCloseBtn;
            }
        }
    }
    HoverTarget::None
}

fn draw_box(
    buf: &mut [u8],
    rc: RECT,
    radius: f32,
    top: [u8; 3],
    bot: [u8; 3],
    border: Option<([u8; 3], f32)>,
    shadow: Option<([u8; 3], f32, f32)>,
) {
    draw_aa_round_rect_wh(buf, WIN_W, WIN_H, rc, radius, top, bot, border, shadow);
}

unsafe fn paint_billing(hwnd: HWND, st: &BillingState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let buf = std::slice::from_raw_parts_mut(st.dib_bits, (WIN_W * WIN_H * 4) as usize);
    let accent = st.accent;
    let accent_col = rgb(18, 21, 30);

    fill_dark_background(buf, WIN_W, WIN_H, accent);

    // Clean Gemini 3-color header
    draw_aa_circle_wh(buf, WIN_W, WIN_H, (WIN_W - 38) as f32, 34.0, 19.0, [255, 255, 255], Some(([224, 230, 240], 1.0)), 0.05);
    blit_rounded_image_wh(buf, WIN_W, WIN_H, r(WIN_W - 51, 21, WIN_W - 25, 47), 6.0, &st.logo);

    let cb = close_rect();
    let ch = st.hover == HoverTarget::Close;
    draw_aa_circle_wh(
        buf,
        WIN_W,
        WIN_H,
        (cb.left + cb.right) as f32 * 0.5,
        (cb.top + cb.bottom) as f32 * 0.5,
        16.0,
        if ch { [232, 240, 254] } else { [255, 255, 255] },
        Some((if ch { [190, 214, 251] } else { [224, 230, 240] }, 1.0)),
        0.04,
    );

    let mb = minimize_rect();
    let mh = st.hover == HoverTarget::Minimize;
    draw_aa_circle_wh(
        buf,
        WIN_W,
        WIN_H,
        (mb.left + mb.right) as f32 * 0.5,
        (mb.top + mb.bottom) as f32 * 0.5,
        16.0,
        if mh { [239, 242, 248] } else { [255, 255, 255] },
        Some(([230, 234, 242], 1.0)),
        0.06,
    );
    draw_box(
        buf,
        r(mb.left + 10, (mb.top + mb.bottom) / 2 - 1, mb.right - 10, (mb.top + mb.bottom) / 2 + 1),
        1.0,
        [18, 21, 30],
        [18, 21, 30],
        None,
        None,
    );

    let mdc = st.mem_dc;
    draw_label(
        mdc,
        "تحت السجادة — الاشتراك والتفعيل",
        r(96, 12, WIN_W - 68, 36),
        16,
        700,
        rgb(18, 21, 30),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    let sub = if st.lifts_used >= MAX_FREE_LIFTS
        && !st.entitlement.as_ref().map(|e| e.is_unlimited).unwrap_or(false)
    {
        format!(
            "خلصت الـ {} رفعات المجانية • فعّل السجادة مدى الحياة ({} ج.م / ${})",
            MAX_FREE_LIFTS, PLAN_PRICE_EGP, PLAN_PRICE_USD
        )
    } else {
        format!(
            "تفعيل مدى الحياة لجهاز واحد ({} ج.م داخل مصر أو ${} دولي)",
            PLAN_PRICE_EGP, PLAN_PRICE_USD
        )
    };
    draw_label(
        mdc,
        &sub,
        r(96, 35, WIN_W - 68, 54),
        11,
        400,
        rgb(124, 131, 148),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "✕",
        cb,
        12,
        700,
        if ch { rgb(66, 133, 244) } else { rgb(18, 21, 30) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );

    match st.view {
        BillingView::Auth => paint_auth_view(buf, mdc, st, accent, accent_col),
        BillingView::Payment => paint_payment_view(buf, mdc, st, accent),
        BillingView::FreeRequest => paint_free_request_view(buf, mdc, st),
        BillingView::PaidSuccess => paint_paid_view(buf, mdc, st, accent),
    }

    // Footer divider & support pill
    draw_box(buf, r(24, WIN_H - 50, WIN_W - 24, WIN_H - 49), 0.0, [226, 230, 238], [226, 230, 238], None, None);
    let sf = support_footer_rect();
    let sfh = st.hover == HoverTarget::SupportFooter;
    if sfh {
        draw_box(buf, sf, 12.0, [255, 255, 255], [255, 255, 255], Some(([224, 229, 238], 1.0)), None);
    }
    draw_label(
        mdc,
        "واجهتك أي مشكلة؟ تواصل معنا عبر واتساب",
        sf,
        11,
        600,
        if sfh { rgb(18, 21, 30) } else { rgb(124, 131, 148) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    draw_window_border(buf, WIN_W, WIN_H, [224, 229, 238]);

    // Replace remaining pastel green/rose/amber accents with strict 3-color Gemini palette
    if let Some(toast) = &st.toast_msg {
        let tr = r(36, WIN_H - 76, WIN_W - 36, WIN_H - 44);
        draw_box(
            buf,
            tr,
            14.0,
            [232, 240, 254],
            [232, 240, 254],
            Some(([190, 214, 251], 1.0)),
            Some(([18, 21, 30], 0.06, 6.5)),
        );
        draw_label(
            mdc,
            toast,
            tr,
            12,
            700,
            rgb(66, 133, 244),
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    let _ = BitBlt(hdc, 0, 0, WIN_W, WIN_H, mdc, 0, 0, SRCCOPY);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn paint_auth_view(
    buf: &mut [u8],
    mdc: HDC,
    st: &BillingState,
    _accent: [u8; 3],
    _accent_col: COLORREF,
) {
    let banner = r(24, 72, WIN_W - 24, 112);
    let exhausted = st.lifts_used >= MAX_FREE_LIFTS;
    draw_box(
        buf,
        banner,
        18.0,
        if exhausted { [235, 240, 248] } else { [255, 255, 255] },
        if exhausted { [235, 240, 248] } else { [255, 255, 255] },
        Some((if exhausted { [224, 230, 240] } else { [230, 234, 242] }, 1.0)),
        Some(([18, 21, 30], 0.04, 8.0)),
    );
    let banner_txt = if exhausted {
        format!(
            "تم استخدام الـ {} رفعات المجانية. سجّل دخولك أو أنشئ حساباً لفتح الدفع",
            MAX_FREE_LIFTS
        )
    } else {
        format!(
            "الرفعات المجانية المستخدمة: {} من {} — سجّل دخولك لحفظ رخصتك على هذا الجهاز",
            st.lifts_used, MAX_FREE_LIFTS
        )
    };
    draw_label(
        mdc,
        &banner_txt,
        banner,
        11,
        700,
        if exhausted { rgb(18, 21, 30) } else { rgb(18, 21, 30) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // Pure white Bento Card
    draw_box(
        buf,
        r(24, 124, WIN_W - 24, 540),
        22.0,
        [255, 255, 255],
        [253, 254, 255],
        Some(([230, 234, 242], 1.0)),
        Some(([18, 21, 30], 0.06, 12.0)),
    );

    // Matte-black floating pill tab bar
    draw_box(
        buf,
        r(36, 136, 444, 178),
        21.0,
        [18, 21, 30],
        [18, 21, 30],
        None,
        None,
    );
    let ti = auth_tab_signin_rect();
    let tu = auth_tab_signup_rect();
    let active_in = st.auth_mode == AuthMode::SignIn;
    if active_in {
        draw_box(buf, ti, 17.0, [66, 133, 244], [66, 133, 244], None, None);
    } else if st.hover == HoverTarget::AuthTabSignIn {
        draw_box(buf, ti, 17.0, [36, 40, 48], [36, 40, 48], None, None);
    }
    if !active_in {
        draw_box(buf, tu, 17.0, [66, 133, 244], [66, 133, 244], None, None);
    } else if st.hover == HoverTarget::AuthTabSignUp {
        draw_box(buf, tu, 17.0, [36, 40, 48], [36, 40, 48], None, None);
    }
    draw_label(
        mdc,
        "تسجيل الدخول",
        ti,
        12,
        if active_in { 700 } else { 500 },
        if active_in { rgb(255, 255, 255) } else { rgb(184, 192, 210) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "حساب جديد",
        tu,
        12,
        if !active_in { 700 } else { 500 },
        if !active_in { rgb(255, 255, 255) } else { rgb(184, 192, 210) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    if st.auth_mode == AuthMode::SignUp {
        draw_label(
            mdc,
            "الاسم",
            r(36, 184, 444, 204),
            12,
            600,
            rgb(18, 21, 30),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_box(buf, r(36, 208, 444, 244), 11.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);

        draw_label(
            mdc,
            "البريد الإلكتروني",
            r(36, 250, 444, 270),
            12,
            600,
            rgb(18, 21, 30),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_box(buf, r(36, 274, 444, 310), 11.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);

        draw_label(
            mdc,
            "كلمة المرور (6 أحرف أو أكثر)",
            r(36, 316, 444, 336),
            12,
            600,
            rgb(18, 21, 30),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_box(buf, r(36, 340, 444, 376), 11.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);
    } else {
        draw_label(
            mdc,
            "البريد الإلكتروني",
            r(36, 184, 444, 204),
            12,
            600,
            rgb(18, 21, 30),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_box(buf, r(36, 208, 444, 244), 11.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);

        for (i, mail) in st.saved_emails.iter().take(2).enumerate() {
            let cr = saved_email_chip_rect(i);
            let hov = st.hover == HoverTarget::SavedEmail(i);
            draw_box(
                buf,
                cr,
                10.0,
                if hov { [234, 238, 246] } else { [245, 247, 251] },
                if hov { [234, 238, 246] } else { [245, 247, 251] },
                Some(([226, 230, 238], 1.0)),
                None,
            );
            draw_label(
                mdc,
                mail,
                cr,
                11,
                500,
                rgb(68, 76, 92),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        draw_label(
            mdc,
            "كلمة المرور",
            r(36, 278, 444, 298),
            12,
            600,
            rgb(18, 21, 30),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_box(buf, r(36, 302, 444, 338), 11.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);
    }

    if let Some((msg, is_err)) = &st.auth_msg {
        let mr = if st.auth_mode == AuthMode::SignUp {
            r(36, 384, 444, 426)
        } else {
            r(36, 348, 444, 394)
        };
        draw_box(
            buf,
            mr,
            12.0,
            if *is_err { [235, 240, 248] } else { [232, 240, 254] },
            if *is_err { [235, 240, 248] } else { [232, 240, 254] },
            Some((if *is_err { [224, 230, 240] } else { [190, 214, 251] }, 1.0)),
            None,
        );
        draw_label(
            mdc,
            msg,
            r(mr.left + 8, mr.top + 3, mr.right - 8, mr.bottom - 3),
            11,
            600,
            if *is_err { rgb(18, 21, 30) } else { rgb(66, 133, 244) },
            (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
        );
    }

    let sb = auth_submit_rect(st.auth_mode);
    let sh = st.hover == HoverTarget::AuthSubmit;
    draw_box(
        buf,
        sb,
        21.0,
        if sh { [51, 103, 214] } else { [18, 21, 30] },
        if sh { [51, 103, 214] } else { [18, 21, 30] },
        None,
        Some(([18, 21, 30], 0.14, 10.0)),
    );
    let btn_txt = if st.auth_busy {
        "جاري التنفيذ..."
    } else if st.auth_mode == AuthMode::SignUp {
        "إنشاء حساب مجاني"
    } else {
        "تسجيل الدخول"
    };
    draw_label(
        mdc,
        btn_txt,
        sb,
        13,
        700,
        rgb(255, 255, 255),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let sup = auth_support_rect(st.auth_mode);
    let suph = st.hover == HoverTarget::AuthSupportLink;
    draw_box(
        buf,
        sup,
        18.0,
        if suph { [214, 228, 252] } else { [232, 240, 254] },
        if suph { [214, 228, 252] } else { [232, 240, 254] },
        Some(([190, 214, 251], 1.0)),
        None,
    );
    draw_label(
        mdc,
        "تقدر تطلب حساب مجاني مني لو انت غير مقتدر تماماً",
        sup,
        11,
        700,
        rgb(66, 133, 244),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
}

unsafe fn paint_payment_view(
    buf: &mut [u8],
    mdc: HDC,
    st: &BillingState,
    _accent: [u8; 3],
) {
    // Account Bar
    draw_box(buf, r(24, 72, WIN_W - 24, 114), 18.0, [255, 255, 255], [255, 255, 255], Some(([230, 234, 242], 1.0)), Some(([18, 21, 30], 0.04, 8.0)));
    let lb = logout_btn_rect();
    let lh = st.hover == HoverTarget::LogoutBtn;
    draw_box(
        buf,
        lb,
        12.0,
        if lh { [226, 232, 243] } else { [235, 240, 248] },
        if lh { [226, 232, 243] } else { [235, 240, 248] },
        Some(([224, 230, 240], 1.0)),
        None,
    );
    draw_label(
        mdc,
        "خروج",
        lb,
        11,
        700,
        rgb(18, 21, 30),
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    let (dot_col, txt_col) = if let Some(ent) = &st.entitlement {
        if ent.device_mismatch {
            ([18, 21, 30], rgb(18, 21, 30))
        } else if ent.is_provisional {
            ([66, 133, 244], rgb(66, 133, 244))
        } else if ent.is_unlimited {
            ([66, 133, 244], rgb(66, 133, 244))
        } else {
            ([18, 21, 30], rgb(100, 108, 124))
        }
    } else {
        ([18, 21, 30], rgb(100, 108, 124))
    };
    draw_aa_circle_wh(buf, WIN_W, WIN_H, (WIN_W - 40) as f32, 102.0, 4.0, dot_col, None, 0.0);

    let email = st.entitlement.as_ref().map(|e| e.email.as_str()).unwrap_or("");
    let plan_txt = if let Some(ent) = &st.entitlement {
        if ent.device_mismatch {
            "مرتبط بجهاز آخر".to_string()
        } else if ent.is_provisional {
            format!("تفعيل مؤقت ({})", ent.provisional_remaining_ar)
        } else if ent.is_unlimited {
            "مدفوع • مدى الحياة".to_string()
        } else {
            format!("تجريبي ({}/{})", st.lifts_used, MAX_FREE_LIFTS)
        }
    } else {
        format!("تجريبي ({}/{})", st.lifts_used, MAX_FREE_LIFTS)
    };
    draw_label(
        mdc,
        email,
        r(96, 74, WIN_W - 36, 94),
        12,
        700,
        rgb(18, 21, 30),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
    );
    draw_label(
        mdc,
        &plan_txt,
        r(96, 93, WIN_W - 50, 112),
        11,
        600,
        txt_col,
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    // Pro Highlights
    draw_box(buf, r(24, 122, WIN_W - 24, 196), 18.0, [255, 255, 255], [255, 255, 255], Some(([230, 234, 242], 1.0)), Some(([18, 21, 30], 0.04, 8.0)));
    draw_label(
        mdc,
        "✓  رفع وطيّ السجادة بدون أي حدود مدى الحياة",
        r(34, 126, WIN_W - 34, 148),
        12,
        600,
        rgb(18, 21, 30),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        "✓  إزالة النص المنسوج من على السجادة فوراً عند التفعيل",
        r(34, 148, WIN_W - 34, 170),
        12,
        600,
        rgb(18, 21, 30),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );
    draw_label(
        mdc,
        &format!("✓  رخصة دائمة لجهاز واحد ({} رفعات مجانية • 8 ساعات مؤقت بمصر)", MAX_FREE_LIFTS),
        r(34, 170, WIN_W - 34, 192),
        11,
        500,
        rgb(100, 108, 124),
        (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
    );

    if st.entitlement.as_ref().map(|e| e.device_mismatch).unwrap_or(false) {
        draw_box(buf, r(24, 212, WIN_W - 24, 340), 18.0, [235, 240, 248], [235, 240, 248], Some(([224, 230, 240], 1.0)), None);
        draw_label(
            mdc,
            "هذا الحساب مرتبط بجهاز آخر بالفعل.\nالرخصة صالحة لجهاز واحد فقط — سجّل الخروج واستخدم الحساب الخاص بهذا الجهاز.",
            r(36, 224, WIN_W - 36, 328),
            13,
            700,
            rgb(18, 21, 30),
            (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
        );
        return;
    }

    if st.region.is_egypt {
        draw_box(buf, r(24, 202, WIN_W - 24, 244), 21.0, [18, 21, 30], [18, 21, 30], None, None);
        let pe = pay_tab_egypt_rect();
        let pi = pay_tab_intl_rect();
        let active_eg = st.pay_tab == PayTab::Egypt;
        if active_eg {
            draw_box(buf, pe, 17.0, [66, 133, 244], [66, 133, 244], None, None);
        } else if st.hover == HoverTarget::PayTabEgypt {
            draw_box(buf, pe, 17.0, [36, 40, 48], [36, 40, 48], None, None);
        }
        if !active_eg {
            draw_box(buf, pi, 17.0, [66, 133, 244], [66, 133, 244], None, None);
        } else if st.hover == HoverTarget::PayTabIntl {
            draw_box(buf, pi, 17.0, [36, 40, 48], [36, 40, 48], None, None);
        }
        draw_label(
            mdc,
            "الدفع داخل مصر",
            pe,
            12,
            if active_eg { 700 } else { 500 },
            if active_eg { rgb(255, 255, 255) } else { rgb(184, 192, 210) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_label(
            mdc,
            "دفع دولي (بطاقة)",
            pi,
            12,
            if !active_eg { 700 } else { 500 },
            if !active_eg { rgb(255, 255, 255) } else { rgb(184, 192, 210) },
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
    }

    let top_y = pay_top_y(st.region.is_egypt);

    if st.pay_tab == PayTab::Egypt {
        if st.region.is_banned {
            draw_box(buf, r(24, top_y + 10, WIN_W - 24, top_y + 178), 18.0, [235, 240, 248], [235, 240, 248], Some(([224, 230, 240], 1.0)), None);
            draw_label(
                mdc,
                "تم حظر هذا الجهاز مؤقتاً\nتجاوزت الحد الأقصى للمحاولات (3 محاولات). لرفع الحظر تواصل معنا:",
                r(36, top_y + 24, WIN_W - 36, top_y + 104),
                13,
                700,
                rgb(18, 21, 30),
                (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
            );
            let bc = banned_contact_rect(top_y);
            let bch = st.hover == HoverTarget::BannedContact;
            draw_box(buf, bc, 18.0, if bch { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
            draw_label(mdc, "تواصل معي لرفع الحظر (تيليجرام)", bc, 13, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
            return;
        }

        if st.region.has_pending || st.region.rate_limited {
            let is_rl = st.region.rate_limited;
            draw_box(
                buf,
                r(24, top_y + 10, WIN_W - 24, top_y + 180),
                18.0,
                if is_rl { [235, 240, 248] } else { [232, 240, 254] },
                if is_rl { [235, 240, 248] } else { [232, 240, 254] },
                Some((if is_rl { [224, 230, 240] } else { [190, 214, 251] }, 1.0)),
                None,
            );
            let txt = if is_rl {
                format!(
                    "يمكنك إرسال طلب تفعيل واحد فقط كل 10 دقائق من نفس الجهاز.\nيرجى المحاولة بعد {} دقيقة.",
                    st.region.retry_after_minutes.max(1)
                )
            } else {
                "لديك طلب تحويل قيد المراجعة اليدوية حالياً.\nسيتم تأكيد وتفعيل حسابك فور المراجعة على تيليجرام.".to_string()
            };
            draw_label(
                mdc,
                &txt,
                r(36, top_y + 22, WIN_W - 36, top_y + 108),
                13,
                700,
                if is_rl { rgb(18, 21, 30) } else { rgb(66, 133, 244) },
                (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
            );
            let rb = refresh_status_rect(top_y);
            let rh = st.hover == HoverTarget::RefreshStatusBtn;
            draw_box(buf, rb, 16.0, if rh { [239, 242, 248] } else { [255, 255, 255] }, [255, 255, 255], Some(([224, 229, 238], 1.0)), None);
            draw_label(mdc, "تحديث حالة الطلب", rb, 12, 700, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
            return;
        }

        // 3-step pills (RTL)
        let pills = [
            (r(318, top_y, 456, top_y + 28), "1. التحويل", 1u8),
            (r(171, top_y, 309, top_y + 28), "2. بياناتك", 2u8),
            (r(24, top_y, 162, top_y + 28), "3. الإيصال", 3u8),
        ];
        for (pr, lbl, idx) in pills {
            let act = st.eg_step == idx;
            let done = idx < st.eg_step;
            let hov = st.hover == HoverTarget::EgStepJump(idx);
            draw_box(
                buf,
                pr,
                14.0,
                if act {
                    [18, 21, 30]
                } else if done {
                    if hov { [214, 228, 252] } else { [232, 240, 254] }
                } else {
                    [255, 255, 255]
                },
                if act {
                    [18, 21, 30]
                } else if done {
                    [232, 240, 254]
                } else {
                    [255, 255, 255]
                },
                Some((if act { [18, 21, 30] } else if done { [190, 214, 251] } else { [230, 234, 242] }, 1.0)),
                None,
            );
            let disp = if done { format!("✓ {}", lbl) } else { lbl.to_string() };
            draw_label(
                mdc,
                &disp,
                pr,
                11,
                if act || done { 700 } else { 500 },
                if act {
                    rgb(255, 255, 255)
                } else if done {
                    rgb(66, 133, 244)
                } else {
                    rgb(124, 131, 148)
                },
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
        }

        match st.eg_step {
            1 => {
                draw_box(buf, r(24, top_y + 38, 456, top_y + 138), 18.0, [255, 255, 255], [255, 255, 255], Some(([230, 234, 242], 1.0)), Some(([18, 21, 30], 0.05, 8.0)));
                let dur = if st.region.duration_days == "lifetime" || st.region.duration_days == "0" {
                    "مدى الحياة".to_string()
                } else {
                    format!("{} يوم", st.region.duration_days)
                };
                draw_label(
                    mdc,
                    &format!("{} ج.م • اشتراك {} (جهاز واحد)", st.region.amount_egp, dur),
                    r(130, top_y + 46, 444, top_y + 70),
                    13,
                    700,
                    rgb(18, 21, 30),
                    (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
                );
                draw_box(buf, r(38, top_y + 48, 120, top_y + 70), 11.0, [232, 240, 254], [232, 240, 254], None, None);
                draw_label(mdc, "تفعيل فوري", r(38, top_y + 48, 120, top_y + 70), 11, 700, rgb(66, 133, 244), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
                draw_label(mdc, "حوّل على InstaPay أو محفظة إلكترونية:", r(130, top_y + 76, 444, top_y + 96), 11, 500, rgb(124, 131, 148), (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
                draw_label(mdc, EG_TRANSFER_NUMBER, r(130, top_y + 98, 444, top_y + 128), 20, 700, rgb(18, 21, 30), (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0);
                let cp = copy_num_rect(top_y);
                let cph = st.hover == HoverTarget::CopyNumberBtn;
                draw_box(buf, cp, 12.0, if cph { [234, 238, 246] } else { [245, 247, 251] }, [245, 247, 251], Some(([224, 229, 238], 1.0)), None);
                draw_label(mdc, "نسخ الرقم", cp, 11, 700, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                let mi = method_instapay_rect(top_y);
                let mv = method_vodafone_rect(top_y);
                let is_ip = st.manual_method == ManualMethod::InstaPay;
                draw_box(
                    buf,
                    mi,
                    14.0,
                    if is_ip { [18, 21, 30] } else { [255, 255, 255] },
                    if is_ip { [18, 21, 30] } else { [255, 255, 255] },
                    Some((if is_ip || st.hover == HoverTarget::MethodInstaPay { [18, 21, 30] } else { [224, 229, 238] }, 1.2)),
                    None,
                );
                draw_box(
                    buf,
                    mv,
                    14.0,
                    if !is_ip { [18, 21, 30] } else { [255, 255, 255] },
                    if !is_ip { [18, 21, 30] } else { [255, 255, 255] },
                    Some((if !is_ip || st.hover == HoverTarget::MethodVodafone { [18, 21, 30] } else { [224, 229, 238] }, 1.2)),
                    None,
                );
                draw_label(mdc, "InstaPay", mi, 12, 700, if is_ip { rgb(255, 255, 255) } else { rgb(18, 21, 30) }, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                draw_label(mdc, "فودافون كاش / محفظة", mv, 12, 700, if !is_ip { rgb(255, 255, 255) } else { rgb(18, 21, 30) }, (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                let fr = free_req_trigger_rect(top_y);
                let frh = st.hover == HoverTarget::FreeReqTrigger;
                draw_box(buf, fr, 18.0, if frh { [214, 228, 252] } else { [232, 240, 254] }, if frh { [214, 228, 252] } else { [232, 240, 254] }, Some(([190, 214, 251], 1.0)), None);
                draw_label(mdc, "غير مقتدر؟", r(fr.left, fr.top + 4, fr.right, fr.top + 26), 13, 700, rgb(66, 133, 244), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
                draw_label(mdc, "اطلب حساب مجاني", r(fr.left, fr.top + 24, fr.right, fr.bottom - 4), 11, 500, rgb(66, 133, 244), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                let n1 = eg_next1_rect(top_y);
                let n1h = st.hover == HoverTarget::EgNext1;
                draw_box(buf, n1, 18.0, if n1h { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, Some(([18, 21, 30], 0.14, 10.0)));
                draw_label(mdc, "التالي", r(n1.left, n1.top + 4, n1.right, n1.top + 26), 14, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
                draw_label(mdc, "إدخال بيانات التحويل", r(n1.left, n1.top + 24, n1.right, n1.bottom - 4), 10, 400, rgb(196, 202, 214), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
            }
            2 => {
                let lbl = if st.manual_method == ManualMethod::InstaPay {
                    "رقم الموبايل أو عنوان InstaPay المحوّل منه"
                } else {
                    "رقم المحفظة المحوّل منها (11 رقم)"
                };
                draw_label(mdc, lbl, r(24, top_y + 78, 456, top_y + 100), 13, 700, rgb(18, 21, 30), (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
                draw_box(buf, r(24, top_y + 108, 456, top_y + 144), 11.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);

                let p2 = eg_prev2_rect(top_y);
                let p2h = st.hover == HoverTarget::EgPrev2;
                draw_box(buf, p2, 18.0, if p2h { [239, 242, 248] } else { [255, 255, 255] }, [255, 255, 255], Some(([224, 229, 238], 1.0)), None);
                draw_label(mdc, "السابق", p2, 13, 600, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                let n2 = eg_next2_rect(top_y);
                let n2h = st.hover == HoverTarget::EgNext2;
                draw_box(buf, n2, 18.0, if n2h { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
                draw_label(mdc, "التالي • رفع صورة الإيصال", n2, 12, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                draw_box(buf, r(24, top_y + 220, 456, top_y + 266), 14.0, [232, 240, 254], [232, 240, 254], Some(([190, 214, 251], 1.0)), None);
                draw_label(
                    mdc,
                    &format!("✓ تفعيل مؤقت {} ساعات بمصر فور الإرسال • {} ج.م مدى الحياة", st.region.provisional_hours, st.region.amount_egp),
                    r(34, top_y + 224, 446, top_y + 262),
                    11,
                    700,
                    rgb(66, 133, 244),
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
                );
            }
            _ => {
                draw_label(
                    mdc,
                    "صورة إيصال التحويل (اضغط للاختيار أو اسحب أو Ctrl+V)",
                    r(120, top_y + 42, 456, top_y + 66),
                    11,
                    700,
                    rgb(18, 21, 30),
                    (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
                );
                let pb = paste_btn_rect(top_y);
                let pbh = st.hover == HoverTarget::PasteBtn;
                draw_box(buf, pb, 12.0, if pbh { [234, 238, 246] } else { [255, 255, 255] }, [255, 255, 255], Some(([224, 229, 238], 1.0)), None);
                draw_label(mdc, "لصق صورة", pb, 11, 700, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                let ub = upload_box_rect(top_y);
                let ubh = st.hover == HoverTarget::UploadBox;
                draw_box(
                    buf,
                    ub,
                    18.0,
                    if ubh { [245, 247, 251] } else { [255, 255, 255] },
                    [255, 255, 255],
                    Some((if ubh || !st.receipt_base64.is_empty() { [18, 21, 30] } else { [212, 218, 230] }, 1.4)),
                    None,
                );
                if let Some(prev) = &st.receipt_preview {
                    let pw = prev.width.min(140);
                    let ph = prev.height.min(88);
                    let px = ub.right - 16 - pw;
                    let py = ub.top + (ub.bottom - ub.top - ph) / 2;
                    blit_rounded_image_wh(buf, WIN_W, WIN_H, r(px, py, px + pw, py + ph), 10.0, prev);
                    draw_label(
                        mdc,
                        &st.receipt_label,
                        r(ub.left + 12, ub.top + 8, px - 12, ub.bottom - 8),
                        12,
                        700,
                        rgb(66, 133, 244),
                        (DT_RIGHT | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
                    );
                } else {
                    draw_label(
                        mdc,
                        &st.receipt_label,
                        ub,
                        12,
                        500,
                        rgb(124, 131, 148),
                        (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
                    );
                }

                if let Some((msg, is_err)) = &st.pay_msg {
                    let mr = r(24, top_y + 202, 456, top_y + 238);
                    draw_box(
                        buf,
                        mr,
                        12.0,
                        if *is_err { [235, 240, 248] } else { [232, 240, 254] },
                        if *is_err { [235, 240, 248] } else { [232, 240, 254] },
                        Some((if *is_err { [224, 230, 240] } else { [190, 214, 251] }, 1.0)),
                        None,
                    );
                    draw_label(
                        mdc,
                        msg,
                        mr,
                        11,
                        600,
                        if *is_err { rgb(18, 21, 30) } else { rgb(66, 133, 244) },
                        (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
                    );
                }

                let p3 = eg_prev3_rect(top_y);
                let p3h = st.hover == HoverTarget::EgPrev3;
                draw_box(buf, p3, 18.0, if p3h { [239, 242, 248] } else { [255, 255, 255] }, [255, 255, 255], Some(([224, 229, 238], 1.0)), None);
                draw_label(mdc, "السابق", p3, 13, 600, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

                let sb = eg_submit_rect(top_y);
                let sbh = st.hover == HoverTarget::EgSubmit;
                draw_box(buf, sb, 18.0, if sbh { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
                draw_label(
                    mdc,
                    if st.pay_busy { "جاري إرسال الإيصال وتفعيل الحساب..." } else { "إرسال الإيصال وتأكيد التفعيل" },
                    sb,
                    12,
                    700,
                    rgb(255, 255, 255),
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
                );
            }
        }
    } else {
        // International Polar.sh Panel
        let pills = [
            (r(244, top_y, 456, top_y + 28), "1. المميزات", 1u8),
            (r(24, top_y, 234, top_y + 28), "2. إتمام الدفع", 2u8),
        ];
        for (pr, lbl, idx) in pills {
            let act = st.intl_step == idx;
            draw_box(
                buf,
                pr,
                14.0,
                if act { [18, 21, 30] } else { [255, 255, 255] },
                if act { [18, 21, 30] } else { [255, 255, 255] },
                Some((if act { [18, 21, 30] } else { [230, 234, 242] }, 1.0)),
                None,
            );
            draw_label(
                mdc,
                lbl,
                pr,
                11,
                if act { 700 } else { 500 },
                if act { rgb(255, 255, 255) } else { rgb(124, 131, 148) },
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
        }

        if st.intl_step == 1 {
            draw_box(buf, r(24, top_y + 38, 456, top_y + 188), 18.0, [255, 255, 255], [255, 255, 255], Some(([230, 234, 242], 1.0)), Some(([18, 21, 30], 0.05, 8.0)));
            draw_label(
                mdc,
                &format!("${} • اشتراك مدى الحياة (جهاز واحد)", PLAN_PRICE_USD),
                r(130, top_y + 46, 444, top_y + 72),
                14,
                700,
                rgb(18, 21, 30),
                (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
            draw_box(buf, r(38, top_y + 48, 120, top_y + 70), 11.0, [232, 240, 254], [232, 240, 254], None, None);
            draw_label(mdc, "تفعيل فوري", r(38, top_y + 48, 120, top_y + 70), 11, 700, rgb(66, 133, 244), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

            draw_label(mdc, "✓  رفع وطيّ السجادة بلا حدود مدى الحياة", r(36, top_y + 84, 444, top_y + 110), 12, 600, rgb(18, 21, 30), (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
            draw_label(mdc, "✓  إزالة العلامة المنسوجة من السجادة فوراً", r(36, top_y + 112, 444, top_y + 138), 12, 600, rgb(18, 21, 30), (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
            draw_label(mdc, "✓  تفعيل تلقائي للحساب فور الدفع عبر Polar", r(36, top_y + 140, 444, top_y + 166), 12, 600, rgb(18, 21, 30), (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

            let n1 = intl_next1_rect(top_y);
            let n1h = st.hover == HoverTarget::IntlNext1;
            draw_box(buf, n1, 18.0, if n1h { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
            draw_label(mdc, "التالي • إتمام الدفع بالبطاقة", n1, 13, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
        } else {
            if st.awaiting_checkout {
                draw_box(buf, r(24, top_y + 46, 456, top_y + 106), 16.0, [232, 240, 254], [232, 240, 254], Some(([190, 214, 251], 1.0)), None);
                draw_label(
                    mdc,
                    "بانتظار إتمام الدفع في صفحة Polar...\nسيتم تفعيل السجادة تلقائياً فور الدفع.",
                    r(34, top_y + 52, 446, top_y + 100),
                    12,
                    700,
                    rgb(66, 133, 244),
                    (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
                );
            } else if let Some((msg, is_err)) = &st.pay_msg {
                draw_box(
                    buf,
                    r(24, top_y + 46, 456, top_y + 106),
                    16.0,
                    if *is_err { [235, 240, 248] } else { [232, 240, 254] },
                    if *is_err { [235, 240, 248] } else { [232, 240, 254] },
                    Some((if *is_err { [224, 230, 240] } else { [190, 214, 251] }, 1.0)),
                    None,
                );
                draw_label(mdc, msg, r(34, top_y + 52, 446, top_y + 100), 12, 600, if *is_err { rgb(18, 21, 30) } else { rgb(66, 133, 244) }, (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0);
            } else {
                draw_box(buf, r(24, top_y + 46, 456, top_y + 106), 16.0, [255, 255, 255], [255, 255, 255], Some(([230, 234, 242], 1.0)), None);
                draw_label(
                    mdc,
                    &format!("سيتم فتح صفحة الدفع الآمنة (Polar.sh) بقيمة ${} لمرة واحدة مدى الحياة.", PLAN_PRICE_USD),
                    r(34, top_y + 52, 446, top_y + 100),
                    12,
                    500,
                    rgb(76, 84, 100),
                    (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
                );
            }

            let p2 = intl_prev2_rect(top_y);
            let p2h = st.hover == HoverTarget::IntlPrev2;
            draw_box(buf, p2, 18.0, if p2h { [239, 242, 248] } else { [255, 255, 255] }, [255, 255, 255], Some(([224, 229, 238], 1.0)), None);
            draw_label(mdc, "السابق", p2, 13, 600, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

            let cb = intl_confirm_rect(top_y);
            let cbh = st.hover == HoverTarget::IntlConfirm;
            draw_box(buf, cb, 18.0, if cbh { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
            draw_label(
                mdc,
                if st.pay_busy { "جاري تجهيز صفحة الدفع..." } else { "الترقية الآن والفتح الفوري" },
                cb,
                13,
                700,
                rgb(255, 255, 255),
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
            );
        }
    }
}

unsafe fn paint_free_request_view(buf: &mut [u8], mdc: HDC, st: &BillingState) {
    draw_box(buf, r(24, 86, WIN_W - 24, 360), 22.0, [255, 255, 255], [253, 254, 255], Some(([190, 214, 251], 1.2)), Some(([18, 21, 30], 0.06, 10.0)));
    if st.free_step == 1 {
        draw_label(
            mdc,
            "أقسم بالله العظيم أنني غير مقتدر مادياً تماماً على دفع قيمة الاشتراك.",
            r(40, 118, 440, 192),
            14,
            700,
            rgb(18, 21, 30),
            (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
        );
        let fc = free_cancel_rect();
        let fn1 = free_next1_rect();
        draw_box(buf, fc, 18.0, if st.hover == HoverTarget::FreeCancel { [239, 242, 248] } else { [245, 247, 251] }, [245, 247, 251], Some(([224, 229, 238], 1.0)), None);
        draw_box(buf, fn1, 18.0, if st.hover == HoverTarget::FreeNext1 { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
        draw_label(mdc, "رجوع", fc, 13, 600, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
        draw_label(mdc, "التالي", fn1, 13, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
    } else {
        draw_label(
            mdc,
            "اكتب سبب عدم قدرتك على الدفع:",
            r(40, 108, 440, 134),
            13,
            700,
            rgb(18, 21, 30),
            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0,
        );
        draw_box(buf, r(40, 144, 440, 274), 12.0, [255, 255, 255], [255, 255, 255], Some(([212, 218, 230], 1.2)), None);
        let fp = free_prev2_rect();
        let fs = free_send_rect();
        draw_box(buf, fp, 18.0, if st.hover == HoverTarget::FreePrev2 { [239, 242, 248] } else { [245, 247, 251] }, [245, 247, 251], Some(([224, 229, 238], 1.0)), None);
        draw_box(buf, fs, 18.0, if st.hover == HoverTarget::FreeSend { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
        draw_label(mdc, "السابق", fp, 13, 600, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
        draw_label(mdc, "إرسال الطلب (تيليجرام)", fs, 13, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
    }
}

unsafe fn paint_paid_view(buf: &mut [u8], mdc: HDC, st: &BillingState, _accent: [u8; 3]) {
    let lb = logout_btn_rect();
    let lh = st.hover == HoverTarget::LogoutBtn;
    draw_box(
        buf,
        lb,
        12.0,
        if lh { [226, 232, 243] } else { [235, 240, 248] },
        if lh { [226, 232, 243] } else { [235, 240, 248] },
        Some(([224, 230, 240], 1.0)),
        None,
    );
    draw_label(mdc, "خروج", lb, 11, 700, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

    let ent = st.entitlement.as_ref();
    let email = ent.map(|e| e.email.as_str()).unwrap_or("");
    let prov = ent.map(|e| e.is_provisional).unwrap_or(false);
    let rem = ent.map(|e| e.provisional_remaining_ar.as_str()).unwrap_or("");

    draw_box(
        buf,
        r(24, 132, WIN_W - 24, 434),
        24.0,
        [255, 255, 255],
        [253, 254, 255],
        Some(([190, 214, 251], 1.2)),
        Some(([18, 21, 30], 0.06, 12.0)),
    );
    let seal_fill = if prov { [232, 240, 254] } else { [232, 240, 254] };
    draw_aa_circle_wh(buf, WIN_W, WIN_H, (WIN_W as f32) * 0.5, 182.0, 26.0, seal_fill, None, 0.0);
    draw_label(
        mdc,
        if prov { "⚡" } else { "✓" },
        r(WIN_W / 2 - 24, 158, WIN_W / 2 + 24, 206),
        20,
        700,
        if prov { rgb(66, 133, 244) } else { rgb(66, 133, 244) },
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );

    let title = if prov {
        format!("تم التفعيل المؤقت بنجاح ({})", rem)
    } else {
        "تم تفعيل اشتراكك مدى الحياة بنجاح!".to_string()
    };
    draw_label(mdc, &title, r(36, 218, WIN_W - 36, 250), 16, 700, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);

    draw_box(buf, r(78, 258, WIN_W - 78, 286), 14.0, [245, 247, 251], [245, 247, 251], Some(([230, 234, 242], 1.0)), None);
    draw_label(mdc, email, r(84, 258, WIN_W - 84, 286), 12, 600, rgb(18, 21, 30), (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

    draw_label(
        mdc,
        "تم إزالة النص المنسوج من على السجادة ويمكنك رفعها وطيّها بحرية على هذا الجهاز.",
        r(40, 298, WIN_W - 40, 344),
        12,
        500,
        rgb(100, 108, 124),
        (DT_CENTER | DT_VCENTER | DT_WORDBREAK | DT_RTLREADING).0,
    );

    let cb = paid_close_rect();
    let ch = st.hover == HoverTarget::PaidCloseBtn;
    draw_box(buf, cb, 21.0, if ch { [51, 103, 214] } else { [18, 21, 30] }, [18, 21, 30], None, None);
    draw_label(mdc, "متابعة استخدام السجادة", cb, 13, 700, rgb(255, 255, 255), (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING).0);
}

unsafe fn create_edit(
    parent: HWND,
    hinstance: windows::Win32::Foundation::HMODULE,
    ex_style: WINDOW_EX_STYLE,
    style_flags: u32,
    font: HFONT,
) -> HWND {
    let cls = wide("EDIT");
    let hwnd = CreateWindowExW(
        ex_style,
        PCWSTR(cls.as_ptr()),
        PCWSTR::null(),
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | style_flags),
        0,
        0,
        10,
        10,
        parent,
        HMENU::default(),
        hinstance,
        None,
    )
    .expect("Create EDIT failed");
    SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    hwnd
}

unsafe extern "system" fn billing_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        billing_wnd_proc_inner(hwnd, msg, wparam, lparam)
    }));
    match res {
        Ok(lres) => lres,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn billing_wnd_proc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            SetTextColor(hdc, rgb(18, 21, 30));
            SetBkColor(hdc, rgb(255, 255, 255));
            let brush = BILLING.with(|b| {
                b.try_borrow()
                    .ok()
                    .and_then(|r| r.as_ref().map(|s| s.edit_bg_brush.0 as isize))
                    .unwrap_or(0)
            });
            return LRESULT(brush);
        }
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt).is_ok() {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                let hov = BILLING.with(|b| {
                    b.try_borrow()
                        .ok()
                        .and_then(|r| r.as_ref().map(|s| hit_test(s, pt.x, pt.y)))
                        .unwrap_or(HoverTarget::None)
                });
                if hov != HoverTarget::None {
                    let cur = LoadCursorW(None, IDC_HAND).unwrap_or_default();
                    SetCursor(cur);
                    return LRESULT(1);
                }
            }
            let cur = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            SetCursor(cur);
            return LRESULT(1);
        }
        WM_PAINT => {
            BILLING.with(|b| {
                if let Ok(r) = b.try_borrow() {
                    if let Some(st) = r.as_ref() {
                        paint_billing(hwnd, st);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut c_void);
            let mut buf = vec![0u16; 520];
            let len = DragQueryFileW(hdrop, 0, Some(&mut buf));
            DragFinish(hdrop);
            if len > 0 {
                let path_str = String::from_utf16_lossy(&buf[..len as usize]);
                if let Ok(bytes) = std::fs::read(&path_str) {
                    let name = Path::new(&path_str)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("receipt.jpg")
                        .to_string();
                    BILLING.with(|b| {
                        if let Some(st) = b.borrow_mut().as_mut() {
                            if st.view == BillingView::Payment && st.pay_tab == PayTab::Egypt && st.eg_step == 3 {
                                apply_selected_receipt(st, &bytes, &name);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    });
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 == 'V' as usize && (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
                let is_step3 = BILLING.with(|b| {
                    b.borrow()
                        .as_ref()
                        .map(|s| s.view == BillingView::Payment && s.pay_tab == PayTab::Egypt && s.eg_step == 3)
                        .unwrap_or(false)
                });
                if is_step3 {
                    if let Some((bytes, name)) = read_clipboard_image_bytes(hwnd) {
                        BILLING.with(|b| {
                            if let Some(st) = b.borrow_mut().as_mut() {
                                apply_selected_receipt(st, &bytes, &name);
                                st.toast_msg = Some("تم لصق صورة الإيصال بنجاح!".to_string());
                                let _ = SetTimer(hwnd, TIMER_TOAST, 2600, None);
                            }
                        });
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as i16) as i32;
            let y = ((lparam.0 >> 16) as i16) as i32;

            if pt_in_rect(close_rect(), x, y) {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return LRESULT(0);
            }
            if pt_in_rect(minimize_rect(), x, y) {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                return LRESULT(0);
            }
            if y < 64 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                return LRESULT(0);
            }

            let mut repaint = false;
            let mut hide_after = false;
            let mut focus_target: Option<HWND> = None;
            let mut open_url: Option<String> = None;
            let mut open_upload = false;
            let mut edit_layout: Option<EditLayout> = None;

            BILLING.with(|b| {
                if let Some(st) = b.borrow_mut().as_mut() {
                    let target = hit_test(st, x, y);
                    match target {
                        HoverTarget::SupportFooter => {
                            open_url = Some(WHATSAPP_SUPPORT_URL.to_string());
                        }
                        HoverTarget::AuthTabSignIn => {
                            st.auth_mode = AuthMode::SignIn;
                            st.auth_msg = None;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::AuthTabSignUp => {
                            st.auth_mode = AuthMode::SignUp;
                            st.auth_msg = None;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::SavedEmail(i) => {
                            if let Some(mail) = st.saved_emails.get(i).cloned() {
                                set_edit_text(st.email_edit, &mail);
                                focus_target = Some(st.pass_edit);
                            }
                        }
                        HoverTarget::AuthSubmit if !st.auth_busy => {
                            let email = read_edit_text(st.email_edit);
                            let password = read_edit_text(st.pass_edit);
                            let full_name = read_edit_text(st.name_edit);
                            if email.is_empty() || password.is_empty() {
                                st.auth_msg = Some(("يرجى إدخال البريد الإلكتروني وكلمة المرور.".to_string(), true));
                                repaint = true;
                            } else {
                                st.auth_busy = true;
                                st.auth_msg = None;
                                repaint = true;
                                if st.auth_mode == AuthMode::SignUp {
                                    (st.callback)(BillingAction::SignUp { email, password, full_name });
                                } else {
                                    (st.callback)(BillingAction::SignIn { email, password });
                                }
                            }
                        }
                        HoverTarget::AuthSupportLink => {
                            open_url = Some(TELEGRAM_SUPPORT_HANDLE.to_string());
                        }
                        HoverTarget::LogoutBtn => {
                            (st.callback)(BillingAction::SignOut);
                            let _ = KillTimer(hwnd, TIMER_POLL_UPGRADE);
                            st.entitlement = None;
                            st.awaiting_checkout = false;
                            st.view = BillingView::Auth;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::PayTabEgypt => {
                            st.pay_tab = PayTab::Egypt;
                            st.pay_msg = None;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::PayTabIntl => {
                            st.pay_tab = PayTab::International;
                            st.pay_msg = None;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::CopyNumberBtn => {
                            if copy_text_to_clipboard(hwnd, EG_TRANSFER_NUMBER) {
                                st.toast_msg = Some(format!("تم نسخ الرقم {}", EG_TRANSFER_NUMBER));
                                let _ = SetTimer(hwnd, TIMER_TOAST, 2500, None);
                                repaint = true;
                            }
                        }
                        HoverTarget::MethodInstaPay => {
                            st.manual_method = ManualMethod::InstaPay;
                            repaint = true;
                        }
                        HoverTarget::MethodVodafone => {
                            st.manual_method = ManualMethod::VodafoneCash;
                            repaint = true;
                        }
                        HoverTarget::FreeReqTrigger => {
                            st.view = BillingView::FreeRequest;
                            st.free_step = 1;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::EgNext1 => {
                            st.eg_step = 2;
                            edit_layout = Some(compute_edit_layout(st));
                            focus_target = Some(st.sender_edit);
                            repaint = true;
                        }
                        HoverTarget::EgPrev2 => {
                            st.eg_step = 1;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::EgNext2 => {
                            if read_edit_text(st.sender_edit).is_empty() {
                                st.toast_msg = Some("اكتب رقم المحفظة أو عنوان InstaPay أولاً.".to_string());
                                let _ = SetTimer(hwnd, TIMER_TOAST, 2500, None);
                                focus_target = Some(st.sender_edit);
                                repaint = true;
                            } else {
                                st.eg_step = 3;
                                edit_layout = Some(compute_edit_layout(st));
                                focus_target = Some(hwnd);
                                repaint = true;
                            }
                        }
                        HoverTarget::EgPrev3 => {
                            st.eg_step = 2;
                            edit_layout = Some(compute_edit_layout(st));
                            focus_target = Some(st.sender_edit);
                            repaint = true;
                        }
                        HoverTarget::EgStepJump(step) => {
                            st.eg_step = step;
                            edit_layout = Some(compute_edit_layout(st));
                            if step == 2 {
                                focus_target = Some(st.sender_edit);
                            } else {
                                focus_target = Some(hwnd);
                            }
                            repaint = true;
                        }
                        HoverTarget::IntlStepJump(step) => {
                            st.intl_step = step;
                            st.pay_msg = None;
                            repaint = true;
                        }
                        HoverTarget::PasteBtn => {
                            if let Some((bytes, name)) = read_clipboard_image_bytes(hwnd) {
                                apply_selected_receipt(st, &bytes, &name);
                                st.toast_msg = Some("تم لصق صورة الإيصال بنجاح!".to_string());
                                let _ = SetTimer(hwnd, TIMER_TOAST, 2500, None);
                            } else {
                                st.pay_msg = Some(("لا توجد صورة في الحافظة حالياً. انسخ صورة الإيصال أولاً.".to_string(), true));
                            }
                            repaint = true;
                        }
                        HoverTarget::UploadBox => {
                            open_upload = true;
                        }
                        HoverTarget::EgSubmit if !st.pay_busy => {
                            let sender = read_edit_text(st.sender_edit);
                            if sender.is_empty() {
                                st.pay_msg = Some(("يرجى إدخال رقم المحفظة أو عنوان InstaPay المحوّل منه.".to_string(), true));
                                repaint = true;
                            } else if st.receipt_base64.is_empty() {
                                st.pay_msg = Some(("يرجى إرفاق صورة إيصال التحويل أولاً.".to_string(), true));
                                repaint = true;
                            } else {
                                st.pay_busy = true;
                                st.pay_msg = None;
                                repaint = true;
                                let method = match st.manual_method {
                                    ManualMethod::InstaPay => "instapay",
                                    ManualMethod::VodafoneCash => "vodafone_cash",
                                }
                                .to_string();
                                (st.callback)(BillingAction::SubmitManualPayment {
                                    payment_method: method,
                                    sender_identifier: sender,
                                    receipt_base64: st.receipt_base64.clone(),
                                });
                            }
                        }
                        HoverTarget::IntlNext1 => {
                            st.intl_step = 2;
                            st.pay_msg = None;
                            repaint = true;
                        }
                        HoverTarget::IntlPrev2 => {
                            st.intl_step = 1;
                            st.pay_msg = None;
                            repaint = true;
                        }
                        HoverTarget::IntlConfirm if !st.pay_busy => {
                            st.pay_busy = true;
                            st.pay_msg = None;
                            repaint = true;
                            (st.callback)(BillingAction::CreatePolarCheckout);
                        }
                        HoverTarget::BannedContact => {
                            open_url = Some(TELEGRAM_SUPPORT_HANDLE.to_string());
                        }
                        HoverTarget::RefreshStatusBtn => {
                            (st.callback)(BillingAction::RefreshStatus);
                            st.toast_msg = Some("جاري تحديث الحالة...".to_string());
                            let _ = SetTimer(hwnd, TIMER_TOAST, 2000, None);
                            repaint = true;
                        }
                        HoverTarget::FreeCancel => {
                            st.view = BillingView::Payment;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::FreeNext1 => {
                            st.free_step = 2;
                            edit_layout = Some(compute_edit_layout(st));
                            focus_target = Some(st.reason_edit);
                            repaint = true;
                        }
                        HoverTarget::FreePrev2 => {
                            st.free_step = 1;
                            edit_layout = Some(compute_edit_layout(st));
                            repaint = true;
                        }
                        HoverTarget::FreeSend => {
                            let reason = read_edit_text(st.reason_edit);
                            if reason.is_empty() {
                                st.toast_msg = Some("اكتب سبب عدم قدرتك على الدفع أولاً.".to_string());
                                let _ = SetTimer(hwnd, TIMER_TOAST, 2500, None);
                                focus_target = Some(st.reason_edit);
                                repaint = true;
                            } else {
                                let msg_txt = format!(
                                    "أقسم بالله العظيم أنني غير مقتدر مادياً تماماً.\nالسبب: {}",
                                    reason
                                );
                                open_url = Some(format!(
                                    "{}?text={}",
                                    TELEGRAM_SUPPORT_HANDLE,
                                    percent_encode_utf8(&msg_txt)
                                ));
                            }
                        }
                        HoverTarget::PaidCloseBtn => {
                            hide_after = true;
                        }
                        _ => {}
                    }
                }
            });

            if let Some(layout) = edit_layout {
                apply_edit_layout(layout);
            }

            if open_upload {
                if let Some((bytes, name)) = open_receipt_file_dialog(hwnd) {
                    BILLING.with(|b| {
                        if let Some(st) = b.borrow_mut().as_mut() {
                            apply_selected_receipt(st, &bytes, &name);
                        }
                    });
                    repaint = true;
                }
            }
            if let Some(url) = open_url {
                open_external_url(hwnd, &url);
            }
            if let Some(f) = focus_target {
                let _ = SetFocus(f);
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
            if wparam.0 == TIMER_TOAST {
                let _ = KillTimer(hwnd, TIMER_TOAST);
                BILLING.with(|b| {
                    if let Some(st) = b.borrow_mut().as_mut() {
                        st.toast_msg = None;
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            if wparam.0 == TIMER_POLL_UPGRADE {
                let mut should_poll = false;
                let mut cb_fire = false;
                BILLING.with(|b| {
                    if let Some(st) = b.borrow_mut().as_mut() {
                        st.poll_ticks += 1;
                        if st.poll_ticks > 75 || !st.awaiting_checkout {
                            st.awaiting_checkout = false;
                            let _ = KillTimer(hwnd, TIMER_POLL_UPGRADE);
                        } else {
                            should_poll = true;
                            cb_fire = true;
                        }
                    }
                });
                if should_poll && cb_fire {
                    BILLING.with(|b| {
                        if let Some(st) = b.borrow().as_ref() {
                            (st.callback)(BillingAction::RefreshStatus);
                        }
                    });
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 as i16) as i32;
            let y = ((lparam.0 >> 16) as i16) as i32;
            let mut repaint = false;
            BILLING.with(|b| {
                if let Some(st) = b.borrow_mut().as_mut() {
                    if !st.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        if TrackMouseEvent(&mut tme).is_ok() {
                            st.tracking_leave = true;
                        }
                    }
                    let nh = hit_test(st, x, y);
                    if nh != st.hover {
                        st.hover = nh;
                        repaint = true;
                    }
                }
            });
            if repaint {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            let mut repaint = false;
            BILLING.with(|b| {
                if let Some(st) = b.borrow_mut().as_mut() {
                    st.tracking_leave = false;
                    if st.hover != HoverTarget::None {
                        st.hover = HoverTarget::None;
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

pub fn init_billing_window(
    logo_bytes: &[u8],
    saved_emails: Vec<String>,
    lifts_used: u32,
    accent: [u8; 3],
    callback: impl Fn(BillingAction) + 'static,
) {
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap();
        let cls = wide("UnderTheRugBillingWnd");
        let app_icon = LoadIconW(hinstance, PCWSTR(1usize as *const u16)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(billing_wnd_proc),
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

        let title = wide("تحت السجادة — الاشتراك والتفعيل");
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
        .expect("Create billing window failed");

        let dark: i32 = 0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            std::mem::size_of_val(&corner) as u32,
        );
        DragAcceptFiles(hwnd, true);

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
            .expect("Billing DIB failed");
        SelectObject(mem_dc, dib_bitmap);

        let face = wide("Segoe UI");
        let edit_font = CreateFontW(
            -15,
            0,
            0,
            0,
            500,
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
        let edit_bg_brush = CreateSolidBrush(rgb(255, 255, 255));

        let name_edit = create_edit(hwnd, hinstance, WS_EX_RIGHT | WS_EX_RTLREADING, ES_RIGHT | ES_AUTOHSCROLL, edit_font);
        let email_edit = create_edit(hwnd, hinstance, WS_EX_LEFT, ES_LEFT | ES_AUTOHSCROLL, edit_font);
        let pass_edit = create_edit(hwnd, hinstance, WS_EX_LEFT, ES_LEFT | ES_AUTOHSCROLL | ES_PASSWORD, edit_font);
        let sender_edit = create_edit(hwnd, hinstance, WS_EX_LEFT, ES_LEFT | ES_AUTOHSCROLL, edit_font);
        let reason_edit = create_edit(
            hwnd,
            hinstance,
            WS_EX_RIGHT | WS_EX_RTLREADING,
            ES_RIGHT | ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN,
            edit_font,
        );

        let logo = crate::ui_draw::decode_image_bgra(logo_bytes, 36, 36, false);
        let is_egypt = is_local_egypt_environment();
        let mut region = ManualRegionInfo::default();
        region.is_egypt = is_egypt;

        let st = BillingState {
            hwnd,
            mem_dc,
            dib_bitmap,
            dib_bits: bits as *mut u8,
            edit_font,
            edit_bg_brush,
            logo,
            name_edit,
            email_edit,
            pass_edit,
            sender_edit,
            reason_edit,
            view: BillingView::Auth,
            auth_mode: AuthMode::SignIn,
            pay_tab: if is_egypt { PayTab::Egypt } else { PayTab::International },
            eg_step: 1,
            intl_step: 1,
            free_step: 1,
            manual_method: ManualMethod::InstaPay,
            accent,
            lifts_used,
            saved_emails,
            entitlement: None,
            region,
            auth_busy: false,
            auth_msg: None,
            pay_busy: false,
            pay_msg: None,
            awaiting_checkout: false,
            poll_ticks: 0,
            toast_msg: None,
            receipt_base64: String::new(),
            receipt_label: "اضغط لاختيار صورة الإيصال (JPG / PNG / WebP)".to_string(),
            receipt_preview: None,
            hover: HoverTarget::None,
            tracking_leave: false,
            callback: Box::new(callback),
        };
        sync_edit_controls(&st);

        BILLING.with(|b| {
            *b.borrow_mut() = Some(st);
        });
    }
}

pub fn show_billing_window(lifts_used: u32, accent: [u8; 3]) {
    let mut out: Option<(HWND, EditLayout)> = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            st.lifts_used = lifts_used;
            st.accent = accent;
            if let Some(ent) = &st.entitlement {
                st.view = if ent.is_unlimited && !ent.device_mismatch {
                    BillingView::PaidSuccess
                } else {
                    BillingView::Payment
                };
            } else {
                st.view = BillingView::Auth;
            }
            out = Some((st.hwnd, compute_edit_layout(st)));
        }
    });
    if let Some((hwnd, layout)) = out {
        unsafe {
            apply_edit_layout(layout);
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

pub fn set_billing_accent(accent: [u8; 3]) {
    let mut out_hwnd = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            st.accent = accent;
            out_hwnd = Some(st.hwnd);
        }
    });
    if let Some(hwnd) = out_hwnd {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn set_billing_lifts(lifts_used: u32) {
    let mut out_hwnd = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            st.lifts_used = lifts_used;
            out_hwnd = Some(st.hwnd);
        }
    });
    if let Some(hwnd) = out_hwnd {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn on_auth_result(
    authenticated: bool,
    needs_confirmation: bool,
    msg: Option<String>,
    entitlement: Option<EntitlementInfo>,
    saved_emails: Vec<String>,
) {
    let mut out: Option<(HWND, EditLayout)> = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            st.auth_busy = false;
            st.saved_emails = saved_emails;
            if let Some(e) = entitlement {
                let paid = e.is_unlimited && !e.device_mismatch;
                st.entitlement = Some(e);
                st.view = if paid {
                    BillingView::PaidSuccess
                } else {
                    BillingView::Payment
                };
                st.auth_msg = None;
                st.toast_msg = Some("تم تسجيل الدخول بنجاح!".to_string());
                unsafe {
                    let _ = SetTimer(st.hwnd, TIMER_TOAST, 2500, None);
                }
            } else if needs_confirmation {
                st.auth_msg = msg.map(|m| (m, false));
            } else if !authenticated {
                st.auth_msg = msg.map(|m| (m, true));
            }
            out = Some((st.hwnd, compute_edit_layout(st)));
        }
    });
    if let Some((hwnd, layout)) = out {
        unsafe {
            apply_edit_layout(layout);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn on_entitlement_synced(authenticated: bool, entitlement: Option<EntitlementInfo>) {
    let mut out: Option<(HWND, EditLayout)> = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            if !authenticated {
                st.entitlement = None;
                st.awaiting_checkout = false;
                if st.view != BillingView::FreeRequest {
                    st.view = BillingView::Auth;
                }
            } else if let Some(e) = entitlement {
                let paid = e.is_unlimited && !e.device_mismatch;
                let was_paid = st.entitlement.as_ref().map(|x| x.is_unlimited).unwrap_or(false);
                st.entitlement = Some(e);
                if paid {
                    st.awaiting_checkout = false;
                    unsafe {
                        let _ = KillTimer(st.hwnd, TIMER_POLL_UPGRADE);
                    }
                    if !was_paid {
                        st.view = BillingView::PaidSuccess;
                        st.toast_msg = Some("تم تفعيل الاشتراك مدى الحياة بنجاح!".to_string());
                        unsafe {
                            let _ = SetTimer(st.hwnd, TIMER_TOAST, 3000, None);
                        }
                    }
                } else if st.view == BillingView::Auth || st.view == BillingView::PaidSuccess {
                    st.view = BillingView::Payment;
                }
            }
            out = Some((st.hwnd, compute_edit_layout(st)));
        }
    });
    if let Some((hwnd, layout)) = out {
        unsafe {
            apply_edit_layout(layout);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn on_region_loaded(region: ManualRegionInfo) {
    let mut out: Option<(HWND, EditLayout)> = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            if region.is_egypt && !st.region.is_egypt {
                st.pay_tab = PayTab::Egypt;
            }
            st.region = region;
            out = Some((st.hwnd, compute_edit_layout(st)));
        }
    });
    if let Some((hwnd, layout)) = out {
        unsafe {
            apply_edit_layout(layout);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn on_checkout_result(ok: bool, checkout_url_or_err: String) {
    let mut open_url: Option<(HWND, String)> = None;
    let mut out_hwnd = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            st.pay_busy = false;
            if ok {
                open_url = Some((st.hwnd, checkout_url_or_err.clone()));
                st.awaiting_checkout = true;
                st.poll_ticks = 0;
                st.pay_msg = None;
                unsafe {
                    let _ = SetTimer(st.hwnd, TIMER_POLL_UPGRADE, 3500, None);
                }
            } else {
                st.awaiting_checkout = false;
                st.pay_msg = Some((checkout_url_or_err, true));
            }
            out_hwnd = Some(st.hwnd);
        }
    });
    if let Some(hwnd) = out_hwnd {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
    if let Some((hwnd, url)) = open_url {
        open_external_url(hwnd, &url);
    }
}

pub fn on_manual_payment_result(
    ok: bool,
    provisional_granted: bool,
    banned: bool,
    rate_limited: bool,
    retry_after_minutes: u32,
    message: String,
) {
    let mut out: Option<(HWND, HWND, bool, EditLayout)> = None;
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().as_mut() {
            st.pay_busy = false;
            if ok {
                st.receipt_base64.clear();
                st.receipt_preview = None;
                st.receipt_label = "اضغط لاختيار صورة الإيصال (JPG / PNG / WebP)".to_string();
                if provisional_granted {
                    st.view = BillingView::PaidSuccess;
                    st.toast_msg = Some(message);
                    unsafe {
                        let _ = SetTimer(st.hwnd, TIMER_TOAST, 3500, None);
                    }
                } else {
                    st.region.has_pending = true;
                    st.pay_msg = Some((message, false));
                }
            } else if banned {
                st.region.is_banned = true;
            } else if rate_limited {
                st.region.rate_limited = true;
                st.region.retry_after_minutes = retry_after_minutes.max(1);
            } else {
                st.pay_msg = Some((message, true));
            }
            out = Some((st.hwnd, st.sender_edit, ok, compute_edit_layout(st)));
        }
    });
    if let Some((hwnd, sender_edit, clear_sender, layout)) = out {
        if clear_sender {
            set_edit_text(sender_edit, "");
        }
        unsafe {
            apply_edit_layout(layout);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn cleanup_billing_resources() {
    BILLING.with(|b| {
        if let Some(st) = b.borrow_mut().take() {
            unsafe {
                let _ = ShowWindow(st.hwnd, SW_HIDE);
                let _ = DestroyWindow(st.hwnd);
                let _ = DeleteObject(st.edit_font);
                let _ = DeleteObject(st.edit_bg_brush);
                let _ = DeleteObject(st.dib_bitmap);
                let _ = DeleteDC(st.mem_dc);
            }
        }
    });
}
