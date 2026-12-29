//! IEC 61131-3 Structured Text (ST) tokenizer, reference extractor, IL scanner, and static linter.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Strict IEC 61131-3 Structured Text reserved keywords (uppercase).
///
/// IL-only mnemonics (`LD`, `ST`, `CAL`, `JMP`, `RET`, ...), SFC qualifiers (`D`, `L`, `N`, `P`,
/// `R`, `S`, ...), standard FB types (`TON`, `TOF`, `CTU`, ...), and common pin/variable names
/// (`IN`, `Q`, `PT`, `PV`, `CV`, `CLK`, `EN`, `ENO`, `ON`, ...) are intentionally kept separate
/// so real Control Expert variables and DFB pins are accepted and tracked accurately.
pub const IEC_KEYWORDS: &[&str] = &[
    "ACTION",
    "AND",
    "ARRAY",
    "AT",
    "BOOL",
    "BY",
    "BYTE",
    "CASE",
    "CONFIGURATION",
    "CONSTANT",
    "DATE",
    "DATE_AND_TIME",
    "DINT",
    "DO",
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
    "EXIT",
    "F_EDGE",
    "FALSE",
    "FOR",
    "FROM",
    "FUNCTION",
    "FUNCTION_BLOCK",
    "IF",
    "INITIAL_STEP",
    "INT",
    "LINT",
    "LREAL",
    "LWORD",
    "MOD",
    "NOT",
    "OF",
    "OR",
    "PROGRAM",
    "R_EDGE",
    "READ_ONLY",
    "READ_WRITE",
    "REAL",
    "REPEAT",
    "RESOURCE",
    "RETAIN",
    "RETURN",
    "SINT",
    "STEP",
    "STRING",
    "STRUCT",
    "TASK",
    "THEN",
    "TIME",
    "TIME_OF_DAY",
    "TO",
    "TOD",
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
];

/// IEC 61131-3 Instruction List (IL) mnemonics (uppercase).
pub const IEC_IL_MNEMONICS: &[&str] = &[
    "LD", "LDN", "ST", "STN", "S", "R", "AND", "ANDN", "OR", "ORN", "XOR", "XORN", "NOT", "ADD",
    "SUB", "MUL", "DIV", "MOD", "GT", "GE", "EQ", "NE", "LE", "LT", "JMP", "JMPC", "JMPCN", "CAL",
    "CALC", "CALCN", "RET", "RETC", "RETCN",
];

/// IEC 61131-3 Sequential Function Chart (SFC) action qualifiers (uppercase).
pub const IEC_SFC_QUALIFIERS: &[&str] =
    &["N", "R", "S", "L", "D", "P", "SD", "DS", "SL", "P0", "P1"];

/// Standard IEC 61131-3 function block type names (uppercase).
pub const IEC_STANDARD_FB_TYPES: &[&str] = &[
    "TON", "TOF", "TP", "CTU", "CTD", "CTUD", "R_TRIG", "F_TRIG", "RS", "SR",
];

/// Standard IEC / Control Expert elementary and standard FB types (uppercase).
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

