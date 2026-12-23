use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows::core::{Interface, Result, VARIANT};
use windows::Win32::Foundation::{POINT, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IServiceProvider,
};
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET, STRRET_CSTR, STRRET_OFFSET, STRRET_WSTR};
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, FWF_AUTOARRANGE, FWF_SNAPTOGRID, IEnumIDList, IFolderView, IFolderView2,
    IShellBrowser, IShellFolder, IShellWindows, SHGDN_FORPARSING, SID_STopLevelBrowser,
    SVGIO_ALLVIEW, SVGIO_SELECTION, SVSI_POSITIONITEM, SWC_DESKTOP, SWFO_NEEDDISPATCH,
    ShellWindows, _SVGIO,
};

pub const ICON_VISUAL_CENTER_OFFSET_X: f32 = 36.0;
pub const ICON_VISUAL_CENTER_OFFSET_Y: f32 = 36.0;

#[derive(Clone, Debug)]
pub struct DesktopIconInfo {
    pub parsing_name: String,
    pub display_name: String,
    /// Top-left desktop coordinate reported by Explorer `IFolderView::GetItemPosition`.
    pub raw_x: i32,
    pub raw_y: i32,
    /// Approximate visual center on screen for cloth bumps, selection box & broom collisions.
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IconBackupEntry {
    pub parsing_name: String,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IconsBackup {
    pub orig_folder_flags: Option<u32>,
    pub auto_arrange_was_on: bool,
    pub snap_to_grid_was_on: bool,
    #[serde(default)]
    pub snap_temporarily_disabled: bool,
    pub icons: Vec<IconBackupEntry>,
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Option<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Some(Self { should_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            // COM is already initialized on this thread with another concurrency model.
            Some(Self {
                should_uninit: false,
            })
        } else {
            None
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn backup_file_path() -> Option<PathBuf> {
    Some(crate::wallpaper::app_dir()?.join("icons_backup.json"))
}

pub fn has_icons_backup() -> bool {
    backup_file_path().is_some_and(|p| p.exists())
}

pub fn load_icons_backup() -> Option<IconsBackup> {
    let path = backup_file_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_icons_backup(backup: &IconsBackup) -> bool {
    let Some(path) = backup_file_path() else {
        return false;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(json) = serde_json::to_string_pretty(backup) else {
        return false;
    };
    fs::write(path, json).is_ok()
}

fn delete_icons_backup() {
    if let Some(path) = backup_file_path() {
        let _ = fs::remove_file(path);
    }
}

unsafe fn acquire_desktop_folder_view() -> Result<IFolderView> {
    let shell_windows: IShellWindows =
        CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;

    let loc = VARIANT::from(CSIDL_DESKTOP as i32);
    let empty = VARIANT::default();
    let mut hwnd: i32 = 0;

    let disp = shell_windows.FindWindowSW(
        &loc,
        &empty,
        SWC_DESKTOP,
        &mut hwnd,
        SWFO_NEEDDISPATCH,
    )?;

    let sp: IServiceProvider = disp.cast()?;
    let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser)?;
    let shell_view = browser.QueryActiveShellView()?;
    shell_view.cast()
}

unsafe fn strret_to_string(strret: &STRRET, pidl: *const ITEMIDLIST) -> String {
    let utype = strret.uType as i32;
    if utype == STRRET_WSTR.0 {
        let pwstr = strret.Anonymous.pOleStr;
        if pwstr.is_null() {
            return String::new();
        }
        let s = pwstr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s
    } else if utype == STRRET_OFFSET.0 {
        if pidl.is_null() {
            return String::new();
        }
        let off = strret.Anonymous.uOffset as usize;
        let ptr = (pidl as *const u8).add(off);
        let mut len = 0usize;
        while len < 520 && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
    } else if utype == STRRET_CSTR.0 {
        let bytes = &strret.Anonymous.cStr;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    } else {
        String::new()
    }
}

unsafe fn icon_name_from_pidl(
    shell_folder: Option<&IShellFolder>,
    pidl: *const ITEMIDLIST,
    fallback_idx: i32,
) -> (String, String) {
    let Some(sf) = shell_folder else {
        let fb = format!("idx:{fallback_idx}");
        return (fb.clone(), fb);
    };
    let mut sr_parse = STRRET::default();
    let parsing = if sf
        .GetDisplayNameOf(pidl, SHGDN_FORPARSING, &mut sr_parse)
        .is_ok()
    {
        strret_to_string(&sr_parse, pidl)
    } else {
        String::new()
    };
    let mut sr_disp = STRRET::default();
    let display = if sf
        .GetDisplayNameOf(
            pidl,
            windows::Win32::UI::Shell::SHGDN_NORMAL,
            &mut sr_disp,
        )
        .is_ok()
    {
        strret_to_string(&sr_disp, pidl)
    } else {
        String::new()
    };

    let key = if !parsing.is_empty() {
        parsing
    } else if !display.is_empty() {
        display.clone()
    } else {
        format!("idx:{fallback_idx}")
    };
    let label = if !display.is_empty() {
        display
    } else {
        key.rsplit(['\\', '/']).next().unwrap_or(&key).to_string()
    };
    (key, label)
}

unsafe fn read_icons_with_flag(flags: _SVGIO) -> Result<Vec<DesktopIconInfo>> {
    let folder_view = acquire_desktop_folder_view()?;
    let shell_folder: Option<IShellFolder> = folder_view.GetFolder().ok();

    if flags == SVGIO_SELECTION {
        let mut items = Vec::new();
        let Ok(enum_ids) = folder_view.Items::<IEnumIDList>(flags) else {
            return Ok(items);
        };
        let mut pidl_buf: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
        let mut idx = 0i32;
        while idx < 512 {
            let mut fetched = 0u32;
            let hr = enum_ids.Next(&mut pidl_buf, Some(&mut fetched));
            if hr.is_err() || fetched == 0 || pidl_buf[0].is_null() {
                break;
            }
            let pidl = pidl_buf[0];
            pidl_buf[0] = std::ptr::null_mut();
            let pos_res = folder_view.GetItemPosition(pidl);
            let (parsing_name, display_name) =
                icon_name_from_pidl(shell_folder.as_ref(), pidl, idx);
            CoTaskMemFree(Some(pidl as *const c_void));
            if let Ok(pt) = pos_res {
                items.push(DesktopIconInfo {
                    parsing_name,
                    display_name,
                    raw_x: pt.x,
                    raw_y: pt.y,
                    x: pt.x as f32 + ICON_VISUAL_CENTER_OFFSET_X,
                    y: pt.y as f32 + ICON_VISUAL_CENTER_OFFSET_Y,
                });
            }
            idx += 1;
        }
        return Ok(items);
    }

    let count = folder_view.ItemCount(flags)?;
    if count <= 0 || count > 512 {
        return Ok(Vec::new());
    }

    let mut items = Vec::with_capacity(count as usize);
    for i in 0..count {
        let Ok(pidl) = folder_view.Item(i) else {
            continue;
        };
        if pidl.is_null() {
            continue;
        }
        let pos_res = folder_view.GetItemPosition(pidl);
        let (parsing_name, display_name) =
            icon_name_from_pidl(shell_folder.as_ref(), pidl, i);
        CoTaskMemFree(Some(pidl as *const c_void));

        if let Ok(pt) = pos_res {
            items.push(DesktopIconInfo {
                parsing_name,
                display_name,
                raw_x: pt.x,
                raw_y: pt.y,
                x: pt.x as f32 + ICON_VISUAL_CENTER_OFFSET_X,
                y: pt.y as f32 + ICON_VISUAL_CENTER_OFFSET_Y,
            });
        }
    }
    Ok(items)
}

/// Reads real Windows Desktop icon screen coordinates via Shell COM (`IShellWindows` / `IFolderView`)
/// so icons under the rug create gentle organic wool bumps in the cloth without touching `explorer.exe` memory.
pub fn read_desktop_icon_positions() -> Vec<(f32, f32)> {
    let Some(_com) = ComGuard::init() else {
        return Vec::new();
    };
    unsafe {
        let Ok(folder_view) = acquire_desktop_folder_view() else {
            return Vec::new();
        };
        let Ok(count) = folder_view.ItemCount(SVGIO_ALLVIEW) else {
            return Vec::new();
        };
        if count <= 0 || count > 512 {
            return Vec::new();
        }
        let mut positions = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(pidl) = folder_view.Item(i) else {
                continue;
            };
            if pidl.is_null() {
                continue;
            }
            let pos_res = folder_view.GetItemPosition(pidl);
            CoTaskMemFree(Some(pidl as *const c_void));
            if let Ok(pt) = pos_res {
                positions.push((
                    pt.x as f32 + ICON_VISUAL_CENTER_OFFSET_X,
                    pt.y as f32 + ICON_VISUAL_CENTER_OFFSET_Y,
                ));
            }
        }
        positions
    }
}

/// Reads full desktop icon descriptors (stable parsing name + raw/center coords).
pub fn read_desktop_icons() -> Vec<DesktopIconInfo> {
    let Some(_com) = ComGuard::init() else {
        return Vec::new();
    };
    unsafe { read_icons_with_flag(SVGIO_ALLVIEW) }.unwrap_or_default()
}

/// Reads icons currently selected by the user on the Windows Desktop (`SVGIO_SELECTION`).
pub fn read_selected_desktop_icons() -> Vec<DesktopIconInfo> {
    let Some(_com) = ComGuard::init() else {
        return Vec::new();
    };
    unsafe { read_icons_with_flag(SVGIO_SELECTION) }.unwrap_or_default()
}

/// Queries current desktop `FOLDERFLAGS` (e.g., `FWF_AUTOARRANGE`, `FWF_SNAPTOGRID`) via `IFolderView2`.
pub fn get_desktop_folder_flags() -> Option<u32> {
    let _com = ComGuard::init()?;
    unsafe {
        let fv = acquire_desktop_folder_view().ok()?;
        let fv2: IFolderView2 = fv.cast().ok()?;
        fv2.GetCurrentFolderFlags().ok()
    }
}

pub fn is_auto_arrange_enabled(flags: u32) -> bool {
    (flags & (FWF_AUTOARRANGE.0 as u32)) != 0
}

pub fn is_snap_to_grid_enabled(flags: u32) -> bool {
    (flags & (FWF_SNAPTOGRID.0 as u32)) != 0
}

/// Updates specific desktop `FOLDERFLAGS` masked by `mask` via `IFolderView2::SetCurrentFolderFlags`.
pub fn set_desktop_folder_flags(mask: u32, flags: u32) -> bool {
    let Some(_com) = ComGuard::init() else {
        return false;
    };
    unsafe {
        let Ok(fv) = acquire_desktop_folder_view() else {
            return false;
        };
        let Ok(fv2) = fv.cast::<IFolderView2>() else {
            return false;
        };
        fv2.SetCurrentFolderFlags(mask, flags).is_ok()
    }
}

/// Ensures the original desktop icon layout & folder flags are saved before any sweep modifies them.
pub fn ensure_icons_backup() -> bool {
    if has_icons_backup() {
        return true;
    }
    let icons = read_desktop_icons();
    if icons.is_empty() {
        return false;
    }
    let flags = get_desktop_folder_flags();
    let auto_on = flags.is_some_and(is_auto_arrange_enabled);
    let snap_on = flags.is_some_and(is_snap_to_grid_enabled);
    let backup = IconsBackup {
        orig_folder_flags: flags,
        auto_arrange_was_on: auto_on,
        snap_to_grid_was_on: snap_on,
        snap_temporarily_disabled: false,
        icons: icons
            .into_iter()
            .map(|ic| IconBackupEntry {
                parsing_name: ic.parsing_name,
                x: ic.raw_x,
                y: ic.raw_y,
            })
            .collect(),
    };
    save_icons_backup(&backup)
}

/// Temporarily disables `FWF_SNAPTOGRID` during smooth interactive icon dragging so icons glide cleanly.
pub fn begin_temp_disable_snap() -> bool {
    let Some(flags) = get_desktop_folder_flags() else {
        return false;
    };
    if !is_snap_to_grid_enabled(flags) {
        return false;
    }
    let mask = FWF_SNAPTOGRID.0 as u32;
    if set_desktop_folder_flags(mask, 0) {
        if let Some(mut b) = load_icons_backup() {
            b.snap_temporarily_disabled = true;
            save_icons_backup(&b);
        }
        true
    } else {
        false
    }
}

/// Restores `FWF_SNAPTOGRID` immediately after a sweep completes (or on startup crash recovery).
/// Does NOT re-enable `FWF_AUTOARRANGE` here because doing so would immediately evict swept icons
/// out from under the rug!
pub fn end_temp_disable_snap() {
    let Some(mut b) = load_icons_backup() else {
        return;
    };
    if b.snap_temporarily_disabled && b.snap_to_grid_was_on {
        let mask = FWF_SNAPTOGRID.0 as u32;
        let _ = set_desktop_folder_flags(mask, mask);
        b.snap_temporarily_disabled = false;
        save_icons_backup(&b);
    }
}

/// Moves desktop icons by stable parsing name in a single batched `SelectAndPositionItems` COM call.
/// Positions `(raw_x, raw_y)` are Explorer top-left icon coordinates.
pub fn move_desktop_icons_by_name(moves: &[(String, i32, i32)]) -> usize {
    if moves.is_empty() {
        return 0;
    }
    let Some(_com) = ComGuard::init() else {
        return 0;
    };
    let target_map: HashMap<&str, (i32, i32)> = moves
        .iter()
        .map(|(name, x, y)| (name.as_str(), (*x, *y)))
        .collect();

    unsafe {
        let Ok(folder_view) = acquire_desktop_folder_view() else {
            return 0;
        };
        let shell_folder: Option<IShellFolder> = folder_view.GetFolder().ok();
        let Ok(count) = folder_view.ItemCount(SVGIO_ALLVIEW) else {
            return 0;
        };
        if count <= 0 || count > 512 {
            return 0;
        }

        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::with_capacity(moves.len());
        let mut pts: Vec<POINT> = Vec::with_capacity(moves.len());

        for i in 0..count {
            let Ok(pidl) = folder_view.Item(i) else {
                continue;
            };
            if pidl.is_null() {
                continue;
            }
            let (parsing_name, _) = icon_name_from_pidl(shell_folder.as_ref(), pidl, i);
            if let Some(&(tx, ty)) = target_map.get(parsing_name.as_str()) {
                pidls.push(pidl);
                pts.push(POINT { x: tx, y: ty });
            } else {
                CoTaskMemFree(Some(pidl as *const c_void));
            }
        }

        let moved = if !pidls.is_empty() {
            let const_pidls: Vec<*const ITEMIDLIST> =
                pidls.iter().map(|&p| p as *const ITEMIDLIST).collect();
            let ok = folder_view
                .SelectAndPositionItems(
                    const_pidls.len() as u32,
                    const_pidls.as_ptr(),
                    Some(pts.as_ptr()),
                    SVSI_POSITIONITEM.0 as u32,
                )
                .is_ok();
            if ok { pidls.len() } else { 0 }
        } else {
            0
        };

        for pidl in pidls {
            CoTaskMemFree(Some(pidl as *const c_void));
        }
        moved
    }
}

/// Restores all backed-up desktop icon positions and original `FWF_AUTOARRANGE` / `FWF_SNAPTOGRID` flags.
pub fn restore_icons_from_backup() -> std::result::Result<usize, String> {
    let Some(backup) = load_icons_backup() else {
        return Err("لا توجد نسخة احتياطية لأماكن الأيقونات بعد.".to_string());
    };

    // Temporarily disable AutoArrange & SnapToGrid so Explorer honors exact original positions
    let auto_mask = FWF_AUTOARRANGE.0 as u32;
    let snap_mask = FWF_SNAPTOGRID.0 as u32;
    let _ = set_desktop_folder_flags(auto_mask | snap_mask, 0);

    let moves: Vec<(String, i32, i32)> = backup
        .icons
        .iter()
        .map(|e| (e.parsing_name.clone(), e.x, e.y))
        .collect();
    let restored = move_desktop_icons_by_name(&moves);

    // Restore original flags
    let mut target_flags = 0u32;
    if backup.auto_arrange_was_on {
        target_flags |= auto_mask;
    }
    if backup.snap_to_grid_was_on {
        target_flags |= snap_mask;
    }
    let _ = set_desktop_folder_flags(auto_mask | snap_mask, target_flags);

    delete_icons_backup();
    Ok(restored)
}
