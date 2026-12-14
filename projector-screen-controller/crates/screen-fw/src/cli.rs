use crate::config::{clear_wifi, factory_reset, save_config, AP_SSID};
use crate::hardware::HardwareTest;
use crate::http_util::wifi_qr_payload;
use crate::lock::MutexExt;
use crate::web::{schedule_reboot, SharedState};
use log::{info, warn};
use screen_core::{Command, TimingConfig};
use std::sync::{atomic::Ordering, Arc};

const UART_NUM: esp_idf_sys::uart_port_t = esp_idf_sys::uart_port_t_UART_NUM_0;

fn write_str(s: &str) {
    let bytes = s.as_bytes();
    unsafe {
        esp_idf_sys::uart_write_bytes(UART_NUM, bytes.as_ptr() as *const _, bytes.len());
    }
}

fn write_line(s: &str) {
    write_str(s);
    write_str("\r\n");
}

fn print_help() {
    write_line("Commands:");
    write_line("  help                           Show this help");
    write_line("  status                         Show controller, network, timing, and OTA status");
    write_line("  up | down | stop               Drive or stop the screen");
    write_line("  jog_up | jog_down              Short timed jog pulse");
    write_line("  wifi <ssid> [password]         Save Wi-Fi credentials and reboot");
    write_line("  wifi scan                      Scan and list nearby Wi-Fi networks");
    write_line("  wifi clear                     Clear Wi-Fi and reboot into locked WPA2 AP");
    write_line("  ap-pass <8..63-char-pass>      Set WPA2 passphrase for fallback AP & print Wi-Fi QR");
    write_line("  timing <up_s> <dn_s> <jog_ms>  Update and persist motor timing");
    write_line("  invert <on|off>                Set and persist direction relay invert");
    write_line("  test <led|neopixel|oled|relay_dir|all>  Run safe hardware self-test");
    write_line("  reboot                         Stop relays and reboot");
    write_line("  factory-reset                  Erase NVS config and reboot into AP");
}

fn print_status(state: &SharedState) {
    let now = state.uptime_ms();
    let (st_det, outputs, rem_ms, timing) = {
        let mc = state.motion.lock_ok();
        (
            mc.state().detailed_name(),
            mc.outputs(),
            mc.remaining_ms(now),
            mc.config(),
        )
    };
    let cfg = state.cfg.lock_ok().clone();
    let last_ev = state.last_event.lock_ok().clone();
    let ip = state.ip_str.lock_ok().clone();
    let slot = state.ota_slot.lock_ok().clone();
    let ap = state.ap_mode.load(Ordering::Relaxed);
    let wifi_up = state.wifi_up.load(Ordering::Relaxed);
    let mqtt_up = state.mqtt_up.load(Ordering::Relaxed);
    let oled = state.oled_present.load(Ordering::Relaxed);

    write_line(&format!(
        "state={} relays=(pwr={} dir={}) rem_ms={} last_event={}",
        st_det,
        u8::from(outputs.power),
        u8::from(outputs.direction),
        rem_ms,
        last_ev
    ));
    write_line(&format!(
        "net={} ap_sec=WPA2 ip={} ssid='{}' mqtt={} oled={} ota_slot={} uptime_s={}",
        if ap {
            "AP"
        } else if wifi_up {
            "STA"
        } else {
            "DOWN"
        },
        ip,
        if ap { AP_SSID } else { &cfg.wifi_ssid },
        if !cfg.mqtt_enabled {
            "disabled"
        } else if mqtt_up {
            if cfg.mqtt_tls {
                "connected(TLS)"
            } else {
                "connected"
            }
        } else {
            "offline"
        },
        oled,
        slot,
        now / 1000
    ));
    write_line(&format!(
        "timing: up_max_s={} down_max_s={} jog_ms={} invert_dir={}",
        timing.up_max_s, timing.down_max_s, timing.jog_ms, timing.invert_dir
    ));
}

