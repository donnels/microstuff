//! Web UI HTML/CSS templates and JSON payload builders for `screen-fw`.

use crate::config::{AppConfig, AP_SSID, DEFAULT_HOSTNAME};
pub use crate::http_util::html_escape;
use crate::lock::MutexExt;
pub use crate::responses::json_escape;
use crate::web::{ScannedNetwork, SharedState};
use std::sync::atomic::Ordering;

fn mqtt_status_label(cfg: &AppConfig, mqtt_up: bool) -> &'static str {
    if !cfg.mqtt_enabled {
        "disabled"
    } else if mqtt_up {
        if cfg.mqtt_tls { "connected (TLS)" } else { "connected" }
    } else {
        "offline"
    }
}

pub fn health_json(state: &SharedState) -> String {
    let st_det = state.motion.lock_ok().state().detailed_name();
    let cfg = state.cfg.lock_ok().clone();
    let slot = state.ota_slot.lock_ok().clone();
    let ap = state.ap_mode.load(Ordering::Relaxed);
    let wifi = state.wifi_up.load(Ordering::Relaxed);
    let oled = state.oled_present.load(Ordering::Relaxed);
    let mqtt_str = mqtt_status_label(&cfg, state.mqtt_up.load(Ordering::Relaxed));
    let uptime_s = state.uptime_ms() / 1000;
    let fault = state.relay_fault.lock_ok().clone();
    let ota_confirmed = state.ota_confirmed.load(Ordering::Relaxed);
    let ok = fault.is_none() && ota_confirmed;
    let fault_json = fault
        .map(|s| format!("\"{}\"", json_escape(&s)))
        .unwrap_or_else(|| "null".into());
    format!(
        "{{\"ok\":{ok},\"fault\":{fault_json},\"ota_confirmed\":{ota_confirmed},\"firmware_sha256\":\"{}\",\"state\":\"{st_det}\",\"hostname\":\"{DEFAULT_HOSTNAME}.local\",\"ota_slot\":\"{}\",\"uptime_s\":{uptime_s},\
\"ap_mode\":{ap},\"wifi\":{wifi},\"mqtt\":\"{mqtt_str}\",\"oled\":{oled}}}",
        state.firmware_sha256,
        json_escape(&slot)
    )
}

pub fn status_json(state: &SharedState) -> String {
    let now = state.uptime_ms();
    let (st_det, st_mqtt, rem, timing) = {
        let mc = state.motion.lock_ok();
        (
            mc.state().detailed_name(),
            mc.state().mqtt_name(),
            mc.remaining_ms(now),
            mc.config(),
        )
    };
    let cfg = state.cfg.lock_ok().clone();
    let ev = state.last_event.lock_ok().clone();
    let ip = state.ip_str.lock_ok().clone();
    let slot = state.ota_slot.lock_ok().clone();
    let ap = state.ap_mode.load(Ordering::Relaxed);
    let test_str = state
        .active_test
        .lock_ok()
        .map(|t| t.kind.as_str())
        .unwrap_or("none");
    let mqtt_str = mqtt_status_label(&cfg, state.mqtt_up.load(Ordering::Relaxed));
    let fault = state.relay_fault.lock_ok().clone();
    let fault_json = fault
        .map(|s| format!("\"{}\"", json_escape(&s)))
        .unwrap_or_else(|| "null".into());
    // Rolling-window allowances after pruning (jog/min, jog/day, travel/hour).
    let (jog_min_left, jog_day_left, travel_hour_left) = state.rate.lock_ok().remaining(now);

    format!(
        "{{\"fault\":{fault_json},\"firmware_sha256\":\"{}\",\"state\":\"{st_det}\",\"mqtt_state\":\"{st_mqtt}\",\"remaining_ms\":{rem},\
\"last_event\":\"{}\",\"ap_mode\":{ap},\"ap_locked\":true,\"ip\":\"{}\",\"mqtt\":\"{mqtt_str}\",\
\"up_max_s\":{},\"down_max_s\":{},\"jog_ms\":{},\"invert_dir\":{},\
\"oled\":{},\"auth_changed\":{},\"ap_pass_changed\":{},\"ota_slot\":\"{}\",\"uptime_s\":{},\"test_active\":\"{test_str}\",\
\"rate\":{{\"jog_per_min_left\":{},\"jog_per_day_left\":{},\"travel_per_hour_left\":{}}}}}",
        state.firmware_sha256,
        json_escape(&ev),
        json_escape(&ip),
        timing.up_max_s,
        timing.down_max_s,
        timing.jog_ms,
        timing.invert_dir,
        state.oled_present.load(Ordering::Relaxed),
        cfg.auth_changed,
        cfg.ap_pass_changed,
        json_escape(&slot),
        now / 1000,
        jog_min_left,
        jog_day_left,
        travel_hour_left,
    )
}

