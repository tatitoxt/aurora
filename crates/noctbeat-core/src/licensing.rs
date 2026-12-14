//! License validation against the Lemon Squeezy license-key API.
//! Source builds work without a key; official signed builds call this on
//! activation and when grace needs refreshing. No keys live in the repo.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const GRACE_MS: u64 = 72 * 3_600_000; // 72h offline grace
/// Fresh validations are trusted for a day so player/HUD windows don't each
/// wait on the vendor during startup. Revocation still uses the 72h grace
/// envelope already accepted by the offline licensing model.
pub const REVALIDATE_MS: u64 = 24 * 3_600_000;

static LICENSE_WRITE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LicenseState {
    /// Never activated or no key stored — source-build mode.
    Unlicensed,
    Valid {
        customer_email: Option<String>,
        last_validated_ms: u64,
    },
    Invalid {
        reason: String,
    },
    /// Last validation passed but we cannot reach the server now.
    Offline {
        grace_until_ms: u64,
    },
}

/// Injectable HTTP so tests never touch the network.
pub trait Http {
    fn post_json(&self, url: &str, body: &str) -> Result<String, String>;
}

pub struct UreqHttp;

impl Http for UreqHttp {
    fn post_json(&self, url: &str, body: &str) -> Result<String, String> {
        ureq::post(url)
            .timeout(std::time::Duration::from_secs(10))
            .set("Content-Type", "application/x-www-form-urlencoded")
            .set("Accept", "application/json")
            .send_string(body)
            .map_err(|e| e.to_string())?
            .into_string()
            .map_err(|e| e.to_string())
    }
}

pub struct LicenseClient<'a> {
    pub base_url: &'a str,
    pub http: &'a dyn Http,
    /// Expected Lemon Squeezy product. Zero disables licensing and must
    /// never be interpreted as accepting keys from every product.
    pub license_product_id: u64,
    /// Where `license.json` (last good validation) is persisted.
    pub state_path: PathBuf,
    pub instance_name: String,
    /// Injectable clock for tests.
    pub now_ms: fn() -> u64,
}

#[derive(Serialize, Deserialize)]
struct StoredLicense {
    key: String,
    customer_email: Option<String>,
    last_validated_ms: u64,
    /// Lemon Squeezy instance id minted by `licenses/activate`; needed by
    /// `licenses/deactivate`. None for licenses stored before this field.
    #[serde(default)]
    instance_id: Option<String>,
}

fn sanitize_device_name(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in raw.trim().chars().take(48) {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if matches!(c, ' ' | '-' | '_' | '.') && !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "desktop".into()
    } else {
        out
    }
}

/// Human-readable activation label shown in the vendor dashboard. Keeping it
/// stable per device makes license recovery and deactivation understandable.
fn device_instance_name() -> String {
    format!("noctbeat-{}", sanitize_device_name(&whoami::devicename()))
}

impl<'a> LicenseClient<'a> {
    fn expected_product_id(&self) -> u64 {
        self.license_product_id
    }

    pub fn new(http: &'a dyn Http, state_path: impl Into<PathBuf>) -> Self {
        Self {
            base_url: "https://api.lemonsqueezy.com",
            http,
            license_product_id: crate::branding::branding().license_product_id,
            state_path: state_path.into(),
            instance_name: device_instance_name(),
            now_ms: crate::lyrics::unix_ms,
        }
    }

    /// Optimistic startup snapshot, before the background vendor refresh
    /// completes. Unlike the raw file snapshot this enforces product
    /// configuration, clamps future timestamps, carries the offline grace
    /// deadline for stale validations and refuses expired grace.
    pub fn startup_state(&self) -> LicenseState {
        let Some(stored) = self.read() else {
            return LicenseState::Unlicensed;
        };
        if self.expected_product_id() == 0 {
            return LicenseState::Invalid {
                reason: "license product is not configured".into(),
            };
        }
        let now = (self.now_ms)();
        let validated_at = stored.last_validated_ms.min(now);
        let grace_until = validated_at.saturating_add(GRACE_MS);
        if now > grace_until {
            return LicenseState::Invalid {
                reason: "offline grace period (72h) expired".into(),
            };
        }
        if now.saturating_sub(validated_at) < REVALIDATE_MS {
            LicenseState::Valid {
                customer_email: stored.customer_email,
                last_validated_ms: validated_at,
            }
        } else {
            LicenseState::Offline {
                grace_until_ms: grace_until,
            }
        }
    }

