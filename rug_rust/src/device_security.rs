use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows::core::PCWSTR;
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

use crate::supabase_config::{MAX_FREE_BROOM_SWEEPS, MAX_FREE_LIFTS};

const APP_REG_SUBKEY: &str = "Software\\UnderTheRug";
const REG_LICENSE_BLOB: &str = "LicenseBlob";
const REG_DEVICE_SEED: &str = "DeviceSeed";
const CRYPTO_SUBKEY: &str = "SOFTWARE\\Microsoft\\Cryptography";
const KEY_WOW64_64KEY_FLAG: u32 = 0x0100;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedAuthState {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub user_id: String,
    pub email: String,
    pub registered_email: String,
    pub saved_emails: Vec<String>,
    pub lifts_used: u32,
    #[serde(default)]
    pub broom_uses_used: u32,
    pub is_paid_cached: bool,
    pub subscription_expires_at: Option<String>,
    pub is_provisional_cached: bool,
}

#[derive(Serialize, Deserialize)]
struct SealedEnvelope {
    payload: String,
    mac: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}

fn read_registry_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
    extra_flags: u32,
) -> Option<String> {
    unsafe {
        let wsub = wide(subkey);
        let wname = wide(value_name);
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let access = windows::Win32::System::Registry::REG_SAM_FLAGS(KEY_READ.0 | extra_flags);
        if RegOpenKeyExW(root, PCWSTR(wsub.as_ptr()), 0, access, &mut hkey).is_err() {
            return None;
        }

        let mut byte_len: u32 = 0;
        let q1 = RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            None,
            None,
            Some(&mut byte_len),
        );
        if q1.is_err() || byte_len < 2 {
            let _ = RegCloseKey(hkey);
            return None;
        }

        let mut buf = vec![0u8; byte_len as usize];
        let q2 = RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        );
        let _ = RegCloseKey(hkey);
        if q2.is_err() {
            return None;
        }

        let u16_len = (byte_len as usize) / 2;
        let words: Vec<u16> = buf
            .chunks_exact(2)
            .take(u16_len)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = words.iter().position(|&c| c == 0).unwrap_or(words.len());
        let s = String::from_utf16_lossy(&words[..end]).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

fn write_registry_string(subkey: &str, value_name: &str, value: &str) -> bool {
    unsafe {
        let wsub = wide(subkey);
        let wname = wide(value_name);
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wsub.as_ptr()),
            0,
            None,
            windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return false;
        }

        let wval = wide(value);
        let bytes = std::slice::from_raw_parts(
            wval.as_ptr() as *const u8,
            wval.len() * std::mem::size_of::<u16>(),
        );
        let ok = RegSetValueExW(hkey, PCWSTR(wname.as_ptr()), 0, REG_SZ, Some(bytes)).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

/// Returns a deterministic hardware-bound Device ID matching `^[a-zA-Z0-9_-]{8,128}$`.
pub fn get_hardware_device_id() -> String {
    let raw_guid = read_registry_string(
        HKEY_LOCAL_MACHINE,
        CRYPTO_SUBKEY,
        "MachineGuid",
        KEY_WOW64_64KEY_FLAG,
    )
    .or_else(|| read_registry_string(HKEY_LOCAL_MACHINE, CRYPTO_SUBKEY, "MachineGuid", 0))
    .unwrap_or_else(|| {
        if let Some(seed) = read_registry_string(HKEY_CURRENT_USER, APP_REG_SUBKEY, REG_DEVICE_SEED, 0) {
            return seed;
        }
        let comp = std::env::var("COMPUTERNAME").unwrap_or_default();
        let user = std::env::var("USERNAME").unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let generated = sha256_hex(format!("fallback|{}|{}|{}", comp, user, now).as_bytes());
        let _ = write_registry_string(APP_REG_SUBKEY, REG_DEVICE_SEED, &generated);
        generated
    });

    let hash = sha256_hex(format!("UnderTheRug_v1_DeviceSalt|{}", raw_guid).as_bytes());
    format!("dev_{}", &hash[..32])
}

fn license_file_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("UnderTheRug").join("license.dat"))
}

fn compute_state_mac(device_id: &str, payload: &str) -> String {
    sha256_hex(
        format!(
            "UnderTheRug_StateMAC_v1|{}|{}|end",
            device_id, payload
        )
        .as_bytes(),
    )
}

fn decode_sealed_state(raw: &str, device_id: &str) -> Option<PersistedAuthState> {
    let env: SealedEnvelope = serde_json::from_str(raw.trim()).ok()?;
    let expected = compute_state_mac(device_id, &env.payload);
    if env.mac != expected {
        return None;
    }
    serde_json::from_str::<PersistedAuthState>(&env.payload).ok()
}

fn encode_sealed_state(state: &PersistedAuthState, device_id: &str) -> Option<String> {
    let payload = serde_json::to_string(state).ok()?;
    let mac = compute_state_mac(device_id, &payload);
    serde_json::to_string(&SealedEnvelope { payload, mac }).ok()
}

