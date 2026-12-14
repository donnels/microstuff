#!/usr/bin/env bash
# Assemble a versioned, provenance-linked release package tying compiled ESP32
# firmware binaries to source commit, hardware revision, dependency lockfile,
# toolchain container digest, and verification evidence.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJ_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$PROJ_ROOT/.." && pwd)"
source "$SCRIPT_DIR/toolchain.env"

BUILD_DIR="$PROJ_ROOT/build"
for f in firmware.bin bootloader.bin firmware-merged.bin SHA256SUMS; do
  if [[ ! -f "$BUILD_DIR/$f" ]]; then
    echo "ERROR: Missing $BUILD_DIR/$f. Run ./projector-screen-controller/scripts/build.sh first." >&2
    exit 1
  fi
done

(cd "$BUILD_DIR" && sha256sum -c SHA256SUMS >/dev/null)

FW_VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$PROJ_ROOT/crates/screen-fw/Cargo.toml" | head -n1)"
GIT_SHA="$(git -C "$REPO_ROOT" rev-parse HEAD 2>/dev/null || echo unknown)"
GIT_SHORT="$(git -C "$REPO_ROOT" rev-parse --short=12 HEAD 2>/dev/null || echo nogit)"
GIT_DIRTY="false"
if ! git -C "$REPO_ROOT" diff --quiet --ignore-submodules -- 2>/dev/null \
   || ! git -C "$REPO_ROOT" diff --cached --quiet --ignore-submodules -- 2>/dev/null; then
  GIT_DIRTY="true"
fi
# Reproducibility: BUILD_UTC is derived from the source commit date, not the
# wall clock, so two builds of the same commit produce byte-identical
# manifest.json (and therefore identical SHA256SUMS and tarballs).
COMMIT_UTC="$(git -C "$REPO_ROOT" log -1 --format=%cI 2>/dev/null || true)"
if [[ -n "$COMMIT_UTC" ]]; then
  BUILD_UTC="$(date -u -d "$COMMIT_UTC" +%Y-%m-%dT%H:%M:%SZ)"
else
  BUILD_UTC="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
fi
PKG_NAME="projector-screen-controller-v${FW_VERSION}-${GIT_SHORT}"
RELEASE_ROOT="$BUILD_DIR/release"
STAGE_DIR="$RELEASE_ROOT/$PKG_NAME"
TARBALL="$RELEASE_ROOT/${PKG_NAME}.tar.gz"

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

cp "$BUILD_DIR/firmware.bin" "$STAGE_DIR/"
cp "$BUILD_DIR/bootloader.bin" "$STAGE_DIR/"
cp "$BUILD_DIR/firmware-merged.bin" "$STAGE_DIR/"
cp "$PROJ_ROOT/crates/screen-fw/Cargo.lock" "$STAGE_DIR/"
cp "$PROJ_ROOT/crates/screen-fw/sdkconfig.defaults" "$STAGE_DIR/"
cp "$PROJ_ROOT/crates/screen-fw/partitions.csv" "$STAGE_DIR/"
cp "$REPO_ROOT/LICENSE" "$STAGE_DIR/"

python3 - "$PROJ_ROOT" "$STAGE_DIR" "$PKG_NAME" "$FW_VERSION" "$GIT_SHA" "$GIT_SHORT" "$GIT_DIRTY" "$BUILD_UTC" "$IDF_RUST_IMAGE" <<'PY'
import glob
import hashlib
import json
import os
import re
import sys

proj_root, stage_dir, pkg_name, fw_ver, git_sha, git_short, git_dirty, build_utc, idf_img = sys.argv[1:]

def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

ver_cases = []
counts = {"PASS": 0, "DEVIATION": 0, "SKIPPED": 0, "FAILED": 0}
ver_files = {}
for path in sorted(glob.glob(os.path.join(proj_root, "VERIFICATION", "[0-9]*.adoc"))):
    rel = os.path.relpath(path, proj_root)
    ver_files[rel] = sha256_file(path)
    with open(path, "r", encoding="utf-8") as fh:
        content = fh.read()
    sections = re.split(r"(?m)^== (VER-[A-Z]+-\d+):", content)
    for i in range(1, len(sections), 2):
        vid = sections[i]
        body = sections[i + 1]
        m = re.search(
            r"(?m)(?:\*Verdict:\*\s*`(PASS|DEVIATION|SKIPPED|FAILED)`|^=== Verdict\s*\n\s*\*(PASS|DEVIATION|SKIPPED|FAILED)\*)",
            body,
        )
        verdict = (m.group(1) or m.group(2)) if m else "UNKNOWN"
        if verdict in counts:
            counts[verdict] += 1
        ver_cases.append({"id": vid, "verdict": verdict, "source": rel})

