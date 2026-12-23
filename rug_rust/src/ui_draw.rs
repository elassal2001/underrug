use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    AddFontResourceExW, CreateFontW, DrawTextW, EnumFontFamiliesExW, FR_PRIVATE, HFONT, HDC,
    LOGFONTW, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

// Strict 3-Color Gemini Design System:
// 1. Ice White / Pure White Surface
// 2. Deep Gemini Ink (with derived tint/border opacities)
// 3. Gemini Blue (#4285F4) (with derived soft tint/hover opacities)
pub const GEMINI_BG: [u8; 3] = [244, 247, 252];          // #F4F7FC
pub const GEMINI_WHITE: [u8; 3] = [255, 255, 255];       // #FFFFFF
pub const GEMINI_SURFACE: [u8; 3] = [235, 240, 248];     // #EBF0F8 (Ink 5% on White)
pub const GEMINI_SURFACE_HOV: [u8; 3] = [226, 232, 243]; // #E2E8F3 (Ink 9% on White)
pub const GEMINI_BORDER: [u8; 3] = [224, 230, 240];      // #E0E6F0 (Ink 10% on White)

pub const GEMINI_INK: [u8; 3] = [18, 21, 30];            // #12151E
pub const GEMINI_INK_BODY: [u8; 3] = [56, 62, 78];       // #383E4E
pub const GEMINI_INK_MUTED: [u8; 3] = [108, 116, 136];   // #6C7488

pub const GEMINI_BLUE: [u8; 3] = [66, 133, 244];         // #4285F4
pub const GEMINI_BLUE_HOV: [u8; 3] = [51, 103, 214];     // #3367D6
pub const GEMINI_BLUE_SOFT: [u8; 3] = [232, 240, 254];   // #E8F0FE (Blue 10% on White)
pub const GEMINI_BLUE_BORDER: [u8; 3] = [190, 214, 251]; // #BED6FB

pub struct RgbaImage {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

#[inline]
pub fn c_ref(c: [u8; 3]) -> COLORREF {
    rgb(c[0], c[1], c[2])
}

pub fn pt_in_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn sd_round_rect(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let r = r.min(hw).min(hh);
    let qx = px.abs() - (hw - r);
    let qy = py.abs() - (hh - r);
    let out_d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_d = qx.max(qy).min(0.0);
    out_d + in_d - r
}

#[inline]
pub fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
    ]
}

#[inline]
pub fn blend_px(buf: &mut [u8], idx: usize, r: u8, g: u8, b: u8, a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.002 {
        return;
    }
    let inv = 1.0 - a;
    buf[idx] = (b as f32 * a + buf[idx] as f32 * inv) as u8;
    buf[idx + 1] = (g as f32 * a + buf[idx + 1] as f32 * inv) as u8;
    buf[idx + 2] = (r as f32 * a + buf[idx + 2] as f32 * inv) as u8;
    buf[idx + 3] = 255;
}

// ---- Font Detection & Caching (Thmanyah Sans -> IBM Plex Sans Arabic -> thmanyah serif display -> Segoe UI) ----
static RESOLVED_FONT: OnceLock<String> = OnceLock::new();

unsafe extern "system" fn enum_font_cb(
    _lf: *const LOGFONTW,
    _tm: *const windows::Win32::Graphics::Gdi::TEXTMETRICW,
    _font_type: u32,
    lparam: windows::Win32::Foundation::LPARAM,
) -> i32 {
    let found = lparam.0 as *mut bool;
    if !found.is_null() {
        *found = true;
    }
    0 // stop on first match
}

fn try_load_local_fonts() {
    let mut dirs = vec![
        Path::new("assets/fonts").to_path_buf(),
        Path::new("rug_rust/assets/fonts").to_path_buf(),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("assets").join("fonts"));
            dirs.push(parent.join("fonts"));
        }
    }
    for dir in dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("otf") || ext.eq_ignore_ascii_case("ttf") {
                        let wp = wide(&p.to_string_lossy());
                        unsafe {
                            let _ = AddFontResourceExW(PCWSTR(wp.as_ptr()), FR_PRIVATE, None);
                        }
                    }
                }
            }
        }
    }
}

