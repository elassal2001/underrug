use std::io::Cursor;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use serde_json::{json, Value};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::device_security::{
    PersistedAuthState, is_local_egypt_environment, push_saved_email, save_persisted_state,
};
use crate::supabase_config::{
    MAX_FREE_BROOM_SWEEPS, MAX_FREE_LIFTS, PLAN_PRICE_EGP, PROVISIONAL_HOURS_DEFAULT, SupabaseConfig,
};

pub const WM_APP_API_EVENT: u32 = 0x8000 + 42; // WM_APP + 42

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct EntitlementInfo {
    pub user_id: String,
    pub email: String,
    pub plan_code: String,
    pub effective_plan: String,
    pub plan_name_ar: String,
    pub subscription_status: String,
    pub subscription_expires_at: Option<String>,
    pub max_lifts: Option<u32>,
    pub is_unlimited: bool,
    pub is_provisional: bool,
    pub provisional_remaining_ar: String,
    pub device_mismatch: bool,
}

#[derive(Clone, Debug)]
pub struct ManualRegionInfo {
    pub is_egypt: bool,
    pub is_banned: bool,
    pub rate_limited: bool,
    pub retry_after_minutes: u32,
    pub attempts_used: u32,
    pub max_attempts: u32,
    pub amount_egp: u32,
    pub duration_days: String,
    pub provisional_hours: u32,
    pub has_pending: bool,
}

