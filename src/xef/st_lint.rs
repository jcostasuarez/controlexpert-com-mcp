//! IEC 61131-3 Structured Text (ST) tokenizer, reference extractor, and static linter.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// IEC 61131-3 / Control Expert reserved keywords (uppercase).
pub const IEC_KEYWORDS: &[&str] = &[
    "ACTION",
    "AND",
    "ANDN",
    "ARRAY",
    "AT",
    "BOOL",
    "BY",
    "BYTE",
    "CAL",
    "CALC",
    "CALCN",
    "CASE",
    "CD",
    "CDT",
    "CLK",
    "CONCAT",
    "CONFIGURATION",
    "CONSTANT",
    "CTD",
    "CTU",
    "CTUD",
    "CU",
    "CV",
    "D",
    "DATE",
    "DATE_AND_TIME",
    "DINT",
    "DO",
    "DS",
    "DT",
    "DWORD",
    "EBOOL",
    "ELSE",
    "ELSIF",
    "END_ACTION",
    "END_CASE",
    "END_CONFIGURATION",
    "END_FOR",
    "END_FUNCTION",
    "END_FUNCTION_BLOCK",
    "END_IF",
    "END_PROGRAM",
    "END_REPEAT",
    "END_RESOURCE",
    "END_STEP",
    "END_STRUCT",
    "END_TRANSITION",
    "END_TYPE",
    "END_VAR",
    "END_WHILE",
    "EN",
    "ENO",
    "EQ",
    "EXIT",
    "F_EDGE",
    "FALSE",
    "FOR",
    "FROM",
    "FUNCTION",
    "FUNCTION_BLOCK",
    "GE",
    "GT",
    "IF",
    "IN",
    "INITIAL_STEP",
    "INT",
    "JMP",
    "JMPC",
    "JMPCN",
    "L",
    "LD",
    "LDN",
    "LE",
    "LINT",
    "LREAL",
    "LT",
    "LWORD",
    "MOD",
    "MOVE",
    "MUL",
    "N",
    "NE",
    "NOT",
    "OF",
    "ON",
    "OR",
    "ORN",
    "P",
    "P0",
    "P1",
    "PRIORITY",
    "PROGRAM",
    "PT",
    "PV",
    "Q",
    "Q1",
    "QU",
    "QD",
    "R",
    "R1",
    "R_EDGE",
    "READ_ONLY",
    "READ_WRITE",
    "REAL",
    "RELEASE",
    "REPEAT",
    "RESOURCE",
    "RET",
    "RETAIN",
    "RETC",
    "RETCN",
    "RETURN",
    "S",
    "S1",
    "SD",
    "SHL",
    "SHR",
    "SINGLE",
    "SINT",
    "SL",
    "ST",
    "STEP",
    "STN",
    "STRING",
    "STRUCT",
    "SUB",
    "TASK",
    "THEN",
    "TIME",
    "TIME_OF_DAY",
    "TO",
    "TOD",
    "TOF",
    "TON",
    "TP",
    "TRANSITION",
    "TRUE",
    "TYPE",
    "UDINT",
    "UINT",
    "ULINT",
    "UNTIL",
    "USINT",
    "VAR",
    "VAR_ACCESS",
    "VAR_CONFIG",
    "VAR_EXTERNAL",
    "VAR_GLOBAL",
    "VAR_IN_OUT",
    "VAR_INPUT",
    "VAR_OUTPUT",
    "VAR_TEMP",
    "WHILE",
    "WITH",
    "WORD",
    "WSTRING",
    "XOR",
    "XORN",
];

/// Standard IEC / Control Expert elementary types (uppercase).
pub const IEC_BUILTIN_TYPES: &[&str] = &[
    "BOOL",
    "EBOOL",
    "BYTE",
    "WORD",
    "DWORD",
    "LWORD",
    "SINT",
    "USINT",
    "INT",
    "UINT",
    "DINT",
    "UDINT",
    "LINT",
    "ULINT",
    "REAL",
    "LREAL",
    "TIME",
    "DATE",
    "TOD",
    "TIME_OF_DAY",
    "DT",
    "DATE_AND_TIME",
    "STRING",
    "WSTRING",
    "ANY",
    "ANY_BIT",
    "ANY_INT",
    "ANY_NUM",
    "ANY_REAL",
    "TON",
    "TOF",
    "TP",
    "CTU",
    "CTD",
    "CTUD",
    "R_TRIG",
    "F_TRIG",
    "RS",
    "SR",
];