fn handle_line(line: &str, state: &SharedState) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }

    let mut parts = trimmed.splitn(3, ' ');
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg1 = parts.next().map(str::trim).unwrap_or("");
    let arg2 = parts.next().map(str::trim).unwrap_or("");

    match cmd.as_str() {
        "help" | "?" => print_help(),
        "status" => print_status(state),
        "up" | "down" | "stop" | "jog_up" | "jog_down" => {
            if let Some(c) = Command::parse(&cmd) {
                match state.enqueue_command(c) {
                    Ok(()) => write_line(&format!("OK: queued {cmd}")),
                    Err(err) => write_line(&format!("ERR: {err}")),
                }
            }
        }
        "wifi" => {
            if arg1.eq_ignore_ascii_case("scan") {
                write_line("Scanning nearby Wi-Fi networks...");
                match state.rescan_wifi() {
                    Ok(list) if list.is_empty() => write_line("No networks found."),
                    Ok(list) => {
                        for n in list {
                            write_line(&format!("  {:32} {:4} dBm  {}", n.ssid, n.rssi, n.auth));
                        }
                    }
                    Err(e) => write_line(&format!("ERR: {e}")),
                }
            } else if arg1.eq_ignore_ascii_case("clear") {
                match clear_wifi(&state.nvs) {
                    Ok(()) => {
                        write_line("OK: Wi-Fi cleared. Rebooting into standalone AP...");
                        schedule_reboot();
                    }
                    Err(e) => write_line(&format!("ERR: {e}")),
                }
            } else if arg1.is_empty() {
                write_line("Usage: wifi <ssid> [password] | wifi scan | wifi clear");
            } else {
                let res = {
                    let mut c = state.cfg.lock_ok();
                    c.wifi_ssid = arg1.to_string();
                    c.wifi_pass = arg2.to_string();
                    save_config(&state.nvs, &c)
                };
                match res {
                    Ok(()) => {
                        write_line(&format!("OK: saved Wi-Fi SSID '{arg1}'. Rebooting..."));
                        schedule_reboot();
                    }
                    Err(e) => write_line(&format!("ERR: {e}")),
                }
            }
        }
        "ap-pass" => {
            let pass = trimmed.strip_prefix("ap-pass").map(str::trim).unwrap_or("");
            if !screen_core::is_valid_ap_pass(pass) {
                write_line("Usage: ap-pass <8..63 printable ASCII chars>");
                return;
            }
            let res = {
                let mut c = state.cfg.lock_ok();
                c.ap_pass = pass.to_string();
                c.ap_pass_changed = true;
                save_config(&state.nvs, &c)
            };
            match res {
                Ok(()) => {
                    write_line("OK: saved fallback AP WPA2 passphrase.");
                    write_line(&format!(
                        "Wi-Fi QR payload: {}",
                        wifi_qr_payload(AP_SSID, pass)
                    ));
                }
                Err(e) => write_line(&format!("ERR: {e}")),
            }
        }
        "timing" => {
            let nums: Vec<&str> = trimmed.split_whitespace().skip(1).collect();
            if nums.len() != 3 {
                write_line("Usage: timing <up_max_s> <down_max_s> <jog_ms>");
                return;
            }
            let (Ok(up), Ok(dn), Ok(jog)) = (
                nums[0].parse::<u16>(),
                nums[1].parse::<u16>(),
                nums[2].parse::<u16>(),
            ) else {
                write_line("ERR: invalid numbers");
                return;
            };
            let res = {
                let mut c = state.cfg.lock_ok();
                c.timing = TimingConfig {
                    up_max_s: up,
                    down_max_s: dn,
                    jog_ms: jog,
                    invert_dir: c.timing.invert_dir,
                }
                .clamped();
                state.motion.lock_ok().update_config(c.timing);
                save_config(&state.nvs, &c).map(|()| c.timing)
            };
            match res {
                Ok(t) => write_line(&format!(
                    "OK: up_max_s={} down_max_s={} jog_ms={}",
                    t.up_max_s, t.down_max_s, t.jog_ms
                )),
                Err(e) => write_line(&format!("ERR: {e}")),
            }
        }
        "invert" => {
            let val = match arg1.to_ascii_lowercase().as_str() {
                "on" | "1" | "true" => Some(true),
                "off" | "0" | "false" => Some(false),
                _ => None,
            };
            let Some(inv) = val else {
                write_line("Usage: invert <on|off>");
                return;
            };
            let res = {
                let mut c = state.cfg.lock_ok();
                c.timing.invert_dir = inv;
                state.motion.lock_ok().update_config(c.timing);
                save_config(&state.nvs, &c)
            };
            match res {
                Ok(()) => write_line(&format!("OK: invert_dir={inv}")),
                Err(e) => write_line(&format!("ERR: {e}")),
            }
        }
        "test" => {
            let Some(kind) = HardwareTest::parse(arg1) else {
                write_line("Usage: test <led|neopixel|oled|relay_dir|all>");
                return;
            };
            match state.start_hardware_test(kind) {
                Ok(dur) => write_line(&format!(
                    "OK: running {} test for {} ms (oled_present={})",
                    kind.as_str(),
                    dur,
                    state.oled_present.load(Ordering::Relaxed)
                )),
                Err(msg) => write_line(&format!("ERR: {msg}")),
            }
        }
        "reboot" => {
            let _ = state.cmd_tx.send(Command::Stop);
            write_line("OK: rebooting...");
            schedule_reboot();
        }
        "factory-reset" => {
            let _ = state.cmd_tx.send(Command::Stop);
            match factory_reset(&state.nvs) {
                Ok(()) => {
                    write_line("OK: factory reset complete. Rebooting into AP...");
                    schedule_reboot();
                }
                Err(e) => write_line(&format!("ERR: {e}")),
            }
        }
        _ => write_line(&format!("Unknown command '{cmd}'. Type 'help'.")),
    }
}

/// Interactive line-oriented CLI on UART0 (115200 8N1).
pub fn spawn_serial_cli(state: Arc<SharedState>) {
    let rc = unsafe {
        esp_idf_sys::uart_driver_install(UART_NUM, 512, 0, 0, std::ptr::null_mut(), 0)
    };
    if rc != esp_idf_sys::ESP_OK && rc != esp_idf_sys::ESP_ERR_INVALID_STATE {
        warn!("Serial CLI uart_driver_install failed: {rc}");
        return;
    }

    let _ = std::thread::Builder::new()
        .name("serial-cli".into())
        .stack_size(6144)
        .spawn(move || {
            info!("Serial CLI ready on UART0 (115200 8N1); type 'help'");
            write_str("\r\nscreen> ");
            let mut line = String::with_capacity(128);
            let mut byte = [0u8; 1];
            loop {
                let n = unsafe {
                    esp_idf_sys::uart_read_bytes(UART_NUM, byte.as_mut_ptr() as *mut _, 1, 50)
                };
                if n <= 0 {
                    continue;
                }
                match byte[0] {
                    b'\r' | b'\n' => {
                        write_str("\r\n");
                        if !line.is_empty() {
                            handle_line(&line, &state);
                            line.clear();
                        }
                        write_str("screen> ");
                    }
                    0x08 | 0x7f => {
                        if line.pop().is_some() {
                            write_str("\x08 \x08");
                        }
                    }
                    c if (0x20..=0x7e).contains(&c) => {
                        if line.len() < 160 {
                            line.push(c as char);
                            let s = [c];
                            if let Ok(ch) = std::str::from_utf8(&s) {
                                write_str(ch);
                            }
                        }
                    }
                    _ => {}
                }
            }
        });
}