impl Default for ManualRegionInfo {
    fn default() -> Self {
        Self {
            is_egypt: is_local_egypt_environment(),
            is_banned: false,
            rate_limited: false,
            retry_after_minutes: 0,
            attempts_used: 0,
            max_attempts: 3,
            amount_egp: PLAN_PRICE_EGP,
            duration_days: "lifetime".to_string(),
            provisional_hours: PROVISIONAL_HOURS_DEFAULT,
            has_pending: false,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ApiRequest {
    SyncEntitlement {
        silent: bool,
    },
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
    AuthorizeLift {
        increment: bool,
    },
    AuthorizeBroom {
        increment: bool,
    },
    CheckManualRegion,
    CreatePolarCheckout,
    SubmitManualPayment {
        payment_method: String,
        sender_identifier: String,
        receipt_base64: String,
    },
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum ApiEvent {
    StatusSynced {
        silent: bool,
        authenticated: bool,
        entitlement: Option<EntitlementInfo>,
        error: Option<String>,
    },
    AuthSucceeded {
        needs_confirmation: bool,
        message: Option<String>,
        entitlement: Option<EntitlementInfo>,
    },
    AuthFailed {
        error: String,
    },
    SignedOut,
    LiftAuthorized {
        allowed: bool,
        is_unlimited: bool,
        lifts_used: u32,
        device_mismatch: bool,
        error: Option<String>,
    },
    BroomAuthorized {
        allowed: bool,
        is_unlimited: bool,
        broom_uses_used: u32,
        device_mismatch: bool,
        error: Option<String>,
    },
    ManualRegionLoaded {
        region: ManualRegionInfo,
    },
    CheckoutCreated {
        checkout_url: String,
    },
    CheckoutFailed {
        unauthenticated: bool,
        error: String,
    },
    ManualPaymentSubmitted {
        provisional_granted: bool,
        message: String,
        entitlement: Option<EntitlementInfo>,
    },
    ManualPaymentFailed {
        unauthenticated: bool,
        banned: bool,
        rate_limited: bool,
        retry_after_minutes: u32,
        device_mismatch: bool,
        error: String,
    },
}

pub struct ApiBridge {
    req_tx: Sender<ApiRequest>,
    evt_rx: Receiver<ApiEvent>,
}

impl ApiBridge {
    pub fn spawn(
        notify_hwnd: HWND,
        config: SupabaseConfig,
        device_id: String,
        shared_state: Arc<Mutex<PersistedAuthState>>,
    ) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<ApiRequest>();
        let (evt_tx, evt_rx) = mpsc::channel::<ApiEvent>();
        let hwnd_raw = notify_hwnd.0 as usize;

        thread::spawn(move || {
            let worker = WorkerClient {
                agent: ureq::AgentBuilder::new()
                    .timeout_connect(Duration::from_secs(10))
                    .timeout_read(Duration::from_secs(25))
                    .timeout_write(Duration::from_secs(25))
                    .build(),
                config,
                device_id,
                shared_state,
            };

            while let Ok(req) = req_rx.recv() {
                let evt = worker.handle_request(req);
                let _ = evt_tx.send(evt);
                unsafe {
                    if hwnd_raw != 0 {
                        let target = HWND(hwnd_raw as *mut std::ffi::c_void);
                        let _ = PostMessageW(target, WM_APP_API_EVENT, WPARAM(0), LPARAM(0));
                    }
                }
            }
        });

        Self { req_tx, evt_rx }
    }

    pub fn send(&self, req: ApiRequest) {
        let _ = self.req_tx.send(req);
    }

    pub fn poll_events(&self) -> Vec<ApiEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

struct WorkerClient {
    agent: ureq::Agent,
    config: SupabaseConfig,
    device_id: String,
    shared_state: Arc<Mutex<PersistedAuthState>>,
}

struct HttpReply {
    ok: bool,
    status: u16,
    json: Value,
}

impl WorkerClient {
    fn now_sec() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn http_json(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        extra_headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<HttpReply, String> {
        if !self.config.is_configured() {
            return Err("إعدادات Supabase غير مكتملة بعد. راجع ملف supabase.cfg أو إعدادات الربط.".to_string());
        }

        let url = format!("{}{}", self.config.url, path);
        let mut req = self
            .agent
            .request(method, &url)
            .set("apikey", &self.config.publishable_key)
            .set("Content-Type", "application/json");

        if let Some(tok) = bearer {
            req = req.set("Authorization", &format!("Bearer {}", tok));
        }
        for (k, v) in extra_headers {
            req = req.set(k, v);
        }

        let resp = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };

        match resp {
            Ok(r) => {
                let status = r.status();
                let text = r.into_string().unwrap_or_default();
                let json = serde_json::from_str::<Value>(&text)
                    .unwrap_or_else(|_| json!({ "raw": text }));
                Ok(HttpReply {
                    ok: (200..300).contains(&status),
                    status,
                    json,
                })
            }
            Err(ureq::Error::Status(status, r)) => {
                let text = r.into_string().unwrap_or_default();
                let json = serde_json::from_str::<Value>(&text)
                    .unwrap_or_else(|_| json!({ "raw": text }));
                Ok(HttpReply {
                    ok: false,
                    status,
                    json,
                })
            }
            Err(ureq::Error::Transport(_)) => {
                Err("تعذر الاتصال بالخادم. تحقق من اتصال الإنترنت وحاول مرة أخرى.".to_string())
            }
        }
    }

    fn load_state_snapshot(&self) -> PersistedAuthState {
        self.shared_state.lock().unwrap().clone()
    }

    fn update_and_save_state(&self, f: impl FnOnce(&mut PersistedAuthState)) -> PersistedAuthState {
        let mut guard = self.shared_state.lock().unwrap();
        f(&mut guard);
        save_persisted_state(&self.device_id, &guard);
        guard.clone()
    }

    fn clear_session(&self) {
        self.update_and_save_state(|st| {
            st.access_token.clear();
            st.refresh_token.clear();
            st.expires_at = 0;
            st.user_id.clear();
            st.email.clear();
            st.is_paid_cached = false;
            st.subscription_expires_at = None;
            st.is_provisional_cached = false;
        });
    }

    fn save_session_from_auth(&self, raw: &Value, fallback_email: &str) -> bool {
        let session_obj = if raw.get("access_token").is_some() {
            raw
        } else if let Some(s) = raw.get("session") {
            s
        } else {
            return false;
        };

        let Some(access) = session_obj.get("access_token").and_then(|v| v.as_str()) else {
            return false;
        };
        let refresh = session_obj
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let now = Self::now_sec();
        let expires_at = session_obj
            .get("expires_at")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| {
                now + session_obj
                    .get("expires_in")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(3600)
            });

        let user_val = session_obj.get("user").or_else(|| raw.get("user"));
        let uid = user_val
            .and_then(|u| u.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let email = user_val
            .and_then(|u| u.get("email"))
            .and_then(|v| v.as_str())
            .unwrap_or(fallback_email)
            .trim()
            .to_lowercase();

        self.update_and_save_state(|st| {
            st.access_token = access.to_string();
            st.refresh_token = refresh;
            st.expires_at = expires_at;
            if !uid.is_empty() {
                st.user_id = uid;
            }
            if !email.is_empty() {
                st.email = email.clone();
                push_saved_email(st, &email);
            }
        });
        true
    }

    fn refresh_session(&self) -> Option<String> {
        let snap = self.load_state_snapshot();
        if snap.refresh_token.is_empty() {
            self.clear_session();
            return None;
        }
        let reply = self
            .http_json(
                "POST",
                "/auth/v1/token?grant_type=refresh_token",
                None,
                &[],
                Some(json!({ "refresh_token": snap.refresh_token })),
            )
            .ok()?;

        if !reply.ok || !self.save_session_from_auth(&reply.json, &snap.email) {
            self.clear_session();
            return None;
        }
        Some(self.load_state_snapshot().access_token)
    }

    fn valid_access_token(&self) -> Option<String> {
        let snap = self.load_state_snapshot();
        if snap.access_token.is_empty() {
            return None;
        }
        if snap.expires_at > 0 && snap.expires_at - Self::now_sec() < 60 {
            return self.refresh_session();
        }
        Some(snap.access_token)
    }

    fn auth_request_with_retry(
        &self,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<HttpReply, (bool, String)> {
        let mut token = match self.valid_access_token() {
            Some(t) => t,
            None => return Err((true, "يجب تسجيل الدخول أولاً.".to_string())),
        };

        let mut reply = self
            .http_json(method, path, Some(&token), extra_headers, body.clone())
            .map_err(|e| (false, e))?;

        if reply.status == 401 {
            token = match self.refresh_session() {
                Some(t) => t,
                None => {
                    return Err((
                        true,
                        "انتهت جلسة تسجيل الدخول. يرجى الدخول مرة أخرى.".to_string(),
                    ));
                }
            };
            reply = self
                .http_json(method, path, Some(&token), extra_headers, body)
                .map_err(|e| (false, e))?;
        }

        Ok(reply)
    }

    fn fetch_entitlement_inner(&self) -> Result<EntitlementInfo, (bool, String)> {
        let reply = self.auth_request_with_retry(
            "POST",
            "/rest/v1/rpc/get_rug_entitlement",
            &[],
            Some(json!({ "p_device_id": self.device_id })),
        )?;

        if !reply.ok {
            let msg = extract_error_msg(&reply.json, "فشل الاتصال بالخادم");
            return Err((reply.status == 401, msg));
        }

        let row = if let Some(arr) = reply.json.as_array() {
            arr.first().cloned().unwrap_or(Value::Null)
        } else {
            reply.json.clone()
        };

        if row.is_null() {
            return Err((false, "لم يتم العثور على ملف الحساب.".to_string()));
        }

        let snap = self.load_state_snapshot();
        let expires_at = row
            .get("subscription_expires_at")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let is_unlimited = row
            .get("is_unlimited")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let device_mismatch = row
            .get("device_mismatch")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut is_provisional = false;
        let mut provisional_remaining_ar = String::new();

        if is_unlimited {
            if let Some(exp_str) = expires_at.as_deref() {
                if let Some(secs_left) = seconds_until_iso(exp_str) {
                    if secs_left > 0 && secs_left <= 12 * 3600 {
                        if let Ok(latest_rep) = self.auth_request_with_retry(
                            "GET",
                            "/rest/v1/manual_payment_requests?select=id,status,provisional_granted,provisional_expires_at&order=created_at.desc&limit=1",
                            &[],
                            None,
                        ) {
                            if latest_rep.ok {
                                if let Some(first) = latest_rep.json.as_array().and_then(|a| a.first()) {
                                    let st = first.get("status").and_then(|v| v.as_str()).unwrap_or("");
                                    let pg = first.get("provisional_granted").and_then(|v| v.as_bool()).unwrap_or(false);
                                    if st == "pending" && pg {
                                        is_provisional = true;
                                        provisional_remaining_ar = format_remaining_ar(secs_left);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let ent = EntitlementInfo {
            user_id: row
                .get("user_id")
                .and_then(|v| v.as_str())
                .unwrap_or(&snap.user_id)
                .to_string(),
            email: row
                .get("email")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&snap.email)
                .to_string(),
            plan_code: row
                .get("plan_code")
                .and_then(|v| v.as_str())
                .unwrap_or("free")
                .to_string(),
            effective_plan: row
                .get("effective_plan")
                .and_then(|v| v.as_str())
                .unwrap_or("free")
                .to_string(),
            plan_name_ar: row
                .get("plan_name_ar")
                .and_then(|v| v.as_str())
                .unwrap_or(if is_unlimited { "مدفوع" } else { "تجريبي" })
                .to_string(),
            subscription_status: row
                .get("subscription_status")
                .and_then(|v| v.as_str())
                .unwrap_or("inactive")
                .to_string(),
            subscription_expires_at: expires_at.clone(),
            max_lifts: row
                .get("max_lifts")
                .and_then(|v| v.as_u64())
                .map(|n| n as u32),
            is_unlimited,
            is_provisional,
            provisional_remaining_ar,
            device_mismatch,
        };

        self.update_and_save_state(|st| {
            st.is_paid_cached = ent.is_unlimited;
            st.subscription_expires_at = ent.subscription_expires_at.clone();
            st.is_provisional_cached = ent.is_provisional;
            if !ent.email.is_empty() {
                st.email = ent.email.clone();
            }
        });

        Ok(ent)
    }

    fn handle_request(&self, req: ApiRequest) -> ApiEvent {
        match req {
            ApiRequest::SyncEntitlement { silent } => match self.fetch_entitlement_inner() {
                Ok(ent) => ApiEvent::StatusSynced {
                    silent,
                    authenticated: true,
                    entitlement: Some(ent),
                    error: None,
                },
                Err((unauth, err)) => ApiEvent::StatusSynced {
                    silent,
                    authenticated: !unauth,
                    entitlement: None,
                    error: Some(err),
                },
            },

            ApiRequest::SignIn { email, password } => {
                let clean_email = email.trim().to_lowercase();
                if clean_email.is_empty() || password.is_empty() {
                    return ApiEvent::AuthFailed {
                        error: "يرجى إدخال البريد الإلكتروني وكلمة المرور.".to_string(),
                    };
                }
                let res = self.http_json(
                    "POST",
                    "/auth/v1/token?grant_type=password",
                    None,
                    &[],
                    Some(json!({ "email": clean_email, "password": password })),
                );
                let reply = match res {
                    Ok(r) => r,
                    Err(e) => return ApiEvent::AuthFailed { error: e },
                };
                if !reply.ok || !self.save_session_from_auth(&reply.json, &clean_email) {
                    let raw_msg = extract_error_msg(&reply.json, "");
                    return ApiEvent::AuthFailed {
                        error: translate_auth_error(&raw_msg),
                    };
                }

                // Record registered email if unset
                self.update_and_save_state(|st| {
                    if st.registered_email.is_empty() {
                        st.registered_email = clean_email.clone();
                    }
                });

                match self.fetch_entitlement_inner() {
                    Ok(ent) => ApiEvent::AuthSucceeded {
                        needs_confirmation: false,
                        message: None,
                        entitlement: Some(ent),
                    },
                    Err((_, e)) => ApiEvent::AuthFailed { error: e },
                }
            }

            ApiRequest::SignUp {
                email,
                password,
                full_name,
            } => {
                let clean_email = email.trim().to_lowercase();
                if clean_email.is_empty() || password.is_empty() {
                    return ApiEvent::AuthFailed {
                        error: "يرجى إدخال البريد الإلكتروني وكلمة المرور.".to_string(),
                    };
                }

                let existing_reg = self.load_state_snapshot().registered_email;
                if !existing_reg.is_empty() && !existing_reg.eq_ignore_ascii_case(&clean_email) {
                    return ApiEvent::AuthFailed {
                        error: "لا يُسمح بإنشاء أكثر من حساب واحد من نفس الجهاز. يرجى تسجيل الدخول بحسابك المسجل.".to_string(),
                    };
                }

                let res = self.http_json(
                    "POST",
                    "/auth/v1/signup",
                    None,
                    &[],
                    Some(json!({
                        "email": clean_email,
                        "password": password,
                        "data": { "full_name": full_name.trim() }
                    })),
                );
                let reply = match res {
                    Ok(r) => r,
                    Err(e) => return ApiEvent::AuthFailed { error: e },
                };
                if !reply.ok {
                    let raw_msg = extract_error_msg(&reply.json, "");
                    return ApiEvent::AuthFailed {
                        error: translate_auth_error(&raw_msg),
                    };
                }

                self.update_and_save_state(|st| {
                    st.registered_email = clean_email.clone();
                    push_saved_email(st, &clean_email);
                });

                if self.save_session_from_auth(&reply.json, &clean_email) {
                    match self.fetch_entitlement_inner() {
                        Ok(ent) => ApiEvent::AuthSucceeded {
                            needs_confirmation: false,
                            message: None,
                            entitlement: Some(ent),
                        },
                        Err((_, e)) => ApiEvent::AuthFailed { error: e },
                    }
                } else {
                    ApiEvent::AuthSucceeded {
                        needs_confirmation: true,
                        message: Some(
                            "تم إنشاء الحساب بنجاح! افحص بريدك الإلكتروني لتفعيل الحساب ثم قم بتسجيل الدخول.".to_string(),
                        ),
                        entitlement: None,
                    }
                }
            }

            ApiRequest::SignOut => {
                if let Some(tok) = self.valid_access_token() {
                    let _ = self.http_json("POST", "/auth/v1/logout", Some(&tok), &[], None);
                }
                self.clear_session();
                ApiEvent::SignedOut
            }

            ApiRequest::AuthorizeLift { increment } => {
                let res = self.auth_request_with_retry(
                    "POST",
                    "/rest/v1/rpc/authorize_rug_lift",
                    &[],
                    Some(json!({
                        "p_device_id": self.device_id,
                        "p_increment": increment
                    })),
                );
                match res {
                    Ok(r) if r.ok => {
                        let allowed = r.json.get("allowed").and_then(|v| v.as_bool()).unwrap_or(false);
                        let is_unlimited = r.json.get("is_unlimited").and_then(|v| v.as_bool()).unwrap_or(false);
                        let lifts_used = r.json.get("lifts_used").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        let device_mismatch = r.json.get("device_mismatch").and_then(|v| v.as_bool()).unwrap_or(false);
                        let err = r.json.get("error").and_then(|v| v.as_str()).map(|s| s.to_string());

                        self.update_and_save_state(|st| {
                            st.lifts_used = st.lifts_used.max(lifts_used).min(MAX_FREE_LIFTS);
                            st.is_paid_cached = is_unlimited && !device_mismatch;
                        });

                        ApiEvent::LiftAuthorized {
                            allowed,
                            is_unlimited,
                            lifts_used,
                            device_mismatch,
                            error: err,
                        }
                    }
                    Ok(r) => ApiEvent::LiftAuthorized {
                        allowed: true,
                        is_unlimited: false,
                        lifts_used: self.load_state_snapshot().lifts_used,
                        device_mismatch: false,
                        error: Some(extract_error_msg(&r.json, "تعذر التحقق من الخادم")),
                    },
                    Err((_, e)) => ApiEvent::LiftAuthorized {
                        allowed: true,
                        is_unlimited: false,
                        lifts_used: self.load_state_snapshot().lifts_used,
                        device_mismatch: false,
                        error: Some(e),
                    },
                }
            }

            ApiRequest::AuthorizeBroom { increment } => {
                let res = self.auth_request_with_retry(
                    "POST",
                    "/rest/v1/rpc/authorize_rug_broom",
                    &[],
                    Some(json!({
                        "p_device_id": self.device_id,
                        "p_increment": increment
                    })),
                );
                match res {
                    Ok(r) if r.ok => {
                        let allowed = r.json.get("allowed").and_then(|v| v.as_bool()).unwrap_or(false);
                        let is_unlimited = r.json.get("is_unlimited").and_then(|v| v.as_bool()).unwrap_or(false);
                        let broom_uses_used = r
                            .json
                            .get("broom_uses_used")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32;
                        let device_mismatch = r.json.get("device_mismatch").and_then(|v| v.as_bool()).unwrap_or(false);
                        let err = r.json.get("error").and_then(|v| v.as_str()).map(|s| s.to_string());

                        self.update_and_save_state(|st| {
                            st.broom_uses_used = st
                                .broom_uses_used
                                .max(broom_uses_used)
                                .min(MAX_FREE_BROOM_SWEEPS);
                            st.is_paid_cached = is_unlimited && !device_mismatch;
                        });

                        ApiEvent::BroomAuthorized {
                            allowed,
                            is_unlimited,
                            broom_uses_used,
                            device_mismatch,
                            error: err,
                        }
                    }
                    Ok(r) => {
                        let snap = self.load_state_snapshot();
                        let local_allowed = snap.broom_uses_used < MAX_FREE_BROOM_SWEEPS;
                        ApiEvent::BroomAuthorized {
                            allowed: local_allowed,
                            is_unlimited: false,
                            broom_uses_used: snap.broom_uses_used,
                            device_mismatch: false,
                            error: Some(extract_error_msg(&r.json, "تعذر التحقق من الخادم")),
                        }
                    }
                    Err((_, e)) => {
                        let snap = self.load_state_snapshot();
                        let local_allowed = snap.broom_uses_used < MAX_FREE_BROOM_SWEEPS;
                        ApiEvent::BroomAuthorized {
                            allowed: local_allowed,
                            is_unlimited: false,
                            broom_uses_used: snap.broom_uses_used,
                            device_mismatch: false,
                            error: Some(e),
                        }
                    }
                }
            }

            ApiRequest::CheckManualRegion => {
                let path = format!("/functions/v1/{}", self.config.fn_manual_payment);
                let mut info = ManualRegionInfo::default();
                if let Ok(r) = self.auth_request_with_retry(
                    "GET",
                    &path,
                    &[("x-device-id", &self.device_id)],
                    None,
                ) {
                    if r.ok && r.json.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                        info.is_egypt = info.is_egypt
                            || r.json.get("is_egypt").and_then(|v| v.as_bool()).unwrap_or(false);
                        info.is_banned = r.json.get("is_banned").and_then(|v| v.as_bool()).unwrap_or(false);
                        info.rate_limited = r.json.get("rate_limited").and_then(|v| v.as_bool()).unwrap_or(false);
                        info.retry_after_minutes = r.json.get("retry_after_minutes").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        info.attempts_used = r.json.get("attempts_used").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        info.max_attempts = r.json.get("max_attempts").and_then(|v| v.as_u64()).unwrap_or(3) as u32;
                        info.amount_egp = r.json.get("amount_egp").and_then(|v| v.as_u64()).unwrap_or(PLAN_PRICE_EGP as u64) as u32;
                        if let Some(d) = r.json.get("duration_days").and_then(|v| v.as_str()) {
                            info.duration_days = d.to_string();
                        }
                        info.provisional_hours = r.json.get("provisional_hours").and_then(|v| v.as_u64()).unwrap_or(PROVISIONAL_HOURS_DEFAULT as u64) as u32;
                    }
                }

                if !info.is_banned && !info.rate_limited {
                    if let Ok(latest) = self.auth_request_with_retry(
                        "GET",
                        "/rest/v1/manual_payment_requests?select=id,status&order=created_at.desc&limit=1",
                        &[],
                        None,
                    ) {
                        if latest.ok {
                            if let Some(first) = latest.json.as_array().and_then(|a| a.first()) {
                                if first.get("status").and_then(|v| v.as_str()) == Some("pending") {
                                    info.has_pending = true;
                                }
                            }
                        }
                    }
                }

                ApiEvent::ManualRegionLoaded { region: info }
            }

            ApiRequest::CreatePolarCheckout => {
                let path = format!("/functions/v1/{}", self.config.fn_checkout);
                let res = self.auth_request_with_retry(
                    "POST",
                    &path,
                    &[("x-device-id", &self.device_id)],
                    Some(json!({ "device_id": self.device_id })),
                );
                match res {
                    Ok(r) if r.ok => {
                        if let Some(url) = r.json.get("checkout_url").and_then(|v| v.as_str()) {
                            ApiEvent::CheckoutCreated {
                                checkout_url: url.to_string(),
                            }
                        } else {
                            ApiEvent::CheckoutFailed {
                                unauthenticated: false,
                                error: extract_error_msg(&r.json, "تعذر فتح صفحة الدفع حالياً."),
                            }
                        }
                    }
                    Ok(r) => ApiEvent::CheckoutFailed {
                        unauthenticated: r.status == 401,
                        error: extract_error_msg(&r.json, "تعذر فتح صفحة الدفع حالياً."),
                    },
                    Err((unauth, e)) => ApiEvent::CheckoutFailed {
                        unauthenticated: unauth,
                        error: e,
                    },
                }
            }

            ApiRequest::SubmitManualPayment {
                payment_method,
                sender_identifier,
                receipt_base64,
            } => {
                let path = format!("/functions/v1/{}", self.config.fn_manual_payment);
                let res = self.auth_request_with_retry(
                    "POST",
                    &path,
                    &[("x-device-id", &self.device_id)],
                    Some(json!({
                        "payment_method": payment_method,
                        "sender_identifier": sender_identifier,
                        "receipt_base64": receipt_base64,
                        "device_id": self.device_id
                    })),
                );
                match res {
                    Ok(r) if r.ok && r.json.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) => {
                        let prov_granted = r.json.get("provisional_granted").and_then(|v| v.as_bool()).unwrap_or(false);
                        let msg = r.json.get("message").and_then(|v| v.as_str()).unwrap_or("تم استلام الإيصال بنجاح.").to_string();
                        let ent = self.fetch_entitlement_inner().ok();
                        ApiEvent::ManualPaymentSubmitted {
                            provisional_granted: prov_granted,
                            message: msg,
                            entitlement: ent,
                        }
                    }
                    Ok(r) => ApiEvent::ManualPaymentFailed {
                        unauthenticated: r.status == 401,
                        banned: r.json.get("banned").and_then(|v| v.as_bool()).unwrap_or(false),
                        rate_limited: r.json.get("rate_limited").and_then(|v| v.as_bool()).unwrap_or(false),
                        retry_after_minutes: r.json.get("retry_after_minutes").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                        device_mismatch: r.json.get("device_mismatch").and_then(|v| v.as_bool()).unwrap_or(false),
                        error: extract_error_msg(&r.json, "تعذر إرسال الإيصال حالياً."),
                    },
                    Err((unauth, e)) => ApiEvent::ManualPaymentFailed {
                        unauthenticated: unauth,
                        banned: false,
                        rate_limited: false,
                        retry_after_minutes: 0,
                        device_mismatch: false,
                        error: e,
                    },
                }
            }
        }
    }
}

fn extract_error_msg(val: &Value, fallback: &str) -> String {
    for key in ["error", "message", "error_description", "msg"] {
        if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if fallback.is_empty() {
        String::new()
    } else {
        fallback.to_string()
    }
}

pub fn translate_auth_error(message: &str) -> String {
    let msg = message.to_lowercase();
    if msg.contains("invalid login credentials") || msg.contains("invalid_credentials") {
        return "البريد الإلكتروني أو كلمة المرور غير صحيحة.".to_string();
    }
    if msg.contains("email not confirmed") {
        return "يرجى تأكيد بريدك الإلكتروني أولاً من الرسالة المرسلة إليك ثم تسجيل الدخول.".to_string();
    }
    if msg.contains("user already registered") || msg.contains("already been registered") {
        return "هذا البريد الإلكتروني مسجل بالفعل. قم بتسجيل الدخول بدلاً من إنشاء حساب جديد.".to_string();
    }
    if msg.contains("password should be at least") {
        return "كلمة المرور يجب أن تكون 6 أحرف على الأقل.".to_string();
    }
    if msg.contains("unable to validate email") || msg.contains("invalid email") {
        return "يرجى إدخال بريد إلكتروني صحيح.".to_string();
    }
    if msg.contains("rate limit") || msg.contains("too many requests") {
        return "محاولات كثيرة متتالية. انتظر قليلاً ثم حاول مرة أخرى.".to_string();
    }
    if message.trim().is_empty() {
        "حدث خطأ أثناء الاتصال بالخادم. حاول مرة أخرى.".to_string()
    } else {
        message.to_string()
    }
}

/// Validates, resizes (max 1600px), and encodes any receipt image into a base64 JPEG data URL <= 2.5MB.
/// Also returns thumbnail BGRA bytes for instant preview in the payment form.
pub fn encode_receipt_image(raw_bytes: &[u8]) -> Result<(String, u32, u32, Vec<u8>), String> {
    let img = image::load_from_memory(raw_bytes)
        .map_err(|_| "الملف المختار ليس صورة صالحة (JPG / PNG / WebP).".to_string())?;

    let (w, h) = (img.width(), img.height());
    let resized = if w > 1600 || h > 1600 {
        img.resize(1600, 1600, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };

    let rgb = resized.to_rgb8();
    let mut jpeg_buf = Vec::new();
    let mut quality = 86u8;
    loop {
        jpeg_buf.clear();
        let mut cursor = Cursor::new(&mut jpeg_buf);
        let mut enc = JpegEncoder::new_with_quality(&mut cursor, quality);
        enc.encode_image(&rgb)
            .map_err(|_| "تعذر معالجة صورة الإيصال.".to_string())?;
        if jpeg_buf.len() <= 2_400_000 || quality <= 50 {
            break;
        }
        quality -= 12;
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_buf);
    let data_url = format!("data:image/jpeg;base64,{}", b64);

    // Build preview BGRA (max 140x92 aspect-fitted)
    let thumb = resized.thumbnail(140, 92).to_rgba8();
    let (tw, th) = thumb.dimensions();
    let mut bgra = vec![0u8; (tw * th * 4) as usize];
    for (i, px) in thumb.pixels().enumerate() {
        bgra[i * 4] = px[2];
        bgra[i * 4 + 1] = px[1];
        bgra[i * 4 + 2] = px[0];
        bgra[i * 4 + 3] = px[3];
    }

    Ok((data_url, tw, th, bgra))
}

/// Parses ISO-8601 UTC/offset date string into seconds remaining from now.
pub fn seconds_until_iso(iso: &str) -> Option<i64> {
    let ts = parse_iso8601_utc_seconds(iso)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    Some(ts - now)
}

pub fn format_remaining_ar(secs_left: i64) -> String {
    if secs_left <= 0 {
        return "ينتهي قريباً".to_string();
    }
    let total_mins = (secs_left + 59) / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 && mins > 0 {
        format!("متبقي {} س و {} د", hours, mins)
    } else if hours > 0 {
        format!("متبقي {} س", hours)
    } else {
        format!("متبقي {} د", mins)
    }
}

/// Checks offline cached entitlement status against expiration timestamp.
pub fn is_cached_paid_still_valid(state: &PersistedAuthState) -> bool {
    if !state.is_paid_cached {
        return false;
    }
    match state.subscription_expires_at.as_deref() {
        None => true, // Lifetime!
        Some(exp) => seconds_until_iso(exp).map(|s| s > 0).unwrap_or(false),
    }
}

fn parse_iso8601_utc_seconds(s: &str) -> Option<i64> {
    // Expected format: YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)
    let b = s.trim();
    if b.len() < 19 {
        return None;
    }
    let year: i64 = b[0..4].parse().ok()?;
    let month: i64 = b[5..7].parse().ok()?;
    let day: i64 = b[8..10].parse().ok()?;
    let hour: i64 = b[11..13].parse().ok()?;
    let min: i64 = b[14..16].parse().ok()?;
    let sec: i64 = b[17..19].parse().ok()?;

    let mut offset_sec = 0i64;
    if let Some(pos) = b[19..].find(['+', '-']) {
        let off = &b[19 + pos..];
        let sign = if off.starts_with('-') { -1i64 } else { 1i64 };
        let clean: String = off[1..].chars().filter(|c| c.is_ascii_digit()).collect();
        if clean.len() >= 4 {
            let oh: i64 = clean[0..2].parse().ok()?;
            let om: i64 = clean[2..4].parse().ok()?;
            offset_sec = sign * (oh * 3600 + om * 60);
        }
    }

    let days = days_from_civil(year, month, day)?;
    Some(days * 86400 + hour * 3600 + min * 60 + sec - offset_sec)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso8601_timestamps_accurately() {
        assert_eq!(parse_iso8601_utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601_utc_seconds("2026-12-08T12:00:00+02:00"),
            parse_iso8601_utc_seconds("2026-12-08T10:00:00Z")
        );
    }

    #[test]
    fn lifetime_cached_paid_is_valid() {
        let st = PersistedAuthState {
            is_paid_cached: true,
            subscription_expires_at: None,
            ..Default::default()
        };
        assert!(is_cached_paid_still_valid(&st));
    }
}
