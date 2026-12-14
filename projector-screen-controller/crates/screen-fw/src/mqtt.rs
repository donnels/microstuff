use crate::config::{AppConfig, DEFAULT_HOSTNAME};
use crate::lock::MutexExt;
use crate::web::SharedState;
use anyhow::Result;
use esp_idf_svc::mqtt::client::{
    EspMqttClient, EventPayload, LwtConfiguration, MqttClientConfiguration, QoS,
};
use esp_idf_svc::tls::X509;
use log::{info, warn};
use screen_core::Command;
use std::ffi::{CStr, CString};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

const MQTT_KEEPALIVE_SECS: u64 = 15;
const MQTT_RECONNECT_SECS: u64 = 5;
const MQTT_EVENT_STACK_BYTES: usize = 6144;

/// Active MQTT/MQTTS client handle.
pub struct MqttHandle {
    client: Mutex<EspMqttClient<'static>>,
    connected: Arc<AtomicBool>,
    just_connected: Arc<AtomicBool>,
    prefix: String,
}

impl MqttHandle {
    /// `state` owns the unified command gate: MQTT commands go through the
    /// same `enqueue_command` path as HTTP and the UART CLI (relay-fault
    /// latch, rolling-window rate limit, LED flash, queue send).
    pub fn start(cfg: &AppConfig, state: Arc<SharedState>) -> Result<Option<Self>> {
        if !cfg.mqtt_enabled || cfg.mqtt_host.trim().is_empty() {
            info!("MQTT disabled or host blank; running standalone");
            return Ok(None);
        }

        let scheme = if cfg.mqtt_tls { "mqtts" } else { "mqtt" };
        let url = format!("{scheme}://{}:{}", cfg.mqtt_host.trim(), cfg.mqtt_port);
        let client_id = format!("{DEFAULT_HOSTNAME}-esp32");
        let avail_topic = format!("{}/availability", cfg.mqtt_prefix);
        let cmd_topic = format!("{}/command", cfg.mqtt_prefix);

        // Audit X7: sound lifetime without `unsafe`. `EspMqttClient<'static>`
        // is parametrized by the config borrow's lifetime, and esp-mqtt keeps
        // the CA PEM pointer and parses it lazily during the asynchronous TLS
        // handshake after `new` has returned — so the bytes must live as long
        // as the client. The PEM therefore leaks into a `&'static CStr` via
        // `Box::leak`: bounded (MqttHandle::start runs once per boot), no
        // transmute, and no drop-order coupling on the handle struct.
        let ca_cert: Option<&'static CStr> = if cfg.mqtt_tls {
            match cfg.mqtt_ca_pem.trim() {
                "" => None,
                pem => Some(Box::leak(CString::new(pem)?.into_boxed_c_str())),
            }
        } else {
            None
        };

        let mut mqtt_cfg = MqttClientConfiguration {
            client_id: Some(&client_id),
            username: if cfg.mqtt_user.is_empty() {
                None
            } else {
                Some(&cfg.mqtt_user)
            },
            password: if cfg.mqtt_pass.is_empty() {
                None
            } else {
                Some(&cfg.mqtt_pass)
            },
            keep_alive_interval: Some(Duration::from_secs(MQTT_KEEPALIVE_SECS)),
            reconnect_timeout: Some(Duration::from_secs(MQTT_RECONNECT_SECS)),
            lwt: Some(LwtConfiguration {
                topic: &avail_topic,
                payload: b"offline",
                qos: QoS::AtLeastOnce,
                retain: true,
            }),
            ..Default::default()
        };

        match ca_cert {
            Some(cert_cstr) => {
                mqtt_cfg.server_certificate = Some(X509::pem(cert_cstr));
                info!("MQTT TLS enabled with custom CA certificate from NVS");
            }
            None if cfg.mqtt_tls => {
                mqtt_cfg.crt_bundle_attach = Some(esp_idf_sys::esp_crt_bundle_attach);
                info!("MQTT TLS enabled with ESP-IDF public CA bundle");
            }
            None => {}
        }

