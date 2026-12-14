#!/usr/bin/env python3
"""Show Pi programmer status, SPARE UPS telemetry, serial state, and portal QR on Waveshare 2.13 e-paper."""

import argparse
import fcntl
import glob
import hashlib
import importlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request

sys.path.insert(0, "/usr/local/lib/pi-programmer")
from PIL import Image, ImageDraw, ImageFont

STATE = os.getenv("PROGRAMMER_EPD_STATE", "/var/lib/pi-programmer/epd-status.hash")
LOCK_PATH = os.getenv("PROGRAMMER_EPD_LOCK", "/run/pi-programmer-epd.lock")
HOST_STATUS_PATH = os.getenv("PROGRAMMER_HOST_STATUS", "/var/lib/pi-programmer/host-status.json")
SPARE_URL_ENV = os.getenv("SPARE_URL", "")
SPARE_CONFIG_PATH = "/etc/wainlux-pi/pi-health.toml"
SPARE_TOKEN_PATH = os.getenv("SPARE_TOKEN_PATH", "/etc/wainlux-pi/shutdown.token")
EPD_QR_INCLUDE_TOKEN = os.getenv("EPD_QR_INCLUDE_TOKEN", "1") != "0"
EPD_MODEL_DEFAULT = os.getenv("EPD_MODEL", "none")
EPD_ROTATE_DEFAULT = int(os.getenv("EPD_ROTATE", "0"))
EPD_SHUTDOWN_STYLE_DEFAULT = os.getenv("EPD_SHUTDOWN_STYLE", "warning").strip().lower()
SPARE_SHUTDOWN_MODE_PATH = os.getenv("SPARE_SHUTDOWN_MODE_PATH", "/run/spare-shutdown-mode")
# Shutdown screen draws inside the SPARE power-off window: skip network fetches and
# host-status bookkeeping by default (SPARE_SHUTDOWN_OFFLINE=0 restores live fetch).
SPARE_SHUTDOWN_OFFLINE = os.getenv("SPARE_SHUTDOWN_OFFLINE", "1") != "0"
EPD_ASSET_NAME = os.getenv("EPD_ASSET_NAME", "USB Data Logger")
EPD_ASSET_TYPE = os.getenv("EPD_ASSET_TYPE", "Type 5 v2")
EPD_ASSET_SERIAL = os.getenv("EPD_ASSET_SERIAL", "192717")
QR_URL_ENV = os.getenv("PROGRAMMER_QR_URL", "")
TITLE_OVERRIDE = os.getenv("PROGRAMMER_TITLE", "")
SSH_USER = os.getenv("PROGRAMMER_SSH_USER", "sean")
FONT_DIR = "/usr/share/fonts/truetype/dejavu/"


