#!/usr/bin/env bash
# Deploy pi-programmer (and canonical SPARE UPS daemon from home/services/spare) to a Raspberry Pi.
set -euo pipefail

SKIP_SPARE=false
SPARE_PROFILE="generic"
# Confirmed hardware default (see README.adoc / setup.adoc); override with --epd-model.
EPD_MODEL="epd2in13_V2"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --skip-spare)
            SKIP_SPARE=true
            shift
            ;;
        --spare-profile)
            SPARE_PROFILE="${2:-}"
            shift 2
            ;;
        --epd-model)
            EPD_MODEL="${2:-}"
            shift 2
            ;;
        -h|--help)
            echo "Usage: $0 [--skip-spare] [--spare-profile PROFILE] [--epd-model MODEL] USER@PI-HOST"
            exit 0
            ;;
        *)
            break
            ;;
    esac
done

TARGET="${1:-}"
if [[ -z "$TARGET" ]]; then
    echo "Usage: $0 [--skip-spare] [--spare-profile PROFILE] [--epd-model MODEL] USER@PI-HOST" >&2
    exit 2
fi
case "$SPARE_PROFILE" in
    generic|ups-lite-auto|x1202) ;;
    *) echo "Unsupported SPARE profile: $SPARE_PROFILE" >&2; exit 2 ;;
esac
case "$EPD_MODEL" in
    ""|none|epd2in13|epd2in13_V2|epd2in13_V3|epd2in13_V4|epd2in13bc|epd2in13b_V3|epd2in13b_V4) ;;
    *) echo "Unsupported e-paper model: $EPD_MODEL" >&2; exit 2 ;;
esac

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SPARE_DIR="${SPARE_DIR:-$SCRIPT_DIR/../../home/services/spare}"
if [[ -x "$SPARE_DIR/scripts/SPARE_install.sh" ]]; then
    SPARE_INSTALLER="$SPARE_DIR/scripts/SPARE_install.sh"
else
    SPARE_INSTALLER="$SCRIPT_DIR/../../wainlux-pi/scripts/SPARE_install.sh"
fi

ssh -o ConnectTimeout=10 "$TARGET" 'sudo -n true' || {
    echo "Deploy requires SSH access and passwordless sudo on $TARGET." >&2
    exit 1
}

echo "== Step 1: Deploy pi-programmer platform"
STAGE="$(ssh "$TARGET" 'mktemp -d')"
[[ "$STAGE" =~ ^/[A-Za-z0-9._/-]+$ ]] || { echo "Failed to create staging dir." >&2; exit 1; }

tar -C "$SCRIPT_DIR" -cf - bin config display docker systemd install.sh | ssh "$TARGET" "tar -C '$STAGE' -xf -"
ssh "$TARGET" "sudo EPD_MODEL='${EPD_MODEL}' bash '$STAGE/install.sh' && rm -rf '$STAGE'"

if ! $SKIP_SPARE; then
    echo "== Step 2: Deploy SPARE host health and operator shutdown (profile=${SPARE_PROFILE})"
    if [[ -x "$SPARE_INSTALLER" ]]; then
        POLICY_ARGS=()
        [[ "$SPARE_PROFILE" == generic ]] && POLICY_ARGS+=(--disable-policy-shutdown)
        "$SPARE_INSTALLER" --enable-operator-shutdown "${POLICY_ARGS[@]}" "$TARGET" "$SPARE_PROFILE"
        ssh "$TARGET" 'sudo systemctl start pi-programmer-epd-status.service' \
            || echo "WARN: optional e-paper refresh failed; host status was refreshed before display access." >&2
    else
        echo "NOTE: SPARE installer not found at $SPARE_INSTALLER; platform and host health deployed." >&2
        echo "Portal shutdown requires SPARE software, not a UPS. Set SPARE_DIR and rerun; SSH sudo poweroff remains available." >&2
    fi
fi
