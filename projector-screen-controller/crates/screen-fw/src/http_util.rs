//! Pure, host-testable HTTP/form/auth helper functions for `screen-fw`
//! (extracted from `web.rs` / `ui.rs` so they can be unit-tested without
//! esp-idf, following the `responses.rs` pattern; audit Q1).
//!
//! No esp-idf or crate dependencies: this file is compiled standalone by
//! `scripts/test.sh` via `rustc --test`.

/// Decode standard base64 (with optional `=` padding) into a UTF-8 string.
/// Returns `None` on any character outside the base64 alphabet.
pub fn base64_decode(input: &str) -> Option<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut val = 0u32;
    let mut bits = 0i32;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let idx = TABLE.iter().position(|&c| c == b)? as u32;
        val = (val << 6) | idx;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((val >> bits) & 0xFF) as u8);
        }
    }
    String::from_utf8(out).ok()
}

/// Percent-decode a URL-encoded form component: `+` becomes space and
/// `%XX` (both hex digits required) becomes the raw byte. Malformed escapes
/// such as `%zz` or `%+1` are emitted literally and deterministically.
pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &bytes[i + 1..i + 3];
            // Both trailing bytes must be ASCII hex digits, so `+`/`-` signs
            // (which `from_str_radix` would otherwise accept) are impossible
            // and malformed escapes like `%zz` or `%+1` stay literal.
            let decoded = std::str::from_utf8(hex)
                .ok()
                .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = decoded {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse an `application/x-www-form-urlencoded` body. Later duplicate keys
/// overwrite earlier ones.
pub fn parse_form(body: &[u8]) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let text = String::from_utf8_lossy(body);
    for pair in text.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(url_decode(k), url_decode(v));
        }
    }
    map
}

