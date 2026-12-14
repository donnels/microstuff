/// OpenAPI 3.0.3 specification served at GET /openapi.json (admin role on STA;
/// 404 for every request while the `docs_en` configuration flag is off, before auth).
pub const OPENAPI_JSON: &str = r##"{
  "openapi": "3.0.3",
  "info": {
    "title": "Projector Screen Controller API",
    "version": "1.0.0",
    "description": "ESP32_Relay_AC_X2 (Rust / ESP-IDF) controller for motorized 220VAC projector screen with series relay interlock, A/B OTA rollback, and safe hardware self-tests. Access is role-based: any authenticated user may read status and issue motion commands; configuration, Wi-Fi, self-tests, OTA, and user management require the admin role."
  },
  "components": {
    "securitySchemes": {
      "basicAuth": {
        "type": "http",
        "scheme": "basic"
      }
    },
    "schemas": {
      "CommandAcknowledgement": {
        "type": "object",
        "required": ["ok", "accepted", "command", "state"],
        "properties": {
          "ok": { "type": "boolean" },
          "accepted": { "type": "boolean" },
          "command": { "type": "string", "enum": ["up", "down", "stop", "jog_up", "jog_down"] },
          "state": { "type": "string" },
          "error": { "type": "string" }
        },
        "additionalProperties": true
      }
    }
  },
  "security": [{ "basicAuth": [] }],
  "paths": {
    "/health": {
      "get": {
        "tags": ["Health"],
        "summary": "Unauthenticated device health check",
        "description": "Read-only health probe for monitoring and OTA verification. Requires no credentials.",
        "security": [],
        "responses": {
          "200": { "description": "Healthy JSON including active slot, uptime, firmware_sha256 (ELF SHA-256), ota_confirmed and fault" },
          "503": { "description": "Boot not yet confirmed or relay fault latched; ok=false" }
        }
      }
    },
    "/api/status": {
      "get": {
        "tags": ["Health"],
        "summary": "Full controller status",
        "description": "Returns commanded state, remaining timer, IP, MQTT state, timing config, OLED presence, active test, OTA slot, firmware_sha256, latched relay fault, and a \"rate\" object {\"jog_per_min_left\":n,\"jog_per_day_left\":n,\"travel_per_hour_left\":n} with the rolling-window allowances after pruning (STOP is never limited or counted).",
        "responses": {
          "200": { "description": "Full status JSON" },
          "401": { "description": "Basic Auth required on LAN STA" }
        }
      }
    },
    "/api/up": {
      "post": {
        "tags": ["Motion"],
        "summary": "Drive screen UP",
        "description": "Enforces 100 ms direction settle and 1000 ms reversal guard; auto-stops at up_max_s. Rate limited to 10 per rolling hour.",
        "responses": {
          "200": { "description": "Enqueued, not completed; existing status fields retained", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CommandAcknowledgement" } } } },
          "429": { "description": "Rate limit (travel_per_hour); ok=false, accepted=false" },
          "503": { "description": "Relay fault or disconnected queue; accepted=false" }
        }
      }
    },
    "/api/down": {
      "post": {
        "tags": ["Motion"],
        "summary": "Drive screen DOWN",
        "description": "Enforces 100 ms direction settle and 1000 ms reversal guard; auto-stops at down_max_s. Rate limited to 10 per rolling hour.",
        "responses": {
          "200": { "description": "Enqueued, not completed; existing status fields retained", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CommandAcknowledgement" } } } },
          "429": { "description": "Rate limit (travel_per_hour); ok=false, accepted=false" },
          "503": { "description": "Relay fault or disconnected queue; accepted=false" }
        }
      }
    },
    "/api/stop": {
      "post": {
        "tags": ["Motion"],
        "summary": "Queue STOP",
        "description": "Cancels core motion when consumed from the shared FIFO. Does not overtake earlier commands; not a safety-rated emergency-stop channel.",
        "responses": {
          "200": { "description": "Stop enqueued; remains accepted during a relay fault", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CommandAcknowledgement" } } } },
          "503": { "description": "Disconnected queue; accepted=false" }
        }
      }
    },
    "/api/jog/up": {
      "post": {
        "tags": ["Motion"],
        "summary": "Timed JOG UP pulse",
        "description": "Moves screen UP for configured jog_ms then stops automatically. Rate limited to 10 per rolling minute and 100 per rolling 24 h.",
        "responses": {
          "200": { "description": "Jog enqueued, not completed", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CommandAcknowledgement" } } } },
          "429": { "description": "Rate limit (jog_per_minute or jog_per_day); ok=false, accepted=false" },
          "503": { "description": "Relay fault or disconnected queue; accepted=false" }
        }
      }
    },
    "/api/jog/down": {
      "post": {
        "tags": ["Motion"],
        "summary": "Timed JOG DOWN pulse",
        "description": "Moves screen DOWN for configured jog_ms then stops automatically. Rate limited to 10 per rolling minute and 100 per rolling 24 h.",
        "responses": {
          "200": { "description": "Jog enqueued, not completed", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CommandAcknowledgement" } } } },
          "429": { "description": "Rate limit (jog_per_minute or jog_per_day); ok=false, accepted=false" },
          "503": { "description": "Relay fault or disconnected queue; accepted=false" }
        }
      }
    },
    "/api/command": {
      "post": {
        "tags": ["Motion"],
        "summary": "Generic motion command",
        "description": "Accepts form body `cmd=up|down|stop|jog_up|jog_down` or plain text command.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "cmd": { "type": "string", "enum": ["up", "down", "stop", "jog_up", "jog_down"] }
                },
                "required": ["cmd"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "Command enqueued, not completed", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CommandAcknowledgement" } } } },
          "400": { "description": "Unknown command" },
          "429": { "description": "Rolling-window rate limit hit; error is one of jog_per_minute, jog_per_day, travel_per_hour; ok=false, accepted=false" },
          "503": { "description": "Relay fault or disconnected queue; accepted=false" }
        }
      }
    },
    "/api/test": {
      "get": {
        "tags": ["Self-Test"],
        "summary": "List hardware self-test targets and active state",
        "responses": { "200": { "description": "Available targets and OLED presence" } }
      },
      "post": {
        "tags": ["Self-Test"],
        "summary": "Run named hardware self-test (admin only)",
        "description": "Relay 1 (Power) stays strictly OFF during all self-tests. Body: `target=led|neopixel|oled|relay_dir|all` or plain text. Requires the admin role; a non-admin caller receives 403.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "target": { "type": "string", "enum": ["led", "neopixel", "oled", "relay_dir", "all"] }
                },
                "required": ["target"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "Self-test started" },
          "409": { "description": "Refused relay_dir while motor is moving" }
        }
      }
    },
    "/api/test/led": {
      "post": {
        "tags": ["Self-Test"],
        "summary": "Test onboard LED (GPIO 23)",
        "description": "Rapidly flashes onboard LED for 3 seconds.",
        "responses": { "200": { "description": "LED test started" } }
      }
    },
    "/api/test/neopixel": {
      "post": {
        "tags": ["Self-Test"],
        "summary": "Test WS2812 NeoPixel (GPIO 18)",
        "description": "Cycles Red, Green, Blue, White over 4 seconds.",
        "responses": { "200": { "description": "NeoPixel test started" } }
      }
    },
    "/api/test/oled": {
      "post": {
        "tags": ["Self-Test"],
        "summary": "Test optional SSD1306 OLED (I2C 0x3C)",
        "description": "Draws border and progress bar pattern for 4 seconds if OLED is connected.",
        "responses": { "200": { "description": "OLED test started (check oled_present field)" } }
      }
    },
    "/api/test/relay_dir": {
      "post": {
        "tags": ["Self-Test"],
        "summary": "Dry-click Direction Relay 2 (GPIO 17)",
        "description": "Pulses Relay 2 for 400 ms while Relay 1 (Power) stays strictly LOW. Only permitted while IDLE.",
        "responses": {
          "200": { "description": "Dry relay test started" },
          "409": { "description": "Motor is active; refused" }
        }
      }
    },
    "/api/test/all": {
      "post": {
        "tags": ["Self-Test"],
        "summary": "Run all safe hardware self-tests",
        "description": "Runs LED, NeoPixel, OLED, and dry Direction Relay tests together (4 s; Relay 1 Power stays OFF).",
        "responses": { "200": { "description": "Combined self-test started" } }
      }
    },
    "/api/wifi/list": {
      "get": {
        "tags": ["Wi-Fi"],
        "summary": "List cached nearby Wi-Fi networks",
        "description": "Fast, non-blocking read of the most recent cached Wi-Fi scan list (populated automatically at boot before entering fallback AP mode). The response object additionally carries a \"scanning\" boolean: true while a POST /api/wifi/scan background scan is in progress.",
        "responses": { "200": { "description": "JSON array of SSID, RSSI (dBm), and auth mode" } }
      }
    },
    "/api/wifi/scan": {
      "get": {
        "tags": ["Wi-Fi"],
        "summary": "List cached nearby Wi-Fi networks (alias for /api/wifi/list)",
        "description": "Backward-compatible v1.0 alias for GET /api/wifi/list.",
        "responses": { "200": { "description": "JSON array of SSID, RSSI (dBm), and auth mode" } }
      },
      "post": {
        "tags": ["Wi-Fi"],
        "summary": "Trigger asynchronous live Wi-Fi scan (admin only)",
        "description": "Starts a background 2.4 GHz RF scan (works in both LAN STA and standalone AP+STA mode) on a dedicated worker thread and returns immediately — this endpoint never blocks. Returns 202 if a new scan was started, or 200 if one is already in progress; the body reports the current cached list and a \"scanning\" flag. Poll GET /api/wifi or GET /api/wifi/list until \"scanning\" is false to read the updated results. Requires the admin role; a non-admin caller receives 403.",
        "responses": {
          "202": { "description": "Scan started; body contains cached networks plus a \"scanning\": true flag" },
          "200": { "description": "A scan was already running; body contains cached networks plus a \"scanning\": true flag" }
        }
      }
    },
    "/api/ap-auth": {
      "post": {
        "tags": ["Wi-Fi"],
        "summary": "Rotate fallback AP WPA2 passphrase (admin only)",
        "description": "Updates the WPA2-Personal passphrase for the locked fallback AP (motor-setup, 8..63 printable ASCII chars) and returns the Wi-Fi QR string for writing down or printing an enclosure label. Requires the admin role; a non-admin caller receives 403.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "ap_pass": { "type": "string", "minLength": 8, "maxLength": 63 }
                },
                "required": ["ap_pass"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "AP passphrase updated; Wi-Fi QR payload returned" },
          "400": { "description": "Passphrase outside 8..63 printable ASCII range" }
        }
      }
    },
    "/update": {
      "post": {
        "tags": ["Firmware & System"],
        "summary": "Upload raw firmware.bin for A/B OTA (admin only)",
        "description": "Streams raw ESP32 app image into the inactive OTA slot and reboots with automatic rollback protection. Requires the admin role; a non-admin caller receives 403.",
        "requestBody": {
          "required": true,
          "content": {
            "application/octet-stream": {
              "schema": { "type": "string", "format": "binary" }
            }
          }
        },
        "responses": {
          "200": { "description": "OTA verified; rebooting into new A/B slot" },
          "400": { "description": "Image too small" },
          "401": { "description": "Basic Auth required" },
          "500": { "description": "OTA flash or verification failed" }
        }
      }
    },
    "/api/reboot": {
      "post": {
        "tags": ["Firmware & System"],
        "summary": "Safe stop and reboot (admin only)",
        "description": "Requires the admin role; a non-admin caller receives 403.",
        "responses": { "200": { "description": "Reboot scheduled" }, "403": { "description": "Admin role required" } }
      }
    },
    "/api/factory-reset": {
      "post": {
        "tags": ["Firmware & System"],
        "summary": "Erase NVS settings and reboot into locked motor-setup WPA2 AP (admin only)",
        "description": "Requires the admin role; a non-admin caller receives 403.",
        "responses": { "200": { "description": "Factory reset scheduled" }, "403": { "description": "Admin role required" } }
      }
    },
    "/api/users": {
      "post": {
        "tags": ["Users"],
        "summary": "Add a user account (admin only)",
        "description": "Adds a user account. Device is limited to 10 accounts total; usernames are unique, at most 32 characters ([A-Za-z0-9_.-]), passwords at most 128 characters. Requires the admin role; a non-admin caller receives 403.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "username": { "type": "string", "maxLength": 32 },
                  "password": { "type": "string", "maxLength": 128 },
                  "role": { "type": "string", "enum": ["admin", "user"] }
                },
                "required": ["username", "password", "role"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "User added; CommandAcknowledgement shape" },
          "400": { "description": "Validation failed (limit, duplicate, length, or charset)" },
          "403": { "description": "Admin role required" }
        }
      }
    },
    "/api/users/delete": {
      "post": {
        "tags": ["Users"],
        "summary": "Delete a user account (admin only)",
        "description": "Deletes the named user account. An admin cannot delete their own account, and the last remaining admin account cannot be deleted. Requires the admin role.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "username": { "type": "string", "maxLength": 32 }
                },
                "required": ["username"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "User deleted" },
          "400": { "description": "Unknown user, self-delete, or last-admin protection" },
          "403": { "description": "Admin role required" }
        }
      }
    },
    "/api/users/reset": {
      "post": {
        "tags": ["Users"],
        "summary": "Reset a user's password (admin only)",
        "description": "Sets a new password for the named user without knowing the old one. Resets of an admin password clear the default-credential warning. Requires the admin role.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "username": { "type": "string", "maxLength": 32 },
                  "password": { "type": "string", "maxLength": 128 }
                },
                "required": ["username", "password"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "Password reset" },
          "400": { "description": "Unknown user or password validation failed" },
          "403": { "description": "Admin role required" }
        }
      }
    },
    "/api/password": {
      "post": {
        "tags": ["Users"],
        "summary": "Change own password (any role)",
        "description": "Sets a new password for the authenticated caller; identity comes from the Basic credentials, not a form field. Available to admin and user roles. An admin password change clears the default-credential warning.",
        "requestBody": {
          "required": true,
          "content": {
            "application/x-www-form-urlencoded": {
              "schema": {
                "type": "object",
                "properties": {
                  "new_password": { "type": "string", "maxLength": 128 }
                },
                "required": ["new_password"]
              }
            }
          }
        },
        "responses": {
          "200": { "description": "Password changed" },
          "400": { "description": "Password validation failed" }
        }
      }
    }
  }
}"##;