/// Common built-in IEC / Control Expert functions (uppercase) that shouldn't be flagged as undeclared variables.
pub const IEC_BUILTIN_FUNCS: &[&str] = &[
    "ABS",
    "SQRT",
    "LN",
    "LOG",
    "EXP",
    "SIN",
    "COS",
    "TAN",
    "ASIN",
    "ACOS",
    "ATAN",
    "EXPT",
    "ADD",
    "SUB",
    "MUL",
    "DIV",
    "MOD",
    "MOVE",
    "SHL",
    "SHR",
    "ROL",
    "ROR",
    "SEL",
    "MAX",
    "MIN",
    "LIMIT",
    "MUX",
    "LEN",
    "LEFT",
    "RIGHT",
    "MID",
    "CONCAT",
    "INSERT",
    "DELETE",
    "REPLACE",
    "FIND",
    "INT_TO_REAL",
    "REAL_TO_INT",
    "DINT_TO_REAL",
    "REAL_TO_DINT",
    "INT_TO_DINT",
    "DINT_TO_INT",
    "INT_TO_WORD",
    "WORD_TO_INT",
    "BOOL_TO_INT",
    "INT_TO_BOOL",
    "EBOOL_TO_BOOL",
    "BOOL_TO_EBOOL",
    "WORD_TO_BOOL",
    "BOOL_TO_WORD",
    "DWORD_TO_REAL",
    "REAL_TO_DWORD",
    "WORD_TO_BYTE",
    "BYTE_TO_WORD",
    "INT_TO_UINT",
    "UINT_TO_INT",
    "DINT_TO_UDINT",
    "UDINT_TO_DINT",
    "TIME_TO_DINT",
    "DINT_TO_TIME",
    "TIME_TO_REAL",
    "INT_TO_STRING",
    "STRING_TO_INT",
    "REAL_TO_STRING",
    "STRING_TO_REAL",
    "DINT_TO_STRING",
    "STRING_TO_DINT",
    "TRUNC",
    "ROUND",
    "INC",
    "DEC",
    "SET",
    "RESET",
    "RE",
    "FE",
    "READ_VAR",
    "WRITE_VAR",
    "ADDM",
    "ADDMX",
    "DATA_EXCH",
    "RRTC_DT",
    "WRTC_DT",
    "SWAP",
    "WORD_AS_BYTE",
    "BYTE_AS_WORD",
    "WORD_AS_DINT",
    "DINT_AS_WORD",
    "INT_AS_DINT",
    "DINT_AS_INT",
    "EXTRACT",
    "BIT_TO_WORD",
    "WORD_TO_BIT",
    "COPY_ARINT_ARREAL",
    "MOVE_INT_AREBOOL",
    "SCALE",
    "HYST",
    "PIDFF",
    "RAMP",
    "LEAD_LAG",
];

pub fn is_iec_keyword(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    IEC_KEYWORDS.contains(&up.as_str())
}

pub fn is_valid_iec_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if name.ends_with('_') || name.contains("__") {
        // Control Expert allows leading underscore and single underscores; consecutive `__` is non-IEC.
        // Still allow single trailing underscore only if strictly needed? Keep strict IEC check:
        if name.contains("__") {
            return false;
        }
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !is_iec_keyword(name)
}

