use std::fs;
use std::path::PathBuf;

#[cfg(not(feature = "store-msix"))]
use windows::core::PCWSTR;
#[cfg(not(feature = "store-msix"))]
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};

#[cfg(not(feature = "store-msix"))]
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(not(feature = "store-msix"))]
const RUN_VALUE_NAME: &str = "UnderTheRug";
#[cfg(feature = "store-msix")]
const STARTUP_TASK_ID: &str = "UnderTheRugStartup";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnimationMode {
    Classic = 0,
    RealisticCloth = 1,
}

impl Default for AnimationMode {
    fn default() -> Self {
        Self::RealisticCloth
    }
}

#[derive(Clone, Copy)]
pub struct SavedConfig {
    pub active_rug: usize,
    pub active_floor: Option<usize>,
    pub scale: f32,
    pub opacity: f32,
    pub dust_enabled: bool,
    pub broom_enabled: bool,
    pub sfx_enabled: bool,
    pub witch_pos: Option<(f32, f32)>,
    pub witch_facing_right: bool,
    pub rug_visible: bool,
    pub rotation: u8,
    pub animation_mode: AnimationMode,
}

impl Default for SavedConfig {
    fn default() -> Self {
        Self {
            active_rug: 0,
            active_floor: None,
            scale: 1.0,
            opacity: 1.0,
            dust_enabled: true,
            broom_enabled: false,
            sfx_enabled: true,
            witch_pos: None,
            witch_facing_right: false,
            rug_visible: true,
            rotation: 0,
            animation_mode: AnimationMode::RealisticCloth,
        }
    }
}

#[cfg(not(feature = "store-msix"))]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let filename = if cfg!(feature = "physics-preview") {
        "settings-physics-v2.cfg"
    } else {
        "settings.cfg"
    };
    Some(PathBuf::from(appdata).join("UnderTheRug").join(filename))
}

pub fn load_config() -> SavedConfig {
    let mut cfg = SavedConfig::default();
    let Some(path) = config_path() else {
        return cfg;
    };
    let Ok(content) = fs::read_to_string(path) else {
        return cfg;
    };
    for line in content.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        match k {
            "active_rug" => {
                if let Ok(n) = v.parse::<usize>() {
                    cfg.active_rug = n.min(crate::renderer::NUM_RUGS - 1);
                }
            }
            "active_floor" => {
                if v.eq_ignore_ascii_case("none") {
                    cfg.active_floor = None;
                } else if let Ok(n) = v.parse::<usize>() {
                    if n < crate::wallpaper::NUM_FLOORS {
                        cfg.active_floor = Some(n);
                    }
                }
            }
            "scale" => {
                if let Ok(s) = v.parse::<f32>() {
                    cfg.scale = s.clamp(0.55, 1.55);
                }
            }
            "opacity" => {
                if let Ok(o) = v.parse::<f32>() {
                    cfg.opacity = o.clamp(0.65, 1.0);
                }
            }
            "dust_enabled" => {
                if let Ok(b) = v.parse::<bool>() {
                    cfg.dust_enabled = b;
                }
            }
            "broom_enabled" => {
                if let Ok(b) = v.parse::<bool>() {
                    cfg.broom_enabled = b;
                }
            }
            "sfx_enabled" => {
                if let Ok(b) = v.parse::<bool>() {
                    cfg.sfx_enabled = b;
                }
            }
            "witch_pos" => {
                if v.eq_ignore_ascii_case("none") {
                    cfg.witch_pos = None;
                } else if let Some((xs, ys)) = v.split_once(',') {
                    if let (Ok(x), Ok(y)) = (xs.trim().parse::<f32>(), ys.trim().parse::<f32>()) {
                        if x.is_finite() && y.is_finite() {
                            cfg.witch_pos = Some((x, y));
                        }
                    }
                }
            }
            "witch_facing_right" => {
                if let Ok(b) = v.parse::<bool>() {
                    cfg.witch_facing_right = b;
                }
            }
            "rug_visible" => {
                if let Ok(b) = v.parse::<bool>() {
                    cfg.rug_visible = b;
                }
            }
            "rotation" => {
                if let Ok(r) = v.parse::<u8>() {
                    cfg.rotation = r % 4;
                }
            }
            "animation_mode" => {
                if v.eq_ignore_ascii_case("classic") || v == "0" {
                    cfg.animation_mode = AnimationMode::Classic;
                } else if v.eq_ignore_ascii_case("realistic") || v == "1" {
                    cfg.animation_mode = AnimationMode::RealisticCloth;
                }
            }
            _ => {}
        }
    }
    cfg
}

