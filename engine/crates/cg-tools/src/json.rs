use std::collections::BTreeMap;

pub fn string(value: &str) -> String {
    let mut out = String::new();
    push_string(&mut out, value);
    out
}

pub fn push_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < '\u{20}' => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

pub fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 15) as usize] as char);
    }
    out
}

pub fn push_u8_counts(out: &mut String, counts: &BTreeMap<u8, usize>, key: &str) {
    out.push('[');
    for (index, (value, count)) in counts.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str("{\"");
        out.push_str(key);
        out.push_str("\":");
        out.push_str(&value.to_string());
        out.push_str(",\"count\":");
        out.push_str(&count.to_string());
        out.push('}');
    }
    out.push(']');
}

pub fn push_i32_array(out: &mut String, values: &[i32]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
    out.push(']');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_escapes_strings() {
        assert_eq!(string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        assert_eq!(string("\u{01}"), "\"\\u0001\"");
    }
}