fn font_exists(hdc: HDC, family: &str) -> bool {
    let mut lf = LOGFONTW::default();
    let wf = wide(family);
    let len = (wf.len() - 1).min(lf.lfFaceName.len() - 1);
    lf.lfFaceName[..len].copy_from_slice(&wf[..len]);
    lf.lfCharSet = windows::Win32::Graphics::Gdi::FONT_CHARSET(1); // DEFAULT_CHARSET
    let mut found = false;
    unsafe {
        let _ = EnumFontFamiliesExW(
            hdc,
            &lf,
            Some(enum_font_cb),
            windows::Win32::Foundation::LPARAM(&mut found as *mut bool as isize),
            0,
        );
    }
    found
}

pub fn active_font_family(hdc: HDC) -> &'static str {
    RESOLVED_FONT
        .get_or_init(|| {
            try_load_local_fonts();
            for candidate in [
                "Thmanyah Sans",
                "thmanyah sans",
                "Thmanyah Sans 1.2",
                "IBM Plex Sans Arabic",
                "thmanyah serif display",
                "Tajawal",
                "Segoe UI",
            ] {
                if font_exists(hdc, candidate) {
                    return candidate.to_string();
                }
            }
            "Segoe UI".to_string()
        })
        .as_str()
}

thread_local! {
    static FONT_CACHE: RefCell<HashMap<(i32, i32), isize>> = RefCell::new(HashMap::new());
}

fn get_cached_font(hdc: HDC, size: i32, weight: i32) -> HFONT {
    let key = (size, weight);
    if let Some(raw) = FONT_CACHE.with(|c| c.borrow().get(&key).copied()) {
        return HFONT(raw as *mut std::ffi::c_void);
    }
    let face = wide(active_font_family(hdc));
    let hfont = unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            PCWSTR(face.as_ptr()),
        )
    };
    FONT_CACHE.with(|c| {
        c.borrow_mut().insert(key, hfont.0 as isize);
    });
    hfont
}

