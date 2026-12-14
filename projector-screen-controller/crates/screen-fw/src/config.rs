use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::warn;
use screen_core::TimingConfig;

use crate::users;

pub const NVS_NAMESPACE: &str = "screen";
pub const DEFAULT_HOSTNAME: &str = "projector-screen";
pub const AP_SSID: &str = "motor-setup";

/// Default credentials are derived from the provisioned runtime serial
/// (`AppConfig::device_serial`, threat model T1), NOT from a shared constant —
/// every device ships with its own default and factory reset returns to *its*
/// serial-derived value. The compile-time `DEVICE_SERIAL` is only the
/// first-boot provisioning source (see `load_config`); it is never consulted
/// again after `sernum` exists, so the enclosure label printed from the
/// serial never stales across OTA images built with a different placeholder.
pub const DEFAULT_WEB_USER: &str = "admin";
pub const DEFAULT_MQTT_PREFIX: &str = "projector-screen";
pub const DEFAULT_MQTT_PORT: u16 = 1883;

/// Compile-time device serial (injected by `build.rs`, placeholder
/// `20261201-0001`): only the fallback/provisioning source for NVS `sernum`.
pub const DEVICE_SERIAL: &str = env!("DEVICE_SERIAL");

#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Provisioned device identity (NVS key `sernum`, written exactly once at
    /// first boot; see `load_config`). Every serial-derived default resolves
    /// from this runtime value so the enclosure label printed from it never
    /// stales across OTA or factory reset.
    pub device_serial: String,
    pub wifi_ssid: String,
    pub wifi_pass: String,
    pub ap_pass: String,
    pub ap_pass_changed: bool,
    pub mqtt_enabled: bool,
    pub mqtt_tls: bool,
    pub mqtt_host: String,
    pub mqtt_port: u16,
    pub mqtt_user: String,
    pub mqtt_pass: String,
    pub mqtt_prefix: String,
    pub mqtt_ca_pem: String,
    /// Threat-model T4: serve Swagger/OpenAPI (`/docs`, `/swagger`,
    /// `/openapi.json`); when false the routes answer 404 per request.
    pub docs_enabled: bool,
    /// Threat model "what else": advertise mDNS. Takes effect on reboot.
    pub mdns_enabled: bool,
    /// Multi-user accounts (UX audit role model). Kept here so every save
    /// path persists the whole configuration atomically.
    pub users: Vec<users::UserEntry>,
    /// Legacy single-credential pair, kept ONLY to migrate pre-multi-user
    /// devices on first load (never written back by `save_config`).
    pub web_user: String,
    pub web_pass: String,
    /// True once any ADMIN password was changed from its serial-derived
    /// default (set by the password/reset endpoints); drives the
    /// default-credential warning banner. Reused from the single-user era.
    pub auth_changed: bool,
    pub timing: TimingConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            // Bench/default behavior: compile-time serial. A real device
            // overrides this from NVS `sernum` in `load_config`.
            device_serial: DEVICE_SERIAL.to_string(),
            wifi_ssid: String::new(),
            wifi_pass: String::new(),
            ap_pass: format!("motor-{DEVICE_SERIAL}"),
            ap_pass_changed: false,
            mqtt_enabled: false,
            mqtt_tls: false,
            mqtt_host: String::new(),
            mqtt_port: DEFAULT_MQTT_PORT,
            mqtt_user: String::new(),
            mqtt_pass: String::new(),
            mqtt_prefix: DEFAULT_MQTT_PREFIX.to_string(),
            mqtt_ca_pem: String::new(),
            docs_enabled: true,
            mdns_enabled: true,
            users: users::seed_defaults(DEVICE_SERIAL),
            web_user: String::new(),
            web_pass: String::new(),
            auth_changed: false,
            timing: TimingConfig::default(),
        }
    }
}

/// Audit X5: every `get_str` load buffer must be >= the largest value any save
/// path can write (web.rs caps at 448 for credentials, 128 for host, 64 for
/// Wi-Fi fields; the old 48/64-byte caps silently dropped longer values and
/// reverted them to defaults).
const NVS_STR_LOAD_LEN: usize = 512;
/// Practical single-value limit for an NVS string (~4 KB page).
const NVS_CA_PEM_LOAD_LEN: usize = 4096;

fn get_str(nvs: &EspNvs<NvsDefault>, key: &str, max_len: usize) -> Option<String> {
    let mut buf = vec![0u8; max_len];
    match nvs.get_str(key, &mut buf) {
        Ok(Some(s)) => Some(s.to_string()),
        Ok(None) => None,
        // A real NVS error (corrupt entry, buffer too small for a legacy value)
        // must not look identical to "key absent": log it distinctly.
        Err(e) => {
            warn!("NVS load of '{key}' failed (falling back to default): {e:?}");
            None
        }
    }
}

