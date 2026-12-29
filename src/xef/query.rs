//! Pure-Rust query, filtering, inspection, and ST-lint orchestration over
//! parsed [`ProjectDoc`] instances (unit-testable without MCP/COM).

use crate::{
    error::{Error, ErrorCode, Result},
    page::PageMeta,
    suggest::{format_suggestions, suggest_similar},
    xef::{
        ProjectDoc,
        st_scope::{StScope, st_units},
        validate::ValidationReport,
    },
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefVariablesParams {
    /// Absolute path to a .XEF, .ZEF, .XSY, or .XVM file.
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Case-insensitive substring filter on variable name, comment, or address.
    #[serde(default)]
    pub text: Option<String>,
    /// Case-insensitive filter on data type (e.g. `BOOL`, `INT`, `REAL`, or a DDT name).
    #[serde(default, alias = "data_type")]
    pub type_name: Option<String>,
    /// Case-insensitive prefix/substring filter on topological address (e.g. `%MW`, `%I0.1`).
    #[serde(default)]
    pub address: Option<String>,
    /// If true, only return variables with a topological address; if false, only unlocated variables.
    #[serde(default)]
    pub has_address: Option<bool>,
    /// Filter by constant flag (`IsConstant=-1`).
    #[serde(default)]
    pub is_constant: Option<bool>,
    /// Pagination offset (default: 0).
    #[serde(default)]
    pub offset: usize,
    /// Maximum items returned (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefSectionsParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Filter by task name (e.g. `MAST`, `FAST`, `AUX0`, `SAFE`).
    #[serde(default)]
    pub task: Option<String>,
    /// Filter by language (`ST`, `IL`, `FBD`, `LD`, `SFC`, `LL984`).
    #[serde(default)]
    pub language: Option<String>,
    /// Case-insensitive filter on section name or comment.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub offset: usize,
    /// Maximum sections returned (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefCrossRefParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Optional case-insensitive filter on variable name.
    #[serde(default)]
    pub variable: Option<String>,
    /// Return only unused variables list (omits full reference sites).
    #[serde(default)]
    pub only_unused: bool,
    /// Return only broken references list.
    #[serde(default)]
    pub only_broken: bool,
    #[serde(default)]
    pub offset: usize,
    /// Maximum reference entries (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

pub fn query_variables(
    doc: &ProjectDoc,
    p: &XefVariablesParams,
    limit: usize,
    cached: bool,
) -> Value {
    let text_q = p.text.as_deref().map(str::to_lowercase);
    let type_q = p.type_name.as_deref().map(str::to_lowercase);
    let addr_q = p.address.as_deref().map(str::to_lowercase);

    let filtered: Vec<_> = doc
        .variables
        .iter()
        .filter(|v| {
            if let Some(q) = &text_q {
                let hit = v.name.to_lowercase().contains(q)
                    || v.comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(q))
                    || v.topological_address
                        .as_deref()
                        .is_some_and(|a| a.to_lowercase().contains(q));
                if !hit {
                    return false;
                }
            }
            if let Some(tq) = &type_q
                && !v.type_name.to_lowercase().contains(tq)
            {
                return false;
            }
            if let Some(aq) = &addr_q
                && !v
                    .topological_address
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(aq))
            {
                return false;
            }
            if let Some(want_addr) = p.has_address
                && v.topological_address.is_some() != want_addr
            {
                return false;
            }
            if let Some(want_const) = p.is_constant
                && v.is_constant() != want_const
            {
                return false;
            }
            true
        })
        .collect();

    let total = filtered.len();
    let items: Vec<_> = filtered.into_iter().skip(p.offset).take(limit).collect();
    let page = PageMeta::new(total, p.offset, limit, items.len());
    let mut out = serde_json::Map::new();
    page.insert_into(&mut out);
    out.insert("cache_hit".into(), json!(cached));
    out.insert("variables".into(), json!(items));
    Value::Object(out)
}