pub fn is_builtin_type(type_name: &str) -> bool {
    let up = type_name.trim().to_ascii_uppercase();
    if IEC_BUILTIN_TYPES.contains(&up.as_str()) {
        return true;
    }
    if up.starts_with("STRING[") || up.starts_with("ARRAY[") || up.starts_with("ARRAY ") {
        return true;
    }
    // Control Expert hardware IODDT types (e.g. T_ANA_IN_BMX, T_DIS_IN_STD, T_COM_ETH, T_M_CPT_STD, T_GEN_MOD)
    if up.starts_with("T_") {
        return true;
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Ident(String),
    Number(String),
    StringLit,
    Address(String),
    Assign, // :=
    Eq,     // =
    Ne,     // <>
    Le,     // <=
    Ge,     // >=
    Lt,
    Gt,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    Comma,
    Semicolon,
    Colon,
    Other(char),
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StDiagnostic {
    pub code: String,
    /// `error` or `warning`
    pub severity: String,
    pub line: usize,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StVarUse {
    /// Root identifier name (before `.field` or `[idx]`).
    pub root: String,
    /// Full dotted access if present (e.g. `Motor1.Run`).
    pub full: String,
    pub line: usize,
    pub is_write: bool,
    pub is_call: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StLintResult {
    pub lines: usize,
    pub errors: usize,
    pub warnings: usize,
    pub diagnostics: Vec<StDiagnostic>,
}

/// Tokenizes ST code while recording unclosed comments or string literals.
pub fn tokenize_st(code: &str) -> (Vec<Token>, Vec<StDiagnostic>) {
    let mut tokens = Vec::new();
    let mut diags = Vec::new();
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment: //
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment: (* ... *) (nested supported in Control Expert)
        if b == b'(' && i + 1 < len && bytes[i + 1] == b'*' {
            let start_line = line;
            let mut depth = 1usize;
            i += 2;
            while i < len && depth > 0 {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if bytes[i] == b'(' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b')' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                diags.push(StDiagnostic {
                    code: "CE2001".into(),
                    severity: "error".into(),
                    line: start_line,
                    message: "Unclosed block comment `(* ... *)`".into(),
                    hint: Some("Add a matching `*)` to close the comment.".into()),
                });
            }
            continue;
        }
        // String literal '...' or "..."
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start_line = line;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'$' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    closed = true;
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            if !closed {
                diags.push(StDiagnostic {
                    code: "CE2002".into(),
                    severity: "error".into(),
                    line: start_line,
                    message: "Unclosed string literal".into(),
                    hint: Some("Close the string with a matching quote.".into()),
                });
            }
            tokens.push(Token {
                kind: TokenKind::StringLit,
                line: start_line,
            });
            continue;
        }
        // Direct address: %MW100, %I0.1.0, %S6, %M10, %SW50, etc.
        if b == b'%' {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'.'
                    || bytes[i] == b'_'
                    || bytes[i] == b':')
            {
                i += 1;
            }
            let addr = String::from_utf8_lossy(&bytes[start..i]).into_owned();
            tokens.push(Token {
                kind: TokenKind::Address(addr),
                line,
            });
            continue;
        }
        // Identifier or typed literal (T#5s, D#2025-01-01, INT#10, 16#FF handled under digits)
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            // Typed literal like T#1s, TIME#500ms, REAL#1.0, DT#2025-01-01-00:00:00
            if i < len && bytes[i] == b'#' {
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_alphanumeric()
                        || matches!(bytes[i], b'_' | b'.' | b'-' | b':' | b'+'))
                {
                    i += 1;
                }
                let lit = String::from_utf8_lossy(&bytes[start..i]).into_owned();
                tokens.push(Token {
                    kind: TokenKind::Number(lit),
                    line,
                });
                continue;
            }
            let ident = String::from_utf8_lossy(&bytes[start..i]).into_owned();
            tokens.push(Token {
                kind: TokenKind::Ident(ident),
                line,
            });
            continue;
        }
        // Numeric literal (including base#hex like 16#FFFF, 2#1010, 1.5e-3)
        if b.is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'#'
                    || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1] != b'.'))
            {
                i += 1;
            }
            let num = String::from_utf8_lossy(&bytes[start..i]).into_owned();
            tokens.push(Token {
                kind: TokenKind::Number(num),
                line,
            });
            continue;
        }
        // Two-char operators
        if i + 1 < len {
            let two = (b, bytes[i + 1]);
            let matched = match two {
                (b':', b'=') => Some(TokenKind::Assign),
                (b'<', b'>') => Some(TokenKind::Ne),
                (b'<', b'=') => Some(TokenKind::Le),
                (b'>', b'=') => Some(TokenKind::Ge),
                (b'=', b'>') => Some(TokenKind::Assign),
                _ => None,
            };
            if let Some(kind) = matched {
                tokens.push(Token { kind, line });
                i += 2;
                continue;
            }
        }
        // Single-char punctuation
        let kind = match b {
            b'=' => TokenKind::Eq,
            b'<' => TokenKind::Lt,
            b'>' => TokenKind::Gt,
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b'.' => TokenKind::Dot,
            b',' => TokenKind::Comma,
            b';' => TokenKind::Semicolon,
            b':' => TokenKind::Colon,
            other => TokenKind::Other(other as char),
        };
        tokens.push(Token { kind, line });
        i += 1;
    }

    (tokens, diags)
}

/// Extracts variable/block references (reads, writes, calls) from an ST snippet.
pub fn extract_st_uses(code: &str) -> Vec<StVarUse> {
    let (tokens, _) = tokenize_st(code);
    extract_uses_from_tokens(&tokens)
}