    /// Activate a key with the vendor: POST `licenses/activate` mints an
    /// instance bound to this machine name. Persists the key, the customer
    /// email and the instance id for offline grace and later deactivation.
    pub fn activate(&self, key: &str) -> LicenseState {
        let product_id = self.expected_product_id();
        if product_id == 0 {
            return LicenseState::Invalid {
                reason: "license product is not configured".into(),
            };
        }
        let body = format!(
            "license_key={}&instance_name={}",
            urlencoded(key),
            urlencoded(&self.instance_name)
        );
        let url = format!("{}/v1/licenses/activate", self.base_url);
        match self.http.post_json(&url, &body) {
            Ok(text) => match parse_activate(&text, product_id) {
                Ok(Some(act)) => {
                    let prev = self.read();
                    let st = StoredLicense {
                        key: key.to_string(),
                        customer_email: act.customer_email.clone(),
                        last_validated_ms: (self.now_ms)(),
                        instance_id: act.instance_id,
                    };
                    if let Err(e) = self.write(&st) {
                        // Roll back the activation we just consumed so a
                        // retry can't exhaust the key's slots.
                        if let Some(id) = &st.instance_id {
                            self.post_deactivate(&st.key, id);
                        }
                        return LicenseState::Invalid {
                            reason: format!("could not save license: {e}"),
                        };
                    }
                    // Free the previous instance, if any — otherwise a
                    // second activation would strand its slot forever.
                    if let Some(prev) = prev {
                        if let Some(id) = &prev.instance_id {
                            if st.instance_id.as_deref() != Some(id.as_str()) {
                                self.post_deactivate(&prev.key, id);
                            }
                        }
                    }
                    LicenseState::Valid {
                        customer_email: st.customer_email.clone(),
                        last_validated_ms: st.last_validated_ms,
                    }
                }
                Ok(None) => LicenseState::Invalid {
                    reason: "license key is not valid".into(),
                },
                Err(reason) => LicenseState::Invalid { reason },
            },
            Err(net) => self.offline_or_invalid(&net),
        }
    }

    /// Periodic re-check: refresh grace when online, keep grace when offline.
    /// Sends the stored instance id when we have one so the vendor confirms
    /// this activation, not just the key.
    pub fn refresh(&self) -> LicenseState {
        let Some(stored) = self.read() else {
            return LicenseState::Unlicensed;
        };
        let product_id = self.expected_product_id();
        if product_id == 0 {
            let _ = std::fs::remove_file(&self.state_path);
            return LicenseState::Invalid {
                reason: "license product is not configured".into(),
            };
        }
        let body = match &stored.instance_id {
            Some(id) => format!(
                "license_key={}&instance_id={}",
                urlencoded(&stored.key),
                urlencoded(id)
            ),
            None => format!(
                "license_key={}&instance_name={}",
                urlencoded(&stored.key),
                urlencoded(&self.instance_name)
            ),
        };
        let url = format!("{}/v1/licenses/validate", self.base_url);
        match self.http.post_json(&url, &body) {
            Ok(text) => match parse_validate(&text, product_id) {
                Ok(Some(email)) => {
                    let st = StoredLicense {
                        last_validated_ms: (self.now_ms)(),
                        customer_email: email.clone(),
                        ..stored
                    };
                    let _ = self.write(&st);
                    LicenseState::Valid {
                        customer_email: email,
                        last_validated_ms: st.last_validated_ms,
                    }
                }
                _ => {
                    let _ = std::fs::remove_file(&self.state_path);
                    LicenseState::Invalid {
                        reason: "license is no longer valid".into(),
                    }
                }
            },
            Err(net) => self.offline_or_invalid(&net),
        }
    }

