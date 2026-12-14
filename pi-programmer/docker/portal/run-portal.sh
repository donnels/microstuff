#!/usr/bin/env bash
# Start or replace the unauthenticated pi-programmer port 80 web portal using Docker or Podman.
set -euo pipefail
cd "$(dirname "$0")"

ENGINE="${CONTAINER_ENGINE:-}"
if [[ -z "$ENGINE" ]]; then
    if command -v docker >/dev/null 2>&1; then
        ENGINE=docker
    elif command -v podman >/dev/null 2>&1; then
        ENGINE=podman
    else
        echo "Neither docker nor podman is installed." >&2
        exit 1
    fi
fi

IMAGE="${PORTAL_IMAGE:-docker.io/library/nginx:1.28-alpine}"
NAME="${PORTAL_CONTAINER_NAME:-pi-programmer-portal}"
BIND="${PORTAL_BIND_ADDRESS:-0.0.0.0}"
PORT="${PORTAL_PORT:-80}"
STATUS_DIR="${HOST_STATUS_DIR:-/var/lib/pi-programmer}"

mkdir -p "$STATUS_DIR"

"$ENGINE" rm -f "$NAME" >/dev/null 2>&1 || true

exec "$ENGINE" run -d \
    --name "$NAME" \
    --restart unless-stopped \
    -p "${BIND}:${PORT}:8080" \
    --add-host host.docker.internal:host-gateway \
    -v "$PWD/nginx.conf:/etc/nginx/conf.d/default.conf:ro" \
    -v "$PWD/site:/usr/share/nginx/html:ro" \
    -v "${STATUS_DIR}:/usr/share/nginx/status:ro" \
    --read-only \
    --tmpfs /var/cache/nginx \
    --tmpfs /var/run \
    --cap-drop ALL \
    --cap-add CHOWN \
    --cap-add DAC_OVERRIDE \
    --cap-add SETGID \
    --cap-add SETUID \
    --security-opt no-new-privileges:true \
    --label pi-programmer.role=portal \
    --label "pi-programmer.url=http://$(hostname).local/" \
    --label spare.protected=false \
    --label spare.health.url=http://host.docker.internal:8093/api/power \
    "$IMAGE"