/// Clean 3-color Gemini light background: crisp ice-white canvas with a whisper of Gemini Blue glow.
pub fn fill_light_bento_background(buf: &mut [u8], win_w: i32, win_h: i32, _accent: [u8; 3]) {
    let w_f = win_w.max(1) as f32;
    let h_f = win_h.max(1) as f32;
    let g1_x = w_f * 0.88;
    let g1_y = h_f * 0.08;
    let g2_x = w_f * 0.10;
    let g2_y = h_f * 0.92;
    let r1_2 = 2.0 * (w_f * 0.44).powi(2);
    let r2_2 = 2.0 * (w_f * 0.42).powi(2);

    for y in 0..win_h {
        let yf = y as f32;
        let dy1 = (yf - g1_y) * (yf - g1_y);
        let dy2 = (yf - g2_y) * (yf - g2_y);
        for x in 0..win_w {
            let xf = x as f32;
            let glow1 = (-((xf - g1_x).powi(2) + dy1) / r1_2).exp() * 0.085;
            let glow2 = (-((xf - g2_x).powi(2) + dy2) / r2_2).exp() * 0.055;
            let g = (glow1 + glow2).clamp(0.0, 0.12);
            let r = GEMINI_BG[0] as f32 + (GEMINI_BLUE[0] as f32 - GEMINI_BG[0] as f32) * g;
            let gr = GEMINI_BG[1] as f32 + (GEMINI_BLUE[1] as f32 - GEMINI_BG[1] as f32) * g;
            let b = GEMINI_BG[2] as f32 + (GEMINI_BLUE[2] as f32 - GEMINI_BG[2] as f32) * g;
            let idx = ((y * win_w + x) * 4) as usize;
            buf[idx] = b.clamp(0.0, 255.0) as u8;
            buf[idx + 1] = gr.clamp(0.0, 255.0) as u8;
            buf[idx + 2] = r.clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
}

pub fn fill_dark_background(buf: &mut [u8], win_w: i32, win_h: i32, accent: [u8; 3]) {
    fill_light_bento_background(buf, win_w, win_h, accent);
}

pub fn draw_bento_card(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    r: RECT,
    radius: f32,
    border_override: Option<([u8; 3], f32)>,
) {
    draw_aa_round_rect_wh(
        buf,
        win_w,
        win_h,
        r,
        radius,
        GEMINI_WHITE,
        GEMINI_WHITE,
        Some(border_override.unwrap_or((GEMINI_BORDER, 1.0))),
        Some((GEMINI_INK, 0.048, 8.0)),
    );
}

/// Smooth analytical rounded rectangle with true Gaussian shadow falloff (zero clipped box halos!).
#[allow(clippy::too_many_arguments)]
pub fn draw_aa_round_rect_wh(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    r: RECT,
    radius: f32,
    top_rgb: [u8; 3],
    bot_rgb: [u8; 3],
    border: Option<([u8; 3], f32)>,
    shadow: Option<([u8; 3], f32, f32)>, // (rgb, peak_alpha, sigma)
) {
    let cx = (r.left + r.right) as f32 * 0.5;
    let cy = (r.top + r.bottom) as f32 * 0.5;
    let hw = (r.right - r.left) as f32 * 0.5;
    let hh = (r.bottom - r.top) as f32 * 0.5;
    let pad = shadow.map(|s| (s.2 * 3.0).ceil() as i32 + 5).unwrap_or(2);

    let x0 = (r.left - pad).max(0);
    let y0 = (r.top - pad).max(0);
    let x1 = (r.right + pad).min(win_w - 1);
    let y1 = (r.bottom + pad).min(win_h - 1);
    let h_span = (r.bottom - r.top).max(1) as f32;

    for y in y0..=y1 {
        let vt = ((y - r.top) as f32 / h_span).clamp(0.0, 1.0);
        let fill_c = lerp_rgb(top_rgb, bot_rgb, vt);
        for x in x0..=x1 {
            let idx = ((y * win_w + x) * 4) as usize;
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            if let Some((sc, sa, sigma)) = shadow {
                let sd = sd_round_rect(px - cx, py - (cy + 2.5), hw, hh, radius);
                if sd >= 0.0 {
                    let s2 = 2.0 * sigma * sigma;
                    let s_cov = (-(sd * sd) / s2.max(1.0)).exp() * sa;
                    if s_cov > 0.003 {
                        blend_px(buf, idx, sc[0], sc[1], sc[2], s_cov);
                    }
                }
            }

            let d = sd_round_rect(px - cx, py - cy, hw, hh, radius);
            if d < 1.0 {
                let fill_cov = smoothstep(0.65, -0.65, d);
                if let Some((bc, bw)) = border {
                    let inner_cov = smoothstep(0.65, -0.65, d + bw);
                    let border_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                    blend_px(buf, idx, fill_c[0], fill_c[1], fill_c[2], inner_cov);
                    blend_px(buf, idx, bc[0], bc[1], bc[2], border_cov);
                } else {
                    blend_px(buf, idx, fill_c[0], fill_c[1], fill_c[2], fill_cov);
                }
            }
        }
    }
}

pub fn draw_window_border(buf: &mut [u8], win_w: i32, win_h: i32, bc: [u8; 3]) {
    for x in 0..win_w {
        let top_i = (x as usize) * 4;
        let bot_i = (((win_h - 1) * win_w + x) as usize) * 4;
        blend_px(buf, top_i, bc[0], bc[1], bc[2], 0.90);
        blend_px(buf, bot_i, bc[0], bc[1], bc[2], 0.90);
    }
    for y in 1..(win_h - 1) {
        let left_i = ((y * win_w) as usize) * 4;
        let right_i = (((y * win_w) + (win_w - 1)) as usize) * 4;
        blend_px(buf, left_i, bc[0], bc[1], bc[2], 0.90);
        blend_px(buf, right_i, bc[0], bc[1], bc[2], 0.90);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_aa_circle_wh(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    cx: f32,
    cy: f32,
    radius: f32,
    fill: [u8; 3],
    border: Option<([u8; 3], f32)>,
    shadow_alpha: f32,
) {
    let sigma = 5.5f32;
    let pad = if shadow_alpha > 0.001 {
        radius.ceil() as i32 + (sigma * 3.0).ceil() as i32 + 4
    } else {
        radius.ceil() as i32 + 2
    };
    let x0 = (cx.floor() as i32 - pad).max(0);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(win_w - 1);
    let y1 = (cy.ceil() as i32 + pad).min(win_h - 1);
    let s2 = 2.0 * sigma * sigma;

    for y in y0..=y1 {
        for x in x0..=x1 {
            let idx = ((y * win_w + x) * 4) as usize;
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            if shadow_alpha > 0.001 {
                let sd = ((px - cx).powi(2) + (py - (cy + 2.0)).powi(2)).sqrt() - radius;
                if sd >= 0.0 {
                    let sc = (-(sd * sd) / s2).exp() * shadow_alpha;
                    if sc > 0.003 {
                        blend_px(buf, idx, GEMINI_INK[0], GEMINI_INK[1], GEMINI_INK[2], sc);
                    }
                }
            }

            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - radius;
            if d < 1.0 {
                let cov = smoothstep(0.65, -0.65, d);
                if let Some((bc, bw)) = border {
                    let inner = smoothstep(0.65, -0.65, d + bw);
                    blend_px(buf, idx, fill[0], fill[1], fill[2], inner);
                    blend_px(buf, idx, bc[0], bc[1], bc[2], (cov - inner).clamp(0.0, 1.0));
                } else {
                    blend_px(buf, idx, fill[0], fill[1], fill[2], cov);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_aa_progress_ring_wh(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    fraction: f32,
    track_rgb: [u8; 3],
    fill_rgb: [u8; 3],
) {
    let frac = fraction.clamp(0.0, 1.0);
    let pad = (radius + thickness).ceil() as i32 + 2;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(win_w - 1);
    let y1 = (cy.ceil() as i32 + pad).min(win_h - 1);
    let half_t = thickness * 0.5;
    let sweep = frac * std::f32::consts::TAU;

    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_d = (dist - radius).abs() - half_t;
            if ring_d < 1.0 {
                let cov = smoothstep(0.65, -0.65, ring_d);
                let idx = ((y * win_w + x) * 4) as usize;
                let mut ang = dx.atan2(-dy);
                if ang < 0.0 {
                    ang += std::f32::consts::TAU;
                }
                if frac > 0.005 && ang <= sweep {
                    blend_px(buf, idx, fill_rgb[0], fill_rgb[1], fill_rgb[2], cov);
                } else {
                    blend_px(buf, idx, track_rgb[0], track_rgb[1], track_rgb[2], cov);
                }
            }
        }
    }
}

/// True RTL horizontal slider: fills smoothly from RIGHT to LEFT!
pub fn draw_aa_slider_rtl_wh(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    r: RECT,
    t: f32,
    fill_rgb: [u8; 3],
) {
    let t = t.clamp(0.0, 1.0);
    let cy = (r.top + r.bottom) / 2;
    let track = RECT {
        left: r.left,
        top: cy - 4,
        right: r.right,
        bottom: cy + 4,
    };
    draw_aa_round_rect_wh(
        buf,
        win_w,
        win_h,
        track,
        4.0,
        GEMINI_SURFACE,
        GEMINI_SURFACE,
        None,
        None,
    );

    let knob_x = r.right - ((r.right - r.left) as f32 * t).round() as i32;
    let knob_x = knob_x.clamp(r.left, r.right);
    if knob_x < r.right - 2 {
        let filled = RECT {
            left: knob_x.min(r.right - 6),
            top: cy - 4,
            right: r.right,
            bottom: cy + 4,
        };
        draw_aa_round_rect_wh(buf, win_w, win_h, filled, 4.0, fill_rgb, fill_rgb, None, None);
    }

    draw_aa_circle_wh(
        buf,
        win_w,
        win_h,
        knob_x as f32,
        cy as f32,
        9.0,
        GEMINI_WHITE,
        Some((fill_rgb, 2.4)),
        0.10,
    );
}

pub fn draw_aa_toggle_wh(buf: &mut [u8], win_w: i32, win_h: i32, r: RECT, on: bool) {
    let (bg, brd) = if on {
        (GEMINI_BLUE, Some((GEMINI_BLUE, 1.0)))
    } else {
        (GEMINI_SURFACE_HOV, Some((GEMINI_BORDER, 1.0)))
    };
    draw_aa_round_rect_wh(buf, win_w, win_h, r, 11.0, bg, bg, brd, None);
    let cy = (r.top + r.bottom) as f32 * 0.5;
    // RTL toggle: ON slides knob to the left, OFF stays on the right
    let kx = if on { r.left as f32 + 11.0 } else { r.right as f32 - 11.0 };
    draw_aa_circle_wh(buf, win_w, win_h, kx, cy, 7.5, GEMINI_WHITE, None, 0.08);
}

pub fn blit_rounded_image_wh(
    buf: &mut [u8],
    win_w: i32,
    win_h: i32,
    dst: RECT,
    radius: f32,
    img: &RgbaImage,
) {
    let dw = (dst.right - dst.left).max(1);
    let dh = (dst.bottom - dst.top).max(1);
    let cx = (dst.left + dst.right) as f32 * 0.5;
    let cy = (dst.top + dst.bottom) as f32 * 0.5;
    let hw = dw as f32 * 0.5;
    let hh = dh as f32 * 0.5;

    for dy in 0..dh {
        let y = dst.top + dy;
        if y < 0 || y >= win_h {
            continue;
        }
        let sy = (dy * img.height / dh).clamp(0, img.height - 1);
        for dx in 0..dw {
            let x = dst.left + dx;
            if x < 0 || x >= win_w {
                continue;
            }
            let d = sd_round_rect(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy, hw, hh, radius);
            if d >= 0.8 {
                continue;
            }
            let mask = smoothstep(0.65, -0.65, d);
            let sx = (dx * img.width / dw).clamp(0, img.width - 1);
            let sidx = ((sy * img.width + sx) * 4) as usize;
            let b = img.bgra[sidx];
            let g = img.bgra[sidx + 1];
            let r = img.bgra[sidx + 2];
            let a = (img.bgra[sidx + 3] as f32 / 255.0) * mask;
            let didx = ((y * win_w + x) * 4) as usize;
            blend_px(buf, didx, r, g, b, a);
        }
    }
}

pub unsafe fn draw_label(
    hdc: HDC,
    text: &str,
    mut r: RECT,
    size: i32,
    weight: i32,
    color: COLORREF,
    flags: u32,
) {
    let font = get_cached_font(hdc, size, weight);
    let old_f = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, color);
    let mut wtext = wide(text);
    let wlen = wtext.len() - 1;
    let _ = DrawTextW(
        hdc,
        &mut wtext[..wlen],
        &mut r,
        windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(flags),
    );
    SelectObject(hdc, old_f);
}

pub fn decode_image_bgra(
    bytes: &[u8],
    w_out: u32,
    h_out: u32,
    rotate_landscape: bool,
) -> RgbaImage {
    let mut img = image::load_from_memory(bytes).expect("decode image");
    if rotate_landscape {
        img = img.rotate90();
    }
    let rgba = img
        .resize_exact(w_out, h_out, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for (i, px) in rgba.pixels().enumerate() {
        bgra[i * 4] = px[2];
        bgra[i * 4 + 1] = px[1];
        bgra[i * 4 + 2] = px[0];
        bgra[i * 4 + 3] = px[3];
    }
    RgbaImage {
        width: w as i32,
        height: h as i32,
        bgra,
    }
}
