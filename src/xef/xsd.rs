//! Official Control Expert XSD schema validator using the `.xsd` files shipped in `<install_dir>\SrcXmlSchema\`.

use crate::error::{Error, ErrorCode, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::Path;

/// Default subprocess timeout (in seconds) for PowerShell/.NET XSD validation.
pub const DEFAULT_XSD_TIMEOUT_SECS: u64 = 30;

/// Environment variable overriding the XSD validation subprocess timeout (in seconds).
pub const XSD_TIMEOUT_ENV: &str = "CE_XSD_TIMEOUT_SECS";

/// A single XSD validation error or warning reported by `.NET XmlSchemaSet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct XsdIssue {
    /// `"error"` or `"warning"`.
    pub severity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    pub message: String,
}

/// Structured result of validating a Control Expert XML/ZEF exchange file against an official XSD schema.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct XsdValidationReport {
    pub valid: bool,
    pub root_tag: String,
    pub schema: String,
    pub schema_path: String,
    pub errors: usize,
    pub warnings: usize,
    pub duration_ms: u64,
    pub issues: Vec<XsdIssue>,
}

/// Maps a Control Expert XML root element tag to the exact official XSD filename in `SrcXmlSchema`.
pub fn schema_for_root_tag(root_tag: &str) -> Option<&'static str> {
    match root_tag {
        "FEFExchangeFile" => Some("FefExchangeFile.xsd"),
        "FMExchangeFile" => Some("FMExchangeFile.xsd"),
        "VariablesExchangeFile" => Some("VariablesExchangeFile.xsd"),
        "XVMExchangeFile" => Some("XVMExchangeFile.xsd"),
        "DDTExchangeFile" => Some("DDTExchangeFile.xsd"),
        "FBExchangeFile" => Some("FBExchangeFile.xsd"),
        "STExchangeFile" => Some("STExchangeFile.xsd"),
        "FBDExchangeFile" => Some("FBDExchangeFile.xsd"),
        "LDExchangeFile" => Some("LDExchangeFile.xsd"),
        "ILExchangeFile" => Some("ILExchangeFile.xsd"),
        "SFCExchangeFile" => Some("SFCExchangeFile.xsd"),
        "PGMExchangeFile" => Some("PGMExchangeFile.xsd"),
        "TABExchangeFile" => Some("TABExchangeFile.xsd"),
        "SCRExchangeFile" => Some("SCRExchangeFile.xsd"),
        "COMExchangeFile" => Some("COMExchangeFile.xsd"),
        "IOExchangeFile" => Some("IOExchangeFile.xsd"),
        // Additional official exchange schemas present in SrcXmlSchema
        "PRSExchangeFile" => Some("PRSExchangeFile.xsd"),
        "PUExchangeFile" => Some("PUExchangeFile.xsd"),
        "LL984NetworkExchangeFile" => Some("LL984NetworkExchangeFile.xsd"),
        "LL984SegmentExchangeFile" => Some("LL984SegmentExchangeFile.xsd"),
        "FDTDTMExchangeFile" => Some("FDTDTMExchangeFile.xsd"),
        _ => None,
    }
}

/// Validates a Control Expert exchange file (`.XEF`, `.ZEF`, `.XFM`, `.XSY`, `.XVM`, `.XDD`, `.XDB`, etc.)
/// against the official Control Expert `.xsd` schemas located in `schema_dir`.
pub fn validate_against_xsd(file_path: &Path, schema_dir: &Path) -> Result<XsdValidationReport> {
    #[cfg(not(windows))]
    {
        let _ = (file_path, schema_dir);
        Err(Error::unsupported(
            "Official Control Expert XSD validation requires Windows/.NET XmlSchemaSet and installed SrcXmlSchema",
        ))
    }

    #[cfg(windows)]
    {
        validate_against_xsd_windows(file_path, schema_dir)
    }
}

