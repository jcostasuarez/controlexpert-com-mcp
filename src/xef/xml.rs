//! Text rules of the XML exchange files: escaping and the encoding declaration.

use std::borrow::Cow;

pub fn xml_escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn xml_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Declares UTF-8 in the XML prolog when it says another encoding, so that text already decoded
/// can be written back as UTF-8.
pub fn normalize_prolog_to_utf8(xml: &str) -> Cow<'_, str> {
    let stripped = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let lead_ws = stripped.len() - stripped.trim_start().len();
    let trimmed = &stripped[lead_ws..];

    if !trimmed.starts_with("<?xml")
        || !trimmed
            .as_bytes()
            .get(5)
            .is_some_and(u8::is_ascii_whitespace)
    {
        return Cow::Borrowed(stripped);
    }
    let Some(decl_end) = trimmed.find("?>") else {
        return Cow::Borrowed(stripped);
    };
    let decl = &trimmed[..decl_end];

    // Find the `encoding` pseudo-attribute on a whitespace boundary.
    let mut search_from = 5;
    let enc_pos = loop {
        let Some(rel) = decl[search_from..].find("encoding") else {
            return Cow::Borrowed(stripped);
        };
        let pos = search_from + rel;
        let prev_ok = decl.as_bytes()[pos - 1].is_ascii_whitespace();
        let next_idx = pos + "encoding".len();
        let next_ok = decl
            .as_bytes()
            .get(next_idx)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'=');
        if prev_ok && next_ok {
            break pos;
        }
        search_from = next_idx;
    };

    let after = &decl[enc_pos + "encoding".len()..];
    let after_trim = after.trim_start();
    let Some(after_eq) = after_trim.strip_prefix('=') else {
        return Cow::Borrowed(stripped);
    };
    let after_eq_trim = after_eq.trim_start();
    let Some(quote) = after_eq_trim
        .chars()
        .next()
        .filter(|&c| c == '"' || c == '\'')
    else {
        return Cow::Borrowed(stripped);
    };
    let value_rest = &after_eq_trim[1..];
    let Some(value_len) = value_rest.find(quote) else {
        return Cow::Borrowed(stripped);
    };
    let value = &value_rest[..value_len];
    if value.eq_ignore_ascii_case("utf-8") {
        return Cow::Borrowed(stripped);
    }

    let value_start = value_rest.as_ptr() as usize - stripped.as_ptr() as usize;
    let mut out = String::with_capacity(stripped.len() + 8);
    out.push_str(&stripped[..value_start]);
    out.push_str("UTF-8");
    out.push_str(&stripped[value_start + value_len..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prolog_rewrites_any_non_utf8_encoding() {
        let utf16 = r#"<?xml version="1.0" encoding="UTF-16"?><FEFExchangeFile/>"#;
        assert_eq!(
            normalize_prolog_to_utf8(utf16).as_ref(),
            r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#
        );
        let win1252 =
            r#"<?xml version="1.0" encoding="windows-1252" standalone="yes"?><FEFExchangeFile/>"#;
        assert_eq!(
            normalize_prolog_to_utf8(win1252).as_ref(),
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><FEFExchangeFile/>"#
        );
        let iso = "<?xml version='1.0' encoding = 'ISO-8859-1'?><FEFExchangeFile/>";
        assert_eq!(
            normalize_prolog_to_utf8(iso).as_ref(),
            "<?xml version='1.0' encoding = 'UTF-8'?><FEFExchangeFile/>"
        );
        let utf8 = r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#;
        assert_eq!(normalize_prolog_to_utf8(utf8).as_ref(), utf8);
    }
}
