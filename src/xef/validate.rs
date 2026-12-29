//! Fast offline pre-build static validator for Control Expert `.XEF`/`.ZEF`/`.XSY`/`.XFM` files,
//! with topological address overlap detection, ST lint integration, validation diff, and SARIF 2.1.0 output.

use super::model::{DdtDef, ProjectDoc, SectionBody, SfcPart};
use super::st_lint::{is_builtin_type, is_valid_iec_identifier, length_note, lint_st};
use super::xref::build_cross_references;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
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

/// One diagnostic code, the severities it is reported with and what it means.
pub struct DiagnosticCode {
    pub code: &'static str,
    pub area: &'static str,
    pub severities: &'static [&'static str],
    pub meaning: &'static str,
}

/// The only list of diagnostic codes: `ce://guide/codes` is written from it.
pub const DIAGNOSTIC_CODES: &[DiagnosticCode] = &[
    DiagnosticCode {
        code: "CE1001",
        area: "Identifiers",
        severities: &["error"],
        meaning: "Invalid name of a DDT or DFB, including names over 32 characters",
    },
    DiagnosticCode {
        code: "CE1002",
        area: "Identifiers",
        severities: &["error"],
        meaning: "Invalid name of a variable, including names over 32 characters",
    },
    DiagnosticCode {
        code: "CE1010",
        area: "Identifiers",
        severities: &["error"],
        meaning: "Duplicate name, ignoring case (DDT, DFB, variable or section)",
    },
    DiagnosticCode {
        code: "CE1020",
        area: "Types",
        severities: &["warning"],
        meaning: "Data type that this file does not declare; it may come from a library",
    },
    DiagnosticCode {
        code: "CE1030",
        area: "Memory",
        severities: &["warning"],
        meaning: "Two variables on exactly the same topological address",
    },
    DiagnosticCode {
        code: "CE1031",
        area: "Memory",
        severities: &["error"],
        meaning: "Malformed topological address",
    },
    DiagnosticCode {
        code: "CE1032",
        area: "Memory",
        severities: &["error"],
        meaning: "Overlapping `%MW`/`%MD`/`%MF` words",
    },
    DiagnosticCode {
        code: "CE2001",
        area: "ST lint",
        severities: &["error"],
        meaning: "Unterminated ST comment",
    },
    DiagnosticCode {
        code: "CE2002",
        area: "ST lint",
        severities: &["error"],
        meaning: "Unterminated ST string literal",
    },
    DiagnosticCode {
        code: "CE2003",
        area: "ST lint",
        severities: &["error"],
        meaning: "Unbalanced ST block (`IF`/`FOR`/`WHILE`/`CASE`/`REPEAT`)",
    },
    DiagnosticCode {
        code: "CE2004",
        area: "ST lint",
        severities: &["error"],
        meaning: "Write to a constant",
    },
    DiagnosticCode {
        code: "CE2005",
        area: "Program",
        severities: &["error", "warning"],
        meaning: "Undeclared variable in the logic, SFC charts included; warning for an unknown function or block call",
    },
    DiagnosticCode {
        code: "CE2010",
        area: "Tasks",
        severities: &["error"],
        meaning: "A task lists a section that does not exist",
    },
    DiagnosticCode {
        code: "CE2011",
        area: "Tasks",
        severities: &["warning"],
        meaning: "Section that no task runs",
    },
    DiagnosticCode {
        code: "CE3001",
        area: "Animation tables",
        severities: &["error"],
        meaning: "Undeclared variable in an animation table",
    },
    DiagnosticCode {
        code: "CE3010",
        area: "Operator screens",
        severities: &["error"],
        meaning: "Undeclared variable in a screen object",
    },
    DiagnosticCode {
        code: "CE3020",
        area: "Functional modules",
        severities: &["warning"],
        meaning: "Unknown `FMId`",
    },
    DiagnosticCode {
        code: "CE4001",
        area: "Audit",
        severities: &["warning"],
        meaning: "Variable declared and never used (with `include_unused: true`)",
    },
];