/// Audit X6: valid MQTT topic prefix — non-empty, at most 64 bytes, and only
/// `[A-Za-z0-9/_-]`. Rejects the wildcards `#`/`+`, whitespace, and other
/// characters that would corrupt topic subscriptions or retained state.
pub fn is_valid_mqtt_prefix(prefix: &str) -> bool {
    !prefix.is_empty()
        && prefix.len() <= 64
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-'))
}

fn get_bool(nvs: &EspNvs<NvsDefault>, key: &str, default: bool) -> bool {
    match nvs.get_u8(key) {
        Ok(Some(v)) => v != 0,
        _ => default,
    }
}

pub fn load_config(nvs_part: &EspDefaultNvsPartition) -> Result<AppConfig> {
    let mut nvs = EspNvs::new(nvs_part.clone(), NVS_NAMESPACE, true)?;
    let mut cfg = AppConfig::default();

    // Provision-once device identity (threat model T1) — resolved FIRST,
    // before any other key, because every serial-derived default below
    // depends on it. The serial is printed ONCE on the enclosure label.
    // NVS is untouched by A/B OTA, so provisioning it here is what makes the
    // label survive OTA updates; `factory_reset` deliberately does NOT list
    // `sernum`, so it also survives factory reset. Only a full 0x0 flash over
    // RX/TX (which erases NVS) invalidates the label.
    let mut sernum_buf = vec![0u8; 64];
    let runtime_serial = match nvs.get_str("sernum", &mut sernum_buf) {
        Ok(stored) => {
            let (serial, provisioned_now) = users::resolve_serial(stored, DEVICE_SERIAL);
            if provisioned_now {
                // First boot on this NVS: write the compile-time serial once.
                // Never written anywhere else; a write failure here only means
                // the next boot re-provisions.
                if let Err(e) = nvs.set_str("sernum", &serial) {
                    warn!("NVS provisioning of 'sernum' failed: {e:?}");
                }
            }
            serial
        }
        // Never clobber a provisioned serial on a read failure: fall back to
        // the compile-time value WITHOUT overwriting; a later successful boot
        // reads (or re-provisions) the provisioned value.
        Err(e) => {
            warn!("NVS read of 'sernum' failed; using compile-time serial without provisioning: {e:?}");
            DEVICE_SERIAL.to_string()
        }
    };
    cfg.device_serial = runtime_serial.clone();
    // All serial-derived defaults now resolve from the RUNTIME serial, so an
    // OTA image with a different compile-time serial cannot stale the label.
    cfg.ap_pass = format!("motor-{runtime_serial}");
    cfg.users = users::seed_defaults(&runtime_serial);

    if let Some(v) = get_str(&nvs, "wifi_ssid", NVS_STR_LOAD_LEN) {
        cfg.wifi_ssid = v;
    }
    if let Some(v) = get_str(&nvs, "wifi_pass", NVS_STR_LOAD_LEN) {
        cfg.wifi_pass = v;
    }
    if let Some(v) = get_str(&nvs, "ap_pass", NVS_STR_LOAD_LEN) {
        if screen_core::is_valid_ap_pass(&v) {
            cfg.ap_pass = v;
        }
    }
    cfg.ap_pass_changed = get_bool(&nvs, "ap_chg", false);
    // Legacy single-credential pair: read only for migration (see below),
    // never written back by `save_config`.
    if let Some(v) = get_str(&nvs, "web_user", NVS_STR_LOAD_LEN) {
        if !v.is_empty() {
            cfg.web_user = v;
        }
    }
    if let Some(v) = get_str(&nvs, "web_pass", NVS_STR_LOAD_LEN) {
        if !v.is_empty() {
            cfg.web_pass = v;
        }
    }
    // auth_chg semantics (multi-user era): true once any ADMIN password was
    // changed away from its serial-derived default; drives the warning banner.
    cfg.auth_changed = get_bool(&nvs, "auth_chg", false);
    cfg.mqtt_enabled = get_bool(&nvs, "mqtt_en", false);
    cfg.mqtt_tls = get_bool(&nvs, "mqtt_tls", false);
    if let Some(v) = get_str(&nvs, "mqtt_host", NVS_STR_LOAD_LEN) {
        cfg.mqtt_host = v;
    }
    if let Ok(Some(p)) = nvs.get_u16("mqtt_port") {
        if p > 0 {
            cfg.mqtt_port = p;
        }
    }
    if let Some(v) = get_str(&nvs, "mqtt_user", NVS_STR_LOAD_LEN) {
        cfg.mqtt_user = v;
    }
    if let Some(v) = get_str(&nvs, "mqtt_pass", NVS_STR_LOAD_LEN) {
        cfg.mqtt_pass = v;
    }
    if let Some(v) = get_str(&nvs, "mqtt_pfx", NVS_STR_LOAD_LEN) {
        // Audit X6: an invalid or empty stored prefix falls back to the default
        // with a warning instead of producing broken topics at runtime.
        if is_valid_mqtt_prefix(&v) {
            cfg.mqtt_prefix = v;
        } else {
            warn!("Stored MQTT prefix invalid; falling back to default '{DEFAULT_MQTT_PREFIX}'");
        }
    }
    if let Some(v) = get_str(&nvs, "mqtt_ca", NVS_CA_PEM_LOAD_LEN) {
        cfg.mqtt_ca_pem = v;
    }
    cfg.docs_enabled = get_bool(&nvs, "docs_en", true);
    cfg.mdns_enabled = get_bool(&nvs, "mdns_en", true);

    // Multi-user store (UX audit role model). NVS layout: `u_count` (u8) plus
    // `u<idx>_name` / `u<idx>_pass` / `u<idx>_role` (u8: 0=admin, 1=user) for
    // idx 0..9. All strings load through the shared 512-byte `NVS_STR_LOAD_LEN`
    // buffer (audit X5 discipline); an over-length or missing entry is dropped
    // with a warning rather than silently truncated.
    let count = nvs.get_u8("u_count")?.unwrap_or(0).min(users::MAX_USERS as u8) as usize;
    let mut loaded: Vec<users::UserEntry> = Vec::with_capacity(count);
    for i in 0..count {
        let name = get_str(&nvs, &format!("u{i}_name"), NVS_STR_LOAD_LEN).unwrap_or_default();
        let pass = get_str(&nvs, &format!("u{i}_pass"), NVS_STR_LOAD_LEN).unwrap_or_default();
        let role = users::Role::from_u8(nvs.get_u8(&format!("u{i}_role"))?.unwrap_or(0));
        if name.is_empty() || pass.is_empty() {
            warn!("NVS user slot {i} incomplete; skipping entry");
            continue;
        }
        loaded.push(users::UserEntry {
            username: name,
            password: pass,
            role,
        });
    }

    // Seeding + migration: an empty store seeds the two serial-derived
    // defaults. A device upgrading from the single-credential era additionally
    // migrates its legacy `web_user`/`web_pass` pair as an admin (skipped when
    // it still holds the serial defaults — those are seeded anyway), then the
    // legacy keys are cleared so migration runs exactly once.
    if loaded.is_empty() {
        loaded = users::seed_defaults(&cfg.device_serial);
    }
    if !cfg.web_user.is_empty() || !cfg.web_pass.is_empty() {
        // Compare against the RUNTIME serial's defaults (not a compile-time
        // constant) so a device that upgrades mid-flight still skips
        // migration when it never changed its serial-derived credentials.
        let is_serial_default = cfg.web_user == DEFAULT_WEB_USER
            && cfg.web_pass == format!("motor-{}", cfg.device_serial);
        if !is_serial_default {
            users::migrate_legacy(&mut loaded, &cfg.web_user, &cfg.web_pass);
        }
        let _ = nvs.remove("web_user");
        let _ = nvs.remove("web_pass");
    }
    cfg.users = loaded;

    let up_max_s = nvs.get_u16("up_max_s")?.unwrap_or(cfg.timing.up_max_s);
    let down_max_s = nvs.get_u16("dn_max_s")?.unwrap_or(cfg.timing.down_max_s);
    let jog_ms = nvs.get_u16("jog_ms")?.unwrap_or(cfg.timing.jog_ms);
    let invert_dir = get_bool(&nvs, "inv_dir", false);
    cfg.timing = TimingConfig {
        up_max_s,
        down_max_s,
        jog_ms,
        invert_dir,
    }
    .clamped();

    Ok(cfg)
}

