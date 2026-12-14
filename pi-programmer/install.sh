#!/usr/bin/env bash
# Provision a bare 32-bit Raspberry Pi OS Lite (Trixie) Pi Zero W as pi-programmer.
# Installs AVR + ESP flash tools, UART serial console, I2C/SPI, Docker port 80 guide/status
# portal, and Waveshare 2.13 e-paper status service.
# Run as root on the Pi (or via deploy.sh from the workstation). Safe to re-run.
set -euo pipefail
cd "$(dirname "$0")"

[ "$(id -u)" = 0 ] || { echo "Run with sudo." >&2; exit 1; }

LOGIN_USER="${SUDO_USER:-sean}"
TARGET_HOSTNAME="${TARGET_HOSTNAME:-piz-programmer}"
EPD_MODEL_ARG="${EPD_MODEL:-}"
ARDUINO_CLI_VERSION="${ARDUINO_CLI_VERSION:-1.4.0}"

if [ -n "$TARGET_HOSTNAME" ] && [ "$(hostname)" != "$TARGET_HOSTNAME" ]; then
    echo "== 0/7 hostname -> ${TARGET_HOSTNAME}"
    hostnamectl set-hostname "$TARGET_HOSTNAME"
    if grep -Eq '^127\.0\.1\.1[[:space:]]' /etc/hosts; then
        sed -i "s|^127\.0\.1\.1[[:space:]].*|127.0.1.1\t${TARGET_HOSTNAME}|" /etc/hosts
    else
        printf "127.0.1.1\t%s\n" "$TARGET_HOSTNAME" >> /etc/hosts
    fi
fi

echo "== 1/7 apt packages (AVR, ESP, I2C, SPI, e-paper, Docker)"
export DEBIAN_FRONTEND=noninteractive
apt-get -o DPkg::Lock::Timeout=-1 update
apt-get -o DPkg::Lock::Timeout=-1 install -y \
    ca-certificates curl i2c-tools \
    avrdude esptool \
    python3-pil python3-qrcode python3-spidev python3-gpiozero python3-lgpio \
    fonts-dejavu-core docker.io

echo "== 2/7 arduino-cli + arduino:avr core"
ARCH="$(uname -m)"
case "$ARCH" in
    armv6l)  ACLI_ARCH="ARMv6" ;;
    armv7l)  ACLI_ARCH="ARMv7" ;;
    aarch64) ACLI_ARCH="ARM64" ;;
    x86_64)  ACLI_ARCH="64bit" ;;
    *)       echo "Unsupported architecture for arduino-cli: $ARCH" >&2; exit 1 ;;
esac

if ! command -v arduino-cli >/dev/null 2>&1 && [ ! -x "/home/${LOGIN_USER}/bin/arduino-cli" ]; then
    ACLI_URL="https://github.com/arduino/arduino-cli/releases/download/v${ARDUINO_CLI_VERSION}/arduino-cli_${ARDUINO_CLI_VERSION}_Linux_${ACLI_ARCH}.tar.gz"
    TMP_ACLI="$(mktemp -d)"
    curl -fsSL "$ACLI_URL" -o "$TMP_ACLI/arduino-cli.tar.gz"
    tar -C "$TMP_ACLI" -xzf "$TMP_ACLI/arduino-cli.tar.gz" arduino-cli
    install -m 0755 "$TMP_ACLI/arduino-cli" /usr/local/bin/arduino-cli
    rm -rf "$TMP_ACLI"
fi

ACLI_BIN="$(command -v arduino-cli || echo "/home/${LOGIN_USER}/bin/arduino-cli")"
if [ -x "$ACLI_BIN" ] && id "$LOGIN_USER" >/dev/null 2>&1; then
    if ! sudo -u "$LOGIN_USER" "$ACLI_BIN" core list 2>/dev/null | grep -q '^arduino:avr\b'; then
        sudo -u "$LOGIN_USER" "$ACLI_BIN" core update-index
        sudo -u "$LOGIN_USER" "$ACLI_BIN" core install arduino:avr
    fi
fi

echo "== 3/7 hardware interfaces (I2C, SPI, UART serial console)"
if [ -f /boot/firmware/config.txt ]; then
    BOOT_CONFIG=/boot/firmware/config.txt
    CMDLINE=/boot/firmware/cmdline.txt
else
    BOOT_CONFIG=/boot/config.txt
    CMDLINE=/boot/cmdline.txt
fi

REBOOT_NEEDED=0
ensure_setting() {
    local key="$1"
    local value="$2"
    if grep -Eq "^[[:space:]]*${key}=${value}\$" "$BOOT_CONFIG"; then
        return 0
    fi
    REBOOT_NEEDED=1
    if grep -Eq "^[[:space:]]*${key}=" "$BOOT_CONFIG"; then
        sed -i "s|^[[:space:]]*${key}=.*|${key}=${value}|" "$BOOT_CONFIG"
    else
        printf "%s=%s\n" "$key" "$value" >> "$BOOT_CONFIG"
    fi
}

ensure_setting dtparam=i2c_arm on
ensure_setting dtparam=spi on
ensure_setting enable_uart 1

if ! grep -q "console=serial0,115200" "$CMDLINE"; then
    sed -i "s|^|console=serial0,115200 |" "$CMDLINE"
    REBOOT_NEEDED=1
