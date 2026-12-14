#!/usr/bin/env bash
# Push build/firmware-merged.bin to pi-programmer and flash ESP32 at offset 0x0 via pi-flash.
# WARNING: Disconnect 220VAC mains completely before connecting the 4-wire 3.3V FTDI UART header!
set -euo pipefail

PI_TARGET="${1:-sean@10.251.2.119}"
PORT="${2:-/dev/ttyUSB0}"
BAUD="${3:-460800}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IMG="$SCRIPT_DIR/../build/firmware-merged.bin"
[[ -f "$IMG" ]] || { echo "Missing $IMG — run ./scripts/build.sh first." >&2; exit 1; }

echo "Copying $IMG to ${PI_TARGET}:/tmp/firmware-merged.bin ..."
scp "$IMG" "${PI_TARGET}:/tmp/firmware-merged.bin"

echo "Flashing ESP32 via pi-flash on ${PI_TARGET} (${PORT} @ ${BAUD})..."
ssh "$PI_TARGET" "sudo pi-flash --port '${PORT}' --dir /tmp -- esptool.py --chip esp32 --port '${PORT}' --baud '${BAUD}' write_flash 0x0 /firmware/firmware-merged.bin"
