"use strict";

const TOKEN_KEY = "pi_programmer_spare_token";
let shutdownSupported = false;

function setText(id, value) {
  const el = document.getElementById(id);
  if (el) el.textContent = value;
}

function getToken() {
  return sessionStorage.getItem(TOKEN_KEY) || "";
}

function setToken(tok) {
  if (tok) {
    sessionStorage.setItem(TOKEN_KEY, tok);
  } else {
    sessionStorage.removeItem(TOKEN_KEY);
  }
  syncShutdownControls();
}

function ingestHashToken() {
  const hash = window.location.hash || "";
  const match = hash.match(/(?:^#|&)token=([A-Fa-f0-9]{16,128})(?:&|$)/);
  if (match) {
    sessionStorage.setItem(TOKEN_KEY, match[1]);
    // Strip token fragment from the URL bar immediately
    window.history.replaceState(null, "", window.location.pathname + window.location.search);
    setText("shutdown-msg", "Operator token loaded from e-paper QR code.");
  }
}

function syncShutdownControls() {
  const btn = document.getElementById("shutdown-btn");
  const hasToken = getToken().length > 0;
  if (!shutdownSupported) {
    setText("shutdown-status", "Host SPARE operator shutdown is disabled (read-only mode).");
    if (btn) btn.disabled = true;
    return;
  }
  setText(
    "shutdown-status",
    hasToken
      ? "Host SPARE shutdown enabled · operator token loaded (ready)."
      : "Host SPARE shutdown enabled · scan the e-paper QR or enter the operator token to unlock."
  );
  if (btn) btn.disabled = !hasToken;
}

async function fetchJson(url) {
  const resp = await fetch(url, { cache: "no-store" });
  const text = await resp.text();
  try {
    return { ok: resp.ok, status: resp.status, data: JSON.parse(text) };
  } catch {
    return { ok: false, status: resp.status, data: null };
  }
}

function renderPower(result) {
  const d = result.data;
  const alertEl = document.getElementById("battery-alert");
  const cardEl = document.getElementById("ups-card");
  if (!d || !d.available) {
    setText("ups-pct", "unavailable");
    setText("ups-volts", "n/a");
    setText("ups-gauge", "none");
    setText("ups-policy", "n/a");
    setText("ups-note", (d && d.note) || "SPARE offline");
    if (alertEl) alertEl.hidden = true;
    if (cardEl) cardEl.classList.remove("card-warn", "card-crit");
    return;
  }
  const hasPct = typeof d.battery_percent === "number";
  const pctVal = hasPct ? d.battery_percent : null;
  const pct = hasPct ? `${pctVal.toFixed(1)}%` : "n/a";
  const volts = typeof d.battery_voltage_v === "number" ? `${d.battery_voltage_v.toFixed(2)} V` : "n/a";
  const gauge = d.gauge ? `${d.gauge} (${d.gauge_address || "?"})` : "unknown";
  const pol = d.shutdown_policy || {};
  const warnPct = typeof pol.warning_percent === "number" ? pol.warning_percent : 50;
  const lowPct = typeof pol.low_battery_percent === "number" ? pol.low_battery_percent : 30;
  const autoEn = Boolean(pol.enabled && !pol.dry_run);
  const trend = d.charging_trend || "";
  const isRising = trend === "rising";

  setText("ups-pct", pct);
  setText("ups-volts", volts);
  setText("ups-gauge", gauge);
  setText("ups-policy", autoEn ? `Warn <=${warnPct}% · Auto-off <${lowPct}%` : `Warn <=${warnPct}% (auto-off disabled)`);

  if (cardEl) cardEl.classList.remove("card-warn", "card-crit");
  if (hasPct && pctVal <= warnPct) {
    const isCrit = !isRising && pctVal <= lowPct + 5;
    if (cardEl) cardEl.classList.add(isCrit ? "card-crit" : "card-warn");
    const trendLabel = trend ? ` · trend: ${trend}` : "";
    setText(
      "ups-note",
      isRising
        ? `CHARGING (${pctVal.toFixed(1)}%${trendLabel})`
        : isCrit
          ? `CRITICAL: shutdown <${lowPct}%${trendLabel}`
          : `LOW BATTERY (<=${warnPct}%${trendLabel})`
    );
    if (alertEl) {
      alertEl.hidden = false;
      alertEl.className = `alert-banner ${isCrit ? "alert-crit" : "alert-warn"}`;
      alertEl.textContent = isRising
        ? `LOW BATTERY — CHARGING (${pctVal.toFixed(1)}% / ${volts}, trend rising): Battery is gaining charge; auto-shutdown held while rising (triggers immediately if unplugged below ${lowPct}%).`
        : `${isCrit ? "CRITICAL" : "LOW"} BATTERY WARNING (${pctVal.toFixed(1)}% / ${volts}${trendLabel}): ` +
          `Battery is at or below ${warnPct}%. ` +
          (autoEn
            ? `Mandatory graceful shutdown runs automatically below ${lowPct}% unless battery is gaining charge.`
            : `Connect external power soon.`);
    }
  } else {
    const trendSuffix = trend ? ` (${trend})` : "";
    setText("ups-note", (autoEn ? "SPARE ok · auto-off armed" : "SPARE ok") + trendSuffix);
    if (alertEl) alertEl.hidden = true;
  }
}

function renderHost(result) {
  const d = result.data;
  if (!result.ok || !d) {
    setText("host-ip", window.location.hostname || "unknown");
    setText("host-disk-temp", "status pending");
    setText("host-uptime", "n/a");
    setText("host-epd", "n/a");
    setText("host-usb", "n/a");
    setText("host-uart", "n/a");
    setText("tool-avr", "n/a");
    setText("tool-esp", "n/a");
    return;
  }

  const host = d.hostname || "Pi Programmer";
  const ip = d.ip || window.location.hostname || "no network";
  const user = d.ssh_user || "sean";

  setText("host-title", host);
  document.title = `${host} · Pi Programmer`;
  setText("host-ip", ip);
  setText("host-disk-temp", `${d.disk_used_pct ?? "?"}% · ${d.cpu_temp_c ?? "n/a"}`);
  setText("host-uptime", d.uptime || "n/a");
  setText("host-epd", d.epd_model || "not active");

  const ports = Array.isArray(d.usb_ports) && d.usb_ports.length > 0 ? d.usb_ports.join(", ") : "no USB target";
  setText("host-usb", ports);
  setText("host-uart", d.uart_serial0 ? "/dev/serial0 (115200)" : "disabled");
  setText("tool-avr", d.arduino_cli || "not found");
  setText("tool-esp", d.esptool || "not found");

  setText("cmd-ssh", `ssh ${user}@${ip}`);
  setText(
    "cmd-esp",
    `# ESP8266 / ESP32 via flasher container\n` +
      `scp firmware-merged.bin ${user}@${ip}:/tmp/firmware-merged.bin\n` +
      `ssh ${user}@${ip} 'sudo pi-flash --port /dev/ttyUSB0 --dir /tmp -- esptool.py --chip esp32 --port /dev/ttyUSB0 --baud 460800 write_flash 0x0 /firmware/firmware-merged.bin'`
  );
}

function renderCapabilities(result) {
  const d = result.data;
  shutdownSupported = Boolean(
    d && (d.operator_shutdown_supported || (d.shutdown && d.shutdown.operator_enabled))
  );
  syncShutdownControls();
}

function isAirportSafeChecked() {
  const chk = document.getElementById("airport-safe-chk");
  return Boolean(chk && chk.checked);
}

async function triggerShutdown() {
  const token = getToken();
  if (!token) {
    setText("shutdown-msg", "No operator token loaded.");
    return;
  }
  const mode = isAirportSafeChecked() ? "airport" : "normal";
  setText(
    "shutdown-msg",
    mode === "airport"
      ? "Sending airport-safe shutdown request to SPARE (USB Data Logger barcode label)…"
      : "Sending authenticated shutdown request to SPARE…"
  );
  try {
    const resp = await fetch("/api/shutdown", {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ mode }),
      cache: "no-store",
    });
    const text = await resp.text();
    let msg = text;
    try {
      const parsed = JSON.parse(text);
      msg = parsed.message || parsed.error || text;
    } catch {
      /* raw text */
    }
    if (resp.ok) {
      setText("shutdown-msg", `Accepted (HTTP ${resp.status}): ${msg}`);
    } else if (resp.status === 401) {
      setToken("");
      setText("shutdown-msg", `Rejected (HTTP 401): ${msg}`);
    } else {
      setText("shutdown-msg", `HTTP ${resp.status}: ${msg}`);
    }
  } catch (err) {
    setText("shutdown-msg", `Request failed: ${err}`);
  }
}

