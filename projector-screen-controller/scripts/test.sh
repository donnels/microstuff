#!/usr/bin/env bash
# Run pure-Rust host unit tests for screen-core (interlock, inversion, timers, jog, parser).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJ_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$PROJ_ROOT/.." && pwd)"
source "$REPO_ROOT/scripts/lib/container.sh"
source "$SCRIPT_DIR/toolchain.env"
container_engine

USERNS_ARGS=()
[[ "$CONTAINER_ENGINE_SELECTED" == "podman" ]] && USERNS_ARGS+=(--userns=keep-id)

container_host run --rm "${USERNS_ARGS[@]}" \
  --user 0:0 -e CONTAINER_UID="$(id -u)" -e CONTAINER_GID="$(id -g)" \
  -e HOME=/tmp \
  --entrypoint /container-user.sh \
  -v "$SCRIPT_DIR/container-user.sh:/container-user.sh:ro,Z" \
  -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR=/tmp/target \
  -e RUSTUP_HOME=/home/esp/.rustup \
  -v "$PROJ_ROOT/crates/screen-core:/work:ro,Z" \
  -v "$PROJ_ROOT/crates/screen-fw/src/responses.rs:/responses.rs:ro,Z" \
  -v "$PROJ_ROOT/crates/screen-fw/src/http_util.rs:/http_util.rs:ro,Z" \
  -v "$PROJ_ROOT/crates/screen-fw/src/users.rs:/users.rs:ro,Z" \
  -w /work \
  "$IDF_RUST_IMAGE" \
  bash -c 'set -euo pipefail; cargo test --locked -- --nocapture; rustc --test /responses.rs -o /tmp/http-tests; /tmp/http-tests; rustc --test /http_util.rs -o /tmp/http-util-tests; /tmp/http-util-tests; rustc --test /users.rs -o /tmp/users-tests; /tmp/users-tests'

python3 - "$PROJ_ROOT/crates/screen-fw/src/openapi.rs" <<'PY'
import json
import pathlib
import re
import sys

source = pathlib.Path(sys.argv[1]).read_text()
match = re.search(r'OPENAPI_JSON: &str = r(#+)"(.*?)"\1;', source, re.S)
assert match, "Missing OpenAPI Rust literal"
spec = json.loads(match.group(2))
assert set(spec["components"]["schemas"]["CommandAcknowledgement"]["required"]) == {"ok", "accepted", "command", "state"}
for route in ("/api/up", "/api/down", "/api/stop", "/api/jog/up", "/api/jog/down", "/api/command"):
    responses = spec["paths"][route]["post"]["responses"]
    assert responses["200"]["content"]["application/json"]["schema"]["$ref"] == "#/components/schemas/CommandAcknowledgement"
    assert "503" in responses
print("PASS: OpenAPI enqueue acknowledgement and rejection contracts")
PY