/// Control Expert hardware IODDT type prefixes (uppercase).
///
/// Targeted so genuine hardware IODDTs (e.g. `T_ANA_IN_BMX`, `T_DIS_IN_STD`, `T_COM_ETH`,
/// `T_M_CPT_STD`, `T_GEN_MOD`) are recognized while undeclared user DDTs named `T_*`
/// (e.g. `T_Missing`, `T_Pump`) are still validated against declared `<DDTSource>` definitions.
pub const IEC_IODDT_PREFIXES: &[&str] = &[
    "T_ANA_IN_",
    "T_ANA_OUT_",
    "T_ANA_STD_",
    "T_U_ANA_",
    "T_M_ANA_",
    "T_DIS_IN_",
    "T_DIS_OUT_",
    "T_U_DIS_",
    "T_M_DIS_",
    "T_COUNT_",
    "T_CPT_",
    "T_M_CPT_",
    "T_UNSIGNED_CPT_",
    "T_SIGNED_CPT_",
    "T_COM_",
    "T_M_COM_",
    "T_GEN_MOD",
    "T_GEN_COM",
    "T_GEN_IN",
    "T_GEN_OUT",
    "T_AXIS_",
    "T_M_AXIS_",
    "T_PTO_",
    "T_CAM_",
    "T_ETH_",
    "T_MODBUS_",
    "T_CANOPEN_",
    "T_PROFIBUS_",
    "T_ASI_",
    "T_HART_",
    "T_WEIGH_",
    "T_ERT_",
    "T_HSBY_",
    "T_CRA_",
    "T_CRP_",
    "T_NOE_",
    "T_NOC_",
    "T_NOM_",
    "T_BMX_",
    "T_BME_",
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

fn is_iec_conv_type(part: &str) -> bool {
    matches!(
        part,
        "BOOL"
            | "EBOOL"
            | "BYTE"
            | "WORD"
            | "DWORD"
            | "LWORD"
            | "SINT"
            | "USINT"
            | "INT"
            | "UINT"
            | "DINT"
            | "UDINT"
            | "LINT"
            | "ULINT"
            | "REAL"
            | "LREAL"
            | "TIME"
            | "DATE"
            | "TOD"
            | "TIME_OF_DAY"
            | "DT"
            | "DATE_AND_TIME"
            | "STRING"
            | "WSTRING"
            | "BIT"
            | "BCD"
            | "GRAY"
            | "ASCII"
            | "UTF8"
            | "ARINT"
            | "ARDINT"
            | "ARREAL"
            | "ARWORD"
            | "ARDWORD"
            | "ARBOOL"
            | "AREBOOL"
            | "ARBYTE"
    )
}

/// Returns true if `name` is a known built-in IEC / Control Expert function, including
/// standard `*_TO_*`, `*_AS_*`, `TO_*`, and `*_BIT` conversion/bit functions.
pub fn is_builtin_func(name: &str) -> bool {
    let up = name.trim().to_ascii_uppercase();
    if IEC_BUILTIN_FUNCS.contains(&up.as_str()) {
        return true;
    }
    if let Some((src, dst)) = up.split_once("_TO_") {
        return is_iec_conv_type(src) && is_iec_conv_type(dst);
    }
    if let Some((src, dst)) = up.split_once("_AS_") {
        return is_iec_conv_type(src) && is_iec_conv_type(dst);
    }
    if let Some(dst) = up.strip_prefix("TO_") {
        return is_iec_conv_type(dst);
    }
    up.ends_with("_BIT") && up.len() > 4
}

pub fn is_iec_keyword(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    IEC_KEYWORDS.contains(&up.as_str())
}

/// Longest name Control Expert accepts for variables, types, fields and sections.
pub const MAX_IDENTIFIER_LEN: usize = 32;

/// Explains an over-long name; empty when the length is fine.
pub fn length_note(name: &str) -> String {
    let len = name.chars().count();
    if len > MAX_IDENTIFIER_LEN {
        format!(": it has {len} characters and Control Expert allows {MAX_IDENTIFIER_LEN}")
    } else {
        String::new()
    }
}

pub fn is_valid_iec_identifier(name: &str) -> bool {
    if name.chars().count() > MAX_IDENTIFIER_LEN {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    // Control Expert allows leading/trailing single underscores; consecutive `__` is non-IEC.
    if name.contains("__") {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !is_iec_keyword(name)
}

/// Returns true if `type_name` matches a recognized Control Expert hardware IODDT prefix.
pub fn is_ioddt_type(type_name: &str) -> bool {
    let up = type_name.trim().to_ascii_uppercase();
    IEC_IODDT_PREFIXES.iter().any(|p| up.starts_with(p))
}

pub fn is_builtin_type(type_name: &str) -> bool {
    let up = type_name.trim().to_ascii_uppercase();
    if IEC_BUILTIN_TYPES.contains(&up.as_str()) {
        return true;
    }
    if let Some(inner) = up
        .strip_prefix("STRING[")
        .or_else(|| up.strip_prefix("WSTRING["))
        .and_then(|s| s.strip_suffix(']'))
    {
        let inner = inner.trim();
        return !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit());
    }
    if up.starts_with("ARRAY[") || up.starts_with("ARRAY ") {
        if let Some((_, elem)) = up.split_once(" OF ") {
            return is_builtin_type(elem);
        }
        return false;
    }
    is_ioddt_type(&up)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Ident(String),
    Number(String),
    StringLit,
    Address(String),
    Assign,       // :=
    OutputAssign, // =>
    Eq,           // =
    Ne,           // <>
    Le,           // <=
    Ge,           // >=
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
    /// Full dotted/indexed access if present (e.g. `Motor1.Run` or `Arr[].Field`).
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
                    if bytes[i + 1] == b'\n' {
                        line += 1;
                    }
                    let next_len = code[i + 1..].chars().next().map_or(1, char::len_utf8);
                    i += 1 + next_len;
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
                let ch_len = code[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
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
        // Direct address: %MW100, %MW100:10, %MW100:X0, %I0.1.0, %S6, %M10, %SW50, etc.
        // Never consume `:` when followed by `=` (`%MW100:=5;`).
        if b == b'%' {
            let start = i;
            i += 1;
            while i < len {
                let c = bytes[i];
                let is_addr_char = c.is_ascii_alphanumeric()
                    || c == b'.'
                    || c == b'_'
                    || (c == b':'
                        && i + 1 < len
                        && bytes[i + 1] != b'='
                        && (bytes[i + 1].is_ascii_alphanumeric() || bytes[i + 1] == b'_'));
                if is_addr_char {
                    i += 1;
                } else {
                    break;
                }
            }
            let addr = code[start..i].to_owned();
            tokens.push(Token {
                kind: TokenKind::Address(addr),
                line,
            });
            continue;
        }
        // Identifier or typed literal (T#5s, D#2025-01-01, INT#10, INT#16#FF, REAL#1.5e-3)
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i < len && bytes[i] == b'#' {
                let prefix_up = code[start..i].to_ascii_uppercase();
                let is_date_lit = matches!(
                    prefix_up.as_str(),
                    "D" | "DATE" | "DT" | "DATE_AND_TIME" | "TOD" | "TIME_OF_DAY"
                );
                let is_float_lit = matches!(prefix_up.as_str(), "REAL" | "LREAL");
                let hash_pos = i;
                i += 1;
                let mut seen_radix_hash = false;
                while i < len {
                    let c = bytes[i];
                    if c == b'#'
                        && !seen_radix_hash
                        && !is_date_lit
                        && i > hash_pos + 1
                        && bytes[i - 1].is_ascii_digit()
                        && i + 1 < len
                        && bytes[i + 1].is_ascii_alphanumeric()
                    {
                        // Typed radix literal like INT#16#FF or BYTE#2#1010_0101
                        seen_radix_hash = true;
                        i += 1;
                        continue;
                    }
                    let valid_body = c.is_ascii_alphanumeric()
                        || c == b'_'
                        || (c == b'.' && (i + 1 >= len || bytes[i + 1] != b'.'))
                        || (c == b':'
                            && is_date_lit
                            && i + 1 < len
                            && bytes[i + 1].is_ascii_digit())
                        || (matches!(c, b'+' | b'-')
                            && (i == hash_pos + 1
                                || (is_float_lit
                                    && !seen_radix_hash
                                    && i > hash_pos + 1
                                    && bytes[i - 1].eq_ignore_ascii_case(&b'e')
                                    && i + 1 < len
                                    && bytes[i + 1].is_ascii_digit())
                                || (is_date_lit
                                    && c == b'-'
                                    && i > hash_pos + 1
                                    && bytes[i - 1].is_ascii_digit()
                                    && i + 1 < len
                                    && bytes[i + 1].is_ascii_digit())));
                    if valid_body {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let lit = code[start..i].to_owned();
                tokens.push(Token {
                    kind: TokenKind::Number(lit),
                    line,
                });
                continue;
            }
            let ident = code[start..i].to_owned();
            tokens.push(Token {
                kind: TokenKind::Ident(ident),
                line,
            });
            continue;
        }
        // Numeric literal (including base#hex like 16#FFFF, 2#1010, 1.5e-3)
        if b.is_ascii_digit() {
            let start = i;
            let mut seen_hash = false;
            while i < len {
                let c = bytes[i];
                if c == b'#' && !seen_hash {
                    seen_hash = true;
                    i += 1;
                    continue;
                }
                let valid_num = c.is_ascii_alphanumeric()
                    || c == b'_'
                    || (c == b'.' && (i + 1 >= len || bytes[i + 1] != b'.'))
                    || (matches!(c, b'+' | b'-')
                        && !seen_hash
                        && i > start
                        && bytes[i - 1].eq_ignore_ascii_case(&b'e')
                        && i + 1 < len
                        && bytes[i + 1].is_ascii_digit());
                if valid_num {
                    i += 1;
                } else {
                    break;
                }
            }
            let num = code[start..i].to_owned();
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
                (b'=', b'>') => Some(TokenKind::OutputAssign),
                _ => None,
            };
            if let Some(kind) = matched {
                tokens.push(Token { kind, line });
                i += 2;
                continue;
            }
        }
        // Single-char punctuation (UTF-8 safe)
        let ch = code[i..].chars().next().unwrap();
        let kind = match ch {
            '=' => TokenKind::Eq,
            '<' => TokenKind::Lt,
            '>' => TokenKind::Gt,
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            '.' => TokenKind::Dot,
            ',' => TokenKind::Comma,
            ';' => TokenKind::Semicolon,
            ':' => TokenKind::Colon,
            other => TokenKind::Other(other),
        };
        tokens.push(Token { kind, line });
        i += ch.len_utf8();
    }

    (tokens, diags)
}

/// Extracts variable/block references (reads, writes, calls) from an ST snippet.
pub fn extract_st_uses(code: &str) -> Vec<StVarUse> {
    let (tokens, _) = tokenize_st(code);
    extract_uses_from_tokens(&tokens)
}

/// Consumes a single chained variable/call reference starting at `tokens[start]`
/// (arbitrary `.field`, `.bit`, and `[...]` suffixes), appends the root `StVarUse`
/// plus recursive reads inside all `[...]` index expressions, and returns the index
/// of the first token after the chain.
fn consume_chain_use(
    tokens: &[Token],
    start: usize,
    force_write: bool,
    force_call: bool,
    uses: &mut Vec<StVarUse>,
) -> usize {
    let TokenKind::Ident(ident) = &tokens[start].kind else {
        return start + 1;
    };
    let line = tokens[start].line;
    let root = ident.clone();
    let mut full = ident.clone();
    let mut j = start + 1;
    let mut index_ranges: Vec<(usize, usize)> = Vec::new();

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
                let inner_start = j + 1;
                let mut depth = 1usize;
                let mut k = j + 1;
                while k < tokens.len() && depth > 0 {
                    match tokens[k].kind {
                        TokenKind::LBracket => depth += 1,
                        TokenKind::RBracket => depth -= 1,
                        _ => {}
                    }
                    if depth > 0 {
                        k += 1;
                    }
                }
                index_ranges.push((inner_start, k));
                full.push_str("[]");
                j = if k < tokens.len() { k + 1 } else { k };
            }
            _ => break,
        }
    }

    let preceded_by_output_assign =
        start > 0 && matches!(tokens[start - 1].kind, TokenKind::OutputAssign);
    let is_call = force_call || matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::LParen));
    let is_write = !is_call
        && (force_write
            || preceded_by_output_assign
            || matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::Assign)));

    uses.push(StVarUse {
        root,
        full,
        line,
        is_write,
        is_call,
    });

    for (inner_start, inner_end) in index_ranges {
        if inner_start < inner_end {
            extract_uses_into(&tokens[inner_start..inner_end], 0, uses);
        }
    }

    j
}

