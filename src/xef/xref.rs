//! Project-wide cross-reference engine, unused audit, and rename impact preview for Control Expert exchange files.

use super::model::{ProjectDoc, SectionBody};
use super::st_lint::{
    extract_il_uses, extract_st_uses, is_builtin_func, is_valid_iec_identifier, length_note,
};
use crate::suggest::suggest_similar;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReferenceSite {
    /// `section`, `dfb`, `anim_table`, `screen`, `task`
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

/// Computes full cross-references across all sections, DFB bodies, animation tables, screens, and task activation conditions.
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
    let mut sfc_step_names: HashSet<String> = HashSet::new();
    for sec in &doc.sections {
        collect_sfc_steps(&sec.body, &mut sfc_step_names);
    }

    let mut sites_by_var: BTreeMap<usize, Vec<ReferenceSite>> = BTreeMap::new();
    let mut broken: Vec<BrokenRef> = Vec::new();

    let mut record = |root: &str,
                      site: ReferenceSite,
                      is_call: bool,
                      local_scope: Option<&HashSet<String>>| {
        if root.is_empty() || root.starts_with('%') {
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
        if dfb_names.contains(&up) || section_names.contains(&up) || sfc_step_names.contains(&up) {
            return;
        }
        if is_call || is_builtin_func(&up) {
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
            None,
            "section",
            &sec.name,
            sec.task.as_deref(),
            &sec.language,
            None,
            &mut record,
        );
    }

    // 2. DFB internal bodies (excluding the DFB's own pins/locals from global lookup,
    //    while allowing VAR_EXTERNAL variables to resolve against global variables).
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
        {
            locals.insert(v.name.to_ascii_uppercase());
        }
        for sub in &dfb.sections {
            collect_sfc_steps(&sub.body, &mut locals);
        }

        if dfb.encrypted {
            for ext in &dfb.external_vars {
                record(
                    &ext.name,
                    ReferenceSite {
                        container_kind: "dfb".into(),
                        container: dfb.name.clone(),
                        task: None,
                        language: None,
                        role: "read".into(),
                        line: None,
                        detail: Some("VAR_EXTERNAL (encrypted DFB)".into()),
                    },
                    false,
                    Some(&locals),
                );
            }
        }

        for sub in &dfb.sections {
            let label = format!("{}.{}", dfb.name, sub.name);
            scan_section_body(
                &sub.body,
                sub.source.as_deref(),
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
            for u in extract_st_uses(&elem.name) {
                record(
                    &u.root,
                    ReferenceSite {
                        container_kind: "anim_table".into(),
                        container: tbl.name.clone(),
                        task: None,
                        language: None,
                        role: "anim_table".into(),
                        line: None,
                        detail: elem
                            .display_base
                            .clone()
                            .or_else(|| (u.full != u.root).then_some(u.full)),
                    },
                    u.is_call,
                    None,
                );
            }
        }
    }

    // 4. Operator screens
    for scr in &doc.screens {
        for obj in &scr.objects {
            for link in &obj.links {
                let is_pilot = link.role == "varPilot";
                for (use_idx, u) in extract_st_uses(&link.name).into_iter().enumerate() {
                    let role = if is_pilot && use_idx == 0 {
                        "screen_pilot"
                    } else {
                        "screen_anim"
                    };
                    record(
                        &u.root,
                        ReferenceSite {
                            container_kind: "screen".into(),
                            container: scr.name.clone(),
                            task: None,
                            language: None,
                            role: role.into(),
                            line: None,
                            detail: Some(format!("object#{} ({})", obj.index, obj.kind)),
                        },
                        u.is_call,
                        None,
                    );
                }
            }
        }
    }

    // 5. Task section activation conditions
    for task in &doc.tasks {
        for sref in &task.sections {
            if let Some(cond) = &sref.activation_condition
                && !cond.trim().is_empty()
            {
                for u in extract_st_uses(cond) {
                    record(
                        &u.root,
                        ReferenceSite {
                            container_kind: "task".into(),
                            container: format!("{}/{}", task.name, sref.name),
                            task: Some(task.name.clone()),
                            language: None,
                            role: if u.is_call { "call" } else { "read" }.into(),
                            line: None,
                            detail: Some(format!("activationCondition: {cond}")),
                        },
                        u.is_call,
                        None,
                    );
                }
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

fn collect_sfc_steps(body: &SectionBody, out: &mut HashSet<String>) {
    for step in &body.sfc_steps {
        out.insert(step.to_ascii_uppercase());
    }
    for part in &body.sfc_parts {
        collect_sfc_steps(&part.body, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_section_body<F>(
    body: &SectionBody,
    fallback_text: Option<&str>,
    container_kind: &str,
    container: &str,
    task: Option<&str>,
    language: &str,
    locals: Option<&HashSet<String>>,
    record: &mut F,
) where
    F: FnMut(&str, ReferenceSite, bool, Option<&HashSet<String>>),
{
    if let Some(text) = body.text.as_deref().or(fallback_text) {
        let uses = if language.eq_ignore_ascii_case("IL") {
            extract_il_uses(text)
        } else {
            extract_st_uses(text)
        };
        for u in uses {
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
            for (use_idx, u) in extract_st_uses(inst).into_iter().enumerate() {
                let is_inst = use_idx == 0;
                record(
                    &u.root,
                    ReferenceSite {
                        container_kind: container_kind.into(),
                        container: container.into(),
                        task: task.map(str::to_owned),
                        language: Some(language.into()),
                        role: if is_inst { "call" } else { "read" }.into(),
                        line: None,
                        detail: Some(format!("FFB {}", blk.type_name)),
                    },
                    is_inst || u.is_call,
                    locals,
                );
            }
        }
        for pin in &blk.inputs {
            if let Some(eff) = &pin.effective {
                for u in extract_st_uses(eff) {
                    record(
                        &u.root,
                        ReferenceSite {
                            container_kind: container_kind.into(),
                            container: container.into(),
                            task: task.map(str::to_owned),
                            language: Some(language.into()),
                            role: if u.is_call { "call" } else { "read" }.into(),
                            line: None,
                            detail: Some(format!("{}.{}", blk.type_name, pin.formal)),
                        },
                        u.is_call,
                        locals,
                    );
                }
            }
        }
        for pin in &blk.outputs {
            if let Some(eff) = &pin.effective {
                for (use_idx, u) in extract_st_uses(eff).into_iter().enumerate() {
                    let role = if u.is_call {
                        "call"
                    } else if use_idx == 0 || u.is_write {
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
                            line: None,
                            detail: Some(format!("{}.{}", blk.type_name, pin.formal)),
                        },
                        u.is_call,
                        locals,
                    );
                }
            }
        }
    }

    for ld in &body.ld_elements {
        if let Some(var) = &ld.variable {
            let is_coil = ld.kind == "coil";
            for (use_idx, u) in extract_st_uses(var).into_iter().enumerate() {
                let role = if u.is_call {
                    "call"
                } else if (is_coil && use_idx == 0) || u.is_write {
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
                        line: None,
                        detail: Some(ld.subkind.clone()),
                    },
                    u.is_call,
                    locals,
                );
            }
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
                        role: if u.is_call {
                            "call"
                        } else if u.is_write {
                            "write"
                        } else {
                            "read"
                        }
                        .into(),
                        line: Some(u.line),
                        detail: Some(ld.kind.clone()),
                    },
                    u.is_call,
                    locals,
                );
            }
        }
    }

    let mut chart_use = |text: &str, main_role: &str, detail: String| {
        for (use_idx, u) in extract_st_uses(text).into_iter().enumerate() {
            record(
                &u.root,
                ReferenceSite {
                    container_kind: container_kind.into(),
                    container: container.into(),
                    task: task.map(str::to_owned),
                    language: Some(language.into()),
                    role: if use_idx == 0 { main_role } else { "read" }.into(),
                    line: None,
                    detail: Some(detail.clone()),
                },
                false,
                locals,
            );
        }
    };
    for (idx, t) in body.sfc_transitions.iter().enumerate() {
        if t.kind == "variable"
            && let Some(name) = &t.condition
        {
            let not = if t.inverted { " (inverted)" } else { "" };
            chart_use(name, "read", format!("transition#{idx}{not}"));
        }
    }
    for a in &body.sfc_actions {
        let place = format!("step {} action {}", a.step, a.qualifier);
        if a.kind == "variable" {
            chart_use(&a.name, "write", place.clone());
        }
        if let Some(time) = &a.time {
            chart_use(time, "read", format!("{place} time"));
        }
    }
    for t in &body.sfc_step_times {
        chart_use(&t.variable, "read", format!("step {} times", t.step));
    }

    for part in &body.sfc_parts {
        let sub_container = format!("{container}/{}[{}]", part.kind, part.name);
        let owned_locals;
        let part_locals = if part.kind == "transition" && !part.name.is_empty() {
            let mut extended = locals.cloned().unwrap_or_default();
            extended.insert(part.name.to_ascii_uppercase());
            owned_locals = extended;
            Some(&owned_locals)
        } else {
            locals
        };
        scan_section_body(
            &part.body,
            part.source.as_deref(),
            container_kind,
            &sub_container,
            task,
            &part.language,
            part_locals,
            record,
        );
    }
}

fn collect_used_types_from_body(body: &SectionBody, used_types: &mut HashSet<String>) {
    for blk in &body.fbd_blocks {
        used_types.insert(blk.type_name.to_ascii_uppercase());
    }
    for part in &body.sfc_parts {
        collect_used_types_from_body(&part.body, used_types);
    }
}

/// Audits unused variables, DDTs, DFBs, and empty sections.
pub fn unused_audit(doc: &ProjectDoc) -> UnusedAuditReport {
    let xref = build_cross_references(doc);

    // Collect all referenced type names across variables, DDT fields, and DFB parameters/locals
    let mut used_types: HashSet<String> = HashSet::new();
    let mut add_type = |t: &str| {
        let mut cur = t.trim().to_ascii_uppercase();
        used_types.insert(cur.clone());
        // Recursively extract element types from `ARRAY[0..9] OF ... OF MyDDT`
        while let Some((_, elem)) = cur.split_once(" OF ") {
            cur = elem.trim().to_owned();
            used_types.insert(cur.clone());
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
    // Also count FBD blocks calling DFB types across top-level sections, nested SFC parts, and DFB sections
    for sec in &doc.sections {
        collect_used_types_from_body(&sec.body, &mut used_types);
    }
    for dfb in &doc.dfbs {
        for sub in &dfb.sections {
            collect_used_types_from_body(&sub.body, &mut used_types);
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

/// Elements of other variables that carry `name` as their alias. They are kept
/// apart from the cross-references: an alias alone does not make a variable used.
fn alias_sites(doc: &ProjectDoc, name: &str) -> Vec<ReferenceSite> {
    let mut sites = Vec::new();
    for v in &doc.variables {
        for (path, alias) in &v.element_aliases {
            if alias.eq_ignore_ascii_case(name) {
                sites.push(ReferenceSite {
                    container_kind: "variable".into(),
                    container: if path.starts_with('[') {
                        format!("{}{path}", v.name)
                    } else {
                        format!("{}.{path}", v.name)
                    },
                    task: None,
                    language: None,
                    role: "alias".into(),
                    line: None,
                    detail: None,
                });
            }
        }
    }
    sites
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
    let mut sites = xref
        .references
        .into_iter()
        .find(|r| r.variable.eq_ignore_ascii_case(old_name))
        .map(|r| r.sites)
        .unwrap_or_default();
    sites.extend(alias_sites(doc, old_name));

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
            "`{new_name}` is not a valid IEC 61131-3 identifier (or is a reserved keyword){}",
            length_note(new_name)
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