pub fn save_config(cfg: &SavedConfig) {
    let Some(path) = config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let floor_str = match cfg.active_floor {
        Some(f) if f < crate::wallpaper::NUM_FLOORS => f.to_string(),
        _ => "none".to_string(),
    };
    let anim_str = match cfg.animation_mode {
        AnimationMode::Classic => "classic",
        AnimationMode::RealisticCloth => "realistic",
    };
    let witch_pos_str = match cfg.witch_pos {
        Some((x, y)) if x.is_finite() && y.is_finite() => format!("{x:.1},{y:.1}"),
        _ => "none".to_string(),
    };
    let body = format!(
        "active_rug={}\nactive_floor={}\nscale={:.4}\nopacity={:.4}\ndust_enabled={}\nbroom_enabled={}\nsfx_enabled={}\nwitch_pos={}\nwitch_facing_right={}\nrug_visible={}\nrotation={}\nanimation_mode={}\n",
        cfg.active_rug.min(crate::renderer::NUM_RUGS - 1),
        floor_str,
        cfg.scale.clamp(0.55, 1.55),
        cfg.opacity.clamp(0.65, 1.0),
        cfg.dust_enabled,
        cfg.broom_enabled,
        cfg.sfx_enabled,
        witch_pos_str,
        cfg.witch_facing_right,
        cfg.rug_visible,
        cfg.rotation % 4,
        anim_str,
    );
    let _ = fs::write(path, body);
}

#[cfg(feature = "store-msix")]
struct ComInitGuard {
    should_uninit: bool,
}

#[cfg(feature = "store-msix")]
impl ComInitGuard {
    fn init() -> Option<Self> {
        use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Some(Self { should_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Some(Self {
                should_uninit: false,
            })
        } else {
            None
        }
    }
}

#[cfg(feature = "store-msix")]
impl Drop for ComInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(feature = "store-msix")]
pub fn is_autostart_enabled() -> bool {
    use windows::core::HSTRING;
    use windows::ApplicationModel::{StartupTask, StartupTaskState};

    let Some(_com) = ComInitGuard::init() else {
        return false;
    };
    let Ok(op) = StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK_ID)) else {
        return false;
    };
    let Ok(task) = op.get() else {
        return false;
    };
    matches!(
        task.State(),
        Ok(StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
    )
}

#[cfg(feature = "store-msix")]
pub fn set_autostart_enabled(enabled: bool) -> bool {
    use windows::core::HSTRING;
    use windows::ApplicationModel::{StartupTask, StartupTaskState};

    let Some(_com) = ComInitGuard::init() else {
        return false;
    };
    let Ok(op) = StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK_ID)) else {
        return false;
    };
    let Ok(task) = op.get() else {
        return false;
    };
    if enabled {
        let Ok(req_op) = task.RequestEnableAsync() else {
            return false;
        };
        matches!(
            req_op.get(),
            Ok(StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
        )
    } else {
        task.Disable().is_ok()
    }
}

#[cfg(not(feature = "store-msix"))]
pub fn is_autostart_enabled() -> bool {
    unsafe {
        let subkey = wide(RUN_SUBKEY);
        let name = wide(RUN_VALUE_NAME);
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let res = RegQueryValueExW(
            hkey,
            PCWSTR(name.as_ptr()),
            None,
            None,
            None,
            None,
        );
        let _ = RegCloseKey(hkey);
        res.is_ok()
    }
}

#[cfg(not(feature = "store-msix"))]
pub fn set_autostart_enabled(enabled: bool) -> bool {
    unsafe {
        let subkey = wide(RUN_SUBKEY);
        let name = wide(RUN_VALUE_NAME);
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }

        let ok = if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\" --startup", exe.display());
                let wcmd = wide(&cmd);
                let bytes = std::slice::from_raw_parts(
                    wcmd.as_ptr() as *const u8,
                    wcmd.len() * std::mem::size_of::<u16>(),
                );
                RegSetValueExW(
                    hkey,
                    PCWSTR(name.as_ptr()),
                    0,
                    REG_SZ,
                    Some(bytes),
                )
                .is_ok()
            } else {
                false
            }
        } else {
            // Deleting a missing value is treated as success for disabling
            let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            true
        };

        let _ = RegCloseKey(hkey);
        ok
    }
}