fn extract_uses_from_tokens(tokens: &[Token]) -> Vec<StVarUse> {
    let mut uses = Vec::new();
    let mut i = 0usize;
    let mut paren_depth = 0usize;

    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::LParen => {
                paren_depth += 1;
                i += 1;
            }
            TokenKind::RParen => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            TokenKind::Ident(ident) => {
                let up = ident.to_ascii_uppercase();
                if IEC_KEYWORDS.contains(&up.as_str()) {
                    i += 1;
                    continue;
                }
                // Named formal parameter inside a call: `FB(IN := x, PT := T#1s)` -> skip formal param `IN`
                if paren_depth > 0
                    && matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Assign))
                    && matches!(
                        i.checked_sub(1)
                            .and_then(|p| tokens.get(p))
                            .map(|t| &t.kind),
                        Some(TokenKind::LParen | TokenKind::Comma)
                    )
                {
                    i += 1;
                    continue;
                }

                let line = tokens[i].line;
                let root = ident.clone();
                let mut full = ident.clone();
                let mut j = i + 1;
                // Consume `.field` and `[...]` chain
                while j < tokens.len() {
                    match &tokens[j].kind {
                        TokenKind::Dot => {
                            if let Some(Token {
                                kind: TokenKind::Ident(field),
                                ..
                            }) = tokens.get(j + 1)
                            {
                                full.push('.');
                                full.push_str(field);
                                j += 2;
                            } else if let Some(Token {
                                kind: TokenKind::Number(bit),
                                ..
                            }) = tokens.get(j + 1)
                            {
                                full.push('.');
                                full.push_str(bit);
                                j += 2;
                            } else {
                                break;
                            }
                        }
                        TokenKind::LBracket => {
                            // Skip balanced [...] so inner index variables ARE scanned too:
                            // stop full-chain scan here and let loop scan inside brackets!
                            break;
                        }
                        _ => break,
                    }
                }
                // Check if followed by `:=` (directly or after `[...]`)
                let mut after = j;
                if matches!(
                    tokens.get(after).map(|t| &t.kind),
                    Some(TokenKind::LBracket)
                ) {
                    let mut depth = 0usize;
                    while after < tokens.len() {
                        match tokens[after].kind {
                            TokenKind::LBracket => depth += 1,
                            TokenKind::RBracket => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    after += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        after += 1;
                    }
                }
                let is_call = matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::LParen));
                let is_write = !is_call
                    && matches!(tokens.get(after).map(|t| &t.kind), Some(TokenKind::Assign));

                uses.push(StVarUse {
                    root,
                    full,
                    line,
                    is_write,
                    is_call,
                });
                i = j;
            }
            _ => i += 1,
        }
    }
    uses
}

