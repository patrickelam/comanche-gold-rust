//! Plain stdout server-event logging.

const MAX_LOG_CHARS: usize = 512;

/// Escape terminal/control characters before untrusted protocol text reaches
/// stdout. Newlines become visible escapes rather than forged extra log rows,
/// and very long messages cannot flood the terminal/log collector.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_LOG_CHARS));
    let mut chars = text.chars();
    let mut count = 0usize;
    while count < MAX_LOG_CHARS {
        let Some(ch) = chars.next() else { break };
        count += 1;
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{{{:04x}}}", ch as u32)),
            ch => out.push(ch),
        }
    }
    if chars.next().is_some() {
        out.push_str("... [truncated]");
    }
    out
}

/// One server-event line on stdout — lobby lifecycle, joins/leaves, and
/// epoch events. Deliberately plain: `cg-server <unix> | <text>`.
pub fn log(text: &str) {
    println!("cg-server {} | {}", crate::clock::unix_now(), sanitize(text));
}

#[cfg(test)]
mod tests {
    #[test]
    fn sanitize_escapes_control_text_and_bounds_length() {
        assert_eq!(super::sanitize("hello\nescape\u{1b}[31m"), "hello\\nescape\\u{001b}[31m");
        let long = "x".repeat(super::MAX_LOG_CHARS + 20);
        let sanitized = super::sanitize(&long);
        assert!(sanitized.ends_with("... [truncated]"));
        assert!(!sanitized.contains('\n'));
    }
}
