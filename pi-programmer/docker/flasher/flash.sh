#!/usr/bin/env bash
# Run esptool, avrdude, or picocom inside the minimal pi-programmer-flasher container (Docker or Podman).
# Examples:
#   ./flash.sh --version
#   ./flash.sh --port /dev/ttyUSB0 --dir /tmp -- esptool.py --chip esp8266 --port /dev/ttyUSB0 --baud 115200 write_flash 0x00000 /firmware/firmware.bin
#   ./flash.sh --port /dev/ttyACM0 --dir /tmp -- avrdude -p atmega328p -c arduino -P /dev/ttyACM0 -b 115200 -U flash:w:/firmware/blink.hex:i
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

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

IMAGE="${FLASHER_IMAGE:-localhost/pi-programmer-flasher:latest}"
PORT=""
FW_DIR=""
BUILD_ONLY=false

while [[ $# -gt 0 ]]; do
    case "$1" in
        --port)
            PORT="${2:-}"
            shift 2
            ;;
        --dir)
            FW_DIR="${2:-}"
            shift 2
            ;;
        --build)
            BUILD_ONLY=true
            shift
            ;;
        --version)
            set -- esptool.py version
            break
            ;;
        --)
            shift
            break
            ;;
        -h|--help)
            sed -n '2,6p' "$0"
            exit 0
            ;;
        *)
            break
            ;;
    esac
done

if $BUILD_ONLY || ! "$ENGINE" image inspect "$IMAGE" >/dev/null 2>&1; then
    "$ENGINE" build -t "$IMAGE" .
    if $BUILD_ONLY; then
        exit 0
    fi
fi

RUN_ARGS=(
    run --rm
    --read-only
    --tmpfs /tmp
    --cap-drop ALL
    --security-opt no-new-privileges:true
    --entrypoint ""
)

if [[ -n "$PORT" ]]; then
    if [[ ! -e "$PORT" ]]; then
        echo "Serial device not found: $PORT" >&2
        exit 1
    fi
    RUN_ARGS+=(--device "${PORT}:${PORT}")
fi

if [[ -n "$FW_DIR" ]]; then
    RUN_ARGS+=(-v "${FW_DIR}:/firmware:ro")
fi

if [[ $# -eq 0 ]]; then
    exec "$ENGINE" "${RUN_ARGS[@]}" "$IMAGE" sh -c 'esptool.py version && avrdude -? 2>&1 | tail -n 1'
fi

exec "$ENGINE" "${RUN_ARGS[@]}" "$IMAGE" "$@"
