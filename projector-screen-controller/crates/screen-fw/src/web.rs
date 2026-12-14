use crate::config::{
    clear_wifi, factory_reset, is_valid_mqtt_prefix, save_config, AppConfig, DEFAULT_MQTT_PREFIX,
    AP_SSID,
};
use crate::hardware::{ActiveTest, HardwareTest};
use crate::http_util::{base64_decode, parse_form, wifi_qr_payload};
use crate::lock::MutexExt;
use crate::openapi::{OPENAPI_JSON, SWAGGER_HTML};
use crate::responses::command_response;
use crate::ui::{
    health_json, html_escape, json_escape, networks_json, render_control_page,
    render_settings_page, render_user_settings_page, status_json,
};
use crate::users::{self, Role};
use anyhow::Result;
use embedded_svc::http::Method;
use embedded_svc::io::Write;
use esp_idf_svc::http::server::{Configuration as HttpConfig, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::ota::EspOta;
use esp_idf_svc::wifi::{BlockingWifi, EspWifi};
use log::{info, warn};
use screen_core::rate::{RateLimiter, RateRejection};
use screen_core::{Command, MotionController, MotionState, TimingConfig};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc, Mutex,
};
use std::time::Duration;

const MAX_SCAN_RESULTS: usize = 15;
const CAPTIVE_DNS_PORT: u16 = 53;
const CAPTIVE_DNS_STACK_BYTES: usize = 4096;
const CAPTIVE_DNS_BUF_BYTES: usize = 512;
const CAPTIVE_DNS_TTL_SECS: u8 = 60;
const REBOOT_THREAD_STACK_BYTES: usize = 2048;
const REBOOT_DELAY_MS: u64 = 700;
const HTTP_MAX_URI_HANDLERS: usize = 40;
const HTTP_STACK_SIZE_BYTES: usize = 10240;
const MAX_CMD_BODY_BYTES: usize = 256;
const MAX_AUTH_BODY_BYTES: usize = 512;
const MAX_SETTINGS_BODY_BYTES: usize = 8192;
const OTA_CHUNK_BYTES: usize = 4096;
const OTA_MIN_IMAGE_BYTES: usize = 65536;
const WIFI_SCAN_THREAD_STACK_BYTES: usize = 8192;
/// MQTT field length caps — everything saveable must be loadable by config.rs.
const MAX_MQTT_HOST_LEN: usize = 128;
const MAX_MQTT_USER_LEN: usize = 64;
const MAX_MQTT_CRED_LEN: usize = 448;
/// Wi-Fi field caps (SSID 32 per 802.11, passphrase 64 per WPA2; kept at 64 to
/// match the NVS load buffers).
const MAX_WIFI_SSID_LEN: usize = 64;
const MAX_WIFI_PASS_LEN: usize = 64;
/// Duration of the distinct rate-limit LED flash window after a rejection.
const RATE_LIMIT_FLASH_MS: u64 = 3000;

#[derive(Debug, Clone)]
pub struct ScannedNetwork {
    pub ssid: String,
    pub rssi: i8,
    pub auth: String,
}

pub fn scan_wifi_networks(wifi: &mut BlockingWifi<EspWifi<'static>>) -> Result<Vec<ScannedNetwork>> {
    let aps = wifi.scan()?;
    let mut best: BTreeMap<String, ScannedNetwork> = BTreeMap::new();
    for ap in aps {
        let ssid = ap.ssid.as_str().trim().to_string();
        if ssid.is_empty() {
            continue;
        }
        let auth = match ap.auth_method {
            Some(embedded_svc::wifi::AuthMethod::None) | None => "OPEN",
            Some(embedded_svc::wifi::AuthMethod::WEP) => "WEP",
            Some(embedded_svc::wifi::AuthMethod::WPA) => "WPA",
            Some(embedded_svc::wifi::AuthMethod::WPA2Personal) => "WPA2",
            Some(embedded_svc::wifi::AuthMethod::WPAWPA2Personal) => "WPA/WPA2",
            Some(embedded_svc::wifi::AuthMethod::WPA3Personal) => "WPA3",
            Some(embedded_svc::wifi::AuthMethod::WPA2WPA3Personal) => "WPA2/WPA3",
            _ => "SECURED",
        }
        .to_string();
        let entry = best.entry(ssid.clone()).or_insert(ScannedNetwork {
            ssid,
            rssi: ap.signal_strength,
            auth: auth.clone(),
        });
        if ap.signal_strength > entry.rssi {
            entry.rssi = ap.signal_strength;
            entry.auth = auth;
        }
    }
    let mut list: Vec<ScannedNetwork> = best.into_values().collect();
    list.sort_by(|a, b| b.rssi.cmp(&a.rssi));
    list.truncate(MAX_SCAN_RESULTS);
    Ok(list)
}