pub fn load_persisted_state(device_id: &str) -> PersistedAuthState {
    let file_raw = license_file_path().and_then(|p| fs::read_to_string(p).ok());
    let reg_raw = read_registry_string(HKEY_CURRENT_USER, APP_REG_SUBKEY, REG_LICENSE_BLOB, 0);

    let file_state = file_raw.as_deref().and_then(|s| decode_sealed_state(s, device_id));
    let reg_state = reg_raw.as_deref().and_then(|s| decode_sealed_state(s, device_id));

    match (file_state, reg_state) {
        (Some(mut f), Some(r)) => {
            // Take maximum lifts_used & broom_uses_used across valid copies to resist partial rollback
            f.lifts_used = f.lifts_used.max(r.lifts_used);
            f.broom_uses_used = f.broom_uses_used.max(r.broom_uses_used);
            if f.registered_email.is_empty() && !r.registered_email.is_empty() {
                f.registered_email = r.registered_email;
            }
            f
        }
        (Some(f), None) => {
            save_persisted_state(device_id, &f);
            f
        }
        (None, Some(r)) => {
            save_persisted_state(device_id, &r);
            r
        }
        (None, None) => {
            // If raw data existed in either location but failed MAC verification (tampered),
            // clamp trial lifts to MAX_FREE_LIFTS so local editing cannot reset the trial.
            let tampered = file_raw.is_some() || reg_raw.is_some();
            let mut st = PersistedAuthState::default();
            if tampered {
                st.lifts_used = MAX_FREE_LIFTS;
                st.broom_uses_used = MAX_FREE_BROOM_SWEEPS;
            }
            save_persisted_state(device_id, &st);
            st
        }
    }
}

pub fn save_persisted_state(device_id: &str, state: &PersistedAuthState) {
    let Some(encoded) = encode_sealed_state(state, device_id) else {
        return;
    };
    if let Some(path) = license_file_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, &encoded);
    }
    let _ = write_registry_string(APP_REG_SUBKEY, REG_LICENSE_BLOB, &encoded);
}

pub fn push_saved_email(state: &mut PersistedAuthState, email: &str) {
    let clean = email.trim().to_lowercase();
    if clean.is_empty() {
        return;
    }
    state.saved_emails.retain(|e| !e.eq_ignore_ascii_case(&clean));
    state.saved_emails.insert(0, clean);
    state.saved_emails.truncate(5);
}

/// Detects Egypt locally via Windows timezone ("Egypt Standard Time" / Cairo) or locale (`ar-EG`).
pub fn is_local_egypt_environment() -> bool {
    unsafe {
        let mut tzi = TIME_ZONE_INFORMATION::default();
        let _ = GetTimeZoneInformation(&mut tzi);
        let end = tzi
            .StandardName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(tzi.StandardName.len());
        let tz_name = String::from_utf16_lossy(&tzi.StandardName[..end]).to_lowercase();
        if tz_name.contains("egypt") || tz_name.contains("cairo") || tzi.Bias == -120 {
            return true;
        }

        let mut locale_buf = [0u16; 85];
        let len = GetUserDefaultLocaleName(&mut locale_buf);
        if len > 0 {
            let loc = String::from_utf16_lossy(&locale_buf[..(len as usize).saturating_sub(1)])
                .to_lowercase();
            if loc == "ar-eg" || loc.ends_with("-eg") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_state_rejects_tampering() {
        let dev = "dev_1234567890abcdef1234567890abcdef";
        let state = PersistedAuthState {
            lifts_used: 2,
            email: "test@example.com".to_string(),
            ..Default::default()
        };
        let encoded = encode_sealed_state(&state, dev).unwrap();
        let decoded = decode_sealed_state(&encoded, dev).unwrap();
        assert_eq!(decoded.lifts_used, 2);

        let tampered = encoded.replace("\\\"lifts_used\\\":2", "\\\"lifts_used\\\":0");
        assert_ne!(tampered, encoded);
        assert!(decode_sealed_state(&tampered, dev).is_none());
    }

    #[test]
    fn legacy_sealed_state_defaults_broom_uses_to_zero() {
        let dev = "dev_1234567890abcdef1234567890abcdef";
        let payload = r#"{"access_token":"","refresh_token":"","expires_at":0,"user_id":"","email":"","registered_email":"","saved_emails":[],"lifts_used":3,"is_paid_cached":false,"subscription_expires_at":null,"is_provisional_cached":false}"#;
        let mac = compute_state_mac(dev, payload);
        let raw = serde_json::to_string(&SealedEnvelope {
            payload: payload.to_string(),
            mac,
        })
        .unwrap();
        let decoded = decode_sealed_state(&raw, dev).unwrap();
        assert_eq!(decoded.lifts_used, 3);
        assert_eq!(decoded.broom_uses_used, 0);
    }

    #[test]
    fn hardware_device_id_matches_edge_pattern() {
        let id = get_hardware_device_id();
        assert!(id.starts_with("dev_"));
        assert!(id.len() >= 12 && id.len() <= 128);
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    }
}