dep_inputs = [
    "crates/screen-fw/Cargo.toml",
    "crates/screen-fw/Cargo.lock",
    "crates/screen-fw/sdkconfig.defaults",
    "crates/screen-fw/partitions.csv",
    "crates/screen-core/Cargo.toml",
    "scripts/toolchain.env",
]

manifest = {
    "package": pkg_name,
    "schema_version": 1,
    "firmware_version": fw_ver,
    "license": "MIT",
    "built_at_utc": build_utc,
    "source": {
        "repository": "microstuff",
        "subdir": "projector-screen-controller",
        "git_commit": git_sha,
        "git_short": git_short,
        "git_dirty": git_dirty == "true",
    },
    "target_hardware": {
        "board": "ESP32_Relay_AC_X2",
        "board_revision": "303E32AC210",
        "module": "ESP32-WROOM-32E",
        "flash_size": "4MB",
        "psram": "disabled",
        "relay_power_gpio": 16,
        "relay_direction_gpio": 17,
    },
    "toolchain": {
        "idf_rust_image": idf_img,
        "offline_rebuild_verified": os.environ.get("OFFLINE_REBUILD_VERIFIED", "0") == "1",
        "offline_rebuild_note": (
            "Air-gapped rebuild requires archived Cargo registry and populated "
            "ESP-IDF .embuild cache or a baked offline OCI builder image verified "
            "under --network=none (see ADR-0050 and VER-OTA-05)."
        ),
    },
    "dependency_inputs_sha256": {
        rel: sha256_file(os.path.join(proj_root, rel)) for rel in dep_inputs
    },
    "artifacts": {
        "firmware.bin": {
            "bytes": os.path.getsize(os.path.join(stage_dir, "firmware.bin")),
            "sha256": sha256_file(os.path.join(stage_dir, "firmware.bin")),
            "usage": "HTTP OTA upload (/update, /api/ota) into inactive ota_0/ota_1 slot",
        },
        "bootloader.bin": {
            "bytes": os.path.getsize(os.path.join(stage_dir, "bootloader.bin")),
            "sha256": sha256_file(os.path.join(stage_dir, "bootloader.bin")),
            "rollback_enabled": True,
            "usage": "ESP-IDF compiled bootloader at 0x1000 (embedded and verified inside firmware-merged.bin)",
        },
        "firmware-merged.bin": {
            "bytes": os.path.getsize(os.path.join(stage_dir, "firmware-merged.bin")),
            "sha256": sha256_file(os.path.join(stage_dir, "firmware-merged.bin")),
            "usage": "Full 0x0 serial flash (custom rollback bootloader + partition table + ota_0)",
        },
    },
    "verification_evidence": {
        "summary_counts": counts,
        "total_cases": len(ver_cases),
        "sources_sha256": ver_files,
        "cases": ver_cases,
    },
}

with open(os.path.join(stage_dir, "manifest.json"), "w", encoding="utf-8") as fh:
    json.dump(manifest, fh, indent=2, sort_keys=False)
    fh.write("\n")
PY

(
  cd "$STAGE_DIR"
  sha256sum firmware.bin bootloader.bin firmware-merged.bin Cargo.lock sdkconfig.defaults partitions.csv LICENSE manifest.json > SHA256SUMS
)

# Reproducible archive: fixed member order, no uid/gid, fixed mtime, and a
# gzip stream without an embedded timestamp.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
  -C "$RELEASE_ROOT" -cf - "$PKG_NAME" | gzip -n > "$TARBALL"
(cd "$RELEASE_ROOT" && sha256sum "$(basename "$TARBALL")" > "$(basename "$TARBALL").sha256")

echo "Packaged release: $TARBALL"
ls -lh "$TARBALL" "$STAGE_DIR/manifest.json" "$STAGE_DIR/SHA256SUMS"
