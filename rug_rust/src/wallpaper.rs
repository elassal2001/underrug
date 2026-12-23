use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SystemParametersInfoW,
};

pub const NUM_FLOORS: usize = 10;

pub const FLOOR_PARQUET_OAK_LIGHT: &[u8] =
    include_bytes!("../../assets/floors/parquet_oak_light.jpg");
pub const FLOOR_PARQUET_HONEY: &[u8] = include_bytes!("../../assets/floors/parquet_honey.jpg");
pub const FLOOR_PARQUET_CARAMEL: &[u8] =
    include_bytes!("../../assets/floors/parquet_caramel.jpg");
pub const FLOOR_PARQUET_BRIGHT: &[u8] =
    include_bytes!("../../assets/floors/parquet_bright.jpg");
pub const FLOOR_PARQUET_CLASSIC: &[u8] =
    include_bytes!("../../assets/floors/parquet_classic.jpg");

pub const FLOOR_CERAMIC_BEIGE: &[u8] = include_bytes!("../../assets/floors/ceramic_beige.jpg");
pub const FLOOR_CERAMIC_MARBLE: &[u8] = include_bytes!("../../assets/floors/ceramic_marble.jpg");
pub const FLOOR_CERAMIC_TERRAZZO: &[u8] =
    include_bytes!("../../assets/floors/ceramic_terrazzo.jpg");
pub const FLOOR_CERAMIC_CHECKER: &[u8] = include_bytes!("../../assets/floors/ceramic_checker.jpg");
pub const FLOOR_CERAMIC_TERRACOTTA: &[u8] =
    include_bytes!("../../assets/floors/ceramic_terracotta.jpg");

pub const FLOOR_TEXTURES: [&[u8]; NUM_FLOORS] = [
    FLOOR_PARQUET_OAK_LIGHT,
    FLOOR_PARQUET_HONEY,
    FLOOR_PARQUET_CARAMEL,
    FLOOR_PARQUET_BRIGHT,
    FLOOR_PARQUET_CLASSIC,
    FLOOR_CERAMIC_BEIGE,
    FLOOR_CERAMIC_MARBLE,
    FLOOR_CERAMIC_TERRAZZO,
    FLOOR_CERAMIC_CHECKER,
    FLOOR_CERAMIC_TERRACOTTA,
];

/// Tile size multiplier relative to screen height so planks/tiles look realistic room-scale
pub const FLOOR_TILE_HEIGHT_RATIO: [f32; NUM_FLOORS] = [
    0.78, // parquet_oak_light (~15 planks tall on 1080p)
    0.88, // parquet_honey
    0.82, // parquet_caramel
    0.78, // parquet_bright
    0.88, // parquet_classic
    0.42, // ceramic_beige
    0.42, // ceramic_marble
    0.42, // ceramic_terrazzo
    0.42, // ceramic_checker
    0.42, // ceramic_terracotta
];

const DESKTOP_REG_KEY: &str = "Control Panel\\Desktop";
static WALLPAPER_IO_LOCK: Mutex<()> = Mutex::new(());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn app_dir() -> Option<PathBuf> {
    #[cfg(feature = "store-msix")]
    {
        // Under MSIX, %APPDATA% is virtualized inside the package VFS and cannot be read
        // by explorer.exe / SystemParametersInfoW(SPI_SETDESKWALLPAPER).
        // ApplicationData::Current().LocalFolder().Path() resolves to the real physical
        // LocalState path on disk, which the OS wallpaper host can read directly.
        if let Ok(app_data) = windows::Storage::ApplicationData::Current() {
            if let Ok(local_folder) = app_data.LocalFolder() {
                if let Ok(path_hstr) = local_folder.Path() {
                    let s = path_hstr.to_string_lossy();
                    if !s.is_empty() {
                        return Some(PathBuf::from(s).join("UnderTheRug"));
                    }
                }
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Some(PathBuf::from(local).join("UnderTheRug"));
        }
    }
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("UnderTheRug"))
}

fn rendered_wallpaper_path() -> Option<PathBuf> {
    Some(app_dir()?.join("rendered_floor.png"))
}

fn backup_meta_path() -> Option<PathBuf> {
    Some(app_dir()?.join("orig_wallpaper.cfg"))
}

fn read_desktop_reg_str(name: &str, default_val: &str) -> String {
    unsafe {
        let subkey = wide(DESKTOP_REG_KEY);
        let mut hkey = Default::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return default_val.to_string();
        }
        let val_name = wide(name);
        let mut buf = [0u16; 64];
        let mut bytes = (buf.len() * 2) as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut bytes),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok && bytes >= 2 {
            let len = ((bytes as usize) / 2).saturating_sub(1);
            String::from_utf16_lossy(&buf[..len])
        } else {
            default_val.to_string()
        }
    }
}