fi

systemctl enable serial-getty@ttyS0.service
if [ -e /dev/ttyS0 ]; then
    systemctl start serial-getty@ttyS0.service
else
    echo "NOTE: UART console will become available after interfaces activate; no USB-UART bridge is required."
fi

# ModemManager probes newly attached /dev/ttyUSB* and /dev/ttyACM* ports with AT
# commands, which disrupts Arduino/ESP8266/ESP32 flashing. Disable it if present.
if systemctl list-unit-files ModemManager.service >/dev/null 2>&1; then
    systemctl disable --now ModemManager.service 2>/dev/null || true
    systemctl mask ModemManager.service 2>/dev/null || true
fi

systemctl enable --now docker.service

if id "$LOGIN_USER" >/dev/null 2>&1; then
    usermod -aG dialout,i2c,spi,gpio,docker "$LOGIN_USER"
fi

echo "== 4/7 align SPARE bind address with docker0 (if SPARE installed)"
DOCKER_BRIDGE="$(ip -4 -o addr show docker0 2>/dev/null | sed -n 's@.*inet \([^/]*\)/.*@\1@p' || true)"
if [ -n "$DOCKER_BRIDGE" ] && [ -f /etc/wainlux-pi/pi-health.toml ]; then
    if grep -q 'bind = "127\.0\.0\.1:8093"' /etc/wainlux-pi/pi-health.toml; then
        sed -i "s|bind = \"127\\.0\\.0\\.1:8093\"|bind = \"${DOCKER_BRIDGE}:8093\"|" /etc/wainlux-pi/pi-health.toml
        systemctl restart wainlux-spare.service || true
    fi
fi

echo "== 5/7 e-paper drivers, renderer, config, and systemd timer"
install -d /usr/local/lib/pi-programmer/waveshare_epd /var/lib/pi-programmer
install -m 0644 display/waveshare_epd/*.py /usr/local/lib/pi-programmer/waveshare_epd/
install -m 0755 bin/epd-status.py /usr/local/sbin/pi-programmer-epd-status

if [ ! -f /etc/default/pi-programmer ]; then
    install -m 0644 config/pi-programmer.default /etc/default/pi-programmer
fi
if [ -n "$EPD_MODEL_ARG" ]; then
    if grep -q '^EPD_MODEL=' /etc/default/pi-programmer; then
        sed -i "s|^EPD_MODEL=.*|EPD_MODEL=${EPD_MODEL_ARG}|" /etc/default/pi-programmer
    else
        printf "EPD_MODEL=%s\n" "$EPD_MODEL_ARG" >> /etc/default/pi-programmer
    fi
fi

install -m 0644 systemd/pi-programmer-epd-status.service /etc/systemd/system/
install -m 0644 systemd/pi-programmer-epd-status.timer /etc/systemd/system/
install -m 0644 systemd/pi-programmer-epd-shutdown.service /etc/systemd/system/
install -m 0644 config/99-pi-programmer-usb-serial.rules /etc/udev/rules.d/
udevadm control --reload-rules
systemctl daemon-reload
systemctl enable --now pi-programmer-epd-status.timer pi-programmer-epd-shutdown.service

echo "== 6/7 host-status.json and optional e-paper refresh"
set -a
# shellcheck disable=SC1091
source /etc/default/pi-programmer
set +a
if [ "${EPD_MODEL:-none}" = none ] || [ -e /dev/spidev0.0 ]; then
    if ! timeout 30 /usr/local/sbin/pi-programmer-epd-status --force --verbose; then
        echo "WARN: optional e-paper refresh failed; refreshing bare-host health instead."
        EPD_MODEL=none /usr/local/sbin/pi-programmer-epd-status --force --verbose
    fi
else
    echo "NOTE: SPI not active; optional HAT unavailable. Host health remains available."
    EPD_MODEL=none /usr/local/sbin/pi-programmer-epd-status --force --verbose
fi

echo "== 7/7 containerized port 80 portal and flasher image"
install -d /opt/pi-programmer/portal/site /opt/pi-programmer/flasher
install -m 0644 docker/portal/compose.yml /opt/pi-programmer/portal/compose.yml
install -m 0644 docker/portal/nginx.conf /opt/pi-programmer/portal/nginx.conf
install -m 0755 docker/portal/run-portal.sh /opt/pi-programmer/portal/run-portal.sh
install -m 0644 docker/portal/site/* /opt/pi-programmer/portal/site/
/opt/pi-programmer/portal/run-portal.sh

install -m 0644 docker/flasher/Dockerfile /opt/pi-programmer/flasher/Dockerfile
install -m 0644 docker/flasher/compose.yml /opt/pi-programmer/flasher/compose.yml
install -m 0755 docker/flasher/flash.sh /opt/pi-programmer/flasher/flash.sh
ln -sf /opt/pi-programmer/flasher/flash.sh /usr/local/bin/pi-flash
/opt/pi-programmer/flasher/flash.sh --build

if [ "$REBOOT_NEEDED" = 1 ]; then
    echo "REBOOT REQUIRED: boot config changed (I2C/SPI/UART). Run 'sudo reboot', then re-verify."
fi
echo "done."
