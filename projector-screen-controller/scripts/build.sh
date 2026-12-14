#!/usr/bin/env bash
# Build ESP32 Rust firmware (screen-fw) inside the digest-pinned espressif/idf-rust container.
# Outputs:
#   build/firmware.bin        - raw app image for Web OTA (/update)
#   build/bootloader.bin      - ESP-IDF compiled bootloader with CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE=y
#   build/firmware-merged.bin - full 4 MB flash image (custom rollback bootloader + partitions + app) for 0x0 serial flash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJ_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$PROJ_ROOT/.." && pwd)"
source "$REPO_ROOT/scripts/lib/container.sh"
source "$SCRIPT_DIR/toolchain.env"
CARGO_CACHE_DIR="${CARGO_CACHE_DIR:-$HOME/.cache/microstuff-esp-cargo}"
CARGO_HOME_DIR="${CARGO_HOME_DIR:-$HOME/.cache/microstuff-esp-cargo-home}"
EMBUILD_CACHE_DIR="${EMBUILD_CACHE_DIR:-$HOME/.cache/microstuff-esp-embuild}"
LOCKED_FLAG=""
[[ -f "$PROJ_ROOT/crates/screen-fw/Cargo.lock" && "${ALLOW_UNLOCKED:-0}" != "1" ]] && LOCKED_FLAG="--locked"

container_engine
mkdir -p "$PROJ_ROOT/build" "$CARGO_CACHE_DIR" "$CARGO_HOME_DIR" "$EMBUILD_CACHE_DIR"

USERNS_ARGS=()
[[ "$CONTAINER_ENGINE_SELECTED" == "podman" ]] && USERNS_ARGS+=(--userns=keep-id)

echo "Building screen-fw with $IDF_RUST_IMAGE ($CONTAINER_ENGINE_SELECTED)..."
container_host run --rm "${USERNS_ARGS[@]}" \
  --user 0:0 -e CONTAINER_UID="$(id -u)" -e CONTAINER_GID="$(id -g)" \
  -e HOME=/tmp \
  --entrypoint /container-user.sh \
  -v "$SCRIPT_DIR/container-user.sh:/container-user.sh:ro,Z" \
  -e CARGO_HOME=/cargo-home -e RUSTUP_HOME=/home/esp/.rustup \
  -v "$PROJ_ROOT:/proj:Z" \
  -v "$CARGO_HOME_DIR:/cargo-home:Z" \
  -v "$CARGO_CACHE_DIR:/cargo-home/registry:Z" \
  -v "$EMBUILD_CACHE_DIR:/proj/crates/screen-fw/.embuild:Z" \
  -w /proj/crates/screen-fw \
  "$IDF_RUST_IMAGE" \
  bash -c "
    set -euo pipefail
    cargo build --release $LOCKED_FLAG
    ELF=target/xtensa-esp32-espidf/release/screen-fw

    # Locate ESP-IDF compiled sdkconfig and rollback-enabled bootloader.bin
    SDKCFG=\$(find target/xtensa-esp32-espidf/release/build -path '*/esp-idf-sys-*/out/sdkconfig' | head -n1)
    BOOTLOADER=\$(find target/xtensa-esp32-espidf/release/build -path '*/esp-idf-sys-*/out/build/bootloader/bootloader.bin' | head -n1)
    if [[ -z \"\$SDKCFG\" || -z \"\$BOOTLOADER\" ]]; then
      echo 'ERROR: Missing compiled ESP-IDF sdkconfig or bootloader.bin' >&2
      exit 1
    fi
    grep -q '^CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE=y$' \"\$SDKCFG\" || {
      echo 'ERROR: CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE=y missing from compiled sdkconfig' >&2
      exit 1
    }
    grep -q '^# CONFIG_SPIRAM is not set$' \"\$SDKCFG\" || {
      echo 'ERROR: CONFIG_SPIRAM must stay disabled (GPIO 16/17 drive relays)' >&2
      exit 1
    }

    cp \"\$BOOTLOADER\" /proj/build/bootloader.bin
    espflash save-image --chip esp32 --flash-size 4mb \"\$ELF\" /proj/build/firmware.bin
    espflash save-image --chip esp32 --flash-size 4mb --merge \
      --bootloader /proj/build/bootloader.bin \
      --partition-table partitions.csv \
      \"\$ELF\" /proj/build/firmware-merged.bin

    # Verify firmware-merged.bin embeds our compiled rollback-enabled bootloader at 0x1000
    BOOT_BYTES=\$(stat -c%s /proj/build/bootloader.bin)
    BOOT_SHA=\$(sha256sum /proj/build/bootloader.bin | awk '{print \$1}')
    MERGED_BOOT_SHA=\$(dd if=/proj/build/firmware-merged.bin bs=1 skip=4096 count=\"\$BOOT_BYTES\" 2>/dev/null | sha256sum | awk '{print \$1}')
    if [[ \"\$BOOT_SHA\" != \"\$MERGED_BOOT_SHA\" ]]; then
      echo \"ERROR: Bootloader mismatch at 0x1000 in firmware-merged.bin (\$MERGED_BOOT_SHA != \$BOOT_SHA)\" >&2
      exit 1
    fi
    echo \"Verified custom rollback bootloader at 0x1000 (\$BOOT_BYTES bytes, sha256=\$BOOT_SHA)\"

    cd /proj/build
    sha256sum firmware.bin bootloader.bin firmware-merged.bin > SHA256SUMS
    ls -lh firmware.bin bootloader.bin firmware-merged.bin SHA256SUMS
  "
