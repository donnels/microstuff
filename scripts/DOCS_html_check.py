#!/usr/bin/env python3
"""Verify published GitHub Pages HTML integrity (links, anchors, and data-URI images).

Checks the actual published HTML output (not just AsciiDoc source syntax):
1. Every `#fragment` href resolves to an existing `id` in the document.
2. Every relative `href` resolves to an existing file inside the publication directory.
3. Every `<img>` uses an embedded `data:` URI (zero external or broken relative image paths).
"""

from html.parser import HTMLParser
import os
import sys
from urllib.parse import unquote, urlsplit


class PublishedHtmlAuditor(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.ids: set[str] = set()
        self.hrefs: list[str] = []
        self.img_srcs: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        attr_map = dict(attrs)
        elem_id = attr_map.get("id")
        if elem_id:
            self.ids.add(elem_id)
        if tag == "a":
            href = attr_map.get("href")
            if href is not None:
                self.hrefs.append(href)
        elif tag == "img":
            src = attr_map.get("src")
            if src is not None:
                self.img_srcs.append(src)


def audit_html(html_path: str) -> int:
    html_path = os.path.abspath(html_path)
    pub_dir = os.path.dirname(html_path)
    if not os.path.isfile(html_path):
        print(f"ERROR: Published HTML file not found: {html_path}", file=sys.stderr)
        return 1

    with open(html_path, "r", encoding="utf-8") as fh:
        content = fh.read()

    auditor = PublishedHtmlAuditor()
    auditor.feed(content)

    errors: list[str] = []
    internal_anchors = 0
    relative_links = 0
    external_links = 0
    data_uri_images = 0

    for href in auditor.hrefs:
        if not href:
            continue
        if href.startswith("#"):
            internal_anchors += 1
            frag = unquote(href[1:])
            if frag and frag not in auditor.ids:
                errors.append(f"Dangling internal anchor: href='{href}'")
            continue

        parts = urlsplit(href)
        if parts.scheme in ("http", "https", "mailto", "tel", "data", "javascript"):
            external_links += 1
            continue

        relative_links += 1
        rel_path = unquote(parts.path)
        resolved = os.path.normpath(os.path.join(pub_dir, rel_path))
        if not resolved.startswith(pub_dir + os.sep) and resolved != pub_dir:
            errors.append(f"Relative link escapes publication dir: href='{href}'")
        elif not os.path.exists(resolved):
            errors.append(
                f"Broken relative link in published HTML: href='{href}' (missing {resolved})"
            )

    for src in auditor.img_srcs:
        if src.startswith("data:"):
            data_uri_images += 1
        else:
            errors.append(f"Non-data-URI image in published HTML: src='{src[:120]}'")

    print(
        f"Published HTML check ({os.path.basename(html_path)}): "
        f"anchors={internal_anchors}, relative_links={relative_links}, "
        f"external_links={external_links}, data_uri_images={data_uri_images}, "
        f"errors={len(errors)}"
    )
    if errors:
        for err in errors:
            print(f"  ERROR: {err}", file=sys.stderr)
        return 1
    if data_uri_images == 0:
        print("  ERROR: Expected embedded data-URI diagrams in published HTML, found 0", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(f"Usage: {sys.argv[0]} <path/to/docs/index.html>", file=sys.stderr)
        sys.exit(2)
    sys.exit(audit_html(sys.argv[1]))