fn write_desktop_reg_str(name: &str, value: &str) {
    unsafe {
        let subkey = wide(DESKTOP_REG_KEY);
        let mut hkey = Default::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .is_ok()
        {
            let val_name = wide(name);
            let wval = wide(value);
            let byte_slice =
                std::slice::from_raw_parts(wval.as_ptr() as *const u8, wval.len() * 2);
            let _ = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(byte_slice));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn get_current_windows_wallpaper() -> String {
    unsafe {
        let mut buf = [0u16; 520];
        let ok = SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            Default::default(),
        )
        .is_ok();
        if ok {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        } else {
            String::new()
        }
    }
}

fn set_windows_wallpaper_file(path: &Path) -> bool {
    let mut wpath = wide(&path.to_string_lossy());
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wpath.as_mut_ptr() as *mut c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    }
}

pub fn has_wallpaper_backup() -> bool {
    backup_meta_path().is_some_and(|p| p.exists())
}

pub fn backup_original_wallpaper_if_needed() {
    let Some(dir) = app_dir() else {
        return;
    };
    let Some(meta_path) = backup_meta_path() else {
        return;
    };
    if meta_path.exists() {
        return;
    }
    let _ = fs::create_dir_all(&dir);

    let current = get_current_windows_wallpaper();
    let style = read_desktop_reg_str("WallpaperStyle", "10");
    let tile = read_desktop_reg_str("TileWallpaper", "0");

    // Avoid backing up our own rendered wallpaper if it somehow persisted
    let rendered = rendered_wallpaper_path();
    let is_ours = rendered
        .as_ref()
        .is_some_and(|r| r.to_string_lossy().eq_ignore_ascii_case(&current));

    let orig_path = if is_ours { String::new() } else { current };
    let mut backup_copy = String::new();
    if !orig_path.is_empty() && Path::new(&orig_path).exists() {
        let ext = Path::new(&orig_path)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .unwrap_or("jpg");
        let copy_path = dir.join(format!("orig_wallpaper_backup.{}", ext));
        if fs::copy(&orig_path, &copy_path).is_ok() {
            backup_copy = copy_path.to_string_lossy().into_owned();
        }
    }

    let body = format!(
        "orig_path={}\nbackup_copy={}\nstyle={}\ntile={}\n",
        orig_path, backup_copy, style, tile
    );
    let _ = fs::write(meta_path, body);
}

pub fn save_and_apply_rendered_wallpaper(rgba: Vec<u8>, width: u32, height: u32) -> bool {
    let _guard = WALLPAPER_IO_LOCK.lock().unwrap();
    let Some(dir) = app_dir() else {
        return false;
    };
    let Some(out_path) = rendered_wallpaper_path() else {
        return false;
    };
    backup_original_wallpaper_if_needed();
    let _ = fs::create_dir_all(&dir);

    let Some(img) = image::RgbaImage::from_raw(width, height, rgba) else {
        return false;
    };
    if img.save(&out_path).is_err() {
        return false;
    }

    write_desktop_reg_str("WallpaperStyle", "10"); // Fill (exact 1:1 with screen dimensions)
    write_desktop_reg_str("TileWallpaper", "0");
    set_windows_wallpaper_file(&out_path)
}

pub fn restore_original_wallpaper() -> bool {
    let _guard = WALLPAPER_IO_LOCK.lock().unwrap();
    let Some(meta_path) = backup_meta_path() else {
        return false;
    };
    let Ok(content) = fs::read_to_string(&meta_path) else {
        return false;
    };

    let mut orig_path = String::new();
    let mut backup_copy = String::new();
    let mut style = "10".to_string();
    let mut tile = "0".to_string();

    for line in content.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "orig_path" => orig_path = v.trim().to_string(),
            "backup_copy" => backup_copy = v.trim().to_string(),
            "style" => style = v.trim().to_string(),
            "tile" => tile = v.trim().to_string(),
            _ => {}
        }
    }

    write_desktop_reg_str("WallpaperStyle", &style);
    write_desktop_reg_str("TileWallpaper", &tile);

    // Prefer non-TranscodedWallpaper original path if it still exists, otherwise our preserved copy
    let is_transcoded = orig_path
        .to_ascii_lowercase()
        .contains("transcodedwallpaper");
    let target = if !orig_path.is_empty() && !is_transcoded && Path::new(&orig_path).exists() {
        PathBuf::from(&orig_path)
    } else if !backup_copy.is_empty() && Path::new(&backup_copy).exists() {
        PathBuf::from(&backup_copy)
    } else if !orig_path.is_empty() && Path::new(&orig_path).exists() {
        PathBuf::from(&orig_path)
    } else {
        let _ = fs::remove_file(&meta_path);
        return false;
    };

    let ok = set_windows_wallpaper_file(&target);
    let _ = fs::remove_file(&meta_path);
    ok
}
