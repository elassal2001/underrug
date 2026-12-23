use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL};

use crate::config;
use crate::supabase_config::SupabaseConfig;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WM_APP_UPDATE_EVENT: u32 = 0x8000 + 43; // WM_APP + 43
pub const PLATFORM_ID: &str = "windows-x64";

/// Embedded Ed25519 release-signing public key (32 bytes, base64).
/// Private key stays strictly offline on the developer release machine (signed via `rug_signer`).
pub const RELEASE_PUBLIC_KEY_B64: &str = "6OiO3CKa19ZqIvT+l6orU85QqWhdjBRxHbzeA7h4K60=";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateManifest {
    pub version: String,
    pub version_code: u64,
    pub download_url: String,
    pub mirror_url: Option<String>,
    pub file_size: u64,
    pub sha256: String,
    pub ed25519_sig: String,
    pub notes_ar: String,
    pub is_mandatory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateManifest),
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    ReadyToInstall {
        version: String,
        staged_path: PathBuf,
        is_mandatory: bool,
    },
    Installing,
    Error(String),
}

#[derive(Clone, Debug)]
pub enum UpdateRequest {
    CheckNow { silent: bool },
    StartDownload(UpdateManifest),
    CancelDownload,
}

#[derive(Clone, Debug)]
pub enum UpdateEvent {
    CheckCompleted {
        silent: bool,
        available: Option<UpdateManifest>,
        error: Option<String>,
    },
    DownloadProgress {
        version: String,
        downloaded: u64,
        total: u64,
    },
    DownloadFinished {
        version: String,
        staged_path: PathBuf,
        is_mandatory: bool,
    },
    DownloadFailed {
        error: String,
    },
}

pub struct UpdateBridge {
    req_tx: Sender<UpdateRequest>,
    evt_rx: Receiver<UpdateEvent>,
    cancel_flag: Arc<AtomicBool>,
}

impl UpdateBridge {
    pub fn spawn(notify_hwnd: HWND, cfg: SupabaseConfig, device_id: String) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<UpdateRequest>();
        let (evt_tx, evt_rx) = mpsc::channel::<UpdateEvent>();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel_flag);
        let hwnd_raw = notify_hwnd.0 as isize;

        thread::spawn(move || {
            let notify = move |ev: UpdateEvent| {
                let _ = evt_tx.send(ev);
                if hwnd_raw != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut std::ffi::c_void),
                            WM_APP_UPDATE_EVENT,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            };

            while let Ok(req) = req_rx.recv() {
                match req {
                    UpdateRequest::CheckNow { silent } => {
                        match check_for_update(&cfg, &device_id, APP_VERSION) {
                            Ok(manifest) => notify(UpdateEvent::CheckCompleted {
                                silent,
                                available: manifest,
                                error: None,
                            }),
                            Err(err) => notify(UpdateEvent::CheckCompleted {
                                silent,
                                available: None,
                                error: Some(err),
                            }),
                        }
                    }
                    UpdateRequest::StartDownload(manifest) => {
                        worker_cancel.store(false, Ordering::SeqCst);
                        let ver = manifest.version.clone();
                        let mand = manifest.is_mandatory;
                        match download_and_verify(&manifest, &worker_cancel, |dl, total| {
                            notify(UpdateEvent::DownloadProgress {
                                version: ver.clone(),
                                downloaded: dl,
                                total,
                            });
                        }) {
                            Ok(staged_path) => notify(UpdateEvent::DownloadFinished {
                                version: ver,
                                staged_path,
                                is_mandatory: mand,
                            }),
                            Err(err) => notify(UpdateEvent::DownloadFailed { error: err }),
                        }
                    }
                    UpdateRequest::CancelDownload => {
                        worker_cancel.store(true, Ordering::SeqCst);
                    }
                }
            }
        });

        Self {
            req_tx,
            evt_rx,
            cancel_flag,
        }
    }

    pub fn send(&self, req: UpdateRequest) {
        if matches!(req, UpdateRequest::CancelDownload) {
            self.cancel_flag.store(true, Ordering::SeqCst);
        }
        let _ = self.req_tx.send(req);
    }

    pub fn poll_events(&self) -> Vec<UpdateEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw
        .trim()
        .trim_start_matches(|c: char| c == 'v' || c == 'V')
        .split(['-', '+'])
        .next()?;
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