        let connected = Arc::new(AtomicBool::new(false));
        let just_connected = Arc::new(AtomicBool::new(false));
        let connected_cb = connected.clone();
        let just_connected_cb = just_connected.clone();
        let cmd_topic_cb = cmd_topic.clone();
        let state_cb = state;

        info!("Starting MQTT client -> {url}");
        let (client, mut conn) = EspMqttClient::new(&url, &mqtt_cfg)?;

        std::thread::Builder::new()
            .name("mqtt-ev".into())
            .stack_size(MQTT_EVENT_STACK_BYTES)
            .spawn(move || {
                while let Ok(event) = conn.next() {
                    match event.payload() {
                        EventPayload::Connected(_) => {
                            info!("MQTT connected (scheduling subscribe + online sync)");
                            connected_cb.store(true, Ordering::Release);
                            just_connected_cb.store(true, Ordering::Release);
                        }
                        EventPayload::Disconnected => {
                            warn!("MQTT disconnected");
                            connected_cb.store(false, Ordering::Release);
                        }
                        EventPayload::Received { data, .. } => {
                            if let Ok(text) = std::str::from_utf8(data) {
                                info!("MQTT rx [{cmd_topic_cb}]: {text}");
                                if let Some(cmd) = Command::parse(text) {
                                    // Unified command gate (fault latch + rate
                                    // limit + queue send; Stop never limited).
                                    // Rejections are logged here and parked on
                                    // `status_events`, which the main loop
                                    // drains onto <prefix>/status — this
                                    // thread has no MqttHandle yet (the handle
                                    // owns this very connection). No retry,
                                    // no command ack.
                                    if let Err(err) = state_cb.enqueue_command(cmd) {
                                        warn!("MQTT rejected {}: {err}", cmd.as_str());
                                        state_cb
                                            .status_events
                                            .lock_ok()
                                            .push(format!("CMD_REJECTED {}", err));
                                    }
                                }
                            }
                        }
                        EventPayload::Error(e) => {
                            warn!("MQTT error: {e:?}");
                        }
                        _ => {}
                    }
                }
            })?;

        Ok(Some(Self {
            client: Mutex::new(client),
            connected,
            just_connected,
            prefix: cfg.mqtt_prefix.clone(),
        }))
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Runs on every initial connect and every broker/Wi-Fi reconnect:
    /// re-subscribes `<prefix>/command`, re-publishes retained `availability = online`,
    /// and republishes the true live retained `<prefix>/state`.
    pub fn sync_if_reconnected(&self, current_state: &str) {
        if !self.just_connected.swap(false, Ordering::AcqRel) {
            return;
        }
        let cmd_topic = format!("{}/command", self.prefix);
        let avail_topic = format!("{}/availability", self.prefix);
        let state_topic = format!("{}/state", self.prefix);
        if let Ok(mut c) = self.client.lock() {
            let sub_res = c.subscribe(&cmd_topic, QoS::AtLeastOnce);
            let avail_res = c.enqueue(&avail_topic, QoS::AtLeastOnce, true, b"online");
            let state_res =
                c.enqueue(&state_topic, QoS::AtLeastOnce, true, current_state.as_bytes());
            info!(
                "MQTT synced: sub={:?} avail={:?} state={:?} ({})",
                sub_res.is_ok(),
                avail_res.is_ok(),
                state_res.is_ok(),
                current_state
            );
        }
    }

    pub fn publish_state(&self, state: &str) {
        if !self.is_connected() {
            return;
        }
        let topic = format!("{}/state", self.prefix);
        if let Ok(mut c) = self.client.lock() {
            let _ = c.enqueue(&topic, QoS::AtLeastOnce, true, state.as_bytes());
        }
    }

    pub fn publish_status(&self, status: &str) {
        if !self.is_connected() {
            return;
        }
        let topic = format!("{}/status", self.prefix);
        if let Ok(mut c) = self.client.lock() {
            let _ = c.enqueue(&topic, QoS::AtMostOnce, false, status.as_bytes());
        }
    }
}
