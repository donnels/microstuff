use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::warn;
use screen_core::TimingConfig;

pub const NVS_NAMESPACE: &str = "screen";
pub const DEFAULT_HOSTNAME: &str = "projector-screen";
pub const AP_SSID: &str = "motor-setup";

/// Default credentials are derived from the compile-time `DEVICE_SERIAL`
/// (injected by `build.rs`, placeholder `20261201-0001`) instead of a shared
/// constant, so every device ships with its own default and factory reset
/// returns to *its* serial-derived value — never a shared secret.
pub const DEFAULT_AP_PASS: &str = concat!("motor-", env!("DEVICE_SERIAL"));
pub const DEFAULT_WEB_USER: &str = "admin";
pub const DEFAULT_WEB_PASS: &str = concat!("motor-", env!("DEVICE_SERIAL"));
pub const DEFAULT_MQTT_PREFIX: &str = "projector-screen";
pub const DEFAULT_MQTT_PORT: u16 = 1883;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub wifi_ssid: String,
    pub wifi_pass: String,
    pub ap_pass: String,
    pub ap_pass_changed: bool,
    pub web_user: String,
    pub web_pass: String,
    pub auth_changed: bool,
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
    pub timing: TimingConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            wifi_ssid: String::new(),
            wifi_pass: String::new(),
            ap_pass: DEFAULT_AP_PASS.to_string(),
            ap_pass_changed: false,
            web_user: DEFAULT_WEB_USER.to_string(),
            web_pass: DEFAULT_WEB_PASS.to_string(),
            auth_changed: false,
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
    let nvs = EspNvs::new(nvs_part.clone(), NVS_NAMESPACE, true)?;
    let mut cfg = AppConfig::default();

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
        cfg.ap_pass.as_str()
    } else {
        DEFAULT_AP_PASS
    };
    nvs.set_str("ap_pass", safe_ap_pass)?;
    nvs.set_u8("ap_chg", u8::from(cfg.ap_pass_changed))?;
    nvs.set_str("web_user", &cfg.web_user)?;
    nvs.set_str("web_pass", &cfg.web_pass)?;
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
        "up_max_s",
        "dn_max_s",
        "jog_ms",
        "inv_dir",
    ] {
        let _ = nvs.remove(key);
    }
    Ok(())
}
