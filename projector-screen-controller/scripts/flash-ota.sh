#!/usr/bin/env bash
# Push build/firmware.bin to the ESP32 Web OTA endpoint (/update) and verify the new A/B slot boots.
set -euo pipefail

HOST="${1:-}"
USER="${2:-admin}"
PASS="${3:-motor-setup}"

if [[ -z "$HOST" ]]; then
  echo "Usage: $0 <device-ip-or-host> [web-user] [web-pass]" >&2
  exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FW="${OTA_FIRMWARE:-$SCRIPT_DIR/../build/firmware.bin}"
[[ -f "$FW" ]] || { echo "Missing $FW — run ./scripts/build.sh first." >&2; exit 1; }

EXPECTED_SHA="$(python3 - "$FW" <<'PY'
import pathlib
import struct
import sys

image = pathlib.Path(sys.argv[1]).read_bytes()
if len(image) < 208 or image[0] != 0xE9 or struct.unpack_from("<I", image, 32)[0] != 0xABCD5432:
    sys.exit("Invalid ESP32 app image or missing app descriptor")
digest = image[176:208]
if not any(digest):
    sys.exit("App image has no ELF SHA-256 identity")
print(digest.hex())
PY
)"

health_fields() {
  python3 -c '
import json, sys
try:
    h = json.load(sys.stdin)
    slot = h["ota_slot"]
    uptime = h["uptime_s"]
    if h["ok"] is not True or slot not in ("ota_0", "ota_1") or type(uptime) is not int or uptime < 0:
        raise ValueError("unhealthy device or invalid slot/uptime")
    print(slot, h.get("firmware_sha256", "unknown"), h.get("ota_confirmed") is True)
except (ValueError, KeyError, TypeError) as error:
    sys.exit(f"Invalid health response: {error}")
'
}

CURL_ARGS=(--noproxy '*' --connect-timeout 3 -H 'Cache-Control: no-cache' -fsS)
BEFORE="$(curl "${CURL_ARGS[@]}" --max-time 5 "http://${HOST}/health")"
FIELDS="$(health_fields <<<"$BEFORE")"
read -r ORIGINAL_SLOT _ _ <<<"$FIELDS"
if [[ "$ORIGINAL_SLOT" == "ota_0" ]]; then EXPECTED_SLOT=ota_1; else EXPECTED_SLOT=ota_0; fi

echo "Uploading $FW to http://${HOST}/update ..."
curl "${CURL_ARGS[@]}" --max-time 120 -u "${USER}:${PASS}" --data-binary "@${FW}" "http://${HOST}/update"
echo ""
echo "Waiting for reboot and A/B OTA health confirmation..."
sleep 6
for attempt in $(seq 1 15); do
  if resp="$(curl "${CURL_ARGS[@]}" --max-time 5 "http://${HOST}/health")"; then
    if fields="$(health_fields <<<"$resp")"; then
      read -r slot sha confirmed <<<"$fields"
      if [[ "$slot" == "$EXPECTED_SLOT" && "$sha" == "$EXPECTED_SHA" && "$confirmed" == "True" ]]; then
        echo "OTA verified: slot=$slot firmware_sha256=$sha (boot confirmed)"
        exit 0
      fi
      echo "Waiting: slot=$slot (expected $EXPECTED_SLOT), image=$sha, confirmed=$confirmed" >&2
    fi
  fi
  sleep 2
done
echo "OTA NOT verified: expected confirmed $EXPECTED_SLOT with firmware_sha256=$EXPECTED_SHA." >&2
echo "The device is unreachable, unhealthy, unchanged, running another image, or has rolled back." >&2
exit 1