/// Extracts the local name of the root XML element via lightweight prefix scanning
/// without building a full DOM.
pub fn extract_root_tag(xml: &str) -> Result<String> {
    let mut rest = xml.strip_prefix('\u{feff}').unwrap_or(xml);

    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Err(Error::new(
                ErrorCode::InvalidXef,
                "XML parse error: unexpected end of document before root element",
            ));
        }
        if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return Err(Error::new(
                    ErrorCode::InvalidXef,
                    "XML parse error: unterminated XML comment before root element",
                ));
            };
            rest = &after[end + 3..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return Err(Error::new(
                    ErrorCode::InvalidXef,
                    "XML parse error: unterminated processing instruction before root element",
                ));
            };
            rest = &after[end + 2..];
            continue;
        }
        if rest.len() >= 9 && rest.as_bytes()[..9].eq_ignore_ascii_case(b"<!DOCTYPE") {
            let after = skip_doctype(rest)?;
            rest = after;
            continue;
        }
        let Some(after_lt) = rest.strip_prefix('<') else {
            return Err(Error::new(
                ErrorCode::InvalidXef,
                "XML parse error: expected `<` at start of root element",
            ));
        };
        if after_lt.is_empty()
            || after_lt.starts_with('/')
            || after_lt.starts_with('!')
            || after_lt.starts_with('?')
        {
            return Err(Error::new(
                ErrorCode::InvalidXef,
                "XML parse error: unexpected markup before root element",
            ));
        }

        let name_end = after_lt
            .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .unwrap_or(after_lt.len());
        let raw_name = &after_lt[..name_end];
        if raw_name.is_empty() {
            return Err(Error::new(
                ErrorCode::InvalidXef,
                "XML parse error: empty root element tag name",
            ));
        }
        let local_name = raw_name
            .rsplit_once(':')
            .map_or(raw_name, |(_, local)| local);
        let mut chars = local_name.chars();
        let valid_start = chars.next().is_some_and(|c| c.is_alphabetic() || c == '_');
        let valid_rest = chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !valid_start || !valid_rest {
            return Err(Error::new(
                ErrorCode::InvalidXef,
                format!("XML parse error: invalid root element tag `{raw_name}`"),
            ));
        }
        return Ok(local_name.to_owned());
    }
}

fn skip_doctype(s: &str) -> Result<&str> {
    let bytes = s.as_bytes();
    let mut i = 9; // past "<!DOCTYPE"
    let mut bracket_depth: usize = 0;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if bracket_depth > 0 && bytes[i..].starts_with(b"<!--") {
            let Some(rel) = s[i + 4..].find("-->") else {
                return Err(Error::new(
                    ErrorCode::InvalidXef,
                    "XML parse error: unterminated comment inside DOCTYPE",
                ));
            };
            i += 4 + rel + 3;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'>' if bracket_depth == 0 => return Ok(&s[i + 1..]),
            _ => {}
        }
        i += 1;
    }

    Err(Error::new(
        ErrorCode::InvalidXef,
        "XML parse error: unterminated DOCTYPE declaration",
    ))
}

/// Ensures an extracted UTF-8 XML string does not declare a non-UTF-8 encoding
/// (`UTF-16*`, `windows-1252`, `ISO-8859-1`, etc.) in its XML prolog before writing
/// it to a temporary UTF-8 file for `.NET XmlReader`.
pub fn normalize_utf8_prolog(xml: &str) -> Cow<'_, str> {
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
    if decl_end > 256 {
        return Cow::Borrowed(stripped);
    }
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

