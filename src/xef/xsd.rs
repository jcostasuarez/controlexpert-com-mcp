//! Official Control Expert XSD schema validator using the `.xsd` files shipped in `<install_dir>\SrcXmlSchema\`.

use crate::error::{Error, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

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

#[cfg(windows)]
const PS_XSD_VALIDATE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$issues = New-Object System.Collections.ArrayList
$schemas = New-Object System.Xml.Schema.XmlSchemaSet
$schemas.XmlResolver = New-Object System.Xml.XmlUrlResolver
[void]$schemas.Add($null, $env:CE_XSD_SCHEMA_PATH)
$schemas.Compile()
$settings = New-Object System.Xml.XmlReaderSettings
$settings.ValidationType = [System.Xml.ValidationType]::Schema
$settings.Schemas = $schemas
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
$reader = [System.Xml.XmlReader]::Create($env:CE_XSD_XML_PATH, $settings)
try {
    while ($reader.Read()) {}
} finally {
    $reader.Close()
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
            "xsd_validation_failed",
            "PowerShell XSD validator produced empty output",
        ));
    }
    let parsed: PsValidationOutput = serde_json::from_str(trimmed).map_err(|e| {
        Error::new(
            "xsd_validation_failed",
            format!("Failed to parse PowerShell XSD validator JSON output: {e}"),
        )
    })?;
    Ok(parsed.issues)
}

/// Ensures an extracted UTF-8 XML string does not declare UTF-16 in its XML prolog
/// before writing it to a temporary UTF-8 file for `.NET XmlReader`.
#[cfg(any(windows, test))]
fn normalize_utf8_prolog(xml: &str) -> std::borrow::Cow<'_, str> {
    let stripped = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let Some(prolog_end) = stripped.find("?>") else {
        return std::borrow::Cow::Borrowed(stripped);
    };
    if !stripped.starts_with("<?xml") || prolog_end > 256 {
        return std::borrow::Cow::Borrowed(stripped);
    }
    let prolog = &stripped[..prolog_end + 2];
    let lower = prolog.to_ascii_lowercase();
    if !lower.contains("utf-16") {
        return std::borrow::Cow::Borrowed(stripped);
    }
    let mut updated = prolog.to_owned();
    for needle in [
        "UTF-16LE", "utf-16le", "UTF-16BE", "utf-16be", "UTF-16", "utf-16",
    ] {
        updated = updated.replace(needle, "UTF-8");
    }
    let mut out = String::with_capacity(stripped.len());
    out.push_str(&updated);
    out.push_str(&stripped[prolog_end + 2..]);
    std::borrow::Cow::Owned(out)
}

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
fn validate_against_xsd_windows(
    file_path: &Path,
    schema_dir: &Path,
) -> Result<XsdValidationReport> {
    use std::process::Command;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    let started = Instant::now();
    let loaded = super::parse::load_xml_from_path(file_path)?;
    let xml_text = loaded.xml.strip_prefix('\u{feff}').unwrap_or(&loaded.xml);
    let doc = roxmltree::Document::parse(xml_text)
        .map_err(|e| Error::new("invalid_xef", format!("XML parse error: {e}")))?;
    let root_tag = doc.root_element().tag_name().name().to_owned();

    let schema_name = schema_for_root_tag(&root_tag).ok_or_else(|| {
        Error::new(
            "schema_not_found",
            format!("No official Control Expert XSD schema mapping for root tag `<{root_tag}>`"),
        )
        .with_hint(
            "Supported root tags include FEFExchangeFile, FMExchangeFile, VariablesExchangeFile, XVMExchangeFile, DDTExchangeFile, FBExchangeFile, STExchangeFile, FBDExchangeFile, LDExchangeFile, ILExchangeFile, SFCExchangeFile, PGMExchangeFile, TABExchangeFile, SCRExchangeFile, COMExchangeFile, and IOExchangeFile.",
        )
    })?;

    let schema_path = schema_dir.join(schema_name);
    if !schema_path.is_file() {
        return Err(Error::new(
            "schema_not_found",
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
        let tmp_path =
            std::env::temp_dir().join(format!("ce_xsd_{}_{nanos}.xef", std::process::id()));
        let normalized = normalize_utf8_prolog(&loaded.xml);
        std::fs::write(&tmp_path, normalized.as_bytes()).map_err(|e| {
            Error::new(
                "file_error",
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

    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            PS_XSD_VALIDATE_SCRIPT,
        ])
        .env("CE_XSD_XML_PATH", &xml_path_for_ps)
        .env("CE_XSD_SCHEMA_PATH", &schema_path)
        .output()
        .map_err(|e| {
            Error::new(
                "xsd_validation_failed",
                format!("Failed to launch powershell.exe for XSD validation: {e}"),
            )
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(Error::new(
            "xsd_validation_failed",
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
    fn normalize_utf8_prolog_rewrites_utf16_declaration_only() {
        let utf16 = r#"<?xml version="1.0" encoding="UTF-16"?><FEFExchangeFile/>"#;
        assert_eq!(
            normalize_utf8_prolog(utf16).as_ref(),
            r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#
        );
        let utf8 = r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#;
        assert_eq!(normalize_utf8_prolog(utf8).as_ref(), utf8);
    }
}