fn extract_uses_from_tokens(tokens: &[Token]) -> Vec<StVarUse> {
    let mut uses = Vec::new();
    extract_uses_into(tokens, 0, &mut uses);
    uses
}

fn extract_uses_into(tokens: &[Token], initial_paren_depth: usize, uses: &mut Vec<StVarUse>) {
    let mut i = 0usize;
    let mut paren_depth = initial_paren_depth;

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
                // Never emit a member name preceded by `.` as a standalone top-level variable.
                if i > 0 && matches!(tokens[i - 1].kind, TokenKind::Dot) {
                    i += 1;
                    continue;
                }
                let up = ident.to_ascii_uppercase();
                if IEC_KEYWORDS.contains(&up.as_str()) {
                    i += 1;
                    continue;
                }
                // Named formal parameter inside a call:
                // - Input/InOut binding: `FB(IN := x, PT := T#1s)` -> skip formal param `IN`/`PT`
                // - Output binding: `FB(Q => OutVar)` or `FB(NOT Q => OutVar)` -> skip formal param `Q`
                if paren_depth > 0 {
                    let next_kind = tokens.get(i + 1).map(|t| &t.kind);
                    if matches!(next_kind, Some(TokenKind::OutputAssign)) {
                        i += 1;
                        continue;
                    }
                    if matches!(next_kind, Some(TokenKind::Assign))
                        && matches!(
                            i.checked_sub(1)
                                .and_then(|p| tokens.get(p))
                                .map(|t| &t.kind),
                            None | Some(TokenKind::LParen | TokenKind::Comma)
                        )
                    {
                        i += 1;
                        continue;
                    }
                }

                i = consume_chain_use(tokens, i, false, false, uses);
            }
            _ => i += 1,
        }
    }
}