pub fn lookup_variable(doc: &ProjectDoc, name: &str, include_references: bool) -> Value {
    let found = doc
        .variables
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case(name));
    let Some(var) = found else {
        let names: Vec<&str> = doc.variables.iter().map(|v| v.name.as_str()).collect();
        let suggestions = suggest_similar(name, names, 5);
        return json!({
            "found": false,
            "query": name,
            "suggestions": suggestions
        });
    };
    let refs = if include_references {
        let xref = doc.cross_references();
        xref.references
            .iter()
            .find(|r| r.variable.eq_ignore_ascii_case(&var.name))
            .cloned()
    } else {
        None
    };
    json!({
        "found": true,
        "variable": var,
        "references": refs
    })
}

pub fn query_ddts(doc: &ProjectDoc, text: Option<&str>, offset: usize, limit: usize) -> Value {
    let q = text.map(str::to_lowercase);
    let filtered: Vec<_> = doc
        .ddts
        .iter()
        .filter(|d| {
            q.as_ref().is_none_or(|q| {
                d.name.to_lowercase().contains(q)
                    || d.comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(q))
            })
        })
        .collect();
    let total = filtered.len();
    let items: Vec<_> = filtered.into_iter().skip(offset).take(limit).collect();
    let page = PageMeta::new(total, offset, limit, items.len());
    let mut out = serde_json::Map::new();
    out.insert("count".into(), json!(total));
    page.insert_into(&mut out);
    out.insert("ddts".into(), json!(items));
    Value::Object(out)
}

pub fn query_dfbs(
    doc: &ProjectDoc,
    text: Option<&str>,
    include_source: bool,
    offset: usize,
    limit: usize,
) -> Value {
    let q = text.map(str::to_lowercase);
    let filtered: Vec<_> = doc
        .dfbs
        .iter()
        .filter(|d| {
            q.as_ref().is_none_or(|q| {
                d.name.to_lowercase().contains(q)
                    || d.comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(q))
            })
        })
        .collect();
    let total = filtered.len();
    let items: Vec<Value> = filtered
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|d| {
            let sections: Vec<Value> = d
                .sections
                .iter()
                .map(|s| {
                    let mut v = json!({
                        "name": s.name,
                        "language": s.language,
                        "comment": s.comment,
                        "lines": s.source.as_deref().map_or(0, |t| t.lines().count()),
                        "fbd_blocks": s.body.fbd_blocks.len(),
                        "ld_elements": s.body.ld_elements.len()
                    });
                    if include_source {
                        v["source"] = json!(s.source);
                    }
                    v
                })
                .collect();
            json!({
                "name": d.name,
                "version": d.version,
                "comment": d.comment,
                "encrypted": d.encrypted,
                "inputs": d.inputs,
                "inouts": d.inouts,
                "outputs": d.outputs,
                "public_vars": d.public_vars,
                "private_vars": d.private_vars,
                "sections": sections
            })
        })
        .collect();
    let page = PageMeta::new(total, offset, limit, items.len());
    let mut out = serde_json::Map::new();
    out.insert("count".into(), json!(total));
    page.insert_into(&mut out);
    out.insert("dfbs".into(), json!(items));
    Value::Object(out)
}