/// Escape text for interpolation into HTML element content and into
/// single- or double-quoted attribute values.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escape one field of a `WIFI:` QR payload per the Wi-Fi QR escaping rules:
/// backslash-escape `\` `;` `,` `:` `"` (audit X9: previously the passphrase
/// was interpolated raw, so a `;` or `"` in a passphrase produced an invalid
/// or misparsed label).
pub fn wifi_qr_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        if matches!(ch, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Build a `WIFI:T:WPA;S:<ssid>;P:<pass>;;` QR payload with both fields
/// escaped for the Wi-Fi QR format.
pub fn wifi_qr_payload(ssid: &str, passphrase: &str) -> String {
    format!(
        "WIFI:T:WPA;S:{};P:{};;",
        wifi_qr_escape(ssid),
        wifi_qr_escape(passphrase)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decode_known_vectors() {
        assert_eq!(base64_decode(""), Some(String::new()));
        assert_eq!(base64_decode("dXNlcjpwYXNz"), Some("user:pass".into()));
        assert_eq!(
            base64_decode("YWRtaW46bW90b3Itc2V0dXA="),
            Some("admin:motor-setup".into())
        );
        // No padding required by this decoder.
        assert_eq!(base64_decode("dXNlcjpwYXNz="), Some("user:pass".into()));
    }

    #[test]
    fn base64_decode_malformed_input_is_rejected() {
        assert_eq!(base64_decode("!!"), None);
        assert_eq!(base64_decode("abc def"), None);
        assert_eq!(base64_decode("dXNlcg\n"), None);
        // Lone character contributes only 6 bits -> zero bytes, deterministically.
        assert_eq!(base64_decode("A"), Some(String::new()));
        // Padding stops decoding at the first '='.
        assert_eq!(base64_decode("dXNlcjpwYXNz=trailing"), Some("user:pass".into()));
    }

    #[test]
    fn base64_decode_non_utf8_payload_is_rejected() {
        // 0xFF 0xFF is not valid UTF-8.
        assert_eq!(base64_decode("//8="), None);
    }

    #[test]
    fn url_decode_plus_is_space_and_percent_escapes_decode() {
        assert_eq!(url_decode("a+b"), "a b");
        assert_eq!(url_decode("%41%42"), "AB");
        assert_eq!(url_decode("cmd=jog%5Fup"), "cmd=jog_up");
        assert_eq!(url_decode(""), "");
    }

    #[test]
    fn url_decode_malformed_escapes_are_literal() {
        // '%' with no two trailing chars stays literal.
        assert_eq!(url_decode("%4"), "%4");
        assert_eq!(url_decode("abc%"), "abc%");
        // Non-hex digits stay literal.
        assert_eq!(url_decode("%zz"), "%zz");
        // Regression (audit C5): '+1' is not a hex number; decode literally,
        // with '+' still decoded as a space per form semantics.
        assert_eq!(url_decode("%+1"), "% 1");
        assert_eq!(url_decode("%-1"), "%-1");
        // Truncated at end of string stays literal.
        assert_eq!(url_decode("%2"), "%2");
    }

    #[test]
    fn url_decode_round_trips_ascii_bytes() {
        for byte in 0u16..=0x7F {
            let encoded = format!("%{byte:02X}");
            let decoded = url_decode(&encoded);
            assert_eq!(decoded.as_bytes()[0] as u16, byte, "byte {byte} mis-decoded");
        }
        // Non-ASCII bytes decode to the replacement character via
        // `from_utf8_lossy` (documented behavior, not an error).
        assert_eq!(url_decode("%FF"), "\u{FFFD}");
    }

    #[test]
    fn parse_form_basic_and_url_encoding() {
        let form = parse_form(b"cmd=stop&target=relay%5Fdir");
        assert_eq!(form.get("cmd").map(String::as_str), Some("stop"));
        assert_eq!(form.get("target").map(String::as_str), Some("relay_dir"));
    }

    #[test]
    fn parse_form_duplicate_keys_last_wins() {
        let form = parse_form(b"a=1&a=2&b=x");
        assert_eq!(form.get("a").map(String::as_str), Some("2"));
        assert_eq!(form.get("b").map(String::as_str), Some("x"));
    }

    #[test]
    fn parse_form_skips_empty_and_valueless_pairs() {
        // Valueless pairs are dropped; an empty *key* (`=2`) is kept, matching
        // the original `split_once('=')` behavior in web.rs.
        let form = parse_form(b"&&a=1&novalue&=2");
        assert_eq!(form.len(), 2);
        assert_eq!(form.get("a").map(String::as_str), Some("1"));
        assert_eq!(form.get("").map(String::as_str), Some("2"));
    }

    #[test]
    fn parse_form_handles_large_values_without_panic() {
        let big = "v".repeat(64 * 1024);
        let body = format!("k={big}");
        let form = parse_form(body.as_bytes());
        assert_eq!(form.get("k").map(|s| s.len()), Some(64 * 1024));
    }

    #[test]
    fn html_escape_escapes_content_and_attribute_contexts() {
        assert_eq!(html_escape("plain"), "plain");
        assert_eq!(html_escape("<script>&\"'</script>"), "&lt;script&gt;&amp;&quot;&#39;&lt;/script&gt;");
        assert_eq!(html_escape(""), "");
        // Unicode passes through unchanged.
        assert_eq!(html_escape("héllo→"), "héllo→");
    }

    #[test]
    fn wifi_qr_payload_escapes_special_characters() {
        assert_eq!(
            wifi_qr_payload("motor-setup", "motor-setup"),
            "WIFI:T:WPA;S:motor-setup;P:motor-setup;;"
        );
        // Regression (audit X9): ';' and '"' in the passphrase must be escaped,
        // and a literal '\' is doubled.
        assert_eq!(
            wifi_qr_payload("my;net", r#"pa:ss,w"ord\"#),
            r#"WIFI:T:WPA;S:my\;net;P:pa\:ss\,w\"ord\\;;"#
        );
        assert_eq!(
            wifi_qr_payload("a,b:c", "d;e"),
            r#"WIFI:T:WPA;S:a\,b\:c;P:d\;e;;"#
        );
    }
}