/// Extracts variable and function-block references from an IEC 61131-3 Instruction List (IL) body.
///
/// Recognizes `ST`/`STN`/`S`/`R` stores as writes, skips jump labels (`Label:` and `JMP`/`JMPC`/`JMPCN`
/// targets), handles `CAL`/`CALC`/`CALCN` FB calls with named parameter lists (`IN := x, Q => y`),
/// and treats load/logic/arithmetic operands as reads.
pub fn extract_il_uses(code: &str) -> Vec<StVarUse> {
    let (tokens, _) = tokenize_st(code);
    let mut uses = Vec::new();
    let mut idx = 0usize;

    while idx < tokens.len() {
        let cur_line = tokens[idx].line;
        let line_start = idx;
        while idx < tokens.len() && tokens[idx].line == cur_line {
            idx += 1;
        }
        let line_end = idx;
        let mut pos = line_start;

        // Optional leading jump label: `LabelName:` (never `:=`, which is TokenKind::Assign)
        if pos + 1 < line_end
            && matches!(tokens[pos].kind, TokenKind::Ident(_))
            && matches!(tokens[pos + 1].kind, TokenKind::Colon)
        {
            pos += 2;
        }

        if pos >= line_end {
            continue;
        }

        // Closing paren for deferred IL expression modifier, e.g. `)` on its own line
        if matches!(tokens[pos].kind, TokenKind::RParen) {
            continue;
        }

        let TokenKind::Ident(op) = &tokens[pos].kind else {
            continue;
        };
        let op_up = op.to_ascii_uppercase();
        pos += 1;

        match op_up.as_str() {
            // Jump targets are labels, not variables.
            "JMP" | "JMPC" | "JMPCN" => {}
            // Return instructions take no variable operand.
            "RET" | "RETC" | "RETCN" => {}
            // Store / Set / Reset instructions write to their target operand.
            "ST" | "STN" | "S" | "R" => {
                if pos < line_end && matches!(tokens[pos].kind, TokenKind::Ident(_)) {
                    let up = match &tokens[pos].kind {
                        TokenKind::Ident(s) => s.to_ascii_uppercase(),
                        _ => unreachable!(),
                    };
                    if !IEC_KEYWORDS.contains(&up.as_str()) {
                        consume_chain_use(&tokens[..line_end], pos, true, false, &mut uses);
                    }
                }
            }
            // Function block calls: `CAL MyFB` or `CAL MyFB(IN := x, Q => y)` (possibly multi-line).
            "CAL" | "CALC" | "CALCN" => {
                if pos < line_end && matches!(tokens[pos].kind, TokenKind::Ident(_)) {
                    let after_inst =
                        consume_chain_use(&tokens[..line_end], pos, false, true, &mut uses);
                    if after_inst < tokens.len()
                        && matches!(tokens[after_inst].kind, TokenKind::LParen)
                    {
                        let mut depth = 1usize;
                        let mut k = after_inst + 1;
                        while k < tokens.len() && depth > 0 {
                            match tokens[k].kind {
                                TokenKind::LParen => depth += 1,
                                TokenKind::RParen => depth -= 1,
                                _ => {}
                            }
                            if depth > 0 {
                                k += 1;
                            }
                        }
                        if after_inst + 1 < k {
                            extract_uses_into(&tokens[after_inst + 1..k], 1, &mut uses);
                        }
                        let after_paren = if k < tokens.len() { k + 1 } else { k };
                        if after_paren > idx {
                            idx = after_paren;
                        }
                    }
                }
            }
            // Standard IL load/logic/arithmetic/compare mnemonics or built-in functions.
            other if IEC_IL_MNEMONICS.contains(&other) || is_builtin_func(other) => {
                // Skip optional `(` in deferred modifier syntax like `AND( B` or `ADD( x`
                if pos < line_end && matches!(tokens[pos].kind, TokenKind::LParen) {
                    pos += 1;
                }
                if pos < line_end {
                    extract_uses_into(&tokens[pos..line_end], 0, &mut uses);
                }
            }
            // Non-standard IL operator (e.g. library EFB/DFB call in IL): record as call, scan operands.
            _ => {
                if !IEC_KEYWORDS.contains(&op_up.as_str()) {
                    uses.push(StVarUse {
                        root: op.clone(),
                        full: op.clone(),
                        line: tokens[pos - 1].line,
                        is_write: false,
                        is_call: true,
                    });
                }
                if pos < line_end && matches!(tokens[pos].kind, TokenKind::LParen) {
                    pos += 1;
                }
                if pos < line_end {
                    extract_uses_into(&tokens[pos..line_end], 0, &mut uses);
                }
            }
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

    for (idx, tok) in tokens.iter().enumerate() {
        let preceded_by_dot = idx > 0 && matches!(tokens[idx - 1].kind, TokenKind::Dot);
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
            TokenKind::Ident(id) if !preceded_by_dot => {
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
            && !(u.is_call && is_builtin_func(&up))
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
