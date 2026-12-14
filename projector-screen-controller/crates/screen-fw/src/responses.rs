pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) >= 0x20 => out.push(c),
            _ => {}
        }
    }
    out
}

pub fn command_response(status: &str, command: &str, result: Result<(), &str>) -> (u16, String) {
    let accepted = result.is_ok();
    let error = result
        .err()
        .map(|e| format!("\"error\":\"{}\",", json_escape(e)))
        .unwrap_or_default();
    (
        if accepted {
            200
        // Rate-limit rejections are client throttling (429), not a device
        // fault (503); the error string is owned by web.rs (`enqueue_command`).
        } else if result.err().is_some_and(|e| e.starts_with("rate limited")) {
            429
        } else {
            503
        },
        format!(
            "{{\"ok\":{accepted},\"accepted\":{accepted},\"command\":\"{}\",{error}{}",
            json_escape(command),
            status
                .strip_prefix('{')
                .expect("status must be a JSON object"),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledges_enqueue_and_preserves_current_status() {
        assert_eq!(
            command_response(r#"{"state":"IDLE","remaining_ms":0}"#, "jog_up", Ok(())),
            (
                200,
                r#"{"ok":true,"accepted":true,"command":"jog_up","state":"IDLE","remaining_ms":0}"#
                    .into()
            ),
        );
    }

    #[test]
    fn fault_and_disconnected_queue_are_explicit_rejections() {
        for error in [
            "relay fault latched; reboot required",
            "command queue unavailable",
        ] {
            let (code, body) = command_response(r#"{"state":"IDLE"}"#, "up", Err(error));
            assert_eq!(code, 503);
            assert_eq!(body, format!(
                "{{\"ok\":false,\"accepted\":false,\"command\":\"up\",\"error\":\"{error}\",\"state\":\"IDLE\"}}"
            ));
        }
    }

    #[test]
    fn rate_limit_rejections_return_429() {
        let (code, body) =
            command_response(r#"{"state":"IDLE"}"#, "jog_up", Err("rate limited (jog_per_minute)"));
        assert_eq!(code, 429);
        assert_eq!(
            body,
            r#"{"ok":false,"accepted":false,"command":"jog_up","error":"rate limited (jog_per_minute)","state":"IDLE"}"#
        );
    }

    #[test]
    fn escapes_error_text_without_breaking_json() {
        let (_, body) = command_response(r#"{"state":"IDLE"}"#, "stop", Err("queue \"closed\"\n"));
        assert!(body.contains(r#""error":"queue \"closed\"\n""#));
    }
}
