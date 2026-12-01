//! Fast offline pre-build static validator for Control Expert `.XEF`/`.ZEF`/`.XSY`/`.XFM` files,
//! with topological address overlap detection, ST lint integration, validation diff, and SARIF 2.1.0 output.

use super::model::ProjectDoc;
use super::st_lint::{is_builtin_type, is_valid_iec_identifier, lint_st};
use super::xref::build_cross_references;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct ValidationDiagnostic {
    pub code: String,
    /// `error`, `warning`, or `info`
    pub severity: String,
    pub category: String,
    pub location: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ValidationReport {
    pub ok: bool,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub diagnostics: Vec<ValidationDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ValidationDiff {
    pub added: Vec<ValidationDiagnostic>,
    pub resolved: Vec<ValidationDiagnostic>,
    pub unchanged_count: usize,
    pub regression: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ValidateOptions {
    pub include_st_lint: bool,
    pub include_unused: bool,
}

impl ValidateOptions {
    pub fn full() -> Self {
        Self {
            include_st_lint: true,
            include_unused: false,
        }
    }
}

pub fn validate_project(doc: &ProjectDoc, opts: ValidateOptions) -> ValidationReport {
    let mut diags: Vec<ValidationDiagnostic> = Vec::new();

    // Known declared types (DDTs + DFBs)
    let mut declared_types: HashSet<String> = HashSet::new();
    let mut ddt_seen: HashMap<String, String> = HashMap::new();
    for ddt in &doc.ddts {
        let up = ddt.name.to_ascii_uppercase();
        if !is_valid_iec_identifier(&ddt.name) {
            diags.push(ValidationDiagnostic {
                code: "CE1001".into(),
                severity: "error".into(),
                category: "types".into(),
                location: format!("DDT:{}", ddt.name),
                message: format!("Invalid DDT identifier `{}`", ddt.name),
                hint: Some(
                    "Use a valid IEC 61131-3 identifier that is not a reserved keyword.".into(),
                ),
            });
        }
        if let Some(prev) = ddt_seen.insert(up.clone(), ddt.name.clone()) {
            diags.push(ValidationDiagnostic {
                code: "CE1010".into(),
                severity: "error".into(),
                category: "types".into(),
                location: format!("DDT:{}", ddt.name),
                message: format!(
                    "Duplicate DDT name `{}` (conflicts with `{prev}`)",
                    ddt.name
                ),
                hint: Some(
                    "IEC 61131-3 names are case-insensitive; rename one of the DDTs.".into(),
                ),
            });
        }
        declared_types.insert(up);
    }

    let mut dfb_seen: HashMap<String, String> = HashMap::new();
    for dfb in &doc.dfbs {
        let up = dfb.name.to_ascii_uppercase();
        if !is_valid_iec_identifier(&dfb.name) {
            diags.push(ValidationDiagnostic {
                code: "CE1001".into(),
                severity: "error".into(),
                category: "types".into(),
                location: format!("DFB:{}", dfb.name),
                message: format!("Invalid DFB identifier `{}`", dfb.name),
                hint: None,
            });
        }
        if let Some(prev) = dfb_seen.insert(up.clone(), dfb.name.clone()) {
            diags.push(ValidationDiagnostic {
                code: "CE1010".into(),
                severity: "error".into(),
                category: "types".into(),
                location: format!("DFB:{}", dfb.name),
                message: format!(
                    "Duplicate DFB name `{}` (conflicts with `{prev}`)",
                    dfb.name
                ),
                hint: None,
            });
        }
        declared_types.insert(up);
    }

    // Variables: identifiers, duplicates, types, topological addresses
    let mut var_seen: HashMap<String, String> = HashMap::new();
    let mut declared_vars_upper: HashSet<String> = HashSet::new();
    let mut constants_upper: HashSet<String> = HashSet::new();
    // Address occupancy maps:
    // Exact string address -> first var name
    let mut exact_addr_map: HashMap<String, String> = HashMap::new();
    // Word memory occupancy (%MW<n> occupied by %MW<n>, %MD<n>/%MD<n-1>, %MF<n>/%MF<n-1>)
    let mut mw_occupancy: BTreeMap<u32, Vec<(String, String)>> = BTreeMap::new();

    for v in &doc.variables {
        let up = v.name.to_ascii_uppercase();
        if !is_valid_iec_identifier(&v.name) {
            diags.push(ValidationDiagnostic {
                code: "CE1002".into(),
                severity: "error".into(),
                category: "variables".into(),
                location: format!("Variable:{}", v.name),
                message: format!("Invalid variable identifier `{}`", v.name),
                hint: Some("Variable names must be valid IEC 61131-3 identifiers.".into()),
            });
        }
        if let Some(prev) = var_seen.insert(up.clone(), v.name.clone()) {
            diags.push(ValidationDiagnostic {
                code: "CE1010".into(),
                severity: "error".into(),
                category: "variables".into(),
                location: format!("Variable:{}", v.name),
                message: format!("Duplicate variable `{}` (conflicts with `{prev}`)", v.name),
                hint: Some("Remove or rename the duplicate variable.".into()),
            });
        }
        declared_vars_upper.insert(up.clone());
        if v.is_constant() {
            constants_upper.insert(up);
        }

        // Data type check
        if !v.type_name.is_empty() && !is_known_type(&v.type_name, &declared_types) {
            diags.push(ValidationDiagnostic {
                code: "CE1020".into(),
                severity: "warning".into(),
                category: "variables".into(),
                location: format!("Variable:{}", v.name),
                message: format!(
                    "Variable `{}` uses type `{}` which is not declared in this file (may come from a standard EFB/IODDT library)",
                    v.name, v.type_name
                ),
                hint: Some("Verify that the DDT/DFB or library EFB exists in the target libset.".into()),
            });
        }

        // Topological address overlap check
        if let Some(addr) = &v.topological_address {
            let norm = addr.trim().to_ascii_uppercase();
            if !norm.starts_with('%') {
                diags.push(ValidationDiagnostic {
                    code: "CE1031".into(),
                    severity: "error".into(),
                    category: "addressing".into(),
                    location: format!("Variable:{}", v.name),
                    message: format!("Topological address `{addr}` must start with `%`"),
                    hint: Some("Examples: %M0, %MW100, %MD102, %MF200, %I0.1.0, %Q0.2.0.".into()),
                });
            } else {
                if let Some(prev_var) = exact_addr_map.insert(norm.clone(), v.name.clone()) {
                    diags.push(ValidationDiagnostic {
                        code: "CE1030".into(),
                        severity: "warning".into(),
                        category: "addressing".into(),
                        location: format!("Variable:{}", v.name),
                        message: format!(
                            "Address `{addr}` on `{}` duplicates `{prev_var}`",
                            v.name
                        ),
                        hint: Some(
                            "Confirm whether intentional aliasing or an addressing collision."
                                .into(),
                        ),
                    });
                }
                if let Some((start_mw, span)) = parse_mw_span(&norm, &v.type_name) {
                    for slot in start_mw..start_mw.saturating_add(span) {
                        mw_occupancy
                            .entry(slot)
                            .or_default()
                            .push((v.name.clone(), norm.clone()));
                    }
                }
            }
        }
    }

    // Report multi-word %MW/%MD/%MF partial overlaps (excluding exact duplicates already reported)
    let mut reported_pairs: HashSet<(String, String)> = HashSet::new();
    for (slot, owners) in &mw_occupancy {
        if owners.len() > 1 {
            for i in 0..owners.len() {
                for j in (i + 1)..owners.len() {
                    let (v1, a1) = &owners[i];
                    let (v2, a2) = &owners[j];
                    if a1 == a2 {
                        continue; // already flagged as exact duplicate
                    }
                    let pair = if v1 <= v2 {
                        (v1.clone(), v2.clone())
                    } else {
                        (v2.clone(), v1.clone())
                    };
                    if reported_pairs.insert(pair) {
                        diags.push(ValidationDiagnostic {
                            code: "CE1032".into(),
                            severity: "error".into(),
                            category: "addressing".into(),
                            location: format!("Memory:%MW{slot}"),
                            message: format!(
                                "Memory word `%MW{slot}` overlaps between `{v1}` ({a1}) and `{v2}` ({a2})"
                            ),
                            hint: Some(
                                "%MD/%MF/32-bit types occupy 2 consecutive %MW registers (e.g. %MD100 uses %MW100 and %MW101)."
                                    .into(),
                            ),
                        });
                    }
                }
            }
        }
    }

    // Functional module IDs
    let fm_ids: HashSet<&str> = doc
        .functional_modules
        .iter()
        .map(|m| m.fm_id.as_str())
        .collect();

    // Tasks vs sections consistency
    let section_set: HashSet<String> = doc
        .sections
        .iter()
        .map(|s| s.name.to_ascii_uppercase())
        .collect();
    let mut scheduled_sections: HashSet<String> = HashSet::new();
    for t in &doc.tasks {
        for sref in &t.sections {
            let up = sref.name.to_ascii_uppercase();
            scheduled_sections.insert(up.clone());
            if !doc.sections.is_empty() && !section_set.contains(&up) {
                diags.push(ValidationDiagnostic {
                    code: "CE2010".into(),
                    severity: "error".into(),
                    category: "program".into(),
                    location: format!("Task:{}/{}", t.name, sref.name),
                    message: format!(
                        "Task `{}` references section `{}` which has no matching <program> definition",
                        t.name, sref.name
                    ),
                    hint: Some("Check for renamed or missing section bodies.".into()),
                });
            }
        }
    }

    // Sections: duplicate names, orphan sections, FMId checks, ST lint
    let mut sec_seen: HashMap<String, String> = HashMap::new();
    let mut st_scope = declared_vars_upper.clone();
    for d in &doc.dfbs {
        st_scope.insert(d.name.to_ascii_uppercase());
    }
    for s in &doc.sections {
        st_scope.insert(s.name.to_ascii_uppercase());
    }

    for sec in &doc.sections {
        let up = sec.name.to_ascii_uppercase();
        if let Some(prev) = sec_seen.insert(up.clone(), sec.name.clone()) {
            diags.push(ValidationDiagnostic {
                code: "CE1010".into(),
                severity: "error".into(),
                category: "program".into(),
                location: format!("Section:{}", sec.name),
                message: format!(
                    "Duplicate section name `{}` (conflicts with `{prev}`)",
                    sec.name
                ),
                hint: None,
            });
        }
        if !doc.tasks.is_empty() && sec.kind == "section" && !scheduled_sections.contains(&up) {
            diags.push(ValidationDiagnostic {
                code: "CE2011".into(),
                severity: "warning".into(),
                category: "program".into(),
                location: format!("Section:{}", sec.name),
                message: format!(
                    "Section `{}` is not listed in any task schedule (<taskDesc>)",
                    sec.name
                ),
                hint: Some(
                    "Add a <sectionDesc> entry in <logicConf> so the PLC executes this section."
                        .into(),
                ),
            });
        }
        if let Some(fm) = &sec.fm_id
            && !fm_ids.is_empty()
            && !fm_ids.contains(fm.as_str())
        {
            diags.push(ValidationDiagnostic {
                code: "CE3020".into(),
                severity: "warning".into(),
                category: "modules".into(),
                location: format!("Section:{}", sec.name),
                message: format!("Section `{}` references unknown FMId `{fm}`", sec.name),
                hint: None,
            });
        }
        if opts.include_st_lint
            && sec.language == "ST"
            && let Some(code) = &sec.body.text
        {
            let scope = if doc.variables.is_empty() {
                None
            } else {
                Some(&st_scope)
            };
            let lint = lint_st(code, scope, Some(&constants_upper));
            for d in lint.diagnostics {
                diags.push(ValidationDiagnostic {
                    code: d.code,
                    severity: d.severity,
                    category: "st_lint".into(),
                    location: format!("Section:{}:{}", sec.name, d.line),
                    message: d.message,
                    hint: d.hint,
                });
            }
        }
    }

    // DFB ST lint (with local scope)
    if opts.include_st_lint {
        for dfb in &doc.dfbs {
            let mut local_scope = st_scope.clone();
            local_scope.insert(dfb.name.to_ascii_uppercase());
            for v in dfb
                .inputs
                .iter()
                .chain(&dfb.inouts)
                .chain(&dfb.outputs)
                .chain(&dfb.public_vars)
                .chain(&dfb.private_vars)
                .chain(&dfb.external_vars)
            {
                local_scope.insert(v.name.to_ascii_uppercase());
            }
            for sub in &dfb.sections {
                if sub.language == "ST"
                    && let Some(code) = &sub.source
                {
                    let lint = lint_st(code, Some(&local_scope), Some(&constants_upper));
                    for d in lint.diagnostics {
                        diags.push(ValidationDiagnostic {
                            code: d.code,
                            severity: d.severity,
                            category: "st_lint".into(),
                            location: format!("DFB:{}.{}:{}", dfb.name, sub.name, d.line),
                            message: d.message,
                            hint: d.hint,
                        });
                    }
                }
            }
        }
    }

    // Cross-reference broken links (animation tables, operator screens, FBD/LD)
    if !doc.variables.is_empty() {
        let xref = build_cross_references(doc);
        for br in xref.broken {
            // Avoid duplicating ST undeclared errors already emitted by ST lint
            if opts.include_st_lint
                && br.site.container_kind == "section"
                && br.site.language.as_deref() == Some("ST")
            {
                continue;
            }
            let (code, category) = match br.site.container_kind.as_str() {
                "anim_table" => ("CE3001", "anim_table"),
                "screen" => ("CE3010", "screens"),
                _ => ("CE2005", "program"),
            };
            let hint = if br.suggestions.is_empty() {
                Some("Declare the variable or fix the reference.".into())
            } else {
                Some(format!("Did you mean: {}?", br.suggestions.join(", ")))
            };
            diags.push(ValidationDiagnostic {
                code: code.into(),
                severity: "error".into(),
                category: category.into(),
                location: format!("{}:{}", br.site.container_kind, br.site.container),
                message: format!("Broken variable reference `{}`", br.name),
                hint,
            });
        }
        if opts.include_unused {
            for name in xref.unused {
                diags.push(ValidationDiagnostic {
                    code: "CE4001".into(),
                    severity: "warning".into(),
                    category: "unused".into(),
                    location: format!("Variable:{name}"),
                    message: format!("Variable `{name}` is declared but never referenced"),
                    hint: Some("Remove if obsolete, or verify external SCADA/HMI access.".into()),
                });
            }
        }
    }

    // Screen FMId checks
    for scr in &doc.screens {
        if let Some(fm) = &scr.fm_id
            && !fm_ids.is_empty()
            && !fm_ids.contains(fm.as_str())
        {
            diags.push(ValidationDiagnostic {
                code: "CE3020".into(),
                severity: "warning".into(),
                category: "screens".into(),
                location: format!("Screen:{}", scr.name),
                message: format!(
                    "Operator screen `{}` references unknown FMId `{fm}`",
                    scr.name
                ),
                hint: None,
            });
        }
    }

    let errors = diags.iter().filter(|d| d.severity == "error").count();
    let warnings = diags.iter().filter(|d| d.severity == "warning").count();
    let infos = diags.iter().filter(|d| d.severity == "info").count();

    ValidationReport {
        ok: errors == 0,
        errors,
        warnings,
        infos,
        diagnostics: diags,
    }
}

pub fn diff_validations(before: &ValidationReport, after: &ValidationReport) -> ValidationDiff {
    let before_set: HashSet<(&str, &str, &str)> = before
        .diagnostics
        .iter()
        .map(|d| (d.code.as_str(), d.location.as_str(), d.message.as_str()))
        .collect();
    let after_set: HashSet<(&str, &str, &str)> = after
        .diagnostics
        .iter()
        .map(|d| (d.code.as_str(), d.location.as_str(), d.message.as_str()))
        .collect();

    let added: Vec<_> = after
        .diagnostics
        .iter()
        .filter(|d| {
            !before_set.contains(&(d.code.as_str(), d.location.as_str(), d.message.as_str()))
        })
        .cloned()
        .collect();
    let resolved: Vec<_> = before
        .diagnostics
        .iter()
        .filter(|d| {
            !after_set.contains(&(d.code.as_str(), d.location.as_str(), d.message.as_str()))
        })
        .cloned()
        .collect();
    let unchanged_count = after.diagnostics.len().saturating_sub(added.len());
    let regression = added.iter().any(|d| d.severity == "error");

    ValidationDiff {
        added,
        resolved,
        unchanged_count,
        regression,
    }
}

/// Converts a `ValidationReport` to SARIF 2.1.0 JSON for CI / GitHub Code Scanning.
pub fn to_sarif(report: &ValidationReport, file_path: &Path) -> Value {
    let results: Vec<Value> = report
        .diagnostics
        .iter()
        .map(|d| {
            let level = match d.severity.as_str() {
                "error" => "error",
                "warning" => "warning",
                _ => "note",
            };
            json!({
                "ruleId": d.code,
                "level": level,
                "message": { "text": format!("[{}] {}", d.location, d.message) },
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": { "uri": file_path.to_string_lossy() }
                    }
                }]
            })
        })
        .collect();

    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "controlexpert-com-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/jcostasuarez/controlexpert-com-mcp"
                }
            },
            "results": results
        }]
    })
}

