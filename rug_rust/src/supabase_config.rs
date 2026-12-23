use std::fs;
use std::path::PathBuf;

/// Supabase project URL & publishable key for "تحت السجادة" (Under The Rug).
/// Replace these with your deployed Under The Rug Supabase project credentials,
/// or override at runtime via `%APPDATA%\UnderTheRug\supabase.cfg` / env vars.
pub const DEFAULT_SUPABASE_URL: &str = "https://wrepuvrhpxpngjzzegyu.supabase.co";
pub const DEFAULT_SUPABASE_PUBLISHABLE_KEY: &str = "sb_publishable_s9G8KZiiZyQaKHZnANvUDg_8kYPe2jD";

pub const FN_CREATE_POLAR_CHECKOUT: &str = "rug-create-polar-checkout";
pub const FN_SUBMIT_MANUAL_PAYMENT: &str = "rug-submit-manual-payment";
pub const FN_CHECK_UPDATE: &str = "rug-check-update";
pub const DEFAULT_UPDATE_CHANNEL: &str = "stable";

pub const MAX_FREE_LIFTS: u32 = 6;
pub const MAX_FREE_BROOM_SWEEPS: u32 = 10;
pub const EG_TRANSFER_NUMBER: &str = "01154976227";
pub const PLAN_PRICE_EGP: u32 = 25;
pub const PLAN_PRICE_USD: &str = "2.50";
pub const PROVISIONAL_HOURS_DEFAULT: u32 = 8;
pub const TELEGRAM_SUPPORT_HANDLE: &str = "https://t.me/MohammedElassal1";
pub const PRIVACY_POLICY_URL: &str =
    "https://moalasal2005-oss.github.io/under-the-rug/privacy-policy.html";

#[derive(Clone, Debug)]
pub struct SupabaseConfig {
    pub url: String,
    pub publishable_key: String,
    pub fn_checkout: String,
    pub fn_manual_payment: String,
    pub fn_check_update: String,
    pub update_channel: String,
}

impl SupabaseConfig {
    pub fn load() -> Self {
        let mut cfg = Self {
            url: DEFAULT_SUPABASE_URL.trim_end_matches('/').to_string(),
            publishable_key: DEFAULT_SUPABASE_PUBLISHABLE_KEY.to_string(),
            fn_checkout: FN_CREATE_POLAR_CHECKOUT.to_string(),
            fn_manual_payment: FN_SUBMIT_MANUAL_PAYMENT.to_string(),
            fn_check_update: FN_CHECK_UPDATE.to_string(),
            update_channel: DEFAULT_UPDATE_CHANNEL.to_string(),
        };

        if let Some(appdata) = std::env::var_os("APPDATA") {
            let path = PathBuf::from(appdata).join("UnderTheRug").join("supabase.cfg");
            if let Ok(text) = fs::read_to_string(path) {
                for line in text.lines() {
                    let Some((k, v)) = line.split_once('=') else {
                        continue;
                    };
                    let k = k.trim();
                    let v = v.trim();
                    if v.is_empty() {
                        continue;
                    }
                    match k {
                        "SUPABASE_URL" | "url" => cfg.url = v.trim_end_matches('/').to_string(),
                        "SUPABASE_PUBLISHABLE_KEY" | "publishable_key" | "anon_key" => {
                            cfg.publishable_key = v.to_string();
                        }
                        "FN_CHECKOUT" | "fn_checkout" => cfg.fn_checkout = v.to_string(),
                        "FN_MANUAL_PAYMENT" | "fn_manual_payment" => {
                            cfg.fn_manual_payment = v.to_string();
                        }
                        "FN_CHECK_UPDATE" | "fn_check_update" => {
                            cfg.fn_check_update = v.to_string();
                        }
                        "UPDATE_CHANNEL" | "update_channel" => {
                            if v == "beta" || v == "stable" {
                                cfg.update_channel = v.to_string();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if let Ok(v) = std::env::var("RUG_SUPABASE_URL") {
            if !v.trim().is_empty() {
                cfg.url = v.trim().trim_end_matches('/').to_string();
            }
        }
        if let Ok(v) = std::env::var("RUG_SUPABASE_KEY") {
            if !v.trim().is_empty() {
                cfg.publishable_key = v.trim().to_string();
            }
        }

        cfg
    }

    pub fn is_configured(&self) -> bool {
        !self.url.contains("YOUR_PROJECT_REF")
            && !self.publishable_key.contains("YOUR_KEY")
            && self.url.starts_with("https://")
    }
}