fn updates_staging_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("UnderTheRug").join("updates");
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("UnderTheRug").join("updates");
    }
    std::env::temp_dir().join("UnderTheRug_updates")
}

fn check_for_update(
    cfg: &SupabaseConfig,
    device_id: &str,
    current_version: &str,
) -> Result<Option<UpdateManifest>, String> {
    if !cfg.is_configured() {
        return Err("إعدادات خادم التحديثات غير مضبوطة".to_string());
    }

    let endpoint = format!("{}/functions/v1/{}", cfg.url, cfg.fn_check_update);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(12))
        .build();

    let body = json!({
        "current_version": current_version,
        "channel": cfg.update_channel,
        "platform": PLATFORM_ID,
        "device_id": device_id,
    });

    let resp = agent
        .post(&endpoint)
        .set("apikey", &cfg.publishable_key)
        .set("Content-Type", "application/json")
        .set("x-device-id", device_id)
        .send_json(body)
        .map_err(|e| format!("تعذر الاتصال بخادم التحديثات: {}", e))?;

    let v: Value = resp
        .into_json()
        .map_err(|e| format!("استجابة غير صالحة من الخادم: {}", e))?;

    if !v.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let msg = v
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("خطأ غير معروف في فحص التحديث");
        return Err(msg.to_string());
    }

    if !v
        .get("update_available")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(None);
    }

    let version = v
        .get("latest_version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !is_newer_version(current_version, &version) {
        return Ok(None);
    }

    let download_url = v
        .get("download_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !download_url.starts_with("https://") {
        return Err("رابط التحديث غير آمن أو غير صالح".to_string());
    }

    let file_size = v.get("file_size").and_then(Value::as_u64).unwrap_or(0);
    let sha256 = v
        .get("sha256")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let ed25519_sig = v
        .get("ed25519_sig")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if file_size == 0 || sha256.len() != 64 || ed25519_sig.is_empty() {
        return Err("بيانات التحقق الخاصة بالتحديث غير مكتملة".to_string());
    }

    let mirror_url = v
        .get("mirror_url")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("https://"));

    Ok(Some(UpdateManifest {
        version,
        version_code: v.get("version_code").and_then(Value::as_u64).unwrap_or(0),
        download_url,
        mirror_url,
        file_size,
        sha256,
        ed25519_sig,
        notes_ar: v
            .get("notes_ar")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        is_mandatory: v
            .get("is_mandatory")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }))
}

pub fn verify_manifest_with_key(
    pub_key_b64: &str,
    version: &str,
    file_size: u64,
    actual_sha256_hex: &str,
    expected_sha256_hex: &str,
    sig_b64: &str,
) -> Result<(), String> {
    let actual_norm = actual_sha256_hex.trim().to_ascii_lowercase();
    let expected_norm = expected_sha256_hex.trim().to_ascii_lowercase();
    if actual_norm.len() != 64 || actual_norm.as_bytes() != expected_norm.as_bytes() {
        return Err("فشل فحص SHA-256: الملف تالف أو غير مطابق".to_string());
    }

    let pk_bytes = base64::engine::general_purpose::STANDARD
        .decode(pub_key_b64.trim())
        .map_err(|_| "المفتاح العام غير صالح".to_string())?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| "طول المفتاح العام غير صحيح".to_string())?;
    let verifying_key =
        VerifyingKey::from_bytes(&pk_arr).map_err(|_| "المفتاح العام معطوب".to_string())?;

    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(sig_b64.trim())
        .map_err(|_| "صيغة التوقيع التشفيري غير صالحة".to_string())?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "طول التوقيع التشفيري غير صحيح".to_string())?;
    let signature = Signature::from_bytes(&sig_arr);

    let canonical = format!("under-the-rug:{}:{}:{}", version, file_size, actual_norm);
    verifying_key
        .verify(canonical.as_bytes(), &signature)
        .map_err(|_| "فشل التحقق من توقيع Ed25519 للملف المنزّل".to_string())
}