/// Self-contained, zero-CDN Swagger / OpenAPI explorer UI served at GET /docs and GET /swagger
/// (404 for every request while the `docs_en` configuration flag is off).
pub const SWAGGER_HTML: &str = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>API Docs (Swagger) · Projector Screen</title>
<style>
:root{color-scheme:light dark;--bg:#f5f6f8;--card:#fff;--fg:#181c20;--muted:#5b6470;--bdr:#d8dee6;--pri:#0f62fe;--get:#0b7a44;--post:#0f62fe;--pub:#198038;--auth:#b28600;--err:#da1e28}
@media(prefers-color-scheme:dark){:root{--bg:#101418;--card:#181e24;--fg:#e7edf4;--muted:#98a4b2;--bdr:#2a333d;--pri:#6aa2ff;--get:#42be65;--post:#6aa2ff;--pub:#42be65;--auth:#f1c21b;--err:#ff5555}}
*{box-sizing:border-box}
body{margin:0 auto;max-width:860px;padding:1rem;font-family:system-ui,-apple-system,sans-serif;background:var(--bg);color:var(--fg);line-height:1.45}
nav{display:flex;justify-content:space-between;align-items:center;border-bottom:1px solid var(--bdr);padding-bottom:.6rem;margin-bottom:1rem}
nav a{color:var(--pri);text-decoration:none;font-weight:600;margin-left:1rem}
.hdr{background:var(--card);border:1px solid var(--bdr);border-radius:8px;padding:1rem;margin-bottom:1rem}
.hdr h2{margin:0 0 .3rem 0}.muted{color:var(--muted);font-size:.88rem}
.tag{margin:1.2rem 0 .5rem 0;font-size:1.05rem;font-weight:700;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
details.op{background:var(--card);border:1px solid var(--bdr);border-radius:8px;margin-bottom:.6rem;overflow:hidden}
details.op>summary{display:flex;align-items:center;gap:.6rem;padding:.65rem .85rem;cursor:pointer;list-style:none}
details.op>summary::-webkit-details-marker{display:none}
.m{font-size:.75rem;font-weight:700;padding:.2rem .5rem;border-radius:4px;color:#fff;min-width:3.4rem;text-align:center;text-transform:uppercase}
.m-get{background:var(--get)}.m-post{background:var(--post)}
.path{font-family:ui-monospace,monospace;font-weight:600;font-size:.95rem}
.sum{color:var(--muted);font-size:.88rem;margin-left:auto;text-align:right}
.badge{font-size:.7rem;font-weight:700;padding:.15rem .45rem;border-radius:4px;border:1px solid currentColor}
.b-pub{color:var(--pub)}.b-auth{color:var(--auth)}
.body{border-top:1px solid var(--bdr);padding:.85rem}
.row{display:flex;gap:.5rem;align-items:center;flex-wrap:wrap;margin-top:.6rem}
input[type=text],input[type=file]{padding:.45rem .6rem;border:1px solid var(--bdr);border-radius:4px;background:var(--bg);color:var(--fg);font-family:ui-monospace,monospace;font-size:.85rem;flex:1;min-width:180px}
button{padding:.48rem .9rem;border-radius:5px;border:0;background:var(--pri);color:#fff;font-weight:600;cursor:pointer}
button.danger{background:var(--err)}
pre{background:var(--bg);border:1px solid var(--bdr);border-radius:6px;padding:.65rem;overflow:auto;font-size:.82rem;margin:.6rem 0 0 0;white-space:pre-wrap;word-break:break-word}
</style>
</head>
<body>
<nav>
  <strong>Projector Screen · OpenAPI</strong>
  <div><a href="/">Control</a><a href="/settings">Settings</a><a href="/docs">API</a></div>
</nav>
<div class="hdr">
  <h2 id="title">OpenAPI 3.0.3</h2>
  <div id="desc" class="muted">Loading specification...</div>
  <div class="row">
    <a href="/openapi.json" target="_blank" style="color:var(--pri);font-weight:600;text-decoration:none">Download /openapi.json</a>
    <span class="muted">· Offline self-contained Swagger explorer (uses your active Basic Auth session)</span>
  </div>
</div>
<div id="ops"></div>
<script>
async function load() {
  const r = await fetch('/openapi.json', { cache: 'no-store' });
  const spec = await r.json();
  document.getElementById('title').textContent = spec.info.title + ' v' + spec.info.version;
  document.getElementById('desc').textContent = spec.info.description;
  const groups = {};
  for (const [path, methods] of Object.entries(spec.paths)) {
    for (const [method, op] of Object.entries(methods)) {
      const tag = (op.tags && op.tags[0]) || 'General';
      (groups[tag] ||= []).push({ path, method: method.toUpperCase(), op });
    }
  }
  const root = document.getElementById('ops');
  for (const [tag, items] of Object.entries(groups)) {
    const h = document.createElement('div');
    h.className = 'tag';
    h.textContent = tag;
    root.appendChild(h);
    for (const item of items) {
      const isPub = Array.isArray(item.op.security) && item.op.security.length === 0;
      const d = document.createElement('details');
      d.className = 'op';
      const isBin = item.op.requestBody?.content?.['application/octet-stream'];
      const isForm = item.op.requestBody?.content?.['application/x-www-form-urlencoded'];
      const danger = item.path === '/api/factory-reset' || item.path === '/api/reboot';
      d.innerHTML =
        `<summary>` +
          `<span class="m m-${item.method.toLowerCase()}">${item.method}</span>` +
          `<span class="path">${item.path}</span>` +
          `<span class="badge ${isPub ? 'b-pub' : 'b-auth'}">${isPub ? 'PUBLIC' : 'BASIC AUTH'}</span>` +
          `<span class="sum">${item.op.summary || ''}</span>` +
        `</summary>` +
        `<div class="body">` +
          `<div class="muted">${item.op.description || item.op.summary || ''}</div>` +
          `<div class="row">` +
            (isForm ? `<input type="text" class="inp" placeholder="${item.path === '/api/test' ? 'target=led' : 'cmd=stop'}">` : '') +
            (isBin ? `<input type="file" class="finp" accept=".bin">` : '') +
            `<button type="button" class="exec ${danger ? 'danger' : ''}">Execute ${item.method}</button>` +
          `</div>` +
          `<pre class="out" style="display:none"></pre>` +
        `</div>`;
      d.querySelector('.exec').onclick = async () => {
        if (danger && !confirm('Execute ' + item.method + ' ' + item.path + '?')) return;
        const out = d.querySelector('.out');
        out.style.display = 'block';
        out.textContent = 'Running...';
        try {
          const opts = { method: item.method, cache: 'no-store' };
          if (isForm) {
            opts.headers = { 'Content-Type': 'application/x-www-form-urlencoded' };
            opts.body = d.querySelector('.inp').value;
          } else if (isBin) {
            const f = d.querySelector('.finp').files[0];
            if (!f) { out.textContent = 'Select firmware.bin first.'; return; }
            opts.body = f;
          }
          const resp = await fetch(item.path, opts);
          let txt = await resp.text();
          try { txt = JSON.stringify(JSON.parse(txt), null, 2); } catch (_) {}
          out.textContent = 'HTTP ' + resp.status + ' ' + resp.statusText + '\n' + txt;
        } catch (e) {
          out.textContent = 'Error: ' + e;
        }
      };
      root.appendChild(d);
    }
  }
}
load();
</script>
</body>
</html>"#;