pub struct SharedState {
    pub cfg: Mutex<AppConfig>,
    pub motion: Mutex<MotionController>,
    pub last_event: Mutex<String>,
    pub ip_str: Mutex<String>,
    pub ap_mode: AtomicBool,
    pub wifi_up: AtomicBool,
    pub mqtt_up: AtomicBool,
    pub wifi_scanning: AtomicBool,
    pub oled_present: AtomicBool,
    pub ota_slot: Mutex<String>,
    pub firmware_sha256: String,
    pub ota_confirmed: AtomicBool,
    pub relay_fault: Mutex<Option<String>>,
    pub nvs: EspDefaultNvsPartition,
    pub cmd_tx: Sender<Command>,
    pub active_test: Mutex<Option<ActiveTest>>,
    pub wifi: Mutex<BlockingWifi<EspWifi<'static>>>,
    pub scanned_networks: Mutex<Vec<ScannedNetwork>>,
    /// Rolling-window command rate limiter (screen-core); Stop is never
    /// limited or recorded.
    pub rate: Mutex<RateLimiter>,
    /// Uptime-ms until which the rate-limit LED flash window is active.
    /// (Mutex, not AtomicU64: the ESP32 target exports no 64-bit atomics.)
    pub rate_limited_until_ms: Mutex<u64>,
    /// Command-gate rejection events originating on the MQTT path. The MQTT
    /// event thread cannot reach `publish_status` (the handle owning that
    /// connection does not exist yet), so it parks them here; the main loop
    /// drains and publishes them on `<prefix>/status` (no new task/thread).
    pub status_events: Mutex<Vec<String>>,
    pub start_instant: std::time::Instant,
}

impl SharedState {
    /// THE unified command gate: every motion command from HTTP, MQTT, and
    /// the UART CLI passes through exactly here — relay-fault latch,
    /// rolling-window rate limit (Stop is never limited or recorded; a
    /// rejection arms the distinct rate-limit LED flash window), then the
    /// queue send. Admission precedes the queue send, so a command that is
    /// admitted but fails to enqueue still consumed its rate-limit slot
    /// (conservative, matching the screen-core limiter's admitted-command
    /// semantics).
    pub fn enqueue_command(&self, cmd: Command) -> std::result::Result<(), &'static str> {
        if cmd != Command::Stop && self.relay_fault.lock_ok().is_some() {
            warn!("Rejected {}: relay fault latched", cmd.as_str());
            return Err("relay fault latched; reboot required");
        }
        if cmd != Command::Stop {
            let now = self.uptime_ms();
            if let Err(kind) = self.rate.lock_ok().admit(&cmd, now) {
                warn!("Rejected {}: rate limit ({})", cmd.as_str(), kind.as_str());
                *self.rate_limited_until_ms.lock_ok() = now + RATE_LIMIT_FLASH_MS;
                return Err(match kind {
                    RateRejection::JogPerMinute => "rate limited (jog_per_minute)",
                    RateRejection::JogPerDay => "rate limited (jog_per_day)",
                    RateRejection::TravelPerHour => "rate limited (travel_per_hour)",
                });
            }
        }
        self.cmd_tx.send(cmd).map_err(|err| {
            warn!("Rejected {}: {err}", cmd.as_str());
            "command queue unavailable"
        })
    }

    pub fn uptime_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    pub fn rescan_wifi(&self) -> Result<Vec<ScannedNetwork>> {
        let list = {
            let mut w = self.wifi.lock_ok();
            scan_wifi_networks(&mut w)?
        };
        *self.scanned_networks.lock_ok() = list.clone();
        info!("Wi-Fi scan found {} network(s)", list.len());
        Ok(list)
    }

    /// Audit S3: kick off a live Wi-Fi scan on a dedicated worker thread so the
    /// single-threaded HTTP server task never blocks on the RF scan. Returns
    /// `false` when a scan is already running or could not be spawned.
    pub fn start_wifi_scan(self: &Arc<Self>) -> bool {
        if self.wifi_scanning.swap(true, Ordering::AcqRel) {
            return false;
        }
        let st = self.clone();
        match std::thread::Builder::new()
            .name("wifi-scan".into())
            .stack_size(WIFI_SCAN_THREAD_STACK_BYTES)
            .spawn(move || {
                if let Err(e) = st.rescan_wifi() {
                    warn!("Background Wi-Fi scan failed: {e}");
                }
                st.wifi_scanning.store(false, Ordering::Release);
            })
        {
            Ok(_handle) => true,
            Err(_) => {
                self.wifi_scanning.store(false, Ordering::Release);
                false
            }
        }
    }

    pub fn start_hardware_test(
        &self,
        kind: HardwareTest,
    ) -> std::result::Result<u64, &'static str> {
        if self.relay_fault.lock_ok().is_some() {
            warn!("Rejected self-test: relay fault latched");
            return Err("relay fault latched; reboot required");
        }
        if matches!(kind, HardwareTest::RelayDir | HardwareTest::All)
            && self.motion.lock_ok().state() != MotionState::Idle
        {
            return Err("cannot run relay self-test while motor is active");
        }
        *self.active_test.lock_ok() = Some(ActiveTest::new(kind));
        *self.last_event.lock_ok() = format!("TEST_{}", kind.as_str().to_ascii_uppercase());
        info!(
            "Hardware self-test started: {} ({} ms)",
            kind.as_str(),
            kind.duration_ms()
        );
        Ok(kind.duration_ms())
    }
}

