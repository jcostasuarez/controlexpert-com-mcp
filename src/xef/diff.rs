//! Semantic comparison between two Control Expert exchange files (`.XEF`/`.ZEF`/`.XSY`/`.XFM`).

use super::model::{ProjectDoc, SectionDef, Variable};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VarChange {
    pub name: String,
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SectionChange {
    pub name: String,
    pub language_a: String,
    pub language_b: String,
    pub lines_a: usize,
    pub lines_b: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diff_preview: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DiffSummary {
    pub identical: bool,
    pub variables_added: usize,
    pub variables_removed: usize,
    pub variables_modified: usize,
    pub ddts_added: usize,
    pub ddts_removed: usize,
    pub ddts_modified: usize,
    pub dfbs_added: usize,
    pub dfbs_removed: usize,
    pub dfbs_modified: usize,
    pub sections_added: usize,
    pub sections_removed: usize,
    pub sections_modified: usize,
    pub screens_added: usize,
    pub screens_removed: usize,
    pub screens_modified: usize,
    pub hardware_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectDiff {
    pub summary: DiffSummary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub metadata_changes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hardware_changes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables_added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables_removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables_modified: Vec<VarChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ddts_added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ddts_removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ddts_modified: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dfbs_added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dfbs_removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dfbs_modified: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections_added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections_removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections_modified: Vec<SectionChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screens_added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screens_removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screens_modified: Vec<String>,
}

pub fn diff_projects(a: &ProjectDoc, b: &ProjectDoc, summary_only: bool) -> ProjectDiff {
    let mut metadata_changes = Vec::new();
    if a.header.project_name != b.header.project_name {
        metadata_changes.push(format!(
            "project_name: {:?} -> {:?}",
            a.header.project_name, b.header.project_name
        ));
    }
    if a.header.project_version != b.header.project_version {
        metadata_changes.push(format!(
            "project_version: {:?} -> {:?}",
            a.header.project_version, b.header.project_version
        ));
    }

    let mut hardware_changes = Vec::new();
    if a.hardware.cpu_part_number != b.hardware.cpu_part_number {
        hardware_changes.push(format!(
            "CPU: {:?} -> {:?}",
            a.hardware.cpu_part_number, b.hardware.cpu_part_number
        ));
    }
    if a.hardware.modules != b.hardware.modules {
        hardware_changes.push(format!(
            "modules: {} -> {}",
            a.hardware.modules.len(),
            b.hardware.modules.len()
        ));
    }
    if a.hardware.networks != b.hardware.networks {
        hardware_changes.push(format!(
            "networks: {} -> {}",
            a.hardware.networks.len(),
            b.hardware.networks.len()
        ));
    }

    // Variables
    let map_a: BTreeMap<String, &Variable> = a
        .variables
        .iter()
        .map(|v| (v.name.to_ascii_uppercase(), v))
        .collect();
    let map_b: BTreeMap<String, &Variable> = b
        .variables
        .iter()
        .map(|v| (v.name.to_ascii_uppercase(), v))
        .collect();
    let mut variables_added = Vec::new();
    let mut variables_removed = Vec::new();
    let mut variables_modified = Vec::new();
    for (k, vb) in &map_b {
        if let Some(va) = map_a.get(k) {
            let mut ch = Vec::new();
            if va.type_name != vb.type_name {
                ch.push(format!("type: {} -> {}", va.type_name, vb.type_name));
            }
            if va.topological_address != vb.topological_address {
                ch.push(format!(
                    "address: {:?} -> {:?}",
                    va.topological_address, vb.topological_address
                ));
            }
            if va.initial_value != vb.initial_value {
                ch.push(format!(
                    "init: {:?} -> {:?}",
                    va.initial_value, vb.initial_value
                ));
            }
            if va.comment != vb.comment {
                ch.push("comment changed".into());
            }
            if va.attributes != vb.attributes {
                ch.push("attributes changed".into());
            }
            if !ch.is_empty() {
                variables_modified.push(VarChange {
                    name: vb.name.clone(),
                    changes: ch,
                });
            }
        } else {
            variables_added.push(vb.name.clone());
        }
    }
    for (k, va) in &map_a {
        if !map_b.contains_key(k) {
            variables_removed.push(va.name.clone());
        }
    }

    // DDTs
    let (ddts_added, ddts_removed, ddts_modified) = diff_named(
        &a.ddts,
        &b.ddts,
        |d| &d.name,
        |x, y| x.fields == y.fields && x.array_def == y.array_def && x.comment == y.comment,
    );

    // DFBs
    let (dfbs_added, dfbs_removed, dfbs_modified) = diff_named(
        &a.dfbs,
        &b.dfbs,
        |d| &d.name,
        |x, y| {
            x.inputs == y.inputs
                && x.inouts == y.inouts
                && x.outputs == y.outputs
                && x.public_vars == y.public_vars
                && x.private_vars == y.private_vars
                && x.sections == y.sections
        },
    );

    // Sections
    let sec_a: BTreeMap<String, &SectionDef> = a
        .sections
        .iter()
        .map(|s| (s.name.to_ascii_uppercase(), s))
        .collect();
    let sec_b: BTreeMap<String, &SectionDef> = b
        .sections
        .iter()
        .map(|s| (s.name.to_ascii_uppercase(), s))
        .collect();
    let mut sections_added = Vec::new();
    let mut sections_removed = Vec::new();
    let mut sections_modified = Vec::new();
    for (k, sb) in &sec_b {
        if let Some(sa) = sec_a.get(k) {
            if sa.language != sb.language || sa.body != sb.body || sa.task != sb.task {
                let la = sa.body.text.as_deref().map_or(0, |t| t.lines().count());
                let lb = sb.body.text.as_deref().map_or(0, |t| t.lines().count());
                let preview = if summary_only {
                    Vec::new()
                } else {
                    line_diff_preview(
                        sa.body.text.as_deref().unwrap_or(""),
                        sb.body.text.as_deref().unwrap_or(""),
                        20,
                    )
                };
                sections_modified.push(SectionChange {
                    name: sb.name.clone(),
                    language_a: sa.language.clone(),
                    language_b: sb.language.clone(),
                    lines_a: la,
                    lines_b: lb,
                    diff_preview: preview,
                });
            }
        } else {
            sections_added.push(sb.name.clone());
        }
    }
    for (k, sa) in &sec_a {
        if !sec_b.contains_key(k) {
            sections_removed.push(sa.name.clone());
        }
    }

    // Operator screens
    let (screens_added, screens_removed, screens_modified) = diff_named(
        &a.screens,
        &b.screens,
        |s| &s.name,
        |x, y| x.objects == y.objects && x.width == y.width && x.height == y.height,
    );

    let summary = DiffSummary {
        identical: metadata_changes.is_empty()
            && hardware_changes.is_empty()
            && variables_added.is_empty()
            && variables_removed.is_empty()
            && variables_modified.is_empty()
            && ddts_added.is_empty()
            && ddts_removed.is_empty()
            && ddts_modified.is_empty()
            && dfbs_added.is_empty()
            && dfbs_removed.is_empty()
            && dfbs_modified.is_empty()
            && sections_added.is_empty()
            && sections_removed.is_empty()
            && sections_modified.is_empty()
            && screens_added.is_empty()
            && screens_removed.is_empty()
            && screens_modified.is_empty(),
        variables_added: variables_added.len(),
        variables_removed: variables_removed.len(),
        variables_modified: variables_modified.len(),
        ddts_added: ddts_added.len(),
        ddts_removed: ddts_removed.len(),
        ddts_modified: ddts_modified.len(),
        dfbs_added: dfbs_added.len(),
        dfbs_removed: dfbs_removed.len(),
        dfbs_modified: dfbs_modified.len(),
        sections_added: sections_added.len(),
        sections_removed: sections_removed.len(),
        sections_modified: sections_modified.len(),
        screens_added: screens_added.len(),
        screens_removed: screens_removed.len(),
        screens_modified: screens_modified.len(),
        hardware_changed: !hardware_changes.is_empty(),
    };

    if summary_only {
        return ProjectDiff {
            summary,
            metadata_changes,
            hardware_changes,
            variables_added: Vec::new(),
            variables_removed: Vec::new(),
            variables_modified: Vec::new(),
            ddts_added: Vec::new(),
            ddts_removed: Vec::new(),
            ddts_modified: Vec::new(),
            dfbs_added: Vec::new(),
            dfbs_removed: Vec::new(),
            dfbs_modified: Vec::new(),
            sections_added: Vec::new(),
            sections_removed: Vec::new(),
            sections_modified: Vec::new(),
            screens_added: Vec::new(),
            screens_removed: Vec::new(),
            screens_modified: Vec::new(),
        };
    }

    ProjectDiff {
        summary,
        metadata_changes,
        hardware_changes,
        variables_added,
        variables_removed,
        variables_modified,
        ddts_added,
        ddts_removed,
        ddts_modified,
        dfbs_added,
        dfbs_removed,
        dfbs_modified,
        sections_added,
        sections_removed,
        sections_modified,
        screens_added,
        screens_removed,
        screens_modified,
    }
}

fn diff_named<T>(
    a: &[T],
    b: &[T],
    name_fn: impl Fn(&T) -> &str,
    eq_fn: impl Fn(&T, &T) -> bool,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let ma: BTreeMap<String, &T> = a
        .iter()
        .map(|x| (name_fn(x).to_ascii_uppercase(), x))
        .collect();
    let mb: BTreeMap<String, &T> = b
        .iter()
        .map(|x| (name_fn(x).to_ascii_uppercase(), x))
        .collect();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    for (k, vb) in &mb {
        if let Some(va) = ma.get(k) {
            if !eq_fn(va, vb) {
                modified.push(name_fn(vb).to_owned());
            }
        } else {
            added.push(name_fn(vb).to_owned());
        }
    }
    for (k, va) in &ma {
        if !mb.contains_key(k) {
            removed.push(name_fn(va).to_owned());
        }
    }
    (added, removed, modified)
}

fn line_diff_preview(a: &str, b: &str, max_lines: usize) -> Vec<String> {
    let la: Vec<&str> = a.lines().collect();
    let lb: Vec<&str> = b.lines().collect();
    let mut out = Vec::new();
    let max_len = la.len().max(lb.len());
    for i in 0..max_len {
        let sa = la.get(i).copied();
        let sb = lb.get(i).copied();
        if sa != sb {
            if let Some(x) = sa {
                out.push(format!("- L{}: {x}", i + 1));
            }
            if let Some(y) = sb {
                out.push(format!("+ L{}: {y}", i + 1));
            }
            if out.len() >= max_lines {
                out.push("... (truncated)".into());
                break;
            }
        }
    }
    out
}