pub fn validate_project(doc: &ProjectDoc, opts: ValidateOptions) -> ValidationReport {
    let mut diags: Vec<ValidationDiagnostic> = Vec::new();

    // Known declared types (DDTs + DFBs)
    let mut declared_types: HashSet<String> = HashSet::new();
    let mut ddt_map: HashMap<String, &DdtDef> = HashMap::new();
    let mut ddt_seen: HashMap<String, String> = HashMap::new();
    for ddt in &doc.ddts {
        let up = ddt.name.to_ascii_uppercase();
        if !is_valid_iec_identifier(&ddt.name) {
            diags.push(ValidationDiagnostic {
                code: "CE1001".into(),
                severity: "error".into(),
                category: "types".into(),
                location: format!("DDT:{}", ddt.name),
                message: format!(
                    "Invalid DDT identifier `{}`{}",
                    ddt.name,
                    length_note(&ddt.name)
                ),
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
        } else {
            ddt_map.insert(up.clone(), ddt);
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
                message: format!(
                    "Invalid DFB identifier `{}`{}",
                    dfb.name,
                    length_note(&dfb.name)
                ),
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

    // Validate DDT field types and array element types
    for ddt in &doc.ddts {
        if let Some(arr) = &ddt.array_def
            && !arr.trim().is_empty()
            && !is_known_type(arr, &declared_types)
        {
            diags.push(ValidationDiagnostic {
                code: "CE1020".into(),
                severity: "warning".into(),
                category: "types".into(),
                location: format!("DDT:{}", ddt.name),
                message: format!(
                    "DDT `{}` uses array type `{arr}` whose element type is not declared in this file",
                    ddt.name
                ),
                hint: Some(
                    "Verify that the element DDT or library type exists in the target libset."
                        .into(),
                ),
            });
        }
        for f in &ddt.fields {
            if !f.type_name.is_empty() && !is_known_type(&f.type_name, &declared_types) {
                diags.push(ValidationDiagnostic {
                    code: "CE1020".into(),
                    severity: "warning".into(),
                    category: "types".into(),
                    location: format!("DDT:{}.{}", ddt.name, f.name),
                    message: format!(
                        "DDT field `{}.{}` uses type `{}` which is not declared in this file",
                        ddt.name, f.name, f.type_name
                    ),
                    hint: Some(
                        "Verify that the DDT or library type exists in the target libset.".into(),
                    ),
                });
            }
        }
    }

    // Validate DFB parameter & local variable types
    for dfb in &doc.dfbs {
        for v in dfb
            .inputs
            .iter()
            .chain(&dfb.inouts)
            .chain(&dfb.outputs)
            .chain(&dfb.public_vars)
            .chain(&dfb.private_vars)
            .chain(&dfb.external_vars)
        {
            if !v.type_name.is_empty() && !is_known_type(&v.type_name, &declared_types) {
                diags.push(ValidationDiagnostic {
                    code: "CE1020".into(),
                    severity: "warning".into(),
                    category: "types".into(),
                    location: format!("DFB:{}.{}", dfb.name, v.name),
                    message: format!(
                        "DFB parameter/variable `{}.{}` uses type `{}` which is not declared in this file",
                        dfb.name, v.name, v.type_name
                    ),
                    hint: Some(
                        "Verify that the DDT/DFB or library EFB exists in the target libset."
                            .into(),
                    ),
                });
            }
        }
    }

    // Variables: identifiers, duplicates, types, topological addresses
    let mut var_seen: HashMap<String, String> = HashMap::new();
    let mut declared_vars_upper: HashSet<String> = HashSet::new();
    let mut constants_upper: HashSet<String> = HashSet::new();
    // Exact string address -> first var name
    let mut exact_addr_map: HashMap<String, String> = HashMap::new();
    // Word memory intervals: (start_mw, end_mw_exclusive, var_name, norm_addr)
    let mut mw_intervals: Vec<(u32, u32, String, String)> = Vec::new();

    for v in &doc.variables {
        let up = v.name.to_ascii_uppercase();
        if !is_valid_iec_identifier(&v.name) {
            diags.push(ValidationDiagnostic {
                code: "CE1002".into(),
                severity: "error".into(),
                category: "variables".into(),
                location: format!("Variable:{}", v.name),
                message: format!(
                    "Invalid variable identifier `{}`{}",
                    v.name,
                    length_note(&v.name)
                ),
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
                if let Some((start_mw, span)) = parse_mw_span(&norm, &v.type_name, &ddt_map) {
                    let end_mw = start_mw.saturating_add(span.max(1));
                    mw_intervals.push((start_mw, end_mw, v.name.clone(), norm));
                }
            }
        }
    }

    // Report multi-word %MW/%MD/%MF/ARRAY/STRING/DDT interval overlaps
    // (excluding exact duplicates already reported as CE1030).
    mw_intervals.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut reported_pairs: HashSet<(String, String)> = HashSet::new();
    for i in 0..mw_intervals.len() {
        let (_, end1, v1, a1) = &mw_intervals[i];
        for (start2, _, v2, a2) in &mw_intervals[i + 1..] {
            if *start2 >= *end1 {
                break;
            }
            if a1 == a2 {
                continue; // already flagged as exact duplicate (CE1030)
            }
            let pair = if v1 <= v2 {
                (v1.clone(), v2.clone())
            } else {
                (v2.clone(), v1.clone())
            };
            if reported_pairs.insert(pair) {
                let slot = *start2;
                diags.push(ValidationDiagnostic {
                    code: "CE1032".into(),
                    severity: "error".into(),
                    category: "addressing".into(),
                    location: format!("Memory:%MW{slot}"),
                    message: format!(
                        "Memory word `%MW{slot}` overlaps between `{v1}` ({a1}) and `{v2}` ({a2})"
                    ),
                    hint: Some(
                        "Multi-word types (%MD/%MF, 32/64-bit scalars, arrays, strings, and DDTs) occupy consecutive %MW registers."
                            .into(),
                    ),
                });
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

    // Sections: duplicate names, orphan sections, FMId checks, ST & SFC ST lint
    let mut sec_seen: HashMap<String, String> = HashMap::new();
    let mut st_scope = declared_vars_upper.clone();
    for d in &doc.dfbs {
        st_scope.insert(d.name.to_ascii_uppercase());
    }
    for s in &doc.sections {
        st_scope.insert(s.name.to_ascii_uppercase());
        collect_sfc_steps(&s.body, &mut st_scope);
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
        if opts.include_st_lint {
            let scope = if doc.variables.is_empty() {
                None
            } else {
                Some(&st_scope)
            };
            if sec.language == "ST"
                && let Some(code) = &sec.body.text
            {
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
            if !sec.body.sfc_parts.is_empty() {
                lint_sfc_parts_st(
                    &sec.body.sfc_parts,
                    &format!("Section:{}", sec.name),
                    scope,
                    Some(&constants_upper),
                    &mut diags,
                );
            }
        }
    }

    // DFB ST lint with strictly isolated DFB local scope & local constants
    if opts.include_st_lint {
        let dfb_names_upper: HashSet<String> = doc
            .dfbs
            .iter()
            .map(|d| d.name.to_ascii_uppercase())
            .collect();

        for dfb in &doc.dfbs {
            let mut local_scope = dfb_names_upper.clone();
            local_scope.insert(dfb.name.to_ascii_uppercase());
            let mut local_constants: HashSet<String> = HashSet::new();

            for v in dfb
                .inputs
                .iter()
                .chain(&dfb.inouts)
                .chain(&dfb.outputs)
                .chain(&dfb.public_vars)
                .chain(&dfb.private_vars)
            {
                let up = v.name.to_ascii_uppercase();
                local_scope.insert(up.clone());
                if v.is_constant() {
                    local_constants.insert(up);
                }
            }
            for v in &dfb.external_vars {
                let up = v.name.to_ascii_uppercase();
                local_scope.insert(up.clone());
                if v.is_constant() || constants_upper.contains(&up) {
                    local_constants.insert(up);
                }
            }
            for sub in &dfb.sections {
                collect_sfc_steps(&sub.body, &mut local_scope);
            }

            for sub in &dfb.sections {
                if sub.language == "ST"
                    && let Some(code) = sub.source.as_deref().or(sub.body.text.as_deref())
                {
                    let lint = lint_st(code, Some(&local_scope), Some(&local_constants));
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
                if !sub.body.sfc_parts.is_empty() {
                    lint_sfc_parts_st(
                        &sub.body.sfc_parts,
                        &format!("DFB:{}.{}", dfb.name, sub.name),
                        Some(&local_scope),
                        Some(&local_constants),
                        &mut diags,
                    );
                }
            }
        }
    }

    // Cross-reference broken links (animation tables, operator screens, FBD/LD/IL/tasks)
    if !doc.variables.is_empty() {
        let xref = build_cross_references(doc);
        for br in xref.broken {
            // Avoid duplicating ST undeclared errors already emitted by ST lint
            if opts.include_st_lint
                && (br.site.container_kind == "section" || br.site.container_kind == "dfb")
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

fn collect_sfc_steps(body: &SectionBody, scope: &mut HashSet<String>) {
    for step in &body.sfc_steps {
        scope.insert(step.to_ascii_uppercase());
    }
    for part in &body.sfc_parts {
        collect_sfc_steps(&part.body, scope);
    }
}

fn lint_sfc_parts_st(
    parts: &[SfcPart],
    parent_prefix: &str,
    scope: Option<&HashSet<String>>,
    constants: Option<&HashSet<String>>,
    diags: &mut Vec<ValidationDiagnostic>,
) {
    for part in parts {
        let prefix = format!("{parent_prefix}/{}[{}]", part.kind, part.name);
        if part.language == "ST"
            && let Some(code) = part.source.as_deref().or(part.body.text.as_deref())
        {
            // SFC ST transitions assign their result to the transition's own name (`Tr_1 := ...;`).
            let owned_scope;
            let effective_scope = if part.kind == "transition" && !part.name.is_empty() {
                if let Some(base) = scope {
                    let mut extended = base.clone();
                    extended.insert(part.name.to_ascii_uppercase());
                    owned_scope = extended;
                    Some(&owned_scope)
                } else {
                    None
                }
            } else {
                scope
            };
            let lint = lint_st(code, effective_scope, constants);
            for d in lint.diagnostics {
                diags.push(ValidationDiagnostic {
                    code: d.code,
                    severity: d.severity,
                    category: "st_lint".into(),
                    location: format!("{prefix}:{}", d.line),
                    message: d.message,
                    hint: d.hint,
                });
            }
        }
        if !part.body.sfc_parts.is_empty() {
            lint_sfc_parts_st(&part.body.sfc_parts, &prefix, scope, constants, diags);
        }
    }
}

fn strip_location_line(loc: &str) -> &str {
    if let Some((prefix, suffix)) = loc.rsplit_once(':')
        && prefix.contains(':')
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
    {
        return prefix;
    }
    loc
}

fn diag_key(d: &ValidationDiagnostic) -> (&str, &str, &str) {
    (
        d.code.as_str(),
        strip_location_line(&d.location),
        d.message.as_str(),
    )
}

pub fn diff_validations(before: &ValidationReport, after: &ValidationReport) -> ValidationDiff {
    let mut before_counts: HashMap<(&str, &str, &str), usize> = HashMap::new();
    for d in &before.diagnostics {
        *before_counts.entry(diag_key(d)).or_insert(0) += 1;
    }
    let mut after_counts: HashMap<(&str, &str, &str), usize> = HashMap::new();
    for d in &after.diagnostics {
        *after_counts.entry(diag_key(d)).or_insert(0) += 1;
    }

    let mut remaining_before = before_counts;
    let mut added = Vec::new();
    for d in &after.diagnostics {
        let key = diag_key(d);
        if let Some(cnt) = remaining_before.get_mut(&key)
            && *cnt > 0
        {
            *cnt -= 1;
        } else {
            added.push(d.clone());
        }
    }

    let mut remaining_after = after_counts;
    let mut resolved = Vec::new();
    for d in &before.diagnostics {
        let key = diag_key(d);
        if let Some(cnt) = remaining_after.get_mut(&key)
            && *cnt > 0
        {
            *cnt -= 1;
        } else {
            resolved.push(d.clone());
        }
    }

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
    let up = trimmed.to_ascii_uppercase();
    if up.starts_with("ARRAY[") || up.starts_with("ARRAY ") {
        if let Some((_, elem)) = up.split_once(" OF ") {
            return is_known_type(elem, declared_types);
        }
        return false;
    }
    if is_builtin_type(trimmed) {
        return true;
    }
    declared_types.contains(&up)
}

/// Parses array dimension bounds (e.g. `0..9` or `0..1, 0..2`) into total element count.
fn parse_array_element_count(array_prefix_upper: &str) -> u32 {
    let Some(lb) = array_prefix_upper.find('[') else {
        return 1;
    };
    let Some(rb) = array_prefix_upper.rfind(']') else {
        return 1;
    };
    if rb <= lb {
        return 1;
    }
    let inner = &array_prefix_upper[lb + 1..rb];
    let mut total = 1u32;
    for dim in inner.split(',') {
        let dim = dim.trim();
        let count = if let Some((lo_s, hi_s)) = dim.split_once("..") {
            match (lo_s.trim().parse::<i64>(), hi_s.trim().parse::<i64>()) {
                (Ok(lo), Ok(hi)) if hi >= lo => u32::try_from(hi - lo + 1).unwrap_or(u32::MAX),
                _ => 1,
            }
        } else {
            1
        };
        total = total.saturating_mul(count.max(1));
    }
    total.max(1)
}

/// Computes approximate byte footprint of an IEC / DDT type for `%MW` interval overlap detection.
fn type_byte_size(type_name: &str, ddt_map: &HashMap<String, &DdtDef>, depth: usize) -> u32 {
    if depth > 16 {
        return 2;
    }
    let up = type_name.trim().to_ascii_uppercase();
    match up.as_str() {
        "BOOL" | "EBOOL" | "BYTE" | "SINT" | "USINT" => return 1,
        "INT" | "UINT" | "WORD" => return 2,
        "DINT" | "UDINT" | "REAL" | "DWORD" | "TIME" | "DATE" | "TOD" | "TIME_OF_DAY" => return 4,
        "LINT" | "ULINT" | "LREAL" | "LWORD" | "DT" | "DATE_AND_TIME" => return 8,
        "STRING" => return 16,
        "WSTRING" => return 32,
        _ => {}
    }
    if let Some(inner) = up.strip_prefix("STRING[").and_then(|s| s.strip_suffix(']'))
        && let Ok(n) = inner.trim().parse::<u32>()
    {
        return n.max(1);
    }
    if let Some(inner) = up
        .strip_prefix("WSTRING[")
        .and_then(|s| s.strip_suffix(']'))
        && let Ok(n) = inner.trim().parse::<u32>()
    {
        return n.max(1).saturating_mul(2);
    }
    if (up.starts_with("ARRAY[") || up.starts_with("ARRAY "))
        && let Some((prefix, elem)) = up.split_once(" OF ")
    {
        let count = parse_array_element_count(prefix);
        let elem_bytes = type_byte_size(elem, ddt_map, depth + 1);
        return count.saturating_mul(elem_bytes).max(2);
    }
    if let Some(ddt) = ddt_map.get(&up) {
        if let Some(arr) = &ddt.array_def {
            return type_byte_size(arr, ddt_map, depth + 1);
        }
        let mut offset = 0u32;
        for f in &ddt.fields {
            let fsize = type_byte_size(&f.type_name, ddt_map, depth + 1);
            if fsize >= 2 && !offset.is_multiple_of(2) {
                offset = offset.saturating_add(1);
            }
            offset = offset.saturating_add(fsize);
        }
        return offset.max(2);
    }
    2
}

fn type_word_span(type_name: &str, ddt_map: &HashMap<String, &DdtDef>) -> u32 {
    type_byte_size(type_name, ddt_map, 0).div_ceil(2).max(1)
}

/// Parses `%MW<n>`, `%MD<n>`, `%MF<n>` into `(start_word, word_span)`.
fn parse_mw_span(
    addr_upper: &str,
    type_name: &str,
    ddt_map: &HashMap<String, &DdtDef>,
) -> Option<(u32, u32)> {
    // Bit extraction like %MW100.3 does not conflict with another bit of %MW100.
    if addr_upper.contains('.') {
        return None;
    }
    if let Some(rest) = addr_upper.strip_prefix("%MW") {
        let idx = rest.parse::<u32>().ok()?;
        let span = type_word_span(type_name, ddt_map);
        return Some((idx, span));
    }
    if let Some(rest) = addr_upper
        .strip_prefix("%MD")
        .or_else(|| addr_upper.strip_prefix("%MF"))
    {
        let idx = rest.parse::<u32>().ok()?;
        let span = type_word_span(type_name, ddt_map).max(2);
        return Some((idx, span));
    }
    None
}