#[cfg(windows)]
const PS_XSD_VALIDATE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
class LocalSchemaResolver : System.Xml.XmlUrlResolver {
    [string]$AllowedDir
    LocalSchemaResolver([string]$dir) {
        $full = [System.IO.Path]::GetFullPath($dir)
        if (-not $full.EndsWith([System.IO.Path]::DirectorySeparatorChar)) {
            $full = $full + [System.IO.Path]::DirectorySeparatorChar
        }
        $this.AllowedDir = $full
    }
    [object] GetEntity([Uri]$absoluteUri, [string]$role, [Type]$ofObjectToReturn) {
        if ($null -eq $absoluteUri -or -not $absoluteUri.IsFile -or $absoluteUri.IsUnc) {
            throw "Blocked non-local schema URI: $absoluteUri"
        }
        $localPath = [System.IO.Path]::GetFullPath($absoluteUri.LocalPath)
        if (-not $localPath.StartsWith($this.AllowedDir, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "Blocked schema URI outside schema directory: $localPath"
        }
        return ([System.Xml.XmlUrlResolver]$this).GetEntity($absoluteUri, $role, $ofObjectToReturn)
    }
}
$issues = New-Object System.Collections.ArrayList
$schemaDir = [System.IO.Path]::GetDirectoryName($env:CE_XSD_SCHEMA_PATH)
$schemas = New-Object System.Xml.Schema.XmlSchemaSet
$schemas.XmlResolver = [LocalSchemaResolver]::new($schemaDir)
[void]$schemas.Add($null, $env:CE_XSD_SCHEMA_PATH)
$schemas.Compile()
$schemas.XmlResolver = $null
$settings = New-Object System.Xml.XmlReaderSettings
$settings.ValidationType = [System.Xml.ValidationType]::Schema
$settings.Schemas = $schemas
$settings.XmlResolver = $null
$settings.DtdProcessing = [System.Xml.DtdProcessing]::Ignore
$settings.ValidationFlags = [System.Xml.Schema.XmlSchemaValidationFlags]::ReportValidationWarnings
$handler = [System.Xml.Schema.ValidationEventHandler]{
    param($sender, $e)
    $line = $null
    $col = $null
    if ($null -ne $e.Exception) {
        if ($e.Exception.LineNumber -gt 0) { $line = [int]$e.Exception.LineNumber }
        if ($e.Exception.LinePosition -gt 0) { $col = [int]$e.Exception.LinePosition }
    }
    [void]$issues.Add([ordered]@{
        severity = $e.Severity.ToString().ToLowerInvariant()
        line = $line
        column = $col
        message = [string]$e.Message
    })
}
$settings.add_ValidationEventHandler($handler)
$stream = [System.IO.File]::OpenRead($env:CE_XSD_XML_PATH)
try {
    $reader = [System.Xml.XmlReader]::Create($stream, $settings)
    try {
        while ($reader.Read()) {}
    } finally {
        $reader.Close()
    }
} finally {
    $stream.Close()
}
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$payload = [ordered]@{ issues = @($issues.ToArray()) }
Write-Output ($payload | ConvertTo-Json -Compress -Depth 5)
"#;

#[cfg(any(windows, test))]
#[derive(Debug, Deserialize)]
struct PsValidationOutput {
    #[serde(default)]
    issues: Vec<XsdIssue>,
}

#[cfg(any(windows, test))]
fn parse_ps_validation_output(stdout: &str) -> Result<Vec<XsdIssue>> {
    let trimmed = stdout.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(Error::new(
            ErrorCode::XsdValidationFailed,
            "PowerShell XSD validator produced empty output",
        ));
    }
    let parsed: PsValidationOutput = serde_json::from_str(trimmed).map_err(|e| {
        Error::new(
            ErrorCode::XsdValidationFailed,
            format!("Failed to parse PowerShell XSD validator JSON output: {e}"),
        )
    })?;
    Ok(parsed.issues)
}

#[cfg(windows)]
static XSD_TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(windows)]
struct TempFileGuard {
    path: std::path::PathBuf,
}

#[cfg(windows)]
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
fn resolve_powershell_path() -> std::path::PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR")) {
        let candidate = std::path::PathBuf::from(root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    std::path::PathBuf::from("powershell.exe")
}

