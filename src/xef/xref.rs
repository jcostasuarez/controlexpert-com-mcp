//! Project-wide cross-reference engine, unused audit, and rename impact preview for Control Expert exchange files.

use super::model::{ProjectDoc, SectionBody};
use super::st_lint::{IEC_BUILTIN_FUNCS, extract_st_uses, is_valid_iec_identifier};
use crate::suggest::suggest_similar;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReferenceSite {
    /// `section`, `dfb`, `anim_table`, `screen`
    pub container_kind: String,
    pub container: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// `read`, `write`, `call`, `anim_table`, `screen_anim`, `screen_pilot`
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VarCrossRef {
    pub variable: String,
    pub type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub reads: usize,
    pub writes: usize,
    pub total_uses: usize,
    pub sites: Vec<ReferenceSite>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BrokenRef {
    pub name: String,
    pub site: ReferenceSite,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CrossRefReport {
    pub total_variables: usize,
    pub referenced_variables: usize,
    pub unused_count: usize,
    pub broken_count: usize,
    pub references: Vec<VarCrossRef>,
    pub unused: Vec<String>,
    pub broken: Vec<BrokenRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct UnusedAuditReport {
    pub unused_variables: Vec<String>,
    pub unused_ddts: Vec<String>,
    pub unused_dfbs: Vec<String>,
    pub empty_sections: Vec<String>,
    pub total_unused_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenamePreview {
    pub old_name: String,
    pub new_name: String,
    pub valid_identifier: bool,
    pub exists: bool,
    pub collision: bool,
    pub affected_sites: usize,
    pub affected_containers: Vec<String>,
    pub sites: Vec<ReferenceSite>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Computes full cross-references across all sections, DFB bodies, animation tables, and screens.
pub fn build_cross_references(doc: &ProjectDoc) -> CrossRefReport {
    let mut var_lookup: HashMap<String, usize> = HashMap::new();
    let mut var_names: Vec<String> = Vec::with_capacity(doc.variables.len());
    for (idx, v) in doc.variables.iter().enumerate() {
        var_lookup.insert(v.name.to_ascii_uppercase(), idx);
        var_names.push(v.name.clone());
    }
    let dfb_names: HashSet<String> = doc
        .dfbs
        .iter()
        .map(|d| d.name.to_ascii_uppercase())
        .collect();
    let section_names: HashSet<String> = doc
        .sections
        .iter()
        .map(|s| s.name.to_ascii_uppercase())
        .collect();

    let mut sites_by_var: BTreeMap<usize, Vec<ReferenceSite>> = BTreeMap::new();
    let mut broken: Vec<BrokenRef> = Vec::new();

    let mut record = |raw_name: &str,
                      site: ReferenceSite,
                      is_call: bool,
                      local_scope: Option<&HashSet<String>>| {
        let root = extract_root_ident(raw_name);
        if root.is_empty() || root.starts_with('%') || is_literal_token(root) {
            return;
        }
        let up = root.to_ascii_uppercase();
        if local_scope.is_some_and(|s| s.contains(&up)) {
            return;
        }
        if let Some(&idx) = var_lookup.get(&up) {
            sites_by_var.entry(idx).or_default().push(site);
            return;
        }
        if dfb_names.contains(&up) || section_names.contains(&up) {
            return;
        }
        if is_call || IEC_BUILTIN_FUNCS.contains(&up.as_str()) {
            return;
        }
        broken.push(BrokenRef {
            name: root.to_owned(),
            site,
            suggestions: suggest_similar(root, &var_names, 3),
        });
    };

    // 1. Program sections
    for sec in &doc.sections {
        scan_section_body(
            &sec.body,
            "section",
            &sec.name,
            sec.task.as_deref(),
            &sec.language,
            None,
            &mut record,
        );
    }

    // 2. DFB internal bodies (excluding the DFB's own pins/locals from global broken check)
    for dfb in &doc.dfbs {
        let mut locals: HashSet<String> = HashSet::new();
        locals.insert(dfb.name.to_ascii_uppercase());
        for v in dfb
            .inputs
            .iter()
            .chain(&dfb.inouts)
            .chain(&dfb.outputs)
            .chain(&dfb.public_vars)
            .chain(&dfb.private_vars)
            .chain(&dfb.external_vars)
        {
            locals.insert(v.name.to_ascii_uppercase());
        }
        for sub in &dfb.sections {
            let label = format!("{}.{}", dfb.name, sub.name);
            scan_section_body(
                &sub.body,
                "dfb",
                &label,
                None,
                &sub.language,
                Some(&locals),
                &mut record,
            );
        }
    }

    // 3. Animation tables
    for tbl in &doc.animation_tables {
        for elem in &tbl.elements {
            record(
                &elem.name,
                ReferenceSite {
                    container_kind: "anim_table".into(),
                    container: tbl.name.clone(),
                    task: None,
                    language: None,
                    role: "anim_table".into(),
                    line: None,
                    detail: elem.display_base.clone(),
                },
                false,
                None,
            );
        }
    }

    // 4. Operator screens
    for scr in &doc.screens {
        for obj in &scr.objects {
            for link in &obj.links {
                let role = if link.role == "varPilot" {
                    "screen_pilot"
                } else {
                    "screen_anim"
                };
                record(
                    &link.name,
                    ReferenceSite {
                        container_kind: "screen".into(),
                        container: scr.name.clone(),
                        task: None,
                        language: None,
                        role: role.into(),
                        line: None,
                        detail: Some(format!("object#{} ({})", obj.index, obj.kind)),
                    },
                    false,
                    None,
                );
            }
        }
    }

    let mut references = Vec::new();
    let mut unused = Vec::new();
    for (idx, v) in doc.variables.iter().enumerate() {
        if let Some(sites) = sites_by_var.remove(&idx) {
            let writes = sites
                .iter()
                .filter(|s| s.role == "write" || s.role == "screen_pilot")
                .count();
            let reads = sites.len().saturating_sub(writes);
            references.push(VarCrossRef {
                variable: v.name.clone(),
                type_name: v.type_name.clone(),
                address: v.topological_address.clone(),
                reads,
                writes,
                total_uses: sites.len(),
                sites,
            });
        } else {
            unused.push(v.name.clone());
        }
    }

    CrossRefReport {
        total_variables: doc.variables.len(),
        referenced_variables: references.len(),
        unused_count: unused.len(),
        broken_count: broken.len(),
        references,
        unused,
        broken,
    }
}

fn scan_section_body<F>(
    body: &SectionBody,
    container_kind: &str,
    container: &str,
    task: Option<&str>,
    language: &str,
    locals: Option<&HashSet<String>>,
    record: &mut F,
) where
    F: FnMut(&str, ReferenceSite, bool, Option<&HashSet<String>>),
{
    if let Some(text) = &body.text {
        for u in extract_st_uses(text) {
            let role = if u.is_call {
                "call"
            } else if u.is_write {
                "write"
            } else {
                "read"
            };
            record(
                &u.root,
                ReferenceSite {
                    container_kind: container_kind.into(),
                    container: container.into(),
                    task: task.map(str::to_owned),
                    language: Some(language.into()),
                    role: role.into(),
                    line: Some(u.line),
                    detail: (u.full != u.root).then_some(u.full),
                },
                u.is_call,
                locals,
            );
        }
    }

    for blk in &body.fbd_blocks {
        if let Some(inst) = &blk.instance_name {
            record(
                inst,
                ReferenceSite {
                    container_kind: container_kind.into(),
                    container: container.into(),
                    task: task.map(str::to_owned),
                    language: Some(language.into()),
                    role: "call".into(),
                    line: None,
                    detail: Some(format!("FFB {}", blk.type_name)),
                },
                true,
                locals,
            );
        }
        for pin in &blk.inputs {
            if let Some(eff) = &pin.effective {
                record(
                    eff,
                    ReferenceSite {
                        container_kind: container_kind.into(),
                        container: container.into(),
                        task: task.map(str::to_owned),
                        language: Some(language.into()),
                        role: "read".into(),
                        line: None,
                        detail: Some(format!("{}.{}", blk.type_name, pin.formal)),
                    },
                    false,
                    locals,
                );
            }
        }
        for pin in &blk.outputs {
            if let Some(eff) = &pin.effective {
                record(
                    eff,
                    ReferenceSite {
                        container_kind: container_kind.into(),
                        container: container.into(),
                        task: task.map(str::to_owned),
                        language: Some(language.into()),
                        role: "write".into(),
                        line: None,
                        detail: Some(format!("{}.{}", blk.type_name, pin.formal)),
                    },
                    false,
                    locals,
                );
            }
        }
    }

    for ld in &body.ld_elements {
        if let Some(var) = &ld.variable {
            let role = if ld.kind == "coil" { "write" } else { "read" };
            record(
                var,
                ReferenceSite {
                    container_kind: container_kind.into(),
                    container: container.into(),
                    task: task.map(str::to_owned),
                    language: Some(language.into()),
                    role: role.into(),
                    line: None,
                    detail: Some(ld.subkind.clone()),
                },
                false,
                locals,
            );
        }
        if let Some(expr) = &ld.expression {
            for u in extract_st_uses(expr) {
                record(
                    &u.root,
                    ReferenceSite {
                        container_kind: container_kind.into(),
                        container: container.into(),
                        task: task.map(str::to_owned),
                        language: Some(language.into()),
                        role: if u.is_write { "write" } else { "read" }.into(),
                        line: Some(u.line),
                        detail: Some(ld.kind.clone()),
                    },
                    u.is_call,
                    locals,
                );
            }
        }
    }

    for part in &body.sfc_parts {
        let sub_container = format!("{container}/{}[{}]", part.kind, part.name);
        scan_section_body(
            &part.body,
            container_kind,
            &sub_container,
            task,
            &part.language,
            locals,
            record,
        );
    }
}

/// Audits unused variables, DDTs, DFBs, and empty sections.
pub fn unused_audit(doc: &ProjectDoc) -> UnusedAuditReport {
    let xref = build_cross_references(doc);

    // Collect all referenced type names across variables, DDT fields, and DFB parameters/locals
    let mut used_types: HashSet<String> = HashSet::new();
    let mut add_type = |t: &str| {
        let up = t.trim().to_ascii_uppercase();
        used_types.insert(up.clone());
        // Extract element type from `ARRAY[0..9] OF MyDDT`
        if let Some(idx) = up.find(" OF ") {
            used_types.insert(up[idx + 4..].trim().to_owned());
        }
    };
    for v in &doc.variables {
        add_type(&v.type_name);
    }
    for ddt in &doc.ddts {
        if let Some(arr) = &ddt.array_def {
            add_type(arr);
        }
        for f in &ddt.fields {
            add_type(&f.type_name);
        }
    }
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
            add_type(&v.type_name);
        }
    }
    // Also count FBD blocks calling DFB types
    for sec in &doc.sections {
        for blk in &sec.body.fbd_blocks {
            used_types.insert(blk.type_name.to_ascii_uppercase());
        }
    }

    let unused_ddts: Vec<String> = doc
        .ddts
        .iter()
        .filter(|d| !used_types.contains(&d.name.to_ascii_uppercase()))
        .map(|d| d.name.clone())
        .collect();

    let unused_dfbs: Vec<String> = doc
        .dfbs
        .iter()
        .filter(|d| !used_types.contains(&d.name.to_ascii_uppercase()))
        .map(|d| d.name.clone())
        .collect();

    let empty_sections: Vec<String> = doc
        .sections
        .iter()
        .filter(|s| {
            !s.body.encrypted
                && s.body.text.as_deref().is_none_or(|t| t.trim().is_empty())
                && s.body.fbd_blocks.is_empty()
                && s.body.ld_elements.is_empty()
                && s.body.sfc_steps.is_empty()
                && s.body.sfc_parts.is_empty()
                && s.body.rung_count == 0
        })
        .map(|s| s.name.clone())
        .collect();

    let total_unused_items =
        xref.unused.len() + unused_ddts.len() + unused_dfbs.len() + empty_sections.len();

    UnusedAuditReport {
        unused_variables: xref.unused,
        unused_ddts,
        unused_dfbs,
        empty_sections,
        total_unused_items,
    }
}

/// Previews the impact of renaming a variable across the entire project.
pub fn rename_preview(doc: &ProjectDoc, old_name: &str, new_name: &str) -> RenamePreview {
    let valid_identifier = is_valid_iec_identifier(new_name);
    let exists = doc
        .variables
        .iter()
        .any(|v| v.name.eq_ignore_ascii_case(old_name));
    let collision = !old_name.eq_ignore_ascii_case(new_name)
        && doc
            .variables
            .iter()
            .any(|v| v.name.eq_ignore_ascii_case(new_name));

    let xref = build_cross_references(doc);
    let sites = xref
        .references
        .into_iter()
        .find(|r| r.variable.eq_ignore_ascii_case(old_name))
        .map(|r| r.sites)
        .unwrap_or_default();

    let mut containers: Vec<String> = sites
        .iter()
        .map(|s| format!("{}:{}", s.container_kind, s.container))
        .collect();
    containers.sort();
    containers.dedup();

    let mut warnings = Vec::new();
    if !exists {
        let names: Vec<&str> = doc.variables.iter().map(|v| v.name.as_str()).collect();
        let sug = crate::suggest::format_suggestions(old_name, names);
        warnings.push(format!("Variable `{old_name}` does not exist{sug}"));
    }
    if !valid_identifier {
        warnings.push(format!(
            "`{new_name}` is not a valid IEC 61131-3 identifier (or is a reserved keyword)"
        ));
    }
    if collision {
        warnings.push(format!(
            "A variable named `{new_name}` already exists (case-insensitive collision)"
        ));
    }
    if sites.iter().any(|s| s.container_kind == "screen") {
        warnings.push(
            "Referenced in operator screens (<IOScreen>): review screen bindings after rename."
                .into(),
        );
    }

    RenamePreview {
        old_name: old_name.to_owned(),
        new_name: new_name.to_owned(),
        valid_identifier,
        exists,
        collision,
        affected_sites: sites.len(),
        affected_containers: containers,
        sites,
        warnings,
    }
}

pub(crate) fn extract_root_ident(expr: &str) -> &str {
    let trimmed = expr.trim();
    if trimmed.starts_with('%') {
        return trimmed;
    }
    let end = trimmed
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(trimmed.len());
    &trimmed[..end]
}

fn is_literal_token(tok: &str) -> bool {
    let up = tok.to_ascii_uppercase();
    if matches!(
        up.as_str(),
        "TRUE" | "FALSE" | "T" | "TIME" | "D" | "DATE" | "DT" | "TOD"
    ) {
        return true;
    }
    tok.bytes().next().is_some_and(|b| b.is_ascii_digit())
}