/// Minimal UDP captive-portal DNS server (redirects every A query to 192.168.4.1 in AP mode).
pub fn spawn_captive_dns(ap_ip: Ipv4Addr) {
    let _ = std::thread::Builder::new()
        .name("captive-dns".into())
        .stack_size(CAPTIVE_DNS_STACK_BYTES)
        .spawn(move || {
            let Ok(sock) = UdpSocket::bind(("0.0.0.0", CAPTIVE_DNS_PORT)) else {
                warn!("Captive DNS bind failed on :{CAPTIVE_DNS_PORT}");
                return;
            };
            info!("Captive DNS active on :{CAPTIVE_DNS_PORT} -> {ap_ip}");
            let mut buf = [0u8; CAPTIVE_DNS_BUF_BYTES];
            loop {
                let Ok((n, peer)) = sock.recv_from(&mut buf) else {
                    continue;
                };
                if n < 12 {
                    continue;
                }
                let mut pos = 12;
                while pos < n && buf[pos] != 0 {
                    pos += (buf[pos] as usize) + 1;
                }
                let q_end = pos + 5;
                if q_end > n || q_end + 16 > buf.len() {
                    continue;
                }
                let mut resp = [0u8; CAPTIVE_DNS_BUF_BYTES];
                resp[..q_end].copy_from_slice(&buf[..q_end]);
                resp[2] = 0x81; // Response, recursion desired
                resp[3] = 0x80; // No error
                resp[6] = 0x00;
                resp[7] = 0x01; // 1 Answer RR
                let ans = [
                    0xC0, 0x0C, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, CAPTIVE_DNS_TTL_SECS,
                    0x00, 0x04, ap_ip.octets()[0], ap_ip.octets()[1], ap_ip.octets()[2],
                    ap_ip.octets()[3],
                ];
                resp[q_end..q_end + 16].copy_from_slice(&ans);
                let _ = sock.send_to(&resp[..q_end + 16], peer);
            }
        });
}

// `base64_decode`, `url_decode` and `parse_form` live in the host-testable
// `crate::http_util` module (audit Q1).

/// Authenticated identity: the Basic-header username plus the account role.
/// In standalone fallback AP mode, WPA2-Personal (key printed as Niimbot QR on
/// the enclosure) already gates Wi-Fi association; allow associated AP clients
/// straight in as full operators — the accepted posture in contracts.adoc and
/// the threat model (physical access grants access, by design).
fn authenticate(
    req: &Request<&mut EspHttpConnection<'_>>,
    state: &SharedState,
) -> Option<(String, Role)> {
    if state.ap_mode.load(Ordering::Relaxed) {
        return Some(("ap-operator".to_string(), Role::Admin));
    }
    let decoded = req
        .header("Authorization")
        .and_then(|h| h.strip_prefix("Basic "))
        .and_then(base64_decode)?;
    // Per Basic-auth framing the password may itself contain ':' — split on
    // the first delimiter only.
    let (user, pass) = decoded.split_once(':')?;
    let role = {
        let c = state.cfg.lock_ok();
        users::authenticate(&c.users, user, pass)?
    };
    Some((user.to_string(), role))
}

/// Gate for any-role routes: returns the identity, or None to be answered
/// with 401 by the caller.
fn require_auth(
    req: &Request<&mut EspHttpConnection<'_>>,
    state: &SharedState,
) -> Option<(String, Role)> {
    authenticate(req, state)
}

/// Gate for admin-only routes: Ok(username) to proceed; Err(true) means
/// "authenticated but insufficient role" (403), Err(false) means
/// unauthenticated (401).
fn require_admin(
    req: &Request<&mut EspHttpConnection<'_>>,
    state: &SharedState,
) -> std::result::Result<String, bool> {
    match authenticate(req, state) {
        Some((user, Role::Admin)) => Ok(user),
        Some((_user, Role::User)) => Err(true),
        None => Err(false),
    }
}

/// 403 for admin-gated /api/* routes and /openapi.json (JSON error body).
fn send_forbidden(req: Request<&mut EspHttpConnection<'_>>) -> Result<()> {
    let mut resp =
        req.into_response(403, Some("Forbidden"), &[("Content-Type", "application/json")])?;
    resp.write_all(b"{\"ok\":false,\"error\":\"admin role required\"}")?;
    Ok(())
}

/// 403 for admin-gated HTML pages (`/docs`, `/swagger`).
fn send_forbidden_page(req: Request<&mut EspHttpConnection<'_>>) -> Result<()> {
    let mut resp =
        req.into_response(403, Some("Forbidden"), &[("Content-Type", "text/html; charset=utf-8")])?;
    resp.write_all(
        b"<!doctype html><html><body style='font-family:sans-serif;background:#111418;color:#e8eef5;padding:2rem'><h3>403 \xe2\x80\x94 Admin role required</h3><p><a href='/' style='color:#4aa3ff'>Back to control page</a></p></body></html>",
    )?;
    Ok(())
}

fn send_unauthorized(req: Request<&mut EspHttpConnection<'_>>) -> Result<()> {
    let mut resp = req.into_response(
        401,
        Some("Unauthorized"),
        &[("WWW-Authenticate", "Basic realm=\"Projector Screen Controller\"")],
    )?;
    resp.write_all(b"Authentication required")?;
    Ok(())
}

/// Threat-model T4: disabled surfaces must look like any unknown path.
fn send_not_found(req: Request<&mut EspHttpConnection<'_>>) -> Result<()> {
    let mut resp = req.into_response(404, Some("Not Found"), &[])?;
    resp.write_all(b"Not Found")?;
    Ok(())
}

fn read_body(req: &mut Request<&mut EspHttpConnection<'_>>, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let n = req.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if data.len() + n > limit {
            break;
        }
        data.extend_from_slice(&chunk[..n]);
    }
    Ok(data)
}