#[cfg(windows)]
fn xsd_timeout() -> std::time::Duration {
    let secs = std::env::var(XSD_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(DEFAULT_XSD_TIMEOUT_SECS);
    std::time::Duration::from_secs(secs)
}

#[cfg(windows)]
fn run_command_with_timeout(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Result<std::process::Output> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            Error::new(
                ErrorCode::XsdValidationFailed,
                format!("Failed to launch PowerShell for XSD validation: {e}"),
            )
        })?;

    // Drain stdout and stderr concurrently to avoid pipe-buffer deadlocks on large outputs.
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return Err(Error::new(
                        ErrorCode::XsdTimeout,
                        format!(
                            "PowerShell XSD validation timed out after {}s (override via {XSD_TIMEOUT_ENV})",
                            timeout.as_secs()
                        ),
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(Error::new(
                    ErrorCode::XsdValidationFailed,
                    format!("Failed waiting for PowerShell XSD validator: {e}"),
                ));
            }
        }
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(windows)]
fn validate_against_xsd_windows(
    file_path: &Path,
    schema_dir: &Path,
) -> Result<XsdValidationReport> {
    use std::process::Command;
    use std::sync::atomic::Ordering;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    let started = Instant::now();
    let loaded = super::parse::load_xml_from_path(file_path)?;
    let root_tag = extract_root_tag(&loaded.xml)?;

    let schema_name = schema_for_root_tag(&root_tag).ok_or_else(|| {
        Error::new(
            ErrorCode::SchemaNotFound,
            format!("No official Control Expert XSD schema mapping for root tag `<{root_tag}>`"),
        )
        .with_hint(
            "Supported root tags include FEFExchangeFile, FMExchangeFile, VariablesExchangeFile, XVMExchangeFile, DDTExchangeFile, FBExchangeFile, STExchangeFile, FBDExchangeFile, LDExchangeFile, ILExchangeFile, SFCExchangeFile, PGMExchangeFile, TABExchangeFile, SCRExchangeFile, COMExchangeFile, and IOExchangeFile.",
        )
    })?;

    let schema_path = schema_dir.join(schema_name);
    if !schema_path.is_file() {
        return Err(Error::new(
            ErrorCode::SchemaNotFound,
            format!(
                "Official XSD schema `{schema_name}` not found at {}",
                schema_path.display()
            ),
        )
        .with_hint(format!(
            "Ensure Control Expert is installed with its SrcXmlSchema directory (checked: {}).",
            schema_dir.display()
        )));
    }

    let mut _temp_guard: Option<TempFileGuard> = None;
    let xml_path_for_ps = if loaded.from_zef {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = XSD_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path =
            std::env::temp_dir().join(format!("ce_xsd_{}_{seq}_{nanos}.xef", std::process::id()));
        let normalized = normalize_utf8_prolog(&loaded.xml);
        std::fs::write(&tmp_path, normalized.as_bytes()).map_err(|e| {
            Error::new(
                ErrorCode::FileError,
                format!(
                    "Failed to write temporary extracted XML to {}: {e}",
                    tmp_path.display()
                ),
            )
        })?;
        _temp_guard = Some(TempFileGuard {
            path: tmp_path.clone(),
        });
        tmp_path
    } else {
        file_path.to_path_buf()
    };

    let ps_exe = resolve_powershell_path();
    let mut cmd = Command::new(&ps_exe);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        PS_XSD_VALIDATE_SCRIPT,
    ])
    .env("CE_XSD_XML_PATH", &xml_path_for_ps)
    .env("CE_XSD_SCHEMA_PATH", &schema_path);

    let output = run_command_with_timeout(&mut cmd, xsd_timeout())?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(Error::new(
            ErrorCode::XsdValidationFailed,
            format!("PowerShell XSD validation failed: {detail}"),
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let issues = parse_ps_validation_output(&stdout)?;
    let errors = issues.iter().filter(|i| i.severity == "error").count();
    let warnings = issues.iter().filter(|i| i.severity == "warning").count();

    Ok(XsdValidationReport {
        valid: errors == 0,
        root_tag,
        schema: schema_name.to_owned(),
        schema_path: schema_path.display().to_string(),
        errors,
        warnings,
        duration_ms: started.elapsed().as_millis() as u64,
        issues,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_for_root_tag_maps_all_official_exchange_types() {
        let cases = [
            ("FEFExchangeFile", "FefExchangeFile.xsd"),
            ("FMExchangeFile", "FMExchangeFile.xsd"),
            ("VariablesExchangeFile", "VariablesExchangeFile.xsd"),
            ("XVMExchangeFile", "XVMExchangeFile.xsd"),
            ("DDTExchangeFile", "DDTExchangeFile.xsd"),
            ("FBExchangeFile", "FBExchangeFile.xsd"),
            ("STExchangeFile", "STExchangeFile.xsd"),
            ("FBDExchangeFile", "FBDExchangeFile.xsd"),
            ("LDExchangeFile", "LDExchangeFile.xsd"),
            ("ILExchangeFile", "ILExchangeFile.xsd"),
            ("SFCExchangeFile", "SFCExchangeFile.xsd"),
            ("PGMExchangeFile", "PGMExchangeFile.xsd"),
            ("TABExchangeFile", "TABExchangeFile.xsd"),
            ("SCRExchangeFile", "SCRExchangeFile.xsd"),
            ("COMExchangeFile", "COMExchangeFile.xsd"),
            ("IOExchangeFile", "IOExchangeFile.xsd"),
        ];
        for (tag, expected) in cases {
            assert_eq!(
                schema_for_root_tag(tag),
                Some(expected),
                "unexpected schema mapping for {tag}"
            );
        }
        assert_eq!(schema_for_root_tag("UnknownRoot"), None);
        assert_eq!(schema_for_root_tag(""), None);
        assert_eq!(schema_for_root_tag("fefexchangefile"), None);
    }

    #[test]
    fn parse_ps_validation_output_handles_empty_and_populated_issues() {
        let empty = parse_ps_validation_output(r#"{"issues":[]}"#).unwrap();
        assert!(empty.is_empty());

        let populated = parse_ps_validation_output(
            "\u{feff}{\"issues\":[{\"severity\":\"error\",\"line\":12,\"column\":5,\"message\":\"Invalid element\"},{\"severity\":\"warning\",\"line\":null,\"column\":null,\"message\":\"Schema warning\"}]}",
        )
        .unwrap();
        assert_eq!(populated.len(), 2);
        assert_eq!(populated[0].severity, "error");
        assert_eq!(populated[0].line, Some(12));
        assert_eq!(populated[0].column, Some(5));
        assert_eq!(populated[1].severity, "warning");
        assert_eq!(populated[1].line, None);
        assert_eq!(populated[1].column, None);
    }

    #[test]
    fn normalize_utf8_prolog_rewrites_any_non_utf8_encoding() {
        let utf16 = r#"<?xml version="1.0" encoding="UTF-16"?><FEFExchangeFile/>"#;
        assert_eq!(
            normalize_utf8_prolog(utf16).as_ref(),
            r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#
        );
        let win1252 =
            r#"<?xml version="1.0" encoding="windows-1252" standalone="yes"?><FEFExchangeFile/>"#;
        assert_eq!(
            normalize_utf8_prolog(win1252).as_ref(),
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><FEFExchangeFile/>"#
        );
        let iso = "<?xml version='1.0' encoding = 'ISO-8859-1'?><FEFExchangeFile/>";
        assert_eq!(
            normalize_utf8_prolog(iso).as_ref(),
            "<?xml version='1.0' encoding = 'UTF-8'?><FEFExchangeFile/>"
        );
        let utf8 = r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#;
        assert_eq!(normalize_utf8_prolog(utf8).as_ref(), utf8);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_with_timeout_kills_hung_subprocess() {
        use std::process::Command;
        use std::time::Duration;

        let ps = resolve_powershell_path();
        let mut cmd = Command::new(&ps);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 30",
        ]);
        let err = run_command_with_timeout(&mut cmd, Duration::from_millis(400))
            .expect_err("hung process must time out");
        assert_eq!(err.code, "xsd_timeout");
    }
}