pub fn query_sections(doc: &ProjectDoc, p: &XefSectionsParams, limit: usize) -> Value {
    let task_q = p.task.as_deref().map(str::to_lowercase);
    let lang_q = p.language.as_deref().map(str::to_lowercase);
    let text_q = p.text.as_deref().map(str::to_lowercase);

    let filtered: Vec<_> = doc
        .sections
        .iter()
        .filter(|s| {
            if let Some(tq) = &task_q
                && !s.task.as_deref().is_some_and(|t| t.to_lowercase() == *tq)
            {
                return false;
            }
            if let Some(lq) = &lang_q
                && s.language.to_lowercase() != *lq
            {
                return false;
            }
            if let Some(q) = &text_q {
                let hit = s.name.to_lowercase().contains(q)
                    || s.comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(q));
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect();

    let total = filtered.len();
    let items: Vec<Value> = filtered
        .into_iter()
        .skip(p.offset)
        .take(limit)
        .map(|s| {
            json!({
                "name": s.name,
                "kind": s.kind,
                "task": s.task,
                "language": s.language,
                "fm_id": s.fm_id,
                "protection": s.protection,
                "comment": s.comment,
                "encrypted": s.body.encrypted,
                "lines": s.body.text.as_deref().map_or(0, |t| t.lines().count()),
                "fbd_blocks": s.body.fbd_blocks.len(),
                "fbd_links": s.body.fbd_links.len(),
                "ld_rungs": s.body.rung_count,
                "ld_elements": s.body.ld_elements.len(),
                "sfc_steps": s.body.sfc_steps.len(),
                "sfc_parts": s.body.sfc_parts.len()
            })
        })
        .collect();
    let page = PageMeta::new(total, p.offset, limit, items.len());
    let mut out = serde_json::Map::new();
    // Avoid repeating the full tasks array on subsequent pagination pages.
    if p.offset == 0 {
        out.insert("tasks".into(), json!(doc.tasks));
    }
    page.insert_into(&mut out);
    out.insert("sections".into(), json!(items));
    Value::Object(out)
}

/// One page of a validation report: errors first, counters of the whole file.
pub fn validation_page(
    mut report: ValidationReport,
    severity: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    let rank = |s: &str| ["error", "warning", "info"].iter().position(|x| *x == s);
    if let Some(wanted) = severity {
        if rank(wanted).is_none() {
            return Err(Error::invalid(format!(
                "severity must be `error`, `warning` or `info`, got `{wanted}`"
            )));
        }
        report.diagnostics.retain(|d| d.severity == wanted);
    }
    report.diagnostics.sort_by_key(|d| rank(&d.severity));
    let total = report.diagnostics.len();
    report.diagnostics = report
        .diagnostics
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect();
    let page = PageMeta::new(total, offset, limit, report.diagnostics.len());
    let mut body = json!(report);
    if let Value::Object(map) = &mut body {
        page.insert_into(map);
    }
    Ok(json!({ "report": body }))
}

pub fn read_section(doc: &ProjectDoc, name: &str) -> Result<Value> {
    let sec = doc
        .sections
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let names: Vec<&str> = doc.sections.iter().map(|s| s.name.as_str()).collect();
            let sug = format_suggestions(name, names);
            Error::new(
                ErrorCode::SectionNotFound,
                format!("Section `{name}` not found{sug}"),
            )
        })?;
    Ok(json!(sec))
}

pub fn lint_project_st(
    doc: Option<&ProjectDoc>,
    section: Option<&str>,
    code: Option<&str>,
    include_clean: bool,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    if let Some(snippet) = code {
        let scope = doc.map(StScope::of_sections).unwrap_or_default();
        return Ok(json!({ "mode": "snippet", "result": scope.lint(snippet) }));
    }

    let Some(d) = doc else {
        return Err(Error::invalid(
            "Provide either `path` (a .XEF/.ZEF/.XST file) or `code` (an ST snippet)",
        ));
    };

    let mut checked = 0usize;
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut reports = Vec::new();

    for unit in st_units(d) {
        if let Some(want) = section
            && !(unit.kind == "section" && unit.owner.eq_ignore_ascii_case(want))
        {
            continue;
        }
        checked += 1;
        let r = unit.lint();
        total_errors += r.errors;
        total_warnings += r.warnings;
        if include_clean || !r.diagnostics.is_empty() {
            let mut report = json!({
                "container": unit.container,
                "kind": unit.kind,
                "result": r
            });
            if unit.kind == "section" {
                report["task"] = json!(unit.task);
            }
            reports.push(report);
        }
    }

    let total = reports.len();
    let page_reports: Vec<_> = reports.into_iter().skip(offset).take(limit).collect();
    let page = PageMeta::new(total, offset, limit, page_reports.len());
    let mut out = serde_json::Map::new();
    out.insert("sections_checked".into(), json!(checked));
    out.insert("errors".into(), json!(total_errors));
    out.insert("warnings".into(), json!(total_warnings));
    page.insert_into(&mut out);
    out.insert("reports".into(), json!(page_reports));
    Ok(Value::Object(out))
}

