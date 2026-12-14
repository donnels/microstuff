#!/usr/bin/env bash
# Exercise the real OTA helper with a fake transport; never contact hardware.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -f "$TMP/firmware.bin" "$TMP/count" "$TMP/output"; rmdir "$TMP"' EXIT
export OTA_FIRMWARE="$TMP/firmware.bin" OTA_TEST_COUNT="$TMP/count"
python3 - "$OTA_FIRMWARE" <<'PY'
import pathlib, struct, sys
image = bytearray(208)
image[0] = 0xE9
struct.pack_into("<I", image, 32, 0xABCD5432)
image[176:208] = bytes.fromhex("12" * 32)
pathlib.Path(sys.argv[1]).write_bytes(image)
PY
curl() {
  [[ "$*" == *"--connect-timeout 3"* && "$*" == *"--max-time "* ]] || return 99
  if [[ "${*: -1}" == */update ]]; then echo '{"ok":true}'; return; fi
  local count
  count="$(cat "$OTA_TEST_COUNT")"
  echo "$((count + 1))" >"$OTA_TEST_COUNT"
  if ((count == 0)); then
    if [[ "$OTA_CASE" == bad_preflight ]]; then echo '{"ok":false}'; return; fi
    if [[ "$OTA_CASE" == delayed ]]; then
      echo '{"ok":true,"ota_slot":"ota_1","uptime_s":80}'
    else
      echo '{"ok":true,"ota_slot":"ota_0","uptime_s":80}'
    fi
    return
  fi
  local slot=ota_1 sha confirmed=true
  sha="$(printf '12%.0s' {1..32})"
  case "$OTA_CASE" in
    unchanged|rollback) slot=ota_0 ;;
    wrong_image) sha="$(printf '34%.0s' {1..32})" ;;
    pending) confirmed=false ;;
    malformed) echo 'not json'; return ;;
    unhealthy) echo '{"ok":false,"ota_slot":"ota_1","uptime_s":1}'; return ;;
    timeout) return 28 ;;
    delayed) slot=ota_0; if ((count == 1)); then slot=ota_1; fi ;;
  esac
  # A pending new slot followed by the original slot models bootloader rollback.
  if [[ "$OTA_CASE" == rollback && "$count" == 1 ]]; then slot=ota_1; confirmed=false; fi
  printf '{"ok":true,"ota_slot":"%s","uptime_s":1,"firmware_sha256":"%s","ota_confirmed":%s}\n' "$slot" "$sha" "$confirmed"
}
sleep() { :; }
export -f curl sleep
for OTA_CASE in success delayed unchanged rollback wrong_image pending malformed unhealthy timeout bad_preflight; do
  export OTA_CASE
  echo 0 >"$OTA_TEST_COUNT"
  rc=0
  bash "$SCRIPT_DIR/flash-ota.sh" fixture.invalid >"$TMP/output" 2>&1 || rc=$?
  case "$OTA_CASE" in
    success|delayed) [[ "$rc" == 0 ]] || { cat "$TMP/output"; exit 1; } ;;
    *) [[ "$rc" != 0 ]] || { echo "DEVIATION: false success for $OTA_CASE"; cat "$TMP/output"; exit 1; } ;;
  esac
  echo "PASS: OTA $OTA_CASE"
done