    /// Free the vendor-side activation and remove the stored key. The
    /// `licenses/deactivate` call is best-effort (offline deactivation still
    /// clears this machine); a missing file is fine; real I/O errors are
    /// returned so callers don't claim success while the key survives.
    pub fn deactivate(&self) -> std::io::Result<()> {
        if let Some(stored) = self.read() {
            if let Some(id) = &stored.instance_id {
                self.post_deactivate(&stored.key, id);
            }
        }
        match std::fs::remove_file(&self.state_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Best-effort `licenses/deactivate` for one instance. Errors are
    /// ignored: callers use it to free slots, never to decide state.
    fn post_deactivate(&self, key: &str, instance_id: &str) {
        let body = format!(
            "license_key={}&instance_id={}",
            urlencoded(key),
            urlencoded(instance_id)
        );
        let url = format!("{}/v1/licenses/deactivate", self.base_url);
        let _ = self.http.post_json(&url, &body);
    }

    fn offline_or_invalid(&self, _net: &str) -> LicenseState {
        let Some(stored) = self.read() else {
            return LicenseState::Invalid {
                reason: "no network and no stored license".into(),
            };
        };
        let now = (self.now_ms)();
        let validated_at = stored.last_validated_ms.min(now);
        let grace_until = validated_at.saturating_add(GRACE_MS);
        if now <= grace_until {
            LicenseState::Offline {
                grace_until_ms: grace_until,
            }
        } else {
            LicenseState::Invalid {
                reason: "offline grace period (72h) expired".into(),
            }
        }
    }

    fn read(&self) -> Option<StoredLicense> {
        let text = std::fs::read_to_string(&self.state_path).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write(&self, st: &StoredLicense) -> std::io::Result<()> {
        if let Some(dir) = self.state_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file_name = self
            .state_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("license.json");
        let seq = LICENSE_WRITE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = self
            .state_path
            .with_file_name(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));
        let write = (|| {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            use std::io::Write as _;
            file.write_all(serde_json::to_string(st)?.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&tmp, &self.state_path)
        })();
        if write.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        write
    }
}

fn urlencoded(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
            _ => format!("%{:02X}", c as u32),
        })
        .collect()
}

struct Activation {
    customer_email: Option<String>,
    instance_id: Option<String>,
}

