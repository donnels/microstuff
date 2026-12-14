mod cli;
mod config;
mod hardware;
mod http_util;
mod lock;
mod mdns;
mod mqtt;
mod openapi;
mod responses;
mod ui;
mod users;
mod web;

use anyhow::Result;
use config::{clear_wifi, load_config, AP_SSID};
use embedded_svc::wifi::{
    AccessPointConfiguration, AuthMethod, ClientConfiguration, Configuration as WifiConfig,
};
use esp_idf_hal::gpio::{PinDriver, Pull};
use esp_idf_hal::peripherals::Peripherals;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::ota::EspOta;
use esp_idf_svc::wifi::{BlockingWifi, EspWifi};
use hardware::{
    board_led_state, indicator_rgb, rate_limit_board_led, rate_limit_rgb, test_board_led,
    test_dir_relay_pulse, test_indicator_rgb,
    HardwareTest, OptionalOled, Ws2812Led,
};
use lock::MutexExt;
use log::{info, warn};
use mqtt::MqttHandle;
use screen_core::relays::{RelayGuard, RelayWrite};
use screen_core::{Command, MotionController, MotionState, RelayOutputs};
use std::net::Ipv4Addr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};
use web::{scan_wifi_networks, spawn_captive_dns, start_http_server, ScannedNetwork, SharedState};

