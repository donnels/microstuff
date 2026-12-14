#!/usr/bin/env bash
# Mock SSH and the SPARE installer; no Pi or optional peripherals required.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -f "$TMP/scripts/SPARE_install.sh" "$TMP/log" "$TMP/output"; rmdir "$TMP/scripts" "$TMP"' EXIT
mkdir "$TMP/scripts"
printf '#!/usr/bin/env bash\nprintf "SPARE %%s\\n" "$*" >>"$DEPLOY_LOG"\n' >"$TMP/scripts/SPARE_install.sh"
chmod +x "$TMP/scripts/SPARE_install.sh"
export SPARE_DIR="$TMP" DEPLOY_LOG="$TMP/log"
ssh() {
    printf 'SSH %s\n' "$*" >>"$DEPLOY_LOG"
    [[ "${PI_MISSING:-0}" != 1 ]] || return 255
    case "${*: -1}" in
        mktemp*) echo /tmp/pi-deploy-fixture ;;
        *"tar -C"*) cat >/dev/null ;;
        *"/dev/i2c-1"*) return 1 ;;
    esac
}
tar() { :; }
export -f ssh tar
for profile in generic ups-lite-auto; do
    : >"$DEPLOY_LOG"
    args=()
    [[ "$profile" == ups-lite-auto ]] && args=(--spare-profile ups-lite-auto --epd-model epd2in13_V2)
    bash "$ROOT/deploy.sh" "${args[@]}" fixture@pi.invalid >"$TMP/output" 2>&1
    if [[ "$profile" == generic ]]; then
        grep -q 'SPARE --enable-operator-shutdown --disable-policy-shutdown fixture@pi.invalid generic' "$DEPLOY_LOG"
    else
        grep -q 'SPARE --enable-operator-shutdown fixture@pi.invalid ups-lite-auto' "$DEPLOY_LOG"
        grep -q "EPD_MODEL='epd2in13_V2'" "$DEPLOY_LOG"
    fi
    if grep -q /dev/i2c-1 "$DEPLOY_LOG"; then echo "DEVIATION: optional I2C gated host shutdown"; exit 1; fi
    echo "PASS: deployment without peripherals ($profile)"
done
export PI_MISSING=1
if bash "$ROOT/deploy.sh" fixture@pi.invalid >"$TMP/output" 2>&1; then
    echo "DEVIATION: missing Pi incorrectly accepted"; exit 1
fi
echo "PASS: missing Pi rejects deployment"