/// `licenses/activate` returns `{activated: bool, license_key:{status,
/// product_id}, instance:{id}, meta:{...}}` — success = activated &&
/// status=="active" and, once configured, the right product.
/// Returns Ok(Some(Activation)), Ok(None) not activated,
/// Err(reason) malformed.
fn parse_activate(text: &str, expected_product_id: u64) -> Result<Option<Activation>, String> {
    if expected_product_id == 0 {
        return Err("license product is not configured".into());
    }
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("bad response: {e}"))?;
    let activated = v
        .get("activated")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    if !activated {
        return Ok(None);
    }
    let status = v
        .pointer("/license_key/status")
        .and_then(|s| s.as_str())
        .unwrap_or("");
    if status != "active" {
        return Err(format!("license status is '{status}'"));
    }
    let pid = v
        .pointer("/license_key/product_id")
        .or_else(|| v.pointer("/meta/product_id"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    if pid != expected_product_id {
        return Err("key belongs to a different product".to_string());
    }
    let email = v
        .get("customer_email")
        .or_else(|| v.pointer("/meta/customer_email"))
        .and_then(|e| e.as_str())
        .map(|s| s.to_string());
    let instance_id = v
        .pointer("/instance/id")
        .and_then(|i| i.as_str())
        .map(|s| s.to_string());
    Ok(Some(Activation {
        customer_email: email,
        instance_id,
    }))
}

/// Lemon Squeezy returns `{valid: bool, license_key: {status}, meta:{store_id},
/// customer_email?}` — success = valid && status=="active".
/// Returns Ok(Some(email)) valid, Ok(None) invalid, Err(reason) malformed.
fn parse_validate(text: &str, expected_product_id: u64) -> Result<Option<Option<String>>, String> {
    if expected_product_id == 0 {
        return Err("license product is not configured".into());
    }
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("bad response: {e}"))?;
    let valid = v.get("valid").and_then(|x| x.as_bool()).unwrap_or(false);
    let status = v
        .pointer("/license_key/status")
        .and_then(|s| s.as_str())
        .unwrap_or("");
    if !valid {
        return Ok(None);
    }
    if status != "active" {
        return Err(format!("license status is '{status}'"));
    }
    let pid = v
        .pointer("/license_key/product_id")
        .or_else(|| v.pointer("/meta/product_id"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    if pid != expected_product_id {
        return Err("key belongs to a different product".to_string());
    }
    let email = v
        .get("customer_email")
        .or_else(|| v.pointer("/meta/customer_email"))
        .and_then(|e| e.as_str())
        .map(|s| s.to_string());
    Ok(Some(email))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured_client<'a>(
        http: &'a dyn Http,
        state_path: impl Into<PathBuf>,
    ) -> LicenseClient<'a> {
        let mut client = LicenseClient::new(http, state_path);
        // Tests exercising the vendor flow use a known product id; the
        // dedicated missing-product tests retain the production default.
        client.license_product_id = 123;
        client
    }

    struct MockHttp(Result<String, String>);
    impl Http for MockHttp {
        fn post_json(&self, _u: &str, _b: &str) -> Result<String, String> {
            self.0.clone()
        }
    }

    /// Records every POST so tests can assert which endpoint was hit with
    /// what body.
    struct RecordingHttp {
        response: Result<String, String>,
        posts: std::cell::RefCell<Vec<(String, String)>>,
    }
    impl RecordingHttp {
        fn ok(body: &str) -> Self {
            Self {
                response: Ok(body.to_string()),
                posts: std::cell::RefCell::new(vec![]),
            }
        }
    }
    impl Http for RecordingHttp {
        fn post_json(&self, url: &str, body: &str) -> Result<String, String> {
            self.posts
                .borrow_mut()
                .push((url.to_string(), body.to_string()));
            self.response.clone()
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("noctbeat-lic-{}-{tag}", std::process::id()))
    }

    fn write_stored(path: &std::path::Path, last_validated_ms: u64) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            path,
            format!(
                r#"{{"key":"KEY","customer_email":"a@b.c","last_validated_ms":{last_validated_ms},"instance_id":"inst1"}}"#
            ),
        )
        .unwrap();
    }

    /// `licenses/activate` response shape; `valid:true` is harmless extra so
    /// the same mock can answer a follow-up `licenses/validate`.
    const ACT: &str = r#"{"activated":true,"valid":true,"license_key":{"status":"active"},
        "instance":{"id":"inst1"},"customer_email":"a@b.c",
        "meta":{"product_id":123}}"#;

    #[test]
    fn device_labels_are_readable_and_stable() {
        assert_eq!(
            sanitize_device_name("Faustos MacBook Air.local"),
            "faustos-macbook-air-local"
        );
        assert_eq!(sanitize_device_name("DESKTOP_01"), "desktop-01");
        assert_eq!(sanitize_device_name(""), "desktop");
        assert!(device_instance_name().starts_with("noctbeat-"));
    }

    #[test]
    fn activate_valid_persists() {
        let http = MockHttp(Ok(ACT.into()));
        let dir = tmp("a");
        let c = configured_client(&http, dir.join("license.json"));
        match c.activate("KEY") {
            LicenseState::Valid { customer_email, .. } => {
                assert_eq!(customer_email.as_deref(), Some("a@b.c"))
            }
            s => panic!("expected Valid, got {s:?}"),
        }
        assert!(matches!(c.startup_state(), LicenseState::Valid { .. }));
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("license.json")).unwrap())
                .unwrap();
        assert_eq!(stored["instance_id"].as_str(), Some("inst1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn activate_posts_to_activate_endpoint() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("ep");
        let c = configured_client(&http, dir.join("license.json"));
        c.activate("K E Y");
        let posts = http.posts.borrow();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].0.ends_with("/v1/licenses/activate"));
        assert!(posts[0].1.contains("license_key=K%20E%20Y"));
        assert!(posts[0].1.contains("instance_name=noctbeat-"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn activation_without_product_id_fails_before_network_call() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("missing-product-activate");
        let c = LicenseClient::new(&http, dir.join("license.json"));
        let state = c.activate("KEY");
        assert!(
            matches!(state, LicenseState::Invalid { ref reason } if reason.contains("product is not configured"))
        );
        assert!(http.posts.borrow().is_empty());
        assert!(!dir.join("license.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_without_product_id_removes_stored_license_without_network_call() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("missing-product-refresh");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("license.json");
        std::fs::write(
            &path,
            r#"{"key":"KEY","customer_email":"a@b.c","last_validated_ms":1,"instance_id":"inst1"}"#,
        )
        .unwrap();
        let c = LicenseClient::new(&http, &path);
        let state = c.refresh();
        assert!(
            matches!(state, LicenseState::Invalid { ref reason } if reason.contains("product is not configured"))
        );
        assert!(http.posts.borrow().is_empty());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parsers_reject_active_license_when_product_id_is_unconfigured() {
        assert!(matches!(
            parse_activate(ACT, 0),
            Err(reason) if reason.contains("product is not configured")
        ));
        assert!(parse_validate(ACT, 0)
            .unwrap_err()
            .contains("product is not configured"));
    }

    #[test]
    fn startup_refresh_reuses_fresh_validation_without_vendor_call() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("fresh");
        let path = dir.join("license.json");
        let c = configured_client(&http, &path);
        c.activate("KEY");
        match c.startup_state() {
            LicenseState::Valid { customer_email, .. } => {
                assert_eq!(customer_email.as_deref(), Some("a@b.c"))
            }
            s => panic!("expected Valid, got {s:?}"),
        }
        assert_eq!(http.posts.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_snapshot_marks_stale_cache_offline_with_grace_deadline() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("stale");
        let path = dir.join("license.json");
        let validated_at = crate::lyrics::unix_ms() - REVALIDATE_MS - 1;
        write_stored(&path, validated_at);
        let c = configured_client(&http, &path);
        match c.startup_state() {
            LicenseState::Offline { grace_until_ms } => {
                assert_eq!(grace_until_ms, validated_at + GRACE_MS)
            }
            s => panic!("expected Offline, got {s:?}"),
        }
        assert!(http.posts.borrow().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_snapshot_rejects_expired_grace_without_vendor_call() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("expired");
        let path = dir.join("license.json");
        write_stored(&path, crate::lyrics::unix_ms() - GRACE_MS - 1);
        let c = configured_client(&http, &path);
        assert!(
            matches!(c.startup_state(), LicenseState::Invalid { ref reason } if reason.contains("expired"))
        );
        assert!(http.posts.borrow().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_snapshot_rejects_fresh_cache_when_product_is_unconfigured() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("unconfigured-startup");
        let path = dir.join("license.json");
        write_stored(&path, crate::lyrics::unix_ms());
        let c = LicenseClient::new(&http, &path);
        assert!(
            matches!(c.startup_state(), LicenseState::Invalid { ref reason } if reason.contains("product is not configured"))
        );
        assert!(http.posts.borrow().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_snapshot_does_not_trust_future_validation_timestamps() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("future");
        let path = dir.join("license.json");
        let now = crate::lyrics::unix_ms();
        write_stored(&path, now + GRACE_MS);
        let c = configured_client(&http, &path);
        match c.startup_state() {
            LicenseState::Valid {
                last_validated_ms, ..
            } => assert!(last_validated_ms <= crate::lyrics::unix_ms()),
            s => panic!("expected Valid, got {s:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stored_license_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("mode");
        let path = dir.join("license.json");
        let c = configured_client(&http, &path);
        c.activate("KEY");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!std::fs::read_dir(&dir).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_sends_instance_id() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("ri");
        let path = dir.join("license.json");
        let c = configured_client(&http, &path);
        c.activate("KEY");
        c.refresh();
        let posts = http.posts.borrow();
        assert_eq!(posts.len(), 2);
        assert!(posts[1].0.ends_with("/v1/licenses/validate"));
        assert!(posts[1].1.contains("instance_id=inst1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reactivate_releases_previous_instance() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("rp");
        let path = dir.join("license.json");
        let c = configured_client(&http, &path);
        c.activate("KEY1");
        // Second activation mints a new instance; the old one must be freed.
        let http2 = RecordingHttp::ok(
            r#"{"activated":true,"valid":true,"license_key":{"status":"active"},
                "instance":{"id":"inst2"},"customer_email":"a@b.c",
                "meta":{"product_id":123}}"#,
        );
        let c2 = LicenseClient {
            http: &http2,
            ..configured_client(&http2, &path)
        };
        match c2.activate("KEY2") {
            LicenseState::Valid { .. } => {}
            s => panic!("expected Valid, got {s:?}"),
        }
        let posts = http2.posts.borrow();
        assert_eq!(posts.len(), 2);
        assert!(posts[1].0.ends_with("/v1/licenses/deactivate"));
        assert!(posts[1].1.contains("instance_id=inst1"));
        assert!(posts[1].1.contains("license_key=KEY1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_save_rolls_back_activation() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("fs");
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the license directory should be: create_dir_all fails.
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, "x").unwrap();
        let c = configured_client(&http, blocker.join("license.json"));
        match c.activate("KEY") {
            LicenseState::Invalid { reason } => assert!(reason.contains("save")),
            s => panic!("expected Invalid, got {s:?}"),
        }
        let posts = http.posts.borrow();
        assert_eq!(posts.len(), 2);
        assert!(posts[1].0.ends_with("/v1/licenses/deactivate"));
        assert!(posts[1].1.contains("instance_id=inst1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deactivate_frees_instance_and_removes_file() {
        let http = RecordingHttp::ok(ACT);
        let dir = tmp("dc");
        let path = dir.join("license.json");
        let c = configured_client(&http, &path);
        c.activate("KEY");
        assert!(path.exists());
        c.deactivate().unwrap();
        assert!(!path.exists());
        let posts = http.posts.borrow();
        assert_eq!(posts.len(), 2);
        assert!(posts[1].0.ends_with("/v1/licenses/deactivate"));
        assert!(posts[1].1.contains("instance_id=inst1"));
        assert!(posts[1].1.contains("license_key=KEY"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deactivate_offline_still_clears() {
        let http = RecordingHttp {
            response: Err("offline".into()),
            posts: std::cell::RefCell::new(vec![]),
        };
        let dir = tmp("do");
        let path = dir.join("license.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"key":"K","customer_email":null,"last_validated_ms":1,"instance_id":"i9"}"#,
        )
        .unwrap();
        let c = configured_client(&http, &path);
        c.deactivate().unwrap();
        assert!(!path.exists());
        let posts = http.posts.borrow();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].0.ends_with("/v1/licenses/deactivate"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn activate_invalid_key() {
        let http = MockHttp(Ok(
            r#"{"valid":false,"error":"license_key not found"}"#.into()
        ));
        let c = configured_client(&http, tmp("i").join("license.json"));
        assert!(matches!(c.activate("BAD"), LicenseState::Invalid { .. }));
    }

    #[test]
    fn suspended_key_is_invalid() {
        let http = MockHttp(Ok(
            r#"{"activated":true,"license_key":{"status":"disabled"}}"#.into(),
        ));
        let c = configured_client(&http, tmp("s").join("license.json"));
        match c.activate("K") {
            LicenseState::Invalid { reason } => assert!(reason.contains("disabled")),
            s => panic!("expected Invalid, got {s:?}"),
        }
    }

    #[test]
    fn offline_within_grace() {
        let ok = MockHttp(Ok(ACT.into()));
        let dir = tmp("g");
        let path = dir.join("license.json");
        let good = configured_client(&ok, &path);
        static mut T: u64 = 1_000_000;
        fn now() -> u64 {
            unsafe { T }
        }
        let good = LicenseClient {
            now_ms: now,
            ..good
        };
        good.activate("KEY");
        // Offline 1h later: still within grace.
        unsafe { T += 3_600_000 };
        let bad = MockHttp(Err("network down".into()));
        let c = LicenseClient {
            http: &bad,
            now_ms: now,
            ..configured_client(&bad, &path)
        };
        match c.refresh() {
            LicenseState::Offline { grace_until_ms } => {
                assert_eq!(grace_until_ms, 1_000_000 + GRACE_MS)
            }
            s => panic!("expected Offline, got {s:?}"),
        }
        // Past grace: invalid.
        unsafe { T += GRACE_MS + 1 };
        match c.refresh() {
            LicenseState::Invalid { reason } => assert!(reason.contains("expired")),
            s => panic!("expected Invalid, got {s:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_refresh_clamps_future_validation_timestamps() {
        let bad = MockHttp(Err("network down".into()));
        let dir = tmp("future-offline");
        let path = dir.join("license.json");
        write_stored(&path, crate::lyrics::unix_ms() + 10 * GRACE_MS);
        let c = configured_client(&bad, &path);
        match c.refresh() {
            LicenseState::Offline { grace_until_ms } => {
                assert!(grace_until_ms <= crate::lyrics::unix_ms() + GRACE_MS)
            }
            s => panic!("expected Offline, got {s:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unlicensed_when_no_file() {
        let http = MockHttp(Err("net".into()));
        let c = LicenseClient::new(&http, tmp("u").join("license.json"));
        assert_eq!(c.startup_state(), LicenseState::Unlicensed);
    }
}
