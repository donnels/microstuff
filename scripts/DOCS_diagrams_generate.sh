#!/usr/bin/env bash
# Render every *.plantuml file in the repository to companion .svg and .png files.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$SCRIPT_DIR/lib/container.sh"

PLANTUML_IMAGE="${PLANTUML_IMAGE:-docker.io/plantuml/plantuml:1.2025.4}"
SCHEMDRAW_IMAGE="${SCHEMDRAW_IMAGE:-localhost/microstuff-schemdraw:0.20}"
container_engine

USERNS_ARGS=()
if [[ "$CONTAINER_ENGINE_SELECTED" == "podman" ]]; then
  USERNS_ARGS+=(--userns=keep-id)
fi

ensure_schemdraw_image() {
  if ! container_host image exists "$SCHEMDRAW_IMAGE" 2>/dev/null; then
    echo "Building Schemdraw image $SCHEMDRAW_IMAGE ($CONTAINER_ENGINE_SELECTED)..."
    container_host build -t "$SCHEMDRAW_IMAGE" "$SCRIPT_DIR/schemdraw"
  fi
}

apply_png_gradient() {
  local dir="$1"
  shift
  ensure_schemdraw_image
  container_host run --rm "${USERNS_ARGS[@]}" \
    -e HOME=/tmp \
    -v "$SCRIPT_DIR/schemdraw/apply_gradient_bg.py:/tools/apply_gradient_bg.py:ro,Z" \
    -v "$dir:/diagrams:Z" \
    -w /diagrams \
    "$SCHEMDRAW_IMAGE" \
    /tools/apply_gradient_bg.py "$@"
}

mapfile -t DIRS < <(find "$REPO_ROOT" -name '*.plantuml' -not -path '*/.git/*' -exec dirname {} \; | sort -u)
if [[ "${#DIRS[@]}" -gt 0 ]]; then
  echo "Rendering PlantUML diagrams using $PLANTUML_IMAGE ($CONTAINER_ENGINE_SELECTED)..."
  for dir in "${DIRS[@]}"; do
    rel="${dir#"$REPO_ROOT/"}"
    echo "  $rel/*.plantuml -> PNG + SVG"
    container_host run --rm "${USERNS_ARGS[@]}" \
      -e HOME=/tmp \
      -e JAVA_TOOL_OPTIONS=-Duser.home=/tmp \
      -v "$dir:/diagrams:Z" \
      -w /diagrams \
      "$PLANTUML_IMAGE" \
      -tpng /diagrams/*.plantuml
    container_host run --rm "${USERNS_ARGS[@]}" \
      -e HOME=/tmp \
      -e JAVA_TOOL_OPTIONS=-Duser.home=/tmp \
      -v "$dir:/diagrams:Z" \
      -w /diagrams \
      "$PLANTUML_IMAGE" \
      -tsvg /diagrams/*.plantuml
  done
fi

mapfile -t SD_FILES < <(find "$REPO_ROOT" -path '*/images/circuit-*.py' -not -path '*/.git/*' | sort)
if [[ "${#SD_FILES[@]}" -gt 0 ]]; then
  ensure_schemdraw_image
  echo "Rendering Schemdraw circuit schematics using $SCHEMDRAW_IMAGE ($CONTAINER_ENGINE_SELECTED)..."
  for sdf in "${SD_FILES[@]}"; do
    dir="$(dirname "$sdf")"
    base="$(basename "$sdf")"
    png_name="${base%.py}.png"
    rel="${sdf#"$REPO_ROOT/"}"
    echo "  $rel -> PNG (#FFF->#AAF gradient) + SVG (#FFF)"
    container_host run --rm "${USERNS_ARGS[@]}" \
      -e HOME=/tmp \
      -e MPLCONFIGDIR=/tmp \
      -v "$dir:/diagrams:Z" \
      -w /diagrams \
      "$SCHEMDRAW_IMAGE" \
      "/diagrams/$base"
    apply_png_gradient "$dir" "/diagrams/$png_name"
  done
fi

# Export KiCad schematics (.kicad_sch) to SVG + PDF if kicad-cli (native or Flatpak) is available
mapfile -t KICAD_FILES < <(find "$REPO_ROOT" -name '*.kicad_sch' -not -path '*/.git/*' | sort)
if [[ "${#KICAD_FILES[@]}" -gt 0 ]]; then
  KICAD_CMD=()
  if command -v kicad-cli >/dev/null 2>&1; then
    KICAD_CMD=(kicad-cli)
  elif command -v host-spawn >/dev/null 2>&1 && host-spawn flatpak info org.kicad.KiCad >/dev/null 2>&1; then
    KICAD_CMD=(host-spawn flatpak run --command=kicad-cli org.kicad.KiCad)
  elif command -v flatpak >/dev/null 2>&1 && flatpak info org.kicad.KiCad >/dev/null 2>&1; then
    KICAD_CMD=(flatpak run --command=kicad-cli org.kicad.KiCad)
  fi
  if [[ "${#KICAD_CMD[@]}" -gt 0 ]]; then
    echo "Exporting KiCad schematics using ${KICAD_CMD[*]}..."
    for kf in "${KICAD_FILES[@]}"; do
      proj_dir="$(cd "$(dirname "$kf")/../.." && pwd)"
      out_img_dir="$proj_dir/images"
      out_pdf="${kf%.kicad_sch}.pdf"
      rel="${kf#"$REPO_ROOT/"}"
      echo "  $rel -> SVG + PDF"
      mkdir -p "$out_img_dir"
      "${KICAD_CMD[@]}" sch export svg --output "$out_img_dir/" "$kf"
      "${KICAD_CMD[@]}" sch export pdf --output "$out_pdf" "$kf"
      rm -f "${kf%.kicad_sch}.kicad_prl"
    done
  else
    echo "NOTE: kicad-cli not found; keeping checked-in KiCad SVG/PDF exports."
  fi
fi

echo "Done."