pub fn query_cross_references(doc: &ProjectDoc, p: &XefCrossRefParams, limit: usize) -> Value {
    let report = doc.cross_references();

    if p.only_unused {
        let total = report.unused.len();
        let slice: Vec<_> = report
            .unused
            .iter()
            .skip(p.offset)
            .take(limit)
            .cloned()
            .collect();
        let page = PageMeta::new(total, p.offset, limit, slice.len());
        let mut out = serde_json::Map::new();
        out.insert("total_variables".into(), json!(report.total_variables));
        out.insert("unused_count".into(), json!(total));
        page.insert_into(&mut out);
        out.insert("unused".into(), json!(slice));
        return Value::Object(out);
    }
    if p.only_broken {
        let total = report.broken.len();
        let slice: Vec<_> = report
            .broken
            .iter()
            .skip(p.offset)
            .take(limit)
            .cloned()
            .collect();
        let page = PageMeta::new(total, p.offset, limit, slice.len());
        let mut out = serde_json::Map::new();
        out.insert("broken_count".into(), json!(total));
        page.insert_into(&mut out);
        out.insert("broken".into(), json!(slice));
        return Value::Object(out);
    }

    let var_q = p.variable.as_deref().map(str::to_lowercase);
    let filtered: Vec<_> = report
        .references
        .iter()
        .filter(|r| {
            var_q
                .as_ref()
                .is_none_or(|q| r.variable.to_lowercase().contains(q))
        })
        .collect();
    let total = filtered.len();
    let items: Vec<_> = filtered.into_iter().skip(p.offset).take(limit).collect();
    let page = PageMeta::new(total, p.offset, limit, items.len());
    let mut out = serde_json::Map::new();
    out.insert("total_variables".into(), json!(report.total_variables));
    out.insert(
        "referenced_variables".into(),
        json!(report.referenced_variables),
    );
    out.insert("unused_count".into(), json!(report.unused_count));
    out.insert("broken_count".into(), json!(report.broken_count));
    page.insert_into(&mut out);
    out.insert("references".into(), json!(items));
    if p.offset == 0 {
        let broken_slice: Vec<_> = report.broken.iter().take(limit).collect();
        out.insert("broken".into(), json!(broken_slice));
        if report.broken.len() > limit {
            out.insert("broken_truncated".into(), json!(true));
        }
    }
    Value::Object(out)
}

pub fn inspect_screens(
    doc: &ProjectDoc,
    path: &Path,
    screen_filter: Option<&str>,
    include_objects: bool,
    offset: usize,
    limit: usize,
) -> Value {
    let filter = screen_filter.map(str::to_lowercase);
    let filtered: Vec<_> = doc
        .screens
        .iter()
        .filter(|s| {
            filter
                .as_ref()
                .is_none_or(|q| s.name.to_lowercase().contains(q))
        })
        .collect();
    let total = filtered.len();
    let screens: Vec<Value> = filtered
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|s| {
            let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
            let mut vars: BTreeMap<(&str, &str), usize> = BTreeMap::new();
            for o in &s.objects {
                *by_kind.entry(o.kind.as_str()).or_default() += 1;
                for l in &o.links {
                    *vars.entry((l.name.as_str(), l.role.as_str())).or_default() += 1;
                }
            }
            let mut v = json!({
                "name": s.name,
                "family": s.family,
                "fm_id": s.fm_id,
                "width": s.width,
                "height": s.height,
                "val_screen": s.val_screen,
                "comment": s.comment,
                "object_count": s.objects.len(),
                "objects_by_kind": by_kind,
                "variables": vars.iter().map(|((n, r), c)| json!({"name": n, "role": r, "uses": c})).collect::<Vec<_>>()
            });
            if include_objects {
                v["objects"] = json!(s.objects);
            }
            v
        })
        .collect();
    let page = PageMeta::new(total, offset, limit, screens.len());
    let mut out = serde_json::Map::new();
    out.insert("path".into(), json!(path.to_string_lossy()));
    out.insert("count".into(), json!(total));
    page.insert_into(&mut out);
    out.insert("screens".into(), json!(screens));
    Value::Object(out)
}