pub fn validate_pe_header(path: &Path) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("تعذر فتح الملف للتحقق: {}", e))?;
    let meta = f
        .metadata()
        .map_err(|e| format!("تعذر قراءة حجم الملف: {}", e))?;
    if meta.len() < 0x40 {
        return Err("الملف المنزّل صغير جداً وليس برنامج ويندوز صالح".to_string());
    }
    let mut header = [0u8; 0x40];
    f.read_exact(&mut header)
        .map_err(|e| format!("فشل قراءة ترويسة MZ: {}", e))?;
    if &header[0..2] != b"MZ" {
        return Err("الملف المنزّل لا يبدأ بترويسة MZ صالحة".to_string());
    }
    let pe_offset = u32::from_le_bytes([header[0x3C], header[0x3D], header[0x3E], header[0x3F]]) as u64;
    if pe_offset + 4 > meta.len() {
        return Err("إزاحة ترويسة PE غير صالحة".to_string());
    }
    use std::io::{Seek, SeekFrom};
    f.seek(SeekFrom::Start(pe_offset))
        .map_err(|e| format!("فشل الانتقال لترويسة PE: {}", e))?;
    let mut pe_sig = [0u8; 4];
    f.read_exact(&mut pe_sig)
        .map_err(|e| format!("فشل قراءة ترويسة PE: {}", e))?;
    if &pe_sig != b"PE\0\0" {
        return Err("الملف المنزّل ليس ملف PE تنفيذي صالح".to_string());
    }
    Ok(())
}

fn stream_download_to_part(
    url: &str,
    part_path: &Path,
    expected_size: u64,
    cancel_flag: &AtomicBool,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build();

    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("تعذر تنزيل التحديث: {}", e))?;

    let content_len = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(expected_size);
    let total = if expected_size > 0 { expected_size } else { content_len };

    let mut file = File::create(part_path)
        .map_err(|e| format!("تعذر إنشاء ملف التحميل المؤقت: {}", e))?;
    let mut reader = resp.into_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;

    on_progress(0, total);
    loop {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err("تم إلغاء التحميل".to_string());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("انقطع الاتصال أثناء التحميل: {}", e))?;
        if n == 0 {
            break;
        }
        downloaded += n as u64;
        if expected_size > 0 && downloaded > expected_size {
            return Err("حجم الملف المنزّل يتجاوز الحجم المتوقع".to_string());
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("فشل الكتابة على القرص: {}", e))?;
        hasher.update(&buf[..n]);

        if downloaded - last_reported >= 192 * 1024 || downloaded >= total {
            last_reported = downloaded;
            on_progress(downloaded, total);
        }
    }
    file.flush()
        .map_err(|e| format!("فشل إتمام كتابة الملف على القرص: {}", e))?;

    if downloaded != expected_size {
        return Err(format!(
            "حجم الملف المنزّل غير مكتمل ({} من {} بايت)",
            downloaded, expected_size
        ));
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{:02x}", b));
    }
    Ok(hex)
}