const BUTTON_DEBOUNCE_MS: u64 = 50;
const BUTTON_RESET_MS: u64 = 5000;
const LOOP_TICK_MS: u64 = 20;
const MAX_COMMANDS_PER_TICK: usize = 16;
const WIFI_CHECK_INTERVAL_SECS: u64 = 2;
const WIFI_RECONNECT_INTERVAL_SECS: u64 = 10;
const OLED_REFRESH_MS: u64 = 500;
const OLED_TEST_REFRESH_MS: u64 = 250;
const AP_MAX_CONNECTIONS: u16 = 4;
const FALLBACK_AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);
const BOOT_RGB_ORANGE: (u8, u8, u8) = (255, 90, 0);

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    // SAFETY FIRST (audit S1): install the panic hook BEFORE any hardware init.
    // On every panic, force both relay GPIOs LOW (active-HIGH relays) with a
    // direct register write — no locks, no unwraps, nothing inside the hook that
    // can panic — then chain to the previous hook so the default crash behavior
    // (message + abort/reboot) is preserved.
    const RELAY_POWER_GPIO: esp_idf_svc::sys::gpio_num_t = esp_idf_svc::sys::gpio_num_t_GPIO_NUM_16;
    const RELAY_DIR_GPIO: esp_idf_svc::sys::gpio_num_t = esp_idf_svc::sys::gpio_num_t_GPIO_NUM_17;
    let prev_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        unsafe {
            let _ = esp_idf_svc::sys::gpio_set_level(RELAY_POWER_GPIO, 0);
            let _ = esp_idf_svc::sys::gpio_set_level(RELAY_DIR_GPIO, 0);
        }
        prev_panic_hook(info);
    }));

    let peripherals = Peripherals::take()?;

    // SAFETY FIRST: Initialize both relay GPIOs LOW before any networking or NVS work.
    // GPIO 16 = Relay 1 (Power), GPIO 17 = Relay 2 (Direction).
    let mut relay_power = PinDriver::output(peripherals.pins.gpio16)?;
    let mut relay_dir = PinDriver::output(peripherals.pins.gpio17)?;
    relay_power.set_low()?;
    relay_dir.set_low()?;

    #[cfg(feature = "ota-rollback-fault-test")]
    {
        panic!("VER-OTA-04 deliberate fault injection before OTA slot confirmation");
    }

    #[allow(unreachable_code)]
    let mut board_led = PinDriver::output(peripherals.pins.gpio23)?;
    board_led.set_high()?;

    let mut button_io0 = PinDriver::input(peripherals.pins.gpio0)?;
    button_io0.set_pull(Pull::Up)?;

    info!("=== Projector Screen Controller (Rust / ESP-IDF / ESP32_Relay_AC_X2) ===");

    let mut neo = Ws2812Led::new(peripherals.rmt.channel0, peripherals.pins.gpio18).ok();
    if let Some(led) = neo.as_mut() {
        led.set_rgb(BOOT_RGB_ORANGE.0, BOOT_RGB_ORANGE.1, BOOT_RGB_ORANGE.2);
    }

    let mut oled = OptionalOled::probe(
        peripherals.i2c0,
        peripherals.pins.gpio21,
        peripherals.pins.gpio22,
    );

    let nvs = EspDefaultNvsPartition::take()?;
    let cfg = load_config(&nvs)?;
    let sys_loop = EspSystemEventLoop::take()?;

    // Determine active OTA slot label
    let running_slot = EspOta::new()?.get_running_slot()?;
    let ota_slot_name = running_slot.label.as_str().to_string();
    let signature = running_slot
        .firmware
        .as_ref()
        .and_then(|f| f.signature.as_ref())
        .filter(|s| s.len() == 32)
        .ok_or_else(|| anyhow::anyhow!("running firmware has no ELF SHA-256 identity"))?;
    let firmware_sha256: String = signature.iter().map(|b| format!("{b:02x}")).collect();
    info!("Running from OTA slot: {ota_slot_name}");

    // Bring up Wi-Fi STA if SSID configured; otherwise (or on connect failure) scan nearby
    // networks first and fall back to standalone AP + STA (Mixed) mode so rescans stay available.
    let mut wifi = BlockingWifi::wrap(
        EspWifi::new(peripherals.modem, sys_loop.clone(), Some(nvs.clone()))?,
        sys_loop,
    )?;

    let mut sta_ok = false;
    let mut ip_str = "0.0.0.0".to_string();
    let mut scanned: Vec<ScannedNetwork> = Vec::new();

    if !cfg.wifi_ssid.is_empty() {
        info!("Attempting Wi-Fi STA connect to '{}'", cfg.wifi_ssid);
        let sta_cfg = ClientConfiguration {
            ssid: cfg.wifi_ssid.as_str().try_into().unwrap_or_default(),
            password: cfg.wifi_pass.as_str().try_into().unwrap_or_default(),
            auth_method: if cfg.wifi_pass.is_empty() {
                AuthMethod::None
            } else {
                AuthMethod::WPA2Personal
            },
            ..Default::default()
        };
        if wifi.set_configuration(&WifiConfig::Client(sta_cfg)).is_ok()
            && wifi.start().is_ok()
            && wifi.connect().is_ok()
            && wifi.wait_netif_up().is_ok()
        {
            if let Ok(ip_info) = wifi.wifi().sta_netif().get_ip_info() {
                ip_str = ip_info.ip.to_string();
                sta_ok = true;
                info!("Wi-Fi STA connected: {}", ip_info.ip);
            }
        }
        if !sta_ok {
            warn!("Wi-Fi STA failed; scanning available networks before fallback AP '{AP_SSID}'");
            if let Ok(list) = scan_wifi_networks(&mut wifi) {
                info!("Boot Wi-Fi scan found {} network(s)", list.len());
                scanned = list;
            }
            let _ = wifi.stop();
        }
    }

    if !sta_ok {
        if scanned.is_empty() {
            if wifi
                .set_configuration(&WifiConfig::Client(ClientConfiguration::default()))
                .is_ok()
                && wifi.start().is_ok()
            {
                if let Ok(list) = scan_wifi_networks(&mut wifi) {
                    info!("Boot Wi-Fi scan found {} network(s)", list.len());
                    scanned = list;
                }
                let _ = wifi.stop();
            }
        }
        let ap_cfg = AccessPointConfiguration {
            ssid: AP_SSID.try_into().unwrap_or_default(),
            password: cfg.ap_pass.as_str().try_into().unwrap_or_default(),
            auth_method: AuthMethod::WPA2Personal,
            max_connections: AP_MAX_CONNECTIONS,
            ..Default::default()
        };
        // Mixed (AP+STA) keeps the STA radio interface enabled so /api/wifi/scan works in AP mode.
        wifi.set_configuration(&WifiConfig::Mixed(ClientConfiguration::default(), ap_cfg))?;
        wifi.start()?;
        let ap_ip = wifi
            .wifi()
            .ap_netif()
            .get_ip_info()
            .map(|i| i.ip)
            .unwrap_or(FALLBACK_AP_IP);
        ip_str = ap_ip.to_string();
        spawn_captive_dns(ap_ip);
        info!(
            "Locked standalone AP '{AP_SSID}' (WPA2) active at http://{ap_ip}/ ({} scanned networks cached)",
            scanned.len()
        );
    }

    let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
    let state = Arc::new(SharedState {
        cfg: Mutex::new(cfg.clone()),
        motion: Mutex::new(MotionController::new(cfg.timing)),
        last_event: Mutex::new("BOOT".to_string()),
        ip_str: Mutex::new(ip_str),
        ap_mode: AtomicBool::new(!sta_ok),
        wifi_up: AtomicBool::new(sta_ok),
        mqtt_up: AtomicBool::new(false),
        wifi_scanning: AtomicBool::new(false),
        oled_present: AtomicBool::new(oled.is_present()),
        ota_slot: Mutex::new(ota_slot_name),
        firmware_sha256,
        ota_confirmed: AtomicBool::new(false),
        relay_fault: Mutex::new(None),
        nvs: nvs.clone(),
        cmd_tx: cmd_tx.clone(),
        active_test: Mutex::new(None),
        wifi: Mutex::new(wifi),
        scanned_networks: Mutex::new(scanned),
        rate: Mutex::new(screen_core::rate::RateLimiter::new()),
        rate_limited_until_ms: Mutex::new(0u64),
        status_events: Mutex::new(Vec::new()),
        start_instant: Instant::now(),
    });

    // Start HTTP server (works identically in standalone AP mode and LAN STA mode)
    let _http_server = start_http_server(state.clone())?;

    // Start zero-dependency RFC 6762 mDNS responder (projector-screen.local + _http._tcp.local)
    // Threat model "what else": boot-time opt-out; changing the flag needs a reboot.
    if cfg.mdns_enabled {
        mdns::spawn_mdns_responder(state.clone());
    } else {
        info!("mDNS responder disabled by configuration (reboot to apply changes)");
    }

    // Start optional MQTT / MQTTS client only when on LAN STA and enabled
    let mqtt = if sta_ok {
        match MqttHandle::start(&cfg, state.clone()) {
            Ok(h) => h,
            Err(e) => {
                warn!("MQTT start failed (continuing standalone): {e}");
                None
            }
        }
    } else {
        None
    };

    // OTA ROLLBACK GATE: Network (STA or fallback AP) and HTTP server are up and healthy.
    // Confirm the running A/B slot so the bootloader does not roll back on next reboot.
    EspOta::new()?.mark_running_slot_valid()?;
    state.ota_confirmed.store(true, Ordering::Relaxed);
    info!("OTA running slot confirmed valid (rollback cancelled)");

    // Start interactive UART0 serial CLI (115200 8N1) for bench testing & headless recovery
    cli::spawn_serial_cli(state.clone());

    // Main deterministic 20 ms control loop
    let mut btn_pressed = false;
    let mut btn_down_at = Instant::now();
    let mut btn_long_fired = false;
    let mut last_oled_at = Instant::now() - Duration::from_secs(1);
    let mut last_wifi_check_at = Instant::now();
    let mut last_wifi_reconnect_at = Instant::now() - Duration::from_secs(30);
    let mut last_mqtt_state = "IDLE";
    let mut relay_guard = RelayGuard::default();

    // Audit S2: register this control-loop task with the task watchdog (enabled
    // in sdkconfig.defaults: 10 s timeout, panic on expiry). A wedged loop now
    // triggers a panic + reset instead of freezing with the relays in their
    // last commanded state. NULL subscribes the current task.
    let wdt_add_rc = unsafe { esp_idf_svc::sys::esp_task_wdt_add(std::ptr::null_mut()) };
    if wdt_add_rc != esp_idf_svc::sys::ESP_OK {
        warn!("esp_task_wdt_add failed ({wdt_add_rc}); loop watchdog not armed");
    }

    loop {
        unsafe {
            let _ = esp_idf_svc::sys::esp_task_wdt_reset();
        }
        let now_ms = state.uptime_ms();

        // 0. Non-blocking Wi-Fi STA link monitor & periodic auto-reconnect
        if !state.ap_mode.load(Ordering::Relaxed)
            && last_wifi_check_at.elapsed() >= Duration::from_secs(WIFI_CHECK_INTERVAL_SECS)
        {
            last_wifi_check_at = Instant::now();
            if let Ok(mut w) = state.wifi.try_lock() {
                let link_ok = w.wifi().is_connected().unwrap_or(false);
                let ip_opt = w
                    .wifi()
                    .sta_netif()
                    .get_ip_info()
                    .ok()
                    .map(|i| i.ip)
                    .filter(|ip| !ip.is_unspecified());
                let up_now = link_ok && ip_opt.is_some();
                let was_up = state.wifi_up.swap(up_now, Ordering::Relaxed);
                if let Some(ip) = ip_opt {
                    let ip_s = ip.to_string();
                    let mut guard = state.ip_str.lock_ok();
                    if *guard != ip_s {
                        info!("Wi-Fi STA IP updated: {ip_s}");
                        *guard = ip_s;
                    }
                }
                if up_now && !was_up {
                    info!("Wi-Fi STA link recovered");
                } else if !up_now {
                    if was_up {
                        warn!(
                            "Wi-Fi STA link lost; will retry reconnect every {} s",
                            WIFI_RECONNECT_INTERVAL_SECS
                        );
                    }
                    if last_wifi_reconnect_at.elapsed()
                        >= Duration::from_secs(WIFI_RECONNECT_INTERVAL_SECS)
                    {
                        last_wifi_reconnect_at = Instant::now();
                        info!("Triggering non-blocking Wi-Fi STA reconnect...");
                        let _ = w.wifi_mut().connect();
                    }
                }
            }
        }

        // 1. Poll physical IO0 button (tap = immediate STOP, hold 5 s = clear Wi-Fi -> AP)
        let low = button_io0.is_low();
        if low && !btn_pressed {
            btn_pressed = true;
            btn_down_at = Instant::now();
            btn_long_fired = false;
        } else if low && btn_pressed && !btn_long_fired {
            if btn_down_at.elapsed().as_millis() as u64 >= BUTTON_RESET_MS {
                warn!("IO0 held 5 s: clearing Wi-Fi and rebooting into standalone AP");
                let _ = cmd_tx.send(Command::Stop);
                let _ = clear_wifi(&nvs);
                std::thread::sleep(Duration::from_millis(200));
                unsafe { esp_idf_sys::esp_restart() };
            }
        } else if !low && btn_pressed {
            let held = btn_down_at.elapsed().as_millis() as u64;
            btn_pressed = false;
            if !btn_long_fired && held >= BUTTON_DEBOUNCE_MS {
                let _ = cmd_tx.send(Command::Stop);
            }
        }

        // 2. Drain queued commands from Web UI, MQTT, and button + advance state machine
        let (outputs, mut m_state, mut rem_ms, mut events) = {
            let mut mc = state.motion.lock_ok();
            let mut evs = Vec::new();
            for _ in 0..MAX_COMMANDS_PER_TICK {
                let Ok(cmd) = cmd_rx.try_recv() else { break };
                if relay_guard.faulted() && cmd != Command::Stop {
                    warn!("Discarded {}: relay fault latched", cmd.as_str());
                    continue;
                }
                let ev = mc.apply(cmd, now_ms);
                if let Some(s) = ev.as_str() {
                    evs.push(s);
                }
            }
            let tick_ev = mc.tick(now_ms);
            if let Some(s) = tick_ev.as_str() {
                evs.push(s);
            }
            (mc.outputs(), mc.state(), mc.remaining_ms(now_ms), evs)
        };

        // 2b. Check active hardware self-test (auto-expires when duration completes)
        let running_test = {
            let mut t = state.active_test.lock_ok();
            if let Some(active) = *t {
                if active.is_expired() {
                    info!("Hardware self-test finished: {}", active.kind.as_str());
                    *t = None;
                    None
                } else {
                    Some((active.kind, active.elapsed_ms()))
                }
            } else {
                None
            }
        };

        // 3. Drive series relays strictly from MotionController invariant + hardware write guard.
        //    Defense-in-depth: GPIO writes never change `relay_power` and `relay_dir` in the
        //    same tick, never change `relay_dir` while power is HIGH or < 100 ms after power LOW,
        //    and never assert `relay_power` HIGH < 100 ms after `relay_dir` changed.
        //    (HardwareTest::RelayDir / All may dry-click Relay 2 ONLY when strictly IDLE & Power LOW)
        let desired_dir = if !outputs.power {
            match running_test {
                Some((HardwareTest::RelayDir | HardwareTest::All, el))
                    if m_state == MotionState::Idle =>
                {
                    test_dir_relay_pulse(el)
                }
                _ => outputs.direction,
            }
        } else {
            outputs.direction
        };

        let mut write_relay = |write| {
            match write {
                RelayWrite::Power(high) => relay_power.set_level(high.into()),
                RelayWrite::Direction(high) => relay_dir.set_level(high.into()),
            }?;
            // Round completion up so millisecond truncation cannot shorten the hold.
            Ok::<_, esp_idf_sys::EspError>(state.uptime_ms().saturating_add(1))
        };
        if let Err(err) = relay_guard.drive(
            RelayOutputs {
                power: outputs.power,
                direction: desired_dir,
            },
            state.uptime_ms(),
            &mut write_relay,
        ) {
            warn!("Relay GPIO write failed; motion inhibited until reboot: {err}");
            let mut fault = state.relay_fault.lock_ok();
            if fault.is_none() {
                *fault = Some(format!("relay GPIO write failed: {err}"));
            }
            drop(fault);
            *state.active_test.lock_ok() = None;
            events.clear();
            let mut mc = state.motion.lock_ok();
            mc.apply(Command::Stop, state.uptime_ms());
            m_state = mc.state();
            rem_ms = mc.remaining_ms(state.uptime_ms());
            drop(mc);
            if let Err(stop_err) = relay_guard.drive(
                RelayOutputs {
                    power: false,
                    direction: desired_dir,
                },
                state.uptime_ms(),
                &mut write_relay,
            ) {
                warn!("Emergency power-off write failed; will retry: {stop_err}");
            }
            *state.last_event.lock_ok() = "RELAY_FAULT".into();
            if let Some(m) = mqtt.as_ref() {
                m.publish_status("RELAY_FAULT");
            }
        }

        // 4. Sync MQTT on initial/reconnect & publish events/state transitions
        if let Some(m) = mqtt.as_ref() {
            m.sync_if_reconnected(m_state.mqtt_name());
        }
        let mqtt_connected = mqtt.as_ref().map(|m| m.is_connected()).unwrap_or(false);
        state.mqtt_up.store(mqtt_connected, Ordering::Relaxed);
        for ev in events {
            *state.last_event.lock_ok() = ev.to_string();
            info!("EVENT: {ev} (state={})", m_state.detailed_name());
            if let Some(m) = mqtt.as_ref() {
                m.publish_status(ev);
            }
        }
        // Drain command-gate rejections parked by the MQTT event thread (it
        // cannot reach publish_status itself) onto the <prefix>/status channel.
        let rejected = {
            let mut q = state.status_events.lock_ok();
            std::mem::take(&mut *q)
        };
        for ev in &rejected {
            if let Some(m) = mqtt.as_ref() {
                m.publish_status(ev);
            }
        }
        let cur_mqtt_state = m_state.mqtt_name();
        if cur_mqtt_state != last_mqtt_state {
            last_mqtt_state = cur_mqtt_state;
            if let Some(m) = mqtt.as_ref() {
                m.publish_state(cur_mqtt_state);
            }
        }

        // 5. Update indicators (WS2812 updates only when color changes)
        let ap_mode = state.ap_mode.load(Ordering::Relaxed);
        let wifi_up = state.wifi_up.load(Ordering::Relaxed);
        // Distinct rate-limit indication: only when inside the 3 s flash
        // window AND no hardware test is running (tests keep precedence).
        let rate_limited = state.uptime_ms() < *state.rate_limited_until_ms.lock_ok();
        let (r, g, b) = match running_test {
            Some((HardwareTest::NeoPixel | HardwareTest::All, el)) => test_indicator_rgb(el),
            _ if rate_limited => rate_limit_rgb(state.uptime_ms()),
            _ => indicator_rgb(m_state, ap_mode, wifi_up),
        };
        if let Some(led) = neo.as_mut() {
            led.set_rgb(r, g, b);
        }
        let led_on = match running_test {
            Some((HardwareTest::Led | HardwareTest::All, el)) => test_board_led(el),
            _ if rate_limited => rate_limit_board_led(state.uptime_ms()),
            _ => board_led_state(m_state, ap_mode, wifi_up, state.start_instant.elapsed()),
        };
        let _ = board_led.set_level(led_on.into());

        // 6. Refresh optional OLED
        let oled_interval_ms = match running_test {
            Some((HardwareTest::Oled | HardwareTest::All, _)) => OLED_TEST_REFRESH_MS,
            _ => OLED_REFRESH_MS,
        };
        if oled.is_present() && last_oled_at.elapsed() >= Duration::from_millis(oled_interval_ms) {
            last_oled_at = Instant::now();
            match running_test {
                Some((HardwareTest::Oled | HardwareTest::All, el)) => oled.render_test(el),
                _ => {
                    let ip = state.ip_str.lock_ok().clone();
                    let last_ev = state.last_event.lock_ok().clone();
                    let mqtt_lbl = if !cfg.mqtt_enabled {
                        "Disabled"
                    } else if mqtt_connected {
                        if cfg.mqtt_tls {
                            "TLS OK"
                        } else {
                            "OK"
                        }
                    } else {
                        "Offline"
                    };
                    oled.render(ap_mode, wifi_up, &ip, mqtt_lbl, &last_ev, m_state, rem_ms);
                }
            }
        }

        std::thread::sleep(Duration::from_millis(LOOP_TICK_MS));
    }
}