function bindEvents() {
  const applyBtn = document.getElementById("token-apply-btn");
  const clearBtn = document.getElementById("token-clear-btn");
  const tokenInput = document.getElementById("token-input");
  const shutdownBtn = document.getElementById("shutdown-btn");
  const dialog = document.getElementById("shutdown-dialog");
  const cancelBtn = document.getElementById("cancel-shutdown-btn");
  const confirmBtn = document.getElementById("confirm-shutdown-btn");

  if (applyBtn && tokenInput) {
    applyBtn.addEventListener("click", () => {
      const val = tokenInput.value.trim();
      tokenInput.value = "";
      if (val) {
        setToken(val);
        setText("shutdown-msg", "Operator token unlocked in this browser session.");
      }
    });
  }
  if (clearBtn) {
    clearBtn.addEventListener("click", () => {
      setToken("");
      setText("shutdown-msg", "Operator token cleared.");
    });
  }
  if (shutdownBtn && dialog) {
    shutdownBtn.addEventListener("click", () => {
      setText(
        "shutdown-dialog-desc",
        isAirportSafeChecked()
          ? "Airport-safe mode selected: SPARE will draw the USB Data Logger (Type 5 v2 · SER# 192717) barcode label on e-paper before halting."
          : "This sends an authenticated POST /api/shutdown request to host SPARE, displays SYSTEM DOWN on e-paper, and powers off cleanly."
      );
      dialog.showModal();
    });
  }
  if (cancelBtn && dialog) {
    cancelBtn.addEventListener("click", () => dialog.close());
  }
  if (confirmBtn && dialog) {
    confirmBtn.addEventListener("click", () => {
      dialog.close();
      triggerShutdown();
    });
  }
}

async function refresh() {
  const [power, host, caps] = await Promise.all([
    fetchJson("/api/power"),
    fetchJson("/api/host"),
    fetchJson("/api/capabilities"),
  ]);
  renderPower(power);
  renderHost(host);
  renderCapabilities(caps);
  setText("last-refresh", `updated ${new Date().toLocaleTimeString()}`);
}

ingestHashToken();
bindEvents();
refresh();
setInterval(refresh, 10000);
