#!/usr/bin/env bash
# Build published GitHub Pages output in docs/ (strictly generated data-uri HTML + PDF)
# and lint every standalone .adoc file with --failure-level=WARN into /tmp.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$SCRIPT_DIR/lib/container.sh"

ASCIIDOCTOR_IMAGE="${ASCIIDOCTOR_IMAGE:-docker.io/asciidoctor/docker-asciidoctor:1.89}"
container_engine

# Rebuild docs/ from scratch so only automated published output ever lives there.
rm -rf "$REPO_ROOT/docs"
mkdir -p "$REPO_ROOT/docs"

mapfile -t ADOCS < <(cd "$REPO_ROOT" && find . -name '*.adoc' -not -path './.git/*' -not -path './docs/*' | sed 's|^\./||' | sort)

echo "Linting ${#ADOCS[@]} AsciiDoc sources with --failure-level=WARN ($ASCIIDOCTOR_IMAGE / $CONTAINER_ENGINE_SELECTED)..."
container_host run --rm \
  -v "$REPO_ROOT:/repo:Z" \
  -w /repo \
  --entrypoint sh \
  "$ASCIIDOCTOR_IMAGE" \
  -c 'set -eu
for f in "$@"; do
  asciidoctor --failure-level=WARN -a allow-uri-read -o /tmp/lint.html "$f"
done
echo "  All standalone .adoc sources linted cleanly."' \
  -- "${ADOCS[@]}"

echo "Publishing GitHub Pages output into docs/..."
echo "  HTML (data-uri): README.adoc -> docs/index.html"
container_host run --rm \
  -v "$REPO_ROOT:/repo:Z" \
  -w /repo \
  --entrypoint asciidoctor \
  "$ASCIIDOCTOR_IMAGE" \
  --failure-level=WARN \
  -a allow-uri-read -a data-uri \
  -o docs/index.html \
  README.adoc

echo "  PDF:             README.adoc -> docs/README.pdf"
container_host run --rm \
  -v "$REPO_ROOT:/repo:Z" \
  -w /repo \
  --entrypoint asciidoctor-pdf \
  "$ASCIIDOCTOR_IMAGE" \
  --failure-level=WARN \
  -a allow-uri-read \
  -o docs/README.pdf \
  README.adoc

touch "$REPO_ROOT/docs/.nojekyll"
echo "Verifying published HTML links, anchors, and data-URI images..."
python3 "$SCRIPT_DIR/DOCS_html_check.py" "$REPO_ROOT/docs/index.html"
echo "Published cleanly into docs/:"
ls -lh "$REPO_ROOT/docs/"