pub fn networks_json(list: &[ScannedNetwork], scanning: bool) -> String {
    let mut items = Vec::with_capacity(list.len());
    for n in list {
        items.push(format!(
            "{{\"ssid\":\"{}\",\"rssi\":{},\"auth\":\"{}\"}}",
            json_escape(&n.ssid),
            n.rssi,
            json_escape(&n.auth)
        ));
    }
    format!(
        "{{\"count\":{},\"networks\":[{}],\"scanning\":{scanning}}}",
        list.len(),
        items.join(",")
    )
}

const CSS: &str = r#"<style>
:root{color-scheme:light dark;--bg:#f5f6f8;--card:#fff;--fg:#181c20;--muted:#5b6470;--bdr:#d8dee6;--pri:#0f62fe;--stop:#da1e28;--warn:#fff3cd;--warnb:#e0a800}
@media(prefers-color-scheme:dark){:root{--bg:#101418;--card:#181e24;--fg:#e7edf4;--muted:#98a4b2;--bdr:#2a333d;--pri:#6aa2ff;--stop:#ff5555;--warn:#332800;--warnb:#b38600}}
*{box-sizing:border-box}body{margin:0 auto;max-width:740px;padding:1rem;font-family:system-ui,-apple-system,sans-serif;background:var(--bg);color:var(--fg);line-height:1.45}
nav{display:flex;justify-content:space-between;align-items:center;border-bottom:1px solid var(--bdr);padding-bottom:.6rem;margin-bottom:1rem}
nav a{color:var(--pri);text-decoration:none;font-weight:600;margin-left:1rem}
.card{background:var(--card);border:1px solid var(--bdr);border-radius:8px;padding:1rem;margin-bottom:1rem}
.warn{background:var(--warn);border:1px solid var(--warnb);border-radius:8px;padding:.75rem;margin-bottom:1rem;font-size:.9rem}
.btns{display:grid;grid-template-columns:repeat(3,1fr);gap:.6rem;margin-bottom:.6rem}
.btns2{display:grid;grid-template-columns:repeat(2,1fr);gap:.6rem}
button{padding:.9rem .6rem;border-radius:6px;border:1px solid var(--bdr);background:var(--pri);color:#fff;font-size:1rem;font-weight:600;cursor:pointer}
button.stop{background:var(--stop)}button.sec{background:var(--card);color:var(--fg)}
label{display:block;font-size:.85rem;color:var(--muted);margin-top:.6rem}
input[type=text],input[type=password],input[type=number],textarea{width:100%;padding:.5rem;margin-top:.2rem;border:1px solid var(--bdr);border-radius:4px;background:var(--bg);color:var(--fg);font-family:inherit}
textarea{font-family:ui-monospace,monospace;font-size:.8rem}
.row{display:grid;grid-template-columns:1fr 1fr;gap:.75rem}
.chk{display:flex;align-items:center;gap:.5rem;margin-top:.7rem;color:var(--fg)}
.stat{font-size:1.45rem;font-weight:700}.muted{color:var(--muted);font-size:.85rem}
</style>"#;

pub fn render_control_page(
    ap_mode: bool,
    auth_changed: bool,
    ap_pass_changed: bool,
    caller: &str,
    role: crate::users::Role,
) -> String {
    // Admin affordances (Settings/API nav links) are hidden for the user role
    // rather than shown to 403 — per the UX audit a user never hits a 403 page.
    let admin_links = if role == crate::users::Role::Admin {
        "<a href='/settings'>Settings</a><a href='/docs'>API</a>"
    } else {
        ""
    };
    let banner = if ap_mode {
        format!("<div class='warn'><strong>Locked standalone AP mode ({AP_SSID} · WPA2):</strong> Works without LAN Wi-Fi. Drive the screen directly here, or join a Wi-Fi network in <a href='/settings'>Settings</a>.</div>")
    } else if !auth_changed || !ap_pass_changed {
        "<div class='warn'><strong>Default credentials active:</strong> Rotate BOTH serial-default passwords (admin and user, printed on the enclosure label) in <a href='/settings'>Settings</a> — write down or print a label/QR for the enclosure side.</div>".to_string()
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Projector Screen</title>{CSS}</head>\
<body><nav><strong>Projector Screen (Rust)</strong> <span class='muted'>&middot; {} ({})</span><div><a href='/'>Control</a>{admin_links}</div></nav>{banner}\
<div class='card'><div class='muted'>Commanded State (physical limit switches &amp; manual toggles are unobserved)</div>\
<div class='stat' id='st'>--</div><div class='muted' id='meta'>loading...</div></div>\
<div class='card'><div class='btns'>\
<button onclick=\"cmd('up')\">UP</button>\
<button class='stop' onclick=\"cmd('stop')\">STOP</button>\
<button onclick=\"cmd('down')\">DOWN</button>\
</div><div class='btns2'>\
<button class='sec' onclick=\"cmd('jog_up')\">JOG UP</button>\
<button class='sec' onclick=\"cmd('jog_down')\">JOG DOWN</button>\
</div><div class='muted' id='cmdmsg'></div></div>\
<script>\
async function cmd(c){{const m=document.getElementById('cmdmsg');try{{const r=await fetch('/api/command',{{method:'POST',headers:{{'Content-Type':'application/x-www-form-urlencoded'}},body:'cmd='+encodeURIComponent(c)}});const d=await r.json();m.textContent=r.ok&&d.accepted?'Queued '+d.command:'Rejected: '+(d.error||'HTTP '+r.status);}}catch(e){{m.textContent='Command error: '+e.message;}}poll();}}\
async function poll(){{try{{const r=await fetch('/api/status',{{cache:'no-store'}});const d=await r.json();\
document.getElementById('st').textContent=d.fault?'FAULT (motion inhibited)':d.state+(d.remaining_ms>0?' ('+(d.remaining_ms/1000).toFixed(1)+'s)':'');\
document.getElementById('meta').textContent=(d.fault?'Fault: '+d.fault+' | ':'')+'Last: '+d.last_event+' | '+(d.ap_mode?'AP ':'STA ')+d.ip+' | MQTT: '+d.mqtt+' | Up/Dn: '+d.up_max_s+'s/'+d.down_max_s+'s | Jog: '+d.jog_ms+'ms | Invert: '+(d.invert_dir?'ON':'OFF')+' | OLED: '+(d.oled?'YES':'NO')+' | Slot: '+d.ota_slot;\
}}catch(e){{document.getElementById('meta').textContent='Status error: '+e.message;}}}}poll();setInterval(poll,1000);\
</script></body></html>",
        html_escape(caller),
        role.as_str(),
    )
}

pub fn render_settings_page(c: &AppConfig, nets: &[ScannedNetwork], caller: &str) -> String {
    let mut net_btns = String::new();
    for n in nets {
        let esc = html_escape(&n.ssid);
        net_btns.push_str(&format!(
            "<button type='button' class='sec' style='text-align:left;padding:.5rem .7rem;font-size:.9rem' data-ssid='{esc}' onclick='pickWifi(this.dataset.ssid)'><strong>{esc}</strong> <span class='muted'>({} dBm · {})</span></button>",
            n.rssi,
            html_escape(&n.auth)
        ));
    }
    if net_btns.is_empty() {
        net_btns.push_str("<span class='muted'>No cached networks yet — click Scan Networks.</span>");
    }
    let inv_chk = if c.timing.invert_dir { " checked" } else { "" };
    let mqtt_chk = if c.mqtt_enabled { " checked" } else { "" };
    let tls_chk = if c.mqtt_tls { " checked" } else { "" };
    let docs_chk = if c.docs_enabled { " checked" } else { "" };
    let mdns_chk = if c.mdns_enabled { " checked" } else { "" };
    // User management list: username + role only, never passwords.
    let mut user_rows = String::new();
    for u in &c.users {
        let esc = html_escape(&u.username);
        user_rows.push_str(&format!(
            "<div class='row' style='justify-content:space-between;align-items:center'><span><strong>{esc}</strong> <span class='muted'>({})</span></span><span><button type='button' class='sec' onclick=\"resetUser('{esc}')\">Reset PW</button> <button type='button' class='stop' onclick=\"deleteUser('{esc}')\">Delete</button></span></div>",
            u.role.as_str()
        ));
    }
    let ap_status = if c.ap_pass_changed {
        "Custom WPA2 passphrase set"
    } else {
        "Default factory WPA2 passphrase active — rotate before mounting"
    };
    format!(
        "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Settings · Projector Screen</title>{CSS}</head>\
<body><nav><strong>Settings</strong><div><a href='/'>Control</a><a href='/settings'>Settings</a><a href='/docs'>API</a></div></nav>\
<div class='card'><h3>Wi-Fi (leave blank to stay in standalone AP mode)</h3>\
<div style='display:flex;justify-content:space-between;align-items:center;margin-bottom:.5rem'>\
<span class='muted'>Available Networks (click to fill SSID)</span>\
<button type='button' class='sec' style='padding:.35rem .7rem;font-size:.85rem' onclick='scanWifi()'>Scan Networks</button></div>\
<div id='wifilist' style='display:grid;gap:.4rem;margin-bottom:.8rem'>{net_btns}</div>\
<form method='POST' action='/api/wifi'>\
<label>SSID<input id='wifi_ssid' name='ssid' type='text' value='{}'></label>\
<label>Password (blank keeps existing)<input id='wifi_pass' name='pass' type='password' autocomplete='new-password'></label>\
<div class='btns2' style='margin-top:.8rem'><button type='submit'>Save Wi-Fi &amp; Reboot</button>\
<button type='submit' class='sec' name='clear_wifi' value='1'>Use Standalone AP</button></div></form></div>\
<div class='card'><h3>Motor Timing &amp; Wiring</h3><form method='POST' action='/api/settings'>\
<div class='row'><label>Up Max Time (5-120 s)<input name='up_max_s' type='number' min='5' max='120' value='{}'></label>\
<label>Down Max Time (5-120 s)<input name='down_max_s' type='number' min='5' max='120' value='{}'></label></div>\
<label>Jog Pulse (100-5000 ms)<input name='jog_ms' type='number' min='100' max='5000' value='{}'></label>\
<label class='chk'><input name='invert_dir' type='checkbox' value='1'{inv_chk}> Invert direction relay (use if 220V Up/Down wires are swapped)</label>\
<h3 style='margin-top:1.1rem'>MQTT / MQTTS (Optional)</h3>\
<label class='chk'><input name='mqtt_en' type='checkbox' value='1'{mqtt_chk}> Enable MQTT client</label>\
<label class='chk'><input name='mqtt_tls' type='checkbox' value='1'{tls_chk}> Use TLS (MQTTS, typically port 8883)</label>\
<div class='row'><label>Broker Host / IP<input name='mqtt_host' type='text' value='{}'></label>\
<label>Port<input name='mqtt_port' type='number' min='1' max='65535' value='{}'></label></div>\
<div class='row'><label>MQTT User<input name='mqtt_user' type='text' value='{}'></label>\
<label>MQTT Password (blank keeps existing)<input name='mqtt_pass' type='password' autocomplete='new-password'></label></div>\
<label>Topic Prefix<input name='mqtt_prefix' type='text' value='{}'></label>\
<label>Custom CA Certificate PEM (optional for MQTTS; blank uses public CA bundle)<textarea name='mqtt_ca' rows='4'>{}</textarea></label>\
<h3 style='margin-top:1.1rem'>Services</h3>\
<label class='chk'><input name='docs_en' type='checkbox' value='1'{docs_chk}> Serve API docs (/docs, /swagger, /openapi.json) — applies immediately; off returns 404</label>\
<label class='chk'><input name='mdns_en' type='checkbox' value='1'{mdns_chk}> Advertise mDNS (projector-screen.local) — applies after reboot</label>\
<div style='margin-top:.8rem'><button type='submit'>Save Settings (reboots if MQTT changed)</button></div></form></div>\
<div class='card'><h3>Users (Max 10 &mdash; admin configures, user controls)</h3>\
{user_rows}\
<div class='row' style='margin-top:.6rem'><label>Username<input id='nu_name' type='text' maxlength='32'></label>\
<label>Password<input id='nu_pass' type='password'></label>\
<label>Role<select id='nu_role'><option value='user'>user</option><option value='admin'>admin</option></select></label></div>\
<button type='button' onclick='addUser()'>Add User</button> <span id='umsg' class='muted'></span></div>\
<div class='card'><h3>My Password (signed in as {caller})</h3>\
<label>New Password<input id='mypw' type='password'></label>\
<button type='button' onclick='changeMyPassword()'>Change My Password</button> <span id='pmsg' class='muted'></span></div>\
<div class='card'><h3>Locked Fallback AP (WPA2) &amp; Enclosure Label</h3>\
<p class='muted'>SSID: <code>{AP_SSID}</code> · Security: <strong>WPA2-Personal</strong> ({ap_status}). Never fails open. Write down the passphrase or print a Wi-Fi QR label (<code>WIFI:T:WPA;S:{AP_SSID};P:&lt;passphrase&gt;;;</code>) for the enclosure side.</p>\
<form method='POST' action='/api/ap-auth'>\
<label>New Fallback AP Passphrase (8–63 ASCII chars)<input name='ap_pass' type='password' minlength='8' maxlength='63' autocomplete='new-password' required></label>\
<div style='margin-top:.8rem'><button type='submit'>Update AP Passphrase</button></div></form></div>\
<div class='card'><h3>Hardware Self-Test (Safe: Relay 1 Power Stays OFF)</h3>\
<p class='muted'>Verify onboard LED, WS2812 NeoPixel, optional I2C OLED, or dry-click Direction Relay 2 without energizing the motor.</p>\
<div class='btns'>\
<button class='sec' type='button' onclick=\"runTest('led')\">Test LED</button>\
<button class='sec' type='button' onclick=\"runTest('neopixel')\">Test NeoPixel</button>\
<button class='sec' type='button' onclick=\"runTest('oled')\">Test OLED</button>\
</div><div class='btns2'>\
<button class='sec' type='button' onclick=\"runTest('relay_dir')\">Test Dir Relay</button>\
<button type='button' onclick=\"runTest('all')\">Test All</button>\
</div><div id='testmsg' class='muted' style='margin-top:.5rem'></div></div>\
<div class='card'><h3>A/B Firmware Update (OTA with Auto-Rollback)</h3>\
<p class='muted'>Upload raw <code>firmware.bin</code>. The bootloader rolls back automatically if the new image fails to start.</p>\
<input id='fw' type='file' accept='.bin'>\
<div style='margin-top:.6rem'><button type='button' onclick='doOta()'>Upload &amp; Flash OTA</button> <span id='otamsg' class='muted'></span></div>\
<div class='btns2' style='margin-top:1rem'>\
<form method='POST' action='/api/reboot'><button class='sec' type='submit'>Reboot</button></form>\
<form method='POST' action='/api/factory-reset' onsubmit=\"return confirm('Erase all settings and reboot into motor-setup AP?')\"><button class='stop' type='submit'>Factory Reset</button></form>\
</div></div>\
<script>async function doOta(){{const f=document.getElementById('fw').files[0];if(!f)return;\
const m=document.getElementById('otamsg');m.textContent='Uploading '+f.size+' bytes...';\
const r=await fetch('/update',{{method:'POST',body:f}});m.textContent=await r.text();}}\
async function runTest(t){{const m=document.getElementById('testmsg');m.textContent='Running '+t+'...';\
const r=await fetch('/api/test/'+encodeURIComponent(t),{{method:'POST'}});m.textContent=await r.text();}}\
function pickWifi(s){{document.getElementById('wifi_ssid').value=s;document.getElementById('wifi_pass').focus();}}\
async function scanWifi(){{const box=document.getElementById('wifilist');box.innerHTML='<span class=\"muted\">Scanning nearby Wi-Fi networks...</span>';\
try{{const r=await fetch('/api/wifi/scan',{{method:'POST'}});const d=await r.json();box.innerHTML='';\
if(!d.networks||!d.networks.length){{box.innerHTML='<span class=\"muted\">No networks found.</span>';}}\
for(const n of d.networks){{const b=document.createElement('button');b.type='button';b.className='sec';\
b.style='text-align:left;padding:.5rem .7rem;font-size:.9rem';b.onclick=()=>pickWifi(n.ssid);\
const st=document.createElement('strong');st.textContent=n.ssid;b.appendChild(st);\
const sp=document.createElement('span');sp.className='muted';sp.textContent=' ('+n.rssi+' dBm · '+n.auth+')';b.appendChild(sp);box.appendChild(b);}}\
if(d.scanning){{const n=document.createElement('span');n.className='muted';n.textContent='Live scan running - click Scan Networks again in a few seconds for fresh results.';box.appendChild(n);}}}}catch(e){{box.innerHTML='<span class=\"muted\">Scan failed: '+e+'</span>';}}}}\
async function postJson(path,data){{const r=await fetch(path,{{method:'POST',headers:{{'Content-Type':'application/x-www-form-urlencoded'}},body:new URLSearchParams(data)}});const d=await r.json().catch(()=>({{ok:false,error:'HTTP '+r.status}}));return d;}}\
async function addUser(){{const d=await postJson('/api/users',{{username:nu_name.value.trim(),password:nu_pass.value,role:nu_role.value}});if(d.ok){{location.reload();}}else{{document.getElementById('umsg').textContent='Error: '+(d.error||'failed');}}}}\
async function resetUser(u){{const p=prompt('New password for '+u);if(!p)return;const d=await postJson('/api/users/reset',{{username:u,password:p}});document.getElementById('umsg').textContent=d.ok?('Password updated for '+u):('Error: '+(d.error||'failed'));}}\
async function deleteUser(u){{if(!confirm('Delete user '+u+'?'))return;const d=await postJson('/api/users/delete',{{username:u}});if(d.ok){{location.reload();}}else{{document.getElementById('umsg').textContent='Error: '+(d.error||'failed');}}}}\
async function changeMyPassword(){{const pw=document.getElementById('mypw').value;const d=await postJson('/api/password',{{new_password:pw}});document.getElementById('pmsg').textContent=d.ok?'Password updated - please log in again.':('Error: '+(d.error||'failed'));}}\
</script>\
</body></html>",
        html_escape(&c.wifi_ssid),
        c.timing.up_max_s,
        c.timing.down_max_s,
        c.timing.jog_ms,
        html_escape(&c.mqtt_host),
        c.mqtt_port,
        html_escape(&c.mqtt_user),
        html_escape(&c.mqtt_prefix),
        html_escape(&c.mqtt_ca_pem),
    )
}

/// Settings-lite page for the `user` role: only the own-password form, so a
/// user hitting /settings gets something coherent instead of a 403. All
/// configuration remains admin-only (see `render_settings_page`).
pub fn render_user_settings_page(caller: &str) -> String {
    let esc = html_escape(caller);
    format!(
        "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Settings · Projector Screen</title>{CSS}</head>\
<body><nav><strong>Settings</strong> <span class='muted'>&middot; {esc} (user)</span><div><a href='/'>Control</a></div></nav>\
<div class='card'><h3>My Password</h3>\
<p class='muted'>Device configuration (Wi-Fi, MQTT, users) is managed by an admin account. You can change your own password here.</p>\
<label>New Password<input id='mypw' type='password'></label>\
<button type='button' onclick='changeMyPassword()'>Change My Password</button> <span id='pmsg' class='muted'></span></div>\
<script>\
async function postJson(path,data){{const r=await fetch(path,{{method:'POST',headers:{{'Content-Type':'application/x-www-form-urlencoded'}},body:new URLSearchParams(data)}});const d=await r.json().catch(()=>({{ok:false,error:'HTTP '+r.status}}));return d;}}\
async function changeMyPassword(){{const pw=document.getElementById('mypw').value;const d=await postJson('/api/password',{{new_password:pw}});document.getElementById('pmsg').textContent=d.ok?'Password updated - please log in again.':('Error: '+(d.error||'failed'));}}\
</script>\
</body></html>",
    )
}
