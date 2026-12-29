//! Messages of the Control Expert output window after an analysis or a build.
//!
//! Severity and place come from the numbers and the layout of the rows, not
//! from words, so it works in any language of the editor.

use crate::{com_scope::ComScope, error::Result};
use serde::Serialize;
use serde_json::{Value, json};

const OUTPUT_WINDOW: &str = "UnityProServer.IApplication.OutputWindow:get";
const CONTENTS: &str = "UnityProServer.IOutputWindow.GetContentsAsArray:method";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    /// `error` or `warning`.
    pub severity: &'static str,
    /// Section or block it belongs to, as Control Expert names it (`Main : [MAST]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// Control Expert error code (`E1061`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub text: String,
    /// How many times it is repeated.
    #[serde(skip_serializing_if = "is_one")]
    pub times: usize,
}

fn is_one(n: &usize) -> bool {
    *n == 1
}

/// Reads the errors and warnings of the last analysis or build of `app`.
pub(crate) async fn read_messages(scope: &mut ComScope<'_>, app: &str) -> Result<Vec<Message>> {
    let window = scope.object(app, OUTPUT_WINDOW, &[]).await?;
    let out = scope
        .call_raw(
            &window,
            CONTENTS,
            &[("pContentAsArray", json!({"$variant": "empty"}))],
        )
        .await?;
    Ok(parse_messages(&out["outputs"]["pContentAsArray"]))
}

/// Rows are `[number, text, ...]`. Those of a section come before its total,
/// `{Main : [MAST]} : 2 errors, 0 warnings`.
pub fn parse_messages(contents: &Value) -> Vec<Message> {
    let rows = contents["$array"].as_array().map_or(&[][..], Vec::as_slice);
    let mut messages: Vec<Message> = Vec::new();
    // Messages seen since the last total.
    let mut open = 0;
    for row in rows {
        let number = row[0].as_i64().unwrap_or_default() as u32;
        let text = row[1].as_str().unwrap_or_default().trim();
        if let Some((place, total)) = section_total(text) {
            let first = messages.len() - total.min(messages.len() - open);
            for m in &mut messages[first..] {
                m.place = Some(place.to_owned());
            }
            open = messages.len();
            continue;
        }
        let severity = match number >> 30 {
            0 => continue,
            1 => "warning",
            _ => "error",
        };
        messages.push(located(severity, text));
    }
    let mut unique: Vec<Message> = Vec::new();
    for m in messages {
        let same = |u: &&mut Message| {
            Message {
                times: 1,
                ..(**u).clone()
            } == m
        };
        match unique.iter_mut().find(same) {
            Some(u) => u.times += 1,
            None => unique.push(m),
        }
    }
    unique
}

/// Place and number of messages of a `{place} : n errors, m warnings` row.
fn section_total(text: &str) -> Option<(&str, usize)> {
    let (place, rest) = text.strip_prefix('{')?.split_once('}')?;
    let mut numbers = rest
        .split(|c: char| !c.is_ascii_digit())
        .filter(|n| !n.is_empty())
        .map(|n| n.parse::<usize>().ok());
    let total = numbers.next()?? + numbers.next()??;
    // Other rows with a place carry percentages.
    (numbers.next().is_none() && !rest.contains('%')).then_some((place.trim(), total))
}

/// Splits `(l: 1, c: 6) E1061 text`.
fn located(severity: &'static str, text: &str) -> Message {
    let mut message = Message {
        severity,
        place: None,
        line: None,
        column: None,
        code: None,
        text: text.to_owned(),
        times: 1,
    };
    let mut rest = text;
    if let Some((position, after)) = rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
        let mut numbers = position
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse().ok());
        if let (Some(line), Some(column)) = (numbers.next(), numbers.next()) {
            (message.line, message.column) = (Some(line), Some(column));
            rest = after.trim_start();
        }
    }
    if let Some((code, after)) = rest.split_once(' ')
        && code.len() > 1
        && code.starts_with('E')
        && code[1..].bytes().all(|b| b.is_ascii_digit())
    {
        message.code = Some(code.to_owned());
        rest = after;
    }
    message.text = rest.trim().to_owned();
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows as Control Expert 15.1 returns them.
    fn sample(rows: Value) -> Vec<Message> {
        parse_messages(&json!({ "$array": rows }))
    }

    #[test]
    fn messages_get_severity_section_and_position() {
        let found = sample(json!([
            [0, "Analizando...", 386, null],
            [
                536870913,
                "{Red Ethernet}\t: \tEntrada=0,00% - Salida=0,00% (77,00%)",
                386,
                null
            ],
            [
                678373237,
                "Mantener vínculos de salida en EF deshabilitado (EN=0)",
                386,
                null
            ],
            [
                0,
                "{Pines : [MAST]}\t: \t0 errores, 0 advertencias",
                386,
                null
            ],
            [
                -1610611675,
                "(l: 1, c: 6) E1061 Símbolo no definido 'NOEXISTE'",
                386,
                null
            ],
            [
                -1610611644,
                "(l: 2, c: 1) E1092 Los tipos de datos no coinciden",
                386,
                null
            ],
            [
                0,
                "{Code : [MAST]}\t: \t2 errores, 0 advertencias",
                386,
                null
            ],
            [-1610612736, "Fallo de análisis de objetos", 386, null],
            [
                0,
                "{Last : [MAST]}\t: \t0 errores, 0 advertencias",
                386,
                null
            ]
        ]));
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0].place.as_deref(), Some("Code : [MAST]"));
        assert_eq!((found[0].line, found[0].column), (Some(1), Some(6)));
        assert_eq!(found[0].code.as_deref(), Some("E1061"));
        assert_eq!(found[0].text, "Símbolo no definido 'NOEXISTE'");
        // A general message is not blamed on the section that comes after it.
        assert_eq!(found[2].place, None);
        assert!(found.iter().all(|m| m.severity == "error"));
    }

    #[test]
    fn repeated_warnings_are_counted_and_no_contents_is_no_messages() {
        let row = json!([
            1620443136,
            "Advertencia: La variable 'C' se ha escrito más de una vez.",
            386,
            null
        ]);
        let found = sample(json!([row, row, row]));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].severity, found[0].times), ("warning", 3));
        assert!(parse_messages(&Value::Null).is_empty());
    }
}