pub fn schedule_reboot() {
    let _ = std::thread::Builder::new()
        .name("reboot".into())
        .stack_size(REBOOT_THREAD_STACK_BYTES)
        .spawn(|| {
            std::thread::sleep(Duration::from_millis(REBOOT_DELAY_MS));
            unsafe { esp_idf_sys::esp_restart() };
        });
}

fn handle_test_request(
    req: Request<&mut EspHttpConnection<'_>>,
    st: &SharedState,
    kind: HardwareTest,
) -> Result<()> {
    match st.start_hardware_test(kind) {
        Ok(dur) => {
            let oled = st.oled_present.load(Ordering::Relaxed);
            let out = format!(
                "{{\"ok\":true,\"test\":\"{}\",\"duration_ms\":{dur},\"oled_present\":{oled}}}",
                kind.as_str()
            );
            req.into_response(200, Some("OK"), &[("Content-Type", "application/json")])?
                .write_all(out.as_bytes())?;
        }
        Err(msg) => {
            let out = format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(msg));
            req.into_response(409, Some("Conflict"), &[("Content-Type", "application/json")])?
                .write_all(out.as_bytes())?;
        }
    }
    Ok(())
}

pub fn start_http_server(state: Arc<SharedState>) -> Result<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&HttpConfig {
        max_uri_handlers: HTTP_MAX_URI_HANDLERS,
        stack_size: HTTP_STACK_SIZE_BYTES,
        ..Default::default()
    })?;

    // GET /
    {
        let st = state.clone();
        server.fn_handler("/", Method::Get, move |req| -> Result<()> {
            let Some((caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            let ap = st.ap_mode.load(Ordering::Relaxed);
            let (auth_changed, ap_pass_changed) = {
                let c = st.cfg.lock_ok();
                (c.auth_changed, c.ap_pass_changed)
            };
            let html = render_control_page(ap, auth_changed, ap_pass_changed, &caller, role);
            req.into_ok_response()?.write_all(html.as_bytes())?;
            Ok(())
        })?;
    }

    // GET /settings
    {
        let st = state.clone();
        server.fn_handler("/settings", Method::Get, move |req| -> Result<()> {
            // Any authenticated role gets a coherent page: admin config for
            // admins, own-password-only "settings-lite" for the user role.
            let Some((caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            let html = if role == Role::Admin {
                let c = st.cfg.lock_ok().clone();
                let nets = st.scanned_networks.lock_ok().clone();
                render_settings_page(&c, &nets, &caller)
            } else {
                render_user_settings_page(&caller)
            };
            req.into_ok_response()?.write_all(html.as_bytes())?;
            Ok(())
        })?;
    }

    // GET /api/status (authenticated) & GET /health (unauthenticated, read-only)
    {
        let st = state.clone();
        server.fn_handler("/api/status", Method::Get, move |req| -> Result<()> {
            let Some((_caller, _role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            let body = status_json(&st);
            req.into_response(200, Some("OK"), &[("Content-Type", "application/json")])?
                .write_all(body.as_bytes())?;
            Ok(())
        })?;
    }
    {
        let st = state.clone();
        server.fn_handler("/health", Method::Get, move |req| -> Result<()> {
            let body = health_json(&st);
            let code = if st.relay_fault.lock_ok().is_some()
                || !st.ota_confirmed.load(Ordering::Relaxed)
            {
                503
            } else {
                200
            };
            req.into_response(code, None, &[("Content-Type", "application/json")])?
                .write_all(body.as_bytes())?;
            Ok(())
        })?;
    }

    // POST /api/command (accepts form `cmd=...` or plain text body)
    {
        let st = state.clone();
        server.fn_handler("/api/command", Method::Post, move |mut req| -> Result<()> {
            let Some((_caller, _role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            let body = read_body(&mut req, MAX_CMD_BODY_BYTES)?;
            let form = parse_form(&body);
            let raw_text = String::from_utf8_lossy(&body);
            let cmd_raw = form
                .get("cmd")
                .map(String::as_str)
                .unwrap_or(raw_text.trim());
            if let Some(cmd) = Command::parse(cmd_raw) {
                let result = st.enqueue_command(cmd);
                let (code, out) = command_response(&status_json(&st), cmd.as_str(), result);
                req.into_response(code, None, &[("Content-Type", "application/json")])?
                    .write_all(out.as_bytes())?;
            } else {
                req.into_response(
                    400,
                    Some("Bad Request"),
                    &[("Content-Type", "application/json")],
                )?
                .write_all(b"{\"error\":\"unknown command\"}")?;
            }
            Ok(())
        })?;
    }

    // Direct motion command endpoints (authenticated)
    for (path, cmd) in [
        ("/api/up", Command::Up),
        ("/api/down", Command::Down),
        ("/api/stop", Command::Stop),
        ("/api/jog/up", Command::JogUp),
        ("/api/jog_up", Command::JogUp),
        ("/api/jog/down", Command::JogDown),
        ("/api/jog_down", Command::JogDown),
    ] {
        let st = state.clone();
        server.fn_handler(path, Method::Post, move |req| -> Result<()> {
            let Some((_caller, _role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            let result = st.enqueue_command(cmd);
            let (code, out) = command_response(&status_json(&st), cmd.as_str(), result);
            req.into_response(code, None, &[("Content-Type", "application/json")])?
                .write_all(out.as_bytes())?;
            Ok(())
        })?;
    }

    // Hardware self-test endpoints (authenticated; Relay 1 Power stays strictly OFF)
    {
        let st = state.clone();
        server.fn_handler("/api/test", Method::Get, move |req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let active = st
                .active_test
                .lock_ok()
                .map(|t| t.kind.as_str())
                .unwrap_or("none");
            let oled = st.oled_present.load(Ordering::Relaxed);
            let body = format!(
                "{{\"active\":\"{active}\",\"targets\":[\"led\",\"neopixel\",\"oled\",\"relay_dir\",\"all\"],\"oled_present\":{oled}}}"
            );
            req.into_response(200, Some("OK"), &[("Content-Type", "application/json")])?
                .write_all(body.as_bytes())?;
            Ok(())
        })?;
    }
    {
        let st = state.clone();
        server.fn_handler("/api/test", Method::Post, move |mut req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let body = read_body(&mut req, MAX_CMD_BODY_BYTES)?;
            let form = parse_form(&body);
            let raw_text = String::from_utf8_lossy(&body);
            let target = form
                .get("target")
                .map(String::as_str)
                .unwrap_or(raw_text.trim());
            let Some(kind) = HardwareTest::parse(target) else {
                req.into_response(400, Some("Bad Request"), &[("Content-Type", "application/json")])?
                    .write_all(b"{\"error\":\"unknown test target (use led, neopixel, oled, relay_dir, or all)\"}")?;
                return Ok(());
            };
            handle_test_request(req, &st, kind)
        })?;
    }
    for (path, kind) in [
        ("/api/test/led", HardwareTest::Led),
        ("/api/test/neopixel", HardwareTest::NeoPixel),
        ("/api/test/oled", HardwareTest::Oled),
        ("/api/test/relay_dir", HardwareTest::RelayDir),
        ("/api/test/all", HardwareTest::All),
    ] {
        let st = state.clone();
        server.fn_handler(path, Method::Post, move |req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            handle_test_request(req, &st, kind)
        })?;
    }

    // GET /api/wifi/list (cached list, fast) + GET /api/wifi/scan (v1.0 alias)
    // & POST /api/wifi/scan (trigger live 2.4 GHz RF rescan without blocking)
    for path in ["/api/wifi/list", "/api/wifi/scan"] {
        let st = state.clone();
        server.fn_handler(path, Method::Get, move |req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let list = st.scanned_networks.lock_ok().clone();
            let body = networks_json(&list, false);
            req.into_response(200, Some("OK"), &[("Content-Type", "application/json")])?
                .write_all(body.as_bytes())?;
            Ok(())
        })?;
    }
    {
        let st = state.clone();
        server.fn_handler("/api/wifi/scan", Method::Post, move |req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            // Audit S3: never run the blocking RF scan on the HTTP server task.
            // Trigger the background worker and return the cached list at once;
            // the client re-fetches (GET) once the worker refreshes the cache.
            let started = st.start_wifi_scan();
            let list = st.scanned_networks.lock_ok().clone();
            let body = networks_json(&list, started);
            let (code, reason) = if started {
                (202, "Accepted")
            } else {
                (200, "OK")
            };
            req.into_response(code, Some(reason), &[("Content-Type", "application/json")])?
                .write_all(body.as_bytes())?;
            Ok(())
        })?;
    }

    // POST /api/wifi
    {
        let st = state.clone();
        server.fn_handler("/api/wifi", Method::Post, move |mut req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let body = read_body(&mut req, 1024)?;
            let form = parse_form(&body);
            if form.contains_key("clear_wifi") {
                clear_wifi(&st.nvs)?;
                req.into_ok_response()?
                    .write_all(b"Cleared Wi-Fi. Rebooting into standalone motor-setup AP...")?;
                schedule_reboot();
                return Ok(());
            }
            let ssid = form.get("ssid").map(|s| s.trim().to_string()).unwrap_or_default();
            // Audit X5: keep saved values within the config.rs NVS load buffers
            // so nothing saveable can ever be silently dropped at load time.
            if ssid.len() > MAX_WIFI_SSID_LEN
                || form
                    .get("pass")
                    .is_some_and(|p| p.len() > MAX_WIFI_PASS_LEN)
            {
                req.into_response(400, Some("Bad Request"), &[])?
                    .write_all(b"SSID max 64 characters; WPA2 password max 64 characters")?;
                return Ok(());
            }
            {
                let mut c = st.cfg.lock_ok();
                c.wifi_ssid = ssid.clone();
                if let Some(p) = form.get("pass") {
                    if !p.is_empty() {
                        c.wifi_pass = p.clone();
                    }
                }
                save_config(&st.nvs, &c)?;
            }
            let msg = format!(
                "<html><body><h3>Wi-Fi saved</h3><p>Rebooting to connect to <b>{}</b>. If unreachable, <code>{AP_SSID}</code> AP returns automatically.</p></body></html>",
                html_escape(&ssid)
            );
            req.into_ok_response()?.write_all(msg.as_bytes())?;
            schedule_reboot();
            Ok(())
        })?;
    }

    // POST /api/settings
    {
        let st = state.clone();
        server.fn_handler("/api/settings", Method::Post, move |mut req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let body = read_body(&mut req, MAX_SETTINGS_BODY_BYTES)?;
            let form = parse_form(&body);
            // Audit X6: reject wildcard/whitespace MQTT prefixes at save time
            // (they would corrupt topic subscriptions). An empty prefix resets
            // to the default.
            if let Some(t) = form.get("mqtt_prefix").map(|s| s.trim()) {
                if !t.is_empty() && !is_valid_mqtt_prefix(t) {
                    req.into_response(400, Some("Bad Request"), &[])?
                        .write_all(b"Invalid MQTT topic prefix: use only A-Z a-z 0-9 _ - / (no wildcards, spaces, or '#'/'+')")?;
                    return Ok(());
                }
            }
            // Audit X5: enforce save caps matching the config.rs NVS buffers.
            if form.get("mqtt_host").is_some_and(|h| h.trim().len() > MAX_MQTT_HOST_LEN)
                || form
                    .get("mqtt_user")
                    .is_some_and(|u| u.trim().len() > MAX_MQTT_USER_LEN)
                || form.get("mqtt_pass").is_some_and(|p| p.len() > MAX_MQTT_CRED_LEN)
            {
                req.into_response(400, Some("Bad Request"), &[])?
                    .write_all(b"MQTT host max 128, user max 64, password max 448 characters")?;
                return Ok(());
            }
            let mqtt_changed;
            {
                let mut c = st.cfg.lock_ok();
                let old_mqtt = (
                    c.mqtt_enabled,
                    c.mqtt_tls,
                    c.mqtt_host.clone(),
                    c.mqtt_port,
                    c.mqtt_user.clone(),
                    c.mqtt_pass.clone(),
                    c.mqtt_prefix.clone(),
                    c.mqtt_ca_pem.clone(),
                );
                let up = form.get("up_max_s").and_then(|s| s.parse().ok()).unwrap_or(c.timing.up_max_s);
                let dn = form.get("down_max_s").and_then(|s| s.parse().ok()).unwrap_or(c.timing.down_max_s);
                let jog = form.get("jog_ms").and_then(|s| s.parse().ok()).unwrap_or(c.timing.jog_ms);
                let inv = form.contains_key("invert_dir");
                c.timing = TimingConfig {
                    up_max_s: up,
                    down_max_s: dn,
                    jog_ms: jog,
                    invert_dir: inv,
                }
                .clamped();
                st.motion.lock_ok().update_config(c.timing);

                c.mqtt_enabled = form.contains_key("mqtt_en");
                c.mqtt_tls = form.contains_key("mqtt_tls");
                // Threat-model T4 + mDNS toggles: checkboxes are absent when
                // unchecked, so `contains_key` (not `unwrap_or(current)`) is
                // what makes unchecking persist. Docs apply live; mDNS needs
                // a reboot (hint on the settings page).
                c.docs_enabled = form.contains_key("docs_en");
                c.mdns_enabled = form.contains_key("mdns_en");
                if let Some(h) = form.get("mqtt_host") {
                    c.mqtt_host = h.trim().to_string();
                }
                if let Some(p) = form.get("mqtt_port").and_then(|s| s.parse::<u16>().ok()) {
                    if p > 0 {
                        c.mqtt_port = p;
                    }
                }
                if let Some(u) = form.get("mqtt_user") {
                    c.mqtt_user = u.trim().to_string();
                }
                if let Some(p) = form.get("mqtt_pass") {
                    if !p.is_empty() {
                        c.mqtt_pass = p.clone();
                    }
                }
                if let Some(pfx) = form.get("mqtt_prefix") {
                    let t = pfx.trim();
                    c.mqtt_prefix = if t.is_empty() {
                        DEFAULT_MQTT_PREFIX.to_string()
                    } else {
                        t.to_string()
                    };
                }
                if let Some(ca) = form.get("mqtt_ca") {
                    c.mqtt_ca_pem = ca.trim().to_string();
                }

                let new_mqtt = (
                    c.mqtt_enabled,
                    c.mqtt_tls,
                    c.mqtt_host.clone(),
                    c.mqtt_port,
                    c.mqtt_user.clone(),
                    c.mqtt_pass.clone(),
                    c.mqtt_prefix.clone(),
                    c.mqtt_ca_pem.clone(),
                );
                mqtt_changed = old_mqtt != new_mqtt;
                save_config(&st.nvs, &c)?;
            }
            if mqtt_changed {
                req.into_response(200, Some("OK"), &[("Content-Type", "text/html; charset=utf-8")])?
                    .write_all(
                        b"<html><head><meta http-equiv=\"refresh\" content=\"6;url=/settings\"></head>\
<body style=\"font-family:sans-serif;background:#111418;color:#e8eef5;padding:1.5rem\">\
<h3>Settings saved</h3><p>Rebooting to apply MQTT configuration... redirecting to <a href=\"/settings\" style=\"color:#4aa3ff\">/settings</a> in 6 s.</p></body></html>",
                    )?;
                schedule_reboot();
            } else {
                req.into_response(303, Some("See Other"), &[("Location", "/settings")])?;
            }
            Ok(())
        })?;
    }

    // ---- User management (UX audit role model) ----
    // POST /api/users (admin): add an account. Fields: username, password, role=admin|user.
    {
        let st = state.clone();
        server.fn_handler("/api/users", Method::Post, move |mut req| -> Result<()> {
            if require_admin(&req, &st).is_err() {
                // 401 vs 403 decided by whether credentials were valid at all.
                return match authenticate(&req, &st) {
                    Some(_) => send_forbidden(req),
                    None => send_unauthorized(req),
                };
            }
            let body = read_body(&mut req, MAX_AUTH_BODY_BYTES)?;
            let form = parse_form(&body);
            let username = form.get("username").map(|s| s.trim().to_string()).unwrap_or_default();
            let password = form.get("password").cloned().unwrap_or_default();
            let role = form
                .get("role")
                .and_then(|r| users::Role::parse(r))
                .unwrap_or(Role::User);
            let (code, payload) = {
                let mut c = st.cfg.lock_ok();
                match users::add_user(&mut c.users, &username, &password, role) {
                    Ok(()) => {
                        save_config(&st.nvs, &c)?;
                        (
                            200u16,
                            format!(
                                "{{\"ok\":true,\"username\":\"{}\",\"role\":\"{}\"}}",
                                json_escape(&username),
                                role.as_str()
                            ),
                        )
                    }
                    Err(e) => (400u16, format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e))),
                }
            };
            req.into_response(
                code,
                if code == 200 { Some("OK") } else { Some("Bad Request") },
                &[("Content-Type", "application/json")],
            )?
            .write_all(payload.as_bytes())?;
            Ok(())
        })?;
    }

    // POST /api/users/delete (admin): field username. The caller identity from
    // the Basic header enforces "no deleting your own account" server-side.
    {
        let st = state.clone();
        server.fn_handler("/api/users/delete", Method::Post, move |mut req| -> Result<()> {
            let caller = match require_admin(&req, &st) {
                Ok(u) => u,
                Err(true) => return send_forbidden(req),
                Err(false) => return send_unauthorized(req),
            };
            let body = read_body(&mut req, MAX_AUTH_BODY_BYTES)?;
            let form = parse_form(&body);
            let username = form.get("username").map(|s| s.trim().to_string()).unwrap_or_default();
            let (code, payload) = {
                let mut c = st.cfg.lock_ok();
                match users::delete_user(&mut c.users, &caller, &username) {
                    Ok(()) => {
                        save_config(&st.nvs, &c)?;
                        (200u16, format!("{{\"ok\":true,\"deleted\":\"{}\"}}", json_escape(&username)))
                    }
                    Err(e) => (400u16, format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e))),
                }
            };
            req.into_response(
                code,
                if code == 200 { Some("OK") } else { Some("Bad Request") },
                &[("Content-Type", "application/json")],
            )?
            .write_all(payload.as_bytes())?;
            Ok(())
        })?;
    }

    // POST /api/users/reset (admin): fields username, password.
    {
        let st = state.clone();
        server.fn_handler("/api/users/reset", Method::Post, move |mut req| -> Result<()> {
            if require_admin(&req, &st).is_err() {
                return match authenticate(&req, &st) {
                    Some(_) => send_forbidden(req),
                    None => send_unauthorized(req),
                };
            }
            let body = read_body(&mut req, MAX_AUTH_BODY_BYTES)?;
            let form = parse_form(&body);
            let username = form.get("username").map(|s| s.trim().to_string()).unwrap_or_default();
            let password = form.get("password").cloned().unwrap_or_default();
            let (code, payload) = {
                let mut c = st.cfg.lock_ok();
                let target_role = c.users.iter().find(|u| u.username == username).map(|u| u.role);
                match users::reset_password(&mut c.users, &username, &password) {
                    Ok(()) => {
                        // auth_chg semantics: flag once an ADMIN password moved
                        // off its serial-derived default (banner clears).
                        if target_role == Some(Role::Admin)
                            && password != format!("admin-{}", c.device_serial)
                        {
                            c.auth_changed = true;
                        }
                        save_config(&st.nvs, &c)?;
                        (200u16, format!("{{\"ok\":true,\"reset\":\"{}\"}}", json_escape(&username)))
                    }
                    Err(e) => (400u16, format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e))),
                }
            };
            req.into_response(
                code,
                if code == 200 { Some("OK") } else { Some("Bad Request") },
                &[("Content-Type", "application/json")],
            )?
            .write_all(payload.as_bytes())?;
            Ok(())
        })?;
    }

    // POST /api/password (any authenticated user): change the CALLER's own
    // password; identity comes from the Basic header, never the form.
    {
        let st = state.clone();
        server.fn_handler("/api/password", Method::Post, move |mut req| -> Result<()> {
            let Some((caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            let body = read_body(&mut req, MAX_AUTH_BODY_BYTES)?;
            let form = parse_form(&body);
            let new_password = form.get("new_password").cloned().unwrap_or_default();
            let (code, payload) = {
                let mut c = st.cfg.lock_ok();
                match users::set_password(&mut c.users, &caller, &new_password) {
                    Ok(()) => {
                        if role == Role::Admin && new_password != format!("admin-{}", c.device_serial) {
                            c.auth_changed = true;
                        }
                        save_config(&st.nvs, &c)?;
                        (
                            200u16,
                            "{\"ok\":true,\"message\":\"password updated; log in again with the new password\"}"
                                .to_string(),
                        )
                    }
                    Err(e) => (400u16, format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e))),
                }
            };
            req.into_response(
                code,
                if code == 200 { Some("OK") } else { Some("Bad Request") },
                &[("Content-Type", "application/json")],
            )?
            .write_all(payload.as_bytes())?;
            Ok(())
        })?;
    }

    // POST /api/ap-auth — Update WPA2 passphrase for locked fallback AP (`motor-setup`)
    {
        let st = state.clone();
        server.fn_handler("/api/ap-auth", Method::Post, move |mut req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let body = read_body(&mut req, MAX_AUTH_BODY_BYTES)?;
            let form = parse_form(&body);
            let p = form.get("ap_pass").cloned().unwrap_or_default();
            if !screen_core::is_valid_ap_pass(&p) {
                req.into_response(400, Some("Bad Request"), &[])?
                    .write_all(b"AP passphrase must be 8..63 printable ASCII characters (WPA2)")?;
                return Ok(());
            }
            {
                let mut c = st.cfg.lock_ok();
                c.ap_pass = p.clone();
                c.ap_pass_changed = true;
                save_config(&st.nvs, &c)?;
            }
            // Audit X9: escape WIFI-format special characters in the QR payload.
            let qr_text = wifi_qr_payload(AP_SSID, &p);
            let in_ap = st.ap_mode.load(Ordering::Relaxed);
            let note = if in_ap {
                "Rebooting now so the new WPA2 passphrase takes effect. Reconnect using the new passphrase."
            } else {
                "Saved to NVS for future fallback AP activation."
            };
            let msg = format!(
                "<html><body style=\"font-family:sans-serif;padding:1.5rem\"><h3>Fallback AP passphrase updated (WPA2)</h3>\
<p>{note}</p><p>Write this down or print a Wi-Fi QR label for the enclosure side:</p><pre>{}</pre><p><a href=\"/settings\">Back to Settings</a></p></body></html>",
                html_escape(&qr_text)
            );
            req.into_response(200, Some("OK"), &[("Content-Type", "text/html; charset=utf-8")])?
                .write_all(msg.as_bytes())?;
            if in_ap {
                schedule_reboot();
            }
            Ok(())
        })?;
    }

    // POST /update — Raw binary streaming A/B OTA with bootloader auto-rollback
    {
        let st = state.clone();
        server.fn_handler("/update", Method::Post, move |mut req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let _ = st.cmd_tx.send(Command::Stop);
            info!("OTA upload started");

            let mut ota = EspOta::new()?;
            let mut work = ota.initiate_update()?;
            let mut buf = [0u8; OTA_CHUNK_BYTES];
            let mut total: usize = 0;

            loop {
                let n = req.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if let Err(e) = work.write(&buf[..n]) {
                    let _ = work.abort();
                    req.into_response(500, Some("Internal Server Error"), &[])?
                        .write_all(format!("OTA write failed: {e}").as_bytes())?;
                    return Ok(());
                }
                total += n;
            }

            if total < OTA_MIN_IMAGE_BYTES {
                let _ = work.abort();
                req.into_response(400, Some("Bad Request"), &[])?
                    .write_all(b"OTA image too small; aborted")?;
                return Ok(());
            }

            if let Err(e) = work.complete() {
                req.into_response(500, Some("Internal Server Error"), &[])?
                    .write_all(format!("OTA verify/complete failed: {e}").as_bytes())?;
                return Ok(());
            }

            info!("OTA complete ({total} bytes); rebooting into new A/B slot");
            req.into_ok_response()?
                .write_all(format!("OTA OK ({total} bytes). Rebooting into new A/B slot...").as_bytes())?;
            schedule_reboot();
            Ok(())
        })?;
    }

    // POST /api/reboot & /api/factory-reset
    {
        let st = state.clone();
        server.fn_handler("/api/reboot", Method::Post, move |req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let _ = st.cmd_tx.send(Command::Stop);
            req.into_ok_response()?.write_all(b"Rebooting...")?;
            schedule_reboot();
            Ok(())
        })?;
    }
    {
        let st = state.clone();
        server.fn_handler("/api/factory-reset", Method::Post, move |req| -> Result<()> {
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            let _ = st.cmd_tx.send(Command::Stop);
            factory_reset(&st.nvs)?;
            req.into_ok_response()?
                .write_all(b"Factory reset complete. Rebooting into motor-setup AP...")?;
            schedule_reboot();
            Ok(())
        })?;
    }

    // GET /openapi.json, GET /docs, GET /swagger (authenticated OpenAPI 3.0.3 + offline Swagger UI)
    // Threat-model T4: when `docs_enabled` is off the surface does not exist —
    // every request gets 404 (checked before auth, so the flag also hides the
    // 401 that would confirm a handler lives here). Live effect, no reboot.
    {
        let st = state.clone();
        server.fn_handler("/openapi.json", Method::Get, move |req| -> Result<()> {
            if !st.cfg.lock_ok().docs_enabled {
                return send_not_found(req);
            }
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden(req);
            }
            req.into_response(200, Some("OK"), &[("Content-Type", "application/json")])?
                .write_all(OPENAPI_JSON.as_bytes())?;
            Ok(())
        })?;
    }
    for path in ["/docs", "/swagger"] {
        let st = state.clone();
        server.fn_handler(path, Method::Get, move |req| -> Result<()> {
            if !st.cfg.lock_ok().docs_enabled {
                return send_not_found(req);
            }
            let Some((_caller, role)) = require_auth(&req, &st) else {
                return send_unauthorized(req);
            };
            if role != Role::Admin {
                return send_forbidden_page(req);
            }
            req.into_response(200, Some("OK"), &[("Content-Type", "text/html; charset=utf-8")])?
                .write_all(SWAGGER_HTML.as_bytes())?;
            Ok(())
        })?;
    }

    info!("HTTP server active on port 80");
    Ok(server)
}