def _load_font(filename: str, size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    for base in (FONT_DIR, "/usr/share/fonts/TTF/", "/usr/share/fonts/dejavu/"):
        path = os.path.join(base, filename)
        if os.path.exists(path):
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


BODY = _load_font("DejaVuSansMono.ttf", 12)

SUPPORTED_MODELS = (
    "epd2in13",
    "epd2in13_V2",
    "epd2in13_V3",
    "epd2in13_V4",
    "epd2in13bc",
    "epd2in13b_V3",
    "epd2in13b_V4",
)

TRICOLOR_MODELS = {"epd2in13bc", "epd2in13b_V3", "epd2in13b_V4"}


def title_font(label: str, max_width: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    for size in (18, 16, 14, 12):
        font = _load_font("DejaVuSans-Bold.ttf", size)
        if font.getlength(label) <= max_width:
            return font
    return _load_font("DejaVuSans-Bold.ttf", 11)


def ip_address() -> str:
    try:
        proc = subprocess.run(
            ["ip", "-4", "-br", "addr", "show", "scope", "global"],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError:
        return "no network"
    for line in proc.stdout.strip().splitlines():
        fields = line.split(None, 2)
        if len(fields) == 3 and not fields[0].startswith(("docker", "br-", "veth")):
            return fields[2].split("/")[0]
    return "no network"


def cpu_temp_str() -> str:
    try:
        with open("/sys/class/thermal/thermal_zone0/temp", encoding="ascii") as fh:
            return f"{int(fh.read().strip()) // 1000}C"
    except OSError:
        return "n/a"


def uptime_str() -> str:
    try:
        with open("/proc/uptime", encoding="ascii") as fh:
            secs = int(float(fh.read().split()[0]))
        days, rem = divmod(secs, 86400)
        hours, rem = divmod(rem, 3600)
        mins = rem // 60
        if days:
            return f"{days}d {hours}h {mins}m"
        if hours:
            return f"{hours}h {mins}m"
        return f"{mins}m"
    except OSError:
        return "n/a"


def disk_pct() -> int:
    usage = shutil.disk_usage("/")
    return round(usage.used * 100 / usage.total) if usage.total else 0


def spare_candidate_urls() -> list[str]:
    urls: list[str] = []
    if SPARE_URL_ENV:
        urls.append(SPARE_URL_ENV)
    if os.path.exists(SPARE_CONFIG_PATH):
        try:
            with open(SPARE_CONFIG_PATH, encoding="utf-8") as fh:
                m = re.search(r'^\s*bind\s*=\s*"([^"]+)"', fh.read(), re.MULTILINE)
            if m:
                urls.append(f"http://{m.group(1)}/api/power")
        except OSError:
            pass
    for fallback in ("http://172.17.0.1:8093/api/power", "http://127.0.0.1:8093/api/power"):
        if fallback not in urls:
            urls.append(fallback)
    return urls


def fetch_spare() -> dict | None:
    for url in spare_candidate_urls():
        try:
            with urllib.request.urlopen(url, timeout=2) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except (OSError, ValueError, urllib.error.URLError):
            continue
    return None


def ups_thresholds(power: dict | None) -> tuple[float, float]:
    policy = (power or {}).get("shutdown_policy") or {}
    warn_pct = float(policy.get("warning_percent", 50.0))
    low_pct = float(policy.get("low_battery_percent", 30.0))
    return warn_pct, low_pct


def is_low_battery_warn(power: dict | None) -> bool:
    if not power or not power.get("available"):
        return False
    pct = power.get("battery_percent")
    if pct is None:
        return False
    warn_pct, _ = ups_thresholds(power)
    return float(pct) <= warn_pct


def ups_line(power: dict | None, low_warn: bool = False) -> str:
    if not power:
        return "ups spare-off"
    if not power.get("available"):
        return "ups n/a"
    pct = power.get("battery_percent")
    volts = power.get("battery_voltage_v")
    trend = power.get("charging_trend")
    if trend == "rising":
        prefix = "CHG"
    elif low_warn:
        prefix = "LOW!"
    else:
        prefix = "ups"
    if pct is not None and volts is not None:
        return f"{prefix} {pct:.0f}% {volts:.2f}V"
    if pct is not None:
        return f"{prefix} {pct:.0f}%"
    if volts is not None:
        return f"{prefix} {volts:.2f}V"
    return "ups ok"


def usb_serial_ports() -> list[str]:
    return [os.path.basename(p) for p in sorted(glob.glob("/dev/ttyUSB*") + glob.glob("/dev/ttyACM*"))]


def tool_version(candidates: list[str], args: list[str]) -> str | None:
    for path in candidates:
        bin_path = shutil.which(path) or (path if os.path.isfile(path) and os.access(path, os.X_OK) else None)
        if not bin_path:
            continue
        try:
            proc = subprocess.run([bin_path, *args], capture_output=True, text=True, timeout=5, check=False)
            out = (proc.stdout or proc.stderr).strip().splitlines()
            if out:
                return out[0][:48]
        except (OSError, subprocess.SubprocessError):
            continue
    return None


def write_host_status(payload: dict) -> None:
    status_dir = os.path.dirname(HOST_STATUS_PATH)
    if status_dir:
        os.makedirs(status_dir, exist_ok=True)
    tmp_path = f"{HOST_STATUS_PATH}.tmp"
    with open(tmp_path, "w", encoding="utf-8") as fh:
        json.dump(payload, fh, indent=2)
        fh.write("\n")
    os.chmod(tmp_path, 0o644)
    os.replace(tmp_path, HOST_STATUS_PATH)


def read_shutdown_token() -> str:
    if not EPD_QR_INCLUDE_TOKEN or not os.path.exists(SPARE_TOKEN_PATH):
        return ""
    try:
        with open(SPARE_TOKEN_PATH, encoding="ascii") as fh:
            return fh.read().strip()
    except OSError:
        return ""


# ISO/IEC 16388 Code 39 patterns: 9 elements (bar/space alternating), 'n'=narrow, 'w'=wide
CODE39_TABLE = {
    "0": "nnnwwnwnn", "1": "wnnwnnnnw", "2": "nnwwnnnnw", "3": "wnwwnnnnn",
    "4": "nnnwwnnnw", "5": "wnnwwnnnn", "6": "nnwwwnnnn", "7": "nnnwnnwnw",
    "8": "wnnwnnwnn", "9": "nnwwnnwnn", "A": "wnnnnwnnw", "B": "nnwnnwnnw",
    "C": "wnwnnwnnn", "D": "nnnnwwnnw", "E": "wnnnwwnnn", "F": "nnwnwwnnn",
    "G": "nnnnnwwnw", "H": "wnnnnwwnn", "I": "nnwnnwwnn", "J": "nnnnwwwnn",
    "K": "wnnnnnnww", "L": "nnwnnnnww", "M": "wnwnnnnwn", "N": "nnnnwnnww",
    "O": "wnnnwnnwn", "P": "nnwnwnnwn", "Q": "nnnnnnwww", "R": "wnnnnnwwn",
    "S": "nnwnnnwwn", "T": "nnnnwnwwn", "U": "wwnnnnnnw", "V": "nwwnnnnnw",
    "W": "wwwnnnnnn", "X": "nwnnwnnnw", "Y": "wwnnwnnnn", "Z": "nwwnwnnnn",
    "-": "nwnnnnwnw", ".": "wwnnnnwnn", " ": "nwwnnnwnn", "$": "nwnwnwnnn",
    "/": "nwnwnnnwn", "+": "nwnnnwnwn", "%": "nnnwnwnwn", "*": "nwnnwnwnn",
}


def encode_code39(text: str) -> list[tuple[bool, int]]:
    """Return list of (is_bar, units) for a Code 39 barcode with * start/stop sentinels."""
    cleaned = "".join(ch for ch in text.upper() if ch in CODE39_TABLE and ch != "*")
    if not cleaned:
        cleaned = "000000"
    full = f"*{cleaned}*"
    runs: list[tuple[bool, int]] = []
    for idx, ch in enumerate(full):
        pattern = CODE39_TABLE[ch]
        for elem_idx, width_ch in enumerate(pattern):
            is_bar = (elem_idx % 2) == 0
            units = 2 if width_ch == "w" else 1
            runs.append((is_bar, units))
        if idx < len(full) - 1:
            runs.append((False, 1))  # inter-character narrow space
    return runs


def render_airport_label(
    panel_w: int,
    panel_h: int,
    device_name: str = EPD_ASSET_NAME,
    device_type: str = EPD_ASSET_TYPE,
    serial: str = EPD_ASSET_SERIAL,
) -> Image.Image:
    """Render an airport-safe industrial asset/barcode label on a 1-bit e-paper canvas."""
    image = Image.new("1", (panel_w, panel_h), 255)
    draw = ImageDraw.Draw(image)

    # Crisp double outer frame
    draw.rectangle([(0, 0), (panel_w - 1, panel_h - 1)], outline=0)
    draw.rectangle([(2, 2), (panel_w - 3, panel_h - 3)], outline=0)

    # Top header banner (inverted industrial title bar)
    hdr_h = 24 if panel_h >= 115 else 20
    draw.rectangle([(2, 2), (panel_w - 3, 2 + hdr_h)], fill=0)
    hdr_font = _load_font("DejaVuSans-Bold.ttf", 14 if panel_h >= 115 else 12)
    badge_font = _load_font("DejaVuSansMono-Bold.ttf", 10)
    draw.text((8, 6 if panel_h >= 115 else 4), device_name.upper(), font=hdr_font, fill=255)
    badge = "5V DC"
    bw = int(badge_font.getlength(badge))
    draw.text((panel_w - bw - 8, 8 if panel_h >= 115 else 5), badge, font=badge_font, fill=255)

    # Specification block (Type / Rev + Serial # + compliance marks)
    spec_top = 2 + hdr_h + 3
    spec_bot = 62 if panel_h >= 115 else 52
    mono_bold = _load_font("DejaVuSansMono-Bold.ttf", 11)
    mono_sm = _load_font("DejaVuSansMono.ttf", 10)

    div_x = int(panel_w * 0.54)
    draw.line([(div_x, spec_top - 2), (div_x, spec_bot)], fill=0, width=1)
    draw.line([(2, spec_bot), (panel_w - 3, spec_bot)], fill=0, width=1)

    draw.text((8, spec_top + 1), f"TYPE: {device_type}", font=mono_bold, fill=0)
    draw.text((8, spec_top + 17), "CLASS: USB LOG", font=mono_sm, fill=0)

    draw.text((div_x + 7, spec_top + 1), f"SER# {serial}", font=mono_bold, fill=0)
    draw.text((div_x + 7, spec_top + 17), "CE  RoHS  FC", font=mono_sm, fill=0)

    # Scannable Code 39 barcode centered in lower panel
    runs = encode_code39(serial)
    total_units = sum(u for _, u in runs)
    avail_w = panel_w - 20  # quiet zones
    scale = 2 if (total_units * 2) <= avail_w else 1
    bar_w = total_units * scale
    x = (panel_w - bar_w) // 2
    bar_top = spec_bot + 5
    bar_bot = panel_h - 19
    for is_bar, units in runs:
        seg_w = units * scale
        if is_bar:
            draw.rectangle([(x, bar_top), (x + seg_w - 1, bar_bot)], fill=0)
        x += seg_w

    # Human-readable serial line centered beneath barcode
    hr_text = f"* {' '.join(serial.upper())} *"
    hr_w = int(mono_sm.getlength(hr_text))
    draw.text(((panel_w - hr_w) // 2, bar_bot + 3), hr_text, font=mono_sm, fill=0)
    return image


def warning_icon(size: int = 78) -> Image.Image:
    """Draw a high-contrast 1-bit warning triangle with exclamation mark."""
    img = Image.new("1", (size, size), 255)
    draw = ImageDraw.Draw(img)
    pad = 4
    top = (size // 2, pad)
    bl = (pad, size - pad - 2)
    br = (size - pad, size - pad - 2)

    # Filled black triangle with an inner white triangle for a bold 5 px border
    draw.polygon([top, br, bl], fill=0)
    inner_top = (size // 2, pad + 12)
    inner_bl = (pad + 10, size - pad - 8)
    inner_br = (size - pad - 10, size - pad - 8)
    draw.polygon([inner_top, inner_br, inner_bl], fill=255)

    # Exclamation bar and dot
    cx = size // 2
    bar_w = max(3, size // 18)
    draw.rectangle(
        [(cx - bar_w, pad + 26), (cx + bar_w, size - pad - 24)],
        fill=0,
    )
    dot_r = max(4, size // 16)
    dot_y = size - pad - 16
    draw.ellipse(
        [(cx - dot_r, dot_y - dot_r), (cx + dot_r, dot_y + dot_r)],
        fill=0,
    )
    return img


def qr_image(data: str) -> Image.Image:
    import qrcode

    for box_size in (3, 2):
        qr = qrcode.QRCode(
            error_correction=qrcode.constants.ERROR_CORRECT_L,
            box_size=box_size,
            border=1,
        )
        qr.add_data(data)
        qr.make(fit=True)
        img = qr.make_image(fill_color="black", back_color="white").convert("1")
        if img.width <= 104 and img.height <= 104:
            return img
    return img


def load_epd(model: str):
    if model not in SUPPORTED_MODELS:
        raise ValueError(f"Unsupported EPD_MODEL '{model}'. Supported: {', '.join(SUPPORTED_MODELS)}")
    mod = importlib.import_module(f"waveshare_epd.{model}")
    return mod.EPD()


def init_epd(epd, model: str) -> None:
    if model == "epd2in13":
        epd.init(epd.lut_full_update)
    elif model == "epd2in13_V2":
        epd.init(epd.FULL_UPDATE)
    else:
        epd.init()


def display_image(epd, model: str, image: Image.Image) -> None:
    if model in TRICOLOR_MODELS:
        blank_red = Image.new("1", image.size, 255)
        epd.display(epd.getbuffer(image), epd.getbuffer(blank_red))
    else:
        epd.display(epd.getbuffer(image))


def resolve_shutdown_style(cli_style: str | None, mode_path: str = SPARE_SHUTDOWN_MODE_PATH) -> str:
    """Resolve effective shutdown display style.

    Priority: explicit CLI flag > /run/spare-shutdown-mode ('airport') > EPD_SHUTDOWN_STYLE env ('warning').
    """
    if cli_style in ("airport", "warning"):
        return cli_style
    try:
        with open(mode_path, encoding="ascii") as fh:
            mode = fh.read().strip().lower()
            if mode == "airport":
                return "airport"
    except OSError:
        pass
    return EPD_SHUTDOWN_STYLE_DEFAULT if EPD_SHUTDOWN_STYLE_DEFAULT in ("airport", "warning") else "warning"


def commit_panel(epd, model: str, image: Image.Image, digest: str, preview_path: str) -> None:
    """Write preview PNG or push 1-bit frame to Waveshare e-paper and persist state hash."""
    if preview_path:
        image.save(preview_path)
        return
    init_epd(epd, model)
    display_image(epd, model, image)
    epd.sleep()
    state_dir = os.path.dirname(STATE)
    if state_dir:
        os.makedirs(state_dir, exist_ok=True)
    with open(STATE, "w", encoding="ascii") as fh:
        fh.write(digest)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Refresh Pi programmer e-paper status display.")
    parser.add_argument("--force", action="store_true", help="Redraw even if content hash matches.")
    parser.add_argument("--shutdown", action="store_true", help="Render shutdown screen (replaces QR).")
    parser.add_argument(
        "--shutdown-style",
        default=None,
        choices=("airport", "warning"),
        help="Override shutdown screen style: 'warning' (SYSTEM DOWN, default) or 'airport' (device barcode label).",
    )
    parser.add_argument("--preview", default="", help="Write rendered 1-bit PNG to path without touching e-paper hardware.")
    parser.add_argument("--model", default=EPD_MODEL_DEFAULT, choices=("none", *SUPPORTED_MODELS), help="Optional Waveshare 2.13 driver; none writes host status only.")
    parser.add_argument("--rotate", type=int, default=EPD_ROTATE_DEFAULT, choices=(0, 180), help="Rotation in degrees.")
    parser.add_argument("--verbose", action="store_true", help="Print rendered lines and driver info.")
    args = parser.parse_args()
    if args.preview and args.model == "none":
        parser.error("--preview requires an explicit display --model")
    return args


def main() -> None:
    args = parse_args()
    if args.preview:
        run_refresh(args)
        return
    lock_fh = open(LOCK_PATH, "w", encoding="ascii")
    fcntl.flock(lock_fh.fileno(), fcntl.LOCK_EX)
    try:
        run_refresh(args)
    finally:
        fcntl.flock(lock_fh.fileno(), fcntl.LOCK_UN)
        lock_fh.close()


def run_refresh(args: argparse.Namespace) -> None:
    if args.shutdown and args.model == "none":
        print("No e-paper HAT configured; host shutdown needs no display.")
        return
    effective_shutdown_style = resolve_shutdown_style(args.shutdown_style) if args.shutdown else "warning"
    if args.shutdown and effective_shutdown_style == "airport":
        if args.preview:
            epd = None
            panel_w, panel_h = (212, 104) if args.model in TRICOLOR_MODELS else (250, 122)
        else:
            epd = load_epd(args.model)
            panel_w, panel_h = epd.height, epd.width
        image = render_airport_label(
            panel_w,
            panel_h,
            device_name=EPD_ASSET_NAME,
            device_type=EPD_ASSET_TYPE,
            serial=EPD_ASSET_SERIAL,
        )
        digest = f"SHUTDOWN-AIRPORT-{EPD_ASSET_NAME}-{EPD_ASSET_TYPE}-{EPD_ASSET_SERIAL}"
        if args.rotate:
            image = image.rotate(args.rotate)
        if args.verbose or args.force or args.shutdown:
            print(
                f"model={args.model} size={panel_w}x{panel_h} style=airport "
                f"device={EPD_ASSET_NAME!r} type={EPD_ASSET_TYPE!r} serial={EPD_ASSET_SERIAL!r}"
            )
        commit_panel(epd, args.model, image, digest, args.preview)
        return

    host = TITLE_OVERRIDE or socket.gethostname()
    offline_shutdown = args.shutdown and SPARE_SHUTDOWN_OFFLINE
    ip = ip_address()
    disk = disk_pct()
    temp = cpu_temp_str()
    ports = usb_serial_ports()
    uart_ok = os.path.exists("/dev/serial0")
    power = None if offline_shutdown else fetch_spare()
    portal_base = QR_URL_ENV or (
        f"http://{ip}/" if ip != "no network" else f"http://{host}.local/"
    )
    shutdown_token = read_shutdown_token()
    qr_target = f"{portal_base}#token={shutdown_token}" if shutdown_token else portal_base
    qr_display_log = f"{portal_base}#token=<redacted>" if shutdown_token else portal_base
    low_warn = is_low_battery_warn(power)
    trend = (power or {}).get("charging_trend")
    is_rising = trend == "rising"
    warn_pct, low_pct = ups_thresholds(power)
    if low_warn and is_rising:
        qr_caption = f"CHG<={warn_pct:.0f}% (plugged)"
    elif low_warn:
        qr_caption = f"WARN<={warn_pct:.0f}% OFF@{low_pct:.0f}%"
    else:
        qr_caption = "scan for control" if shutdown_token else "scan for guide"

    if not args.preview and not offline_shutdown:
        write_host_status(
            {
                "hostname": host,
                "ip": ip,
                "ssh_user": SSH_USER,
                "disk_used_pct": disk,
                "cpu_temp_c": temp,
                "uptime": uptime_str(),
                "usb_ports": ports,
                "uart_serial0": uart_ok,
                "epd_model": None if args.model == "none" else args.model,
                "portal_url": portal_base,
                "arduino_cli": tool_version(
                    ["arduino-cli", f"/home/{SSH_USER}/bin/arduino-cli", "/usr/local/bin/arduino-cli"],
                    ["version"],
                ),
                "esptool": tool_version(["esptool", "esptool.py"], ["version"]),
                "updated_at_unix": int(time.time()),
            }
        )

    if args.model == "none":
        if args.verbose or args.force:
            print("Host status refreshed; no e-paper HAT configured.")
        return

    usb_label = ports[0] if ports else "none"
    serial_str = f"usb:{usb_label} {'ser0' if uart_ok else 'no-uart'}"

    if args.preview:
        epd = None
        panel_w, panel_h = (212, 104) if args.model in TRICOLOR_MODELS else (250, 122)
    else:
        epd = load_epd(args.model)
        panel_w, panel_h = epd.height, epd.width

    if args.shutdown:
        right_img = warning_icon(min(84, panel_h - 14))
        max_text_width = panel_w - right_img.width - 12
        tfont = title_font(host, max_text_width)
        rows = [
            (host, tfont, False),
            ("POWERED OFF", BODY, False),
            (f"disk {disk}% {temp}", BODY, False),
            ("ups:-" if offline_shutdown else ups_line(power, False), BODY, False),
            ("usb:off", BODY, False),
            ("SYSTEM DOWN", BODY, True),
        ]
        digest = "SHUTDOWN"
        qr_display_log = "<warning-icon>"
    else:
        right_img = qr_image(qr_target)
        max_text_width = panel_w - right_img.width - 12
        tfont = title_font(host, max_text_width)
        warn_bar = low_warn and not is_rising
        rows = [
            (host, tfont, False),
            (ip, BODY, False),
            (f"disk {disk}% {temp}", BODY, False),
            (ups_line(power, low_warn), BODY, warn_bar),
            (serial_str, BODY, False),
            (qr_caption, BODY, warn_bar),
        ]
        digest = hashlib.sha256(
            repr((args.model, args.rotate, [(r[0], r[2]) for r in rows], qr_target)).encode()
        ).hexdigest()

    if not args.preview and not args.shutdown and not force_needed(args.force, digest):
        return

    image = Image.new("1", (panel_w, panel_h), 255)
    draw = ImageDraw.Draw(image)
    draw.rectangle([(0, 0), (panel_w - 1, panel_h - 1)], outline=0)
    image.paste(right_img, (panel_w - right_img.width - 3, (panel_h - right_img.height) // 2))

    y = 4
    line_step = 16 if panel_h < 115 else 18
    banner_right = panel_w - right_img.width - 6
    for label, font, invert in rows:
        step = 22 if font is tfont else line_step
        if invert:
            draw.rectangle([(3, y - 1), (banner_right, y + step - 3)], fill=0)
            draw.text((5, y), label, font=font, fill=255)
        else:
            draw.text((5, y), label, font=font, fill=0)
        y += step

    if args.rotate:
        image = image.rotate(args.rotate)

    if args.verbose or args.force or args.shutdown:
        print(
            f"model={args.model} size={panel_w}x{panel_h} icon_px={right_img.width}x{right_img.height} "
            f"rotate={args.rotate} right={qr_display_log}"
        )
        for label, _, invert in rows:
            print(f"  {'[!]' if invert else '   '} {label}")

    commit_panel(epd, args.model, image, digest, args.preview)


def force_needed(force: bool, digest: str) -> bool:
    if force or not os.path.exists(STATE):
        return True
    with open(STATE, encoding="ascii") as fh:
        return fh.read().strip() != digest


if __name__ == "__main__":
    main()