pub fn save_config(nvs_part: &EspDefaultNvsPartition, cfg: &AppConfig) -> Result<()> {
    let mut nvs = EspNvs::new(nvs_part.clone(), NVS_NAMESPACE, true)?;
    let t = cfg.timing.clamped();

    nvs.set_str("wifi_ssid", &cfg.wifi_ssid)?;
    nvs.set_str("wifi_pass", &cfg.wifi_pass)?;
    let safe_ap_pass = if screen_core::is_valid_ap_pass(&cfg.ap_pass) {
        cfg.ap_pass.clone()
    } else {
        // Threat model T1: fall back to the provisioned runtime serial, never
        // the compile-time one. Note `sernum` itself is intentionally NOT
        // written here (or anywhere else) — it is provisioned once in
        // `load_config` only.
        format!("motor-{}", cfg.device_serial)
    };
    nvs.set_str("ap_pass", &safe_ap_pass)?;
    nvs.set_u8("ap_chg", u8::from(cfg.ap_pass_changed))?;
    // Multi-user store: write the live accounts and clear any stale
    // higher-index slots left by a previously larger store. The legacy
    // `web_user`/`web_pass` keys are deliberately NOT rewritten — migration
    // removes them at load (see `load_config`).
    nvs.set_u8("u_count", cfg.users.len().min(users::MAX_USERS) as u8)?;
    for (i, u) in cfg.users.iter().take(users::MAX_USERS).enumerate() {
        nvs.set_str(&format!("u{i}_name"), &u.username)?;
        nvs.set_str(&format!("u{i}_pass"), &u.password)?;
        nvs.set_u8(&format!("u{i}_role"), u.role.to_u8())?;
    }
    for i in cfg.users.len().min(users::MAX_USERS)..users::MAX_USERS {
        let _ = nvs.remove(&format!("u{i}_name"));
        let _ = nvs.remove(&format!("u{i}_pass"));
        let _ = nvs.remove(&format!("u{i}_role"));
    }
    nvs.set_u8("auth_chg", u8::from(cfg.auth_changed))?;
    nvs.set_u8("mqtt_en", u8::from(cfg.mqtt_enabled))?;
    nvs.set_u8("mqtt_tls", u8::from(cfg.mqtt_tls))?;
    nvs.set_str("mqtt_host", &cfg.mqtt_host)?;
    nvs.set_u16("mqtt_port", cfg.mqtt_port)?;
    nvs.set_str("mqtt_user", &cfg.mqtt_user)?;
    nvs.set_str("mqtt_pass", &cfg.mqtt_pass)?;
    nvs.set_str("mqtt_pfx", &cfg.mqtt_prefix)?;
    nvs.set_str("mqtt_ca", &cfg.mqtt_ca_pem)?;
    nvs.set_u8("docs_en", u8::from(cfg.docs_enabled))?;
    nvs.set_u8("mdns_en", u8::from(cfg.mdns_enabled))?;
    nvs.set_u16("up_max_s", t.up_max_s)?;
    nvs.set_u16("dn_max_s", t.down_max_s)?;
    nvs.set_u16("jog_ms", t.jog_ms)?;
    nvs.set_u8("inv_dir", u8::from(t.invert_dir))?;
    Ok(())
}