fn download_and_verify(
    manifest: &UpdateManifest,
    cancel_flag: &AtomicBool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let dir = updates_staging_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("تعذر إنشاء مجلد التحديثات: {}", e))?;

    let safe_ver: String = manifest
        .version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let part_path = dir.join(format!("under_the_rug_v{}.part", safe_ver));
    let ready_path = dir.join(format!("under_the_rug_v{}.ready.exe", safe_ver));
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&ready_path);

    let sha_res = match stream_download_to_part(
        &manifest.download_url,
        &part_path,
        manifest.file_size,
        cancel_flag,
        &mut on_progress,
    ) {
        Ok(hex) => Ok(hex),
        Err(primary_err) => {
            if cancel_flag.load(Ordering::SeqCst) {
                Err(primary_err)
            } else if let Some(mirror) = manifest.mirror_url.as_deref() {
                stream_download_to_part(
                    mirror,
                    &part_path,
                    manifest.file_size,
                    cancel_flag,
                    &mut on_progress,
                )
                .map_err(|m_err| format!("{} | {}", primary_err, m_err))
            } else {
                Err(primary_err)
            }
        }
    };

    let actual_sha = match sha_res {
        Ok(hex) => hex,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            return Err(e);
        }
    };

    if let Err(e) = verify_manifest_with_key(
        RELEASE_PUBLIC_KEY_B64,
        &manifest.version,
        manifest.file_size,
        &actual_sha,
        &manifest.sha256,
        &manifest.ed25519_sig,
    ) {
        let _ = fs::remove_file(&part_path);
        return Err(e);
    }

    if let Err(e) = validate_pe_header(&part_path) {
        let _ = fs::remove_file(&part_path);
        return Err(e);
    }

    fs::rename(&part_path, &ready_path)
        .map_err(|e| format!("تعذر تجهيز ملف التحديث بعد التحقق: {}", e))?;
    Ok(ready_path)
}

#[derive(Debug)]
pub enum SwapError {
    PermissionDenied,
    Failed(String),
}

fn move_or_copy_file(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    fs::copy(src, dst)?;
    let _ = fs::remove_file(src);
    Ok(())
}

/// Atomically replaces `target_exe` with `staged_exe`:
/// 1) Renames `target_exe` -> `under_the_rug_rs.old.exe` (allowed on Windows even while running)
/// 2) Moves/copies `staged_exe` -> `target_exe`
/// 3) Automatically rolls back `.old.exe` -> `target_exe` if step 2 fails.
pub fn atomic_swap_binary(target_exe: &Path, staged_exe: &Path) -> Result<PathBuf, SwapError> {
    let dir = target_exe
        .parent()
        .ok_or_else(|| SwapError::Failed("مسار البرنامج غير صالح".to_string()))?;
    let file_stem = target_exe
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("under_the_rug_rs");
    let old_exe = dir.join(format!("{}.old.exe", file_stem));
    let _ = fs::remove_file(&old_exe);

    if let Err(e) = fs::rename(target_exe, &old_exe) {
        if e.kind() == ErrorKind::PermissionDenied {
            return Err(SwapError::PermissionDenied);
        }
        return Err(SwapError::Failed(format!(
            "تعذر إعادة تسمية النسخة الحالية قبل التحديث: {}",
            e
        )));
    }

    if let Err(e) = move_or_copy_file(staged_exe, target_exe) {
        let _ = fs::rename(&old_exe, target_exe);
        if e.kind() == ErrorKind::PermissionDenied {
            return Err(SwapError::PermissionDenied);
        }
        return Err(SwapError::Failed(format!(
            "فشل نسخ ملف التحديث وتمت استعادة النسخة السابقة: {}",
            e
        )));
    }

    Ok(old_exe)
}

fn wait_for_pid_exit(pid: u32, timeout_ms: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            if !handle.is_invalid() {
                let _ = WaitForSingleObject(handle, timeout_ms);
                let _ = CloseHandle(handle);
            }
        }
    }
}

pub fn cleanup_old_update_files() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let stem = exe
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("under_the_rug_rs");
            let old_exe = dir.join(format!("{}.old.exe", stem));
            let _ = fs::remove_file(old_exe);
        }
    }
    let stage = updates_staging_dir();
    if let Ok(entries) = fs::read_dir(&stage) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_file() {
                let _ = fs::remove_file(p);
            }
        }
    }
}

