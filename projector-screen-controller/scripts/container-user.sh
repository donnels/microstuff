#!/usr/bin/env bash
# The pinned image has a private home and an owner-executable linker. Change
# only those container files, then drop root before touching bind mounts.
set -euo pipefail
: "${CONTAINER_UID:?Missing container UID}"
: "${CONTAINER_GID:?Missing container GID}"
chmod a+rx /home/esp /home/esp/.cargo/bin/ldproxy
exec setpriv --reuid="$CONTAINER_UID" --regid="$CONTAINER_GID" --clear-groups "$@"