pub fn clear_wifi(nvs_part: &EspDefaultNvsPartition) -> Result<()> {
    let mut nvs = EspNvs::new(nvs_part.clone(), NVS_NAMESPACE, true)?;
    nvs.set_str("wifi_ssid", "")?;
    nvs.set_str("wifi_pass", "")?;
    Ok(())
}

pub fn factory_reset(nvs_part: &EspDefaultNvsPartition) -> Result<()> {
    let mut nvs = EspNvs::new(nvs_part.clone(), NVS_NAMESPACE, true)?;
    // `sernum` is deliberately ABSENT from this list: the provisioned serial
    // is printed once on the enclosure label and must survive factory reset
    // by design (threat model T1). Only a full 0x0 flash over RX/TX, which
    // erases NVS, invalidates the label.
    for key in [
        "wifi_ssid",
        "wifi_pass",
        "ap_pass",
        "ap_chg",
        "web_user",
        "web_pass",
        "auth_chg",
        "mqtt_en",
        "mqtt_tls",
        "mqtt_host",
        "mqtt_port",
        "mqtt_user",
        "mqtt_pass",
        "mqtt_pfx",
        "mqtt_ca",
        "docs_en",
        "mdns_en",
        "u_count",
        "u0_name",
        "u0_pass",
        "u0_role",
        "u1_name",
        "u1_pass",
        "u1_role",
        "u2_name",
        "u2_pass",
        "u2_role",
        "u3_name",
        "u3_pass",
        "u3_role",
        "u4_name",
        "u4_pass",
        "u4_role",
        "u5_name",
        "u5_pass",
        "u5_role",
        "u6_name",
        "u6_pass",
        "u6_role",
        "u7_name",
        "u7_pass",
        "u7_role",
        "u8_name",
        "u8_pass",
        "u8_role",
        "u9_name",
        "u9_pass",
        "u9_role",
        "up_max_s",
        "dn_max_s",
        "jog_ms",
        "inv_dir",
    ] {
        let _ = nvs.remove(key);
    }
    Ok(())
}