/// Runs early in `main()` before acquiring the single-instance mutex:
/// - Handles `--elevated-replace <target_exe> <staged_exe> <old_pid>` (returns `true` so helper exits)
/// - Handles `--finish-update <old_pid>` (waits for old PID to release mutex, cleans `.old.exe`, returns `false`)
pub fn handle_startup_update_args() -> bool {
    let args: Vec<String> = std::env::args().collect();

    if let Some(pos) = args.iter().position(|a| a == "--elevated-replace") {
        if pos + 3 < args.len() {
            let target_exe = PathBuf::from(&args[pos + 1]);
            let staged_exe = PathBuf::from(&args[pos + 2]);
            let old_pid = args[pos + 3].parse::<u32>().unwrap_or(0);
            let with_startup = args.iter().any(|a| a == "--startup");

            wait_for_pid_exit(old_pid, 10_000);
            let mut swapped = false;
            for _ in 0..8 {
                if atomic_swap_binary(&target_exe, &staged_exe).is_ok() {
                    swapped = true;
                    break;
                }
                thread::sleep(Duration::from_millis(250));
            }
            if swapped {
                let my_pid = std::process::id().to_string();
                let mut cmd = Command::new(&target_exe);
                cmd.arg("--finish-update").arg(&my_pid);
                if with_startup {
                    cmd.arg("--startup");
                }
                let _ = cmd.spawn();
            }
        }
        return true;
    }

    if let Some(pos) = args.iter().position(|a| a == "--finish-update") {
        if pos + 1 < args.len() {
            if let Ok(old_pid) = args[pos + 1].parse::<u32>() {
                wait_for_pid_exit(old_pid, 10_000);
            }
        }
        cleanup_old_update_files();
        if config::is_autostart_enabled() {
            let _ = config::set_autostart_enabled(true);
        }
        return false;
    }

    cleanup_old_update_files();
    false
}