/// Runs static syntax and semantic linting on a Structured Text (ST) snippet.
/// `declared_upper`: set of known variable / DFB / section names (uppercase). If `None`, skips undeclared-var check.
/// `constants_upper`: set of constant variable names (uppercase).
pub fn lint_st(
    code: &str,
    declared_upper: Option<&HashSet<String>>,
    constants_upper: Option<&HashSet<String>>,
) -> StLintResult {
    let lines = if code.is_empty() {
        0
    } else {
        code.lines().count()
    };
    let (tokens, mut diags) = tokenize_st(code);

    // 1. Block structure & delimiter balance
    let mut blocks: Vec<(&'static str, usize)> = Vec::new();
    let mut parens: Vec<usize> = Vec::new();
    let mut brackets: Vec<usize> = Vec::new();

    for tok in &tokens {
        match &tok.kind {
            TokenKind::LParen => parens.push(tok.line),
            TokenKind::RParen => {
                if parens.pop().is_none() {
                    diags.push(StDiagnostic {
                        code: "CE2003".into(),
                        severity: "error".into(),
                        line: tok.line,
                        message: "Unexpected closing parenthesis `)`".into(),
                        hint: None,
                    });
                }
            }
            TokenKind::LBracket => brackets.push(tok.line),
            TokenKind::RBracket => {
                if brackets.pop().is_none() {
                    diags.push(StDiagnostic {
                        code: "CE2003".into(),
                        severity: "error".into(),
                        line: tok.line,
                        message: "Unexpected closing bracket `]`".into(),
                        hint: None,
                    });
                }
            }
            TokenKind::Ident(id) => {
                let up = id.to_ascii_uppercase();
                match up.as_str() {
                    "IF" => blocks.push(("IF", tok.line)),
                    "FOR" => blocks.push(("FOR", tok.line)),
                    "WHILE" => blocks.push(("WHILE", tok.line)),
                    "REPEAT" => blocks.push(("REPEAT", tok.line)),
                    "CASE" => blocks.push(("CASE", tok.line)),
                    "END_IF" => pop_block(&mut blocks, "IF", "END_IF", tok.line, &mut diags),
                    "END_FOR" => pop_block(&mut blocks, "FOR", "END_FOR", tok.line, &mut diags),
                    "END_WHILE" => {
                        pop_block(&mut blocks, "WHILE", "END_WHILE", tok.line, &mut diags)
                    }
                    "END_REPEAT" => {
                        pop_block(&mut blocks, "REPEAT", "END_REPEAT", tok.line, &mut diags)
                    }
                    "END_CASE" => pop_block(&mut blocks, "CASE", "END_CASE", tok.line, &mut diags),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    for (kind, line) in blocks {
        diags.push(StDiagnostic {
            code: "CE2003".into(),
            severity: "error".into(),
            line,
            message: format!("Unclosed `{kind}` block (missing `END_{kind}`)"),
            hint: Some(format!("Add `END_{kind};` to close the block.")),
        });
    }
    for line in parens {
        diags.push(StDiagnostic {
            code: "CE2003".into(),
            severity: "error".into(),
            line,
            message: "Unclosed parenthesis `(`".into(),
            hint: None,
        });
    }
    for line in brackets {
        diags.push(StDiagnostic {
            code: "CE2003".into(),
            severity: "error".into(),
            line,
            message: "Unclosed bracket `[`".into(),
            hint: None,
        });
    }

    // 2. Variable references: undeclared variables & writes to constants
    let uses = extract_uses_from_tokens(&tokens);
    let mut reported_undeclared = HashSet::new();
    for u in &uses {
        let up = u.root.to_ascii_uppercase();
        if let Some(consts) = constants_upper
            && u.is_write
            && consts.contains(&up)
        {
            diags.push(StDiagnostic {
                code: "CE2004".into(),
                severity: "error".into(),
                line: u.line,
                message: format!("Cannot assign to constant variable `{}`", u.root),
                hint: Some("Remove `IsConstant` or assign to a non-constant variable.".into()),
            });
        }
        if let Some(decl) = declared_upper
            && !decl.contains(&up)
            && !(u.is_call && IEC_BUILTIN_FUNCS.contains(&up.as_str()))
            && !IEC_BUILTIN_FUNCS.contains(&up.as_str())
            && reported_undeclared.insert(up)
        {
            diags.push(StDiagnostic {
                    code: "CE2005".into(),
                    severity: if u.is_call { "warning" } else { "error" }.into(),
                    line: u.line,
                    message: if u.is_call {
                        format!(
                            "Call to `{}` is not a declared DFB or standard IEC function (may be a library EFB)",
                            u.root
                        )
                    } else {
                        format!("Undeclared variable `{}`", u.root)
                    },
                    hint: Some(
                        "Declare the variable in the data dictionary or check spelling.".into(),
                    ),
                });
        }
    }

    let errors = diags.iter().filter(|d| d.severity == "error").count();
    let warnings = diags.iter().filter(|d| d.severity == "warning").count();
    StLintResult {
        lines,
        errors,
        warnings,
        diagnostics: diags,
    }
}

fn pop_block(
    stack: &mut Vec<(&'static str, usize)>,
    expected: &'static str,
    closer: &'static str,
    line: usize,
    diags: &mut Vec<StDiagnostic>,
) {
    match stack.last() {
        Some((open, _)) if *open == expected => {
            stack.pop();
        }
        Some((open, open_line)) => {
            diags.push(StDiagnostic {
                code: "CE2003".into(),
                severity: "error".into(),
                line,
                message: format!(
                    "Mismatched `{closer}`: expected `END_{open}` (opened at line {open_line})"
                ),
                hint: None,
            });
            if let Some(pos) = stack.iter().rposition(|(k, _)| *k == expected) {
                stack.remove(pos);
            }
        }
        None => {
            diags.push(StDiagnostic {
                code: "CE2003".into(),
                severity: "error".into(),
                line,
                message: format!("Unexpected `{closer}` without matching `{expected}`"),
                hint: None,
            });
        }
    }
}