fn is_known_type(type_name: &str, declared_types: &HashSet<String>) -> bool {
    let trimmed = type_name.trim();
    if is_builtin_type(trimmed) {
        return true;
    }
    let up = trimmed.to_ascii_uppercase();
    if declared_types.contains(&up) {
        return true;
    }
    if let Some(idx) = up.find(" OF ") {
        let elem = up[idx + 4..].trim();
        return is_builtin_type(elem) || declared_types.contains(elem);
    }
    false
}

/// Parses `%MW<n>`, `%MD<n>`, `%MF<n>` into `(start_word, word_span)`.
fn parse_mw_span(addr_upper: &str, type_name: &str) -> Option<(u32, u32)> {
    // Bit extraction like %MW100.3 does not conflict with another bit of %MW100.
    if addr_upper.contains('.') {
        return None;
    }
    if let Some(rest) = addr_upper.strip_prefix("%MW") {
        let idx = rest.parse::<u32>().ok()?;
        let up_type = type_name.trim().to_ascii_uppercase();
        let span = match up_type.as_str() {
            "DINT" | "UDINT" | "REAL" | "DWORD" | "TIME" => 2,
            "LINT" | "ULINT" | "LREAL" | "LWORD" => 4,
            _ => 1,
        };
        return Some((idx, span));
    }
    if let Some(rest) = addr_upper
        .strip_prefix("%MD")
        .or_else(|| addr_upper.strip_prefix("%MF"))
    {
        let idx = rest.parse::<u32>().ok()?;
        return Some((idx, 2));
    }
    None
}