/// Installs the verified staged binary over the running executable and launches the new version.
/// Falls back cleanly to a one-time UAC elevation prompt if installed under a read-only folder (e.g. Program Files).
pub fn apply_update_and_restart(
    owner_hwnd: HWND,
    staged_exe: &Path,
    preserve_startup_flag: bool,
    pre_exit_cleanup: impl FnOnce(),
) -> Result<(), String> {
    if !staged_exe.is_file() {
        return Err("ملف التحديث الجاهز غير موجود — أعد التحميل".to_string());
    }
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("تعذر تحديد مسار التطبيق الحالي: {}", e))?;
    let cur_pid = std::process::id();

    match atomic_swap_binary(&current_exe, staged_exe) {
        Ok(old_exe) => {
            let mut cmd = Command::new(&current_exe);
            cmd.arg("--finish-update").arg(cur_pid.to_string());
            if preserve_startup_flag {
                cmd.arg("--startup");
            }
            if let Err(e) = cmd.spawn() {
                // Roll back old binary so the app stays completely intact if spawning fails
                let _ = fs::rename(&old_exe, &current_exe);
                return Err(format!("تعذر تشغيل النسخة المحدّثة: {}", e));
            }
            pre_exit_cleanup();
            Ok(())
        }
        Err(SwapError::PermissionDenied) => {
            // Launch the verified staged binary elevated via UAC to swap in Program Files
            let params = format!(
                "--elevated-replace \"{}\" \"{}\" {}{}",
                current_exe.display(),
                staged_exe.display(),
                cur_pid,
                if preserve_startup_flag { " --startup" } else { "" }
            );
            let wverb = wide("runas");
            let wfile = wide(&staged_exe.display().to_string());
            let wparams = wide(&params);
            let res = unsafe {
                ShellExecuteW(
                    owner_hwnd,
                    PCWSTR(wverb.as_ptr()),
                    PCWSTR(wfile.as_ptr()),
                    PCWSTR(wparams.as_ptr()),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if (res.0 as usize) <= 32 {
                return Err("يتطلب المجلد صلاحيات المدير — تم إلغاء التحديث".to_string());
            }
            pre_exit_cleanup();
            Ok(())
        }
        Err(SwapError::Failed(msg)) => Err(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn semver_comparison_and_anti_rollback() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("1.0.0", "v1.1.0"));
        assert!(is_newer_version("1.9.9", "2.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.2.0", "1.1.9"));
        assert!(!is_newer_version("1.0.0", "bad-version"));
    }

    #[test]
    fn ed25519_and_sha256_verification_accepts_valid_and_rejects_tampered() {
        let seed = [42u8; 32];
        let sk = SigningKey::from_bytes(&seed);
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());

        let payload = b"MZ\x90\x00fake-pe-payload-for-test";
        let size = payload.len() as u64;
        let mut hasher = Sha256::new();
        hasher.update(payload);
        let digest = hasher.finalize();
        let sha_hex: String = digest.iter().map(|b| format!("{:02x}", b)).collect();

        let canonical = format!("under-the-rug:{}:{}:{}", "1.2.0", size, sha_hex);
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sk.sign(canonical.as_bytes()).to_bytes());

        assert!(verify_manifest_with_key(&pub_b64, "1.2.0", size, &sha_hex, &sha_hex, &sig_b64).is_ok());

        // Reject version confusion / downgrade attempt using same signature under a different version
        assert!(verify_manifest_with_key(&pub_b64, "9.9.9", size, &sha_hex, &sha_hex, &sig_b64).is_err());

        // Reject SHA mismatch
        let bad_sha = "0".repeat(64);
        assert!(verify_manifest_with_key(&pub_b64, "1.2.0", size, &bad_sha, &sha_hex, &sig_b64).is_err());

        // Reject forged signature from another key
        let rogue = SigningKey::from_bytes(&[7u8; 32]);
        let rogue_sig =
            base64::engine::general_purpose::STANDARD.encode(rogue.sign(canonical.as_bytes()).to_bytes());
        assert!(verify_manifest_with_key(&pub_b64, "1.2.0", size, &sha_hex, &sha_hex, &rogue_sig).is_err());
    }

    #[test]
    fn atomic_swap_replaces_binary_and_rolls_back_on_error() {
        let temp_dir = std::env::temp_dir().join(format!(
            "rug_updater_test_{}_{}",
            std::process::id(),
            APP_VERSION
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let target = temp_dir.join("under_the_rug_rs.exe");
        let staged = temp_dir.join("staged_v2.exe");
        fs::write(&target, b"OLD_VERSION_BYTES").unwrap();
        fs::write(&staged, b"NEW_VERSION_BYTES").unwrap();

        let old = atomic_swap_binary(&target, &staged).expect("swap should succeed");
        assert_eq!(fs::read(&target).unwrap(), b"NEW_VERSION_BYTES");
        assert_eq!(fs::read(&old).unwrap(), b"OLD_VERSION_BYTES");
        assert!(!staged.exists());

        // Rollback check: missing staged file must restore old target bytes safely
        let missing = temp_dir.join("does_not_exist.exe");
        assert!(atomic_swap_binary(&target, &missing).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"NEW_VERSION_BYTES");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn embedded_public_key_decodes_to_valid_32_byte_key() {
        let pk_bytes = base64::engine::general_purpose::STANDARD
            .decode(RELEASE_PUBLIC_KEY_B64)
            .expect("valid base64");
        let arr: [u8; 32] = pk_bytes.try_into().expect("32 bytes");
        assert!(VerifyingKey::from_bytes(&arr).is_ok());
    }

    #[test]
    fn pe_header_validation_accepts_pe_and_rejects_junk() {
        let temp_dir = std::env::temp_dir().join(format!("rug_pe_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let bad_file = temp_dir.join("not_pe.bin");
        fs::write(&bad_file, vec![0x41u8; 256]).unwrap();
        assert!(validate_pe_header(&bad_file).is_err());

        // Minimal synthetic MZ + PE\0\0 header at offset 0x80
        let mut pe_buf = vec![0u8; 256];
        pe_buf[0] = b'M';
        pe_buf[1] = b'Z';
        pe_buf[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe_buf[0x80..0x84].copy_from_slice(b"PE\0\0");
        let ok_file = temp_dir.join("valid_pe.exe");
        fs::write(&ok_file, pe_buf).unwrap();
        assert!(validate_pe_header(&ok_file).is_ok());

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
