//! Comparison of two Control Expert exchange files (`.XEF`/`.ZEF`/`.XSY`/`.XFM`): what changes
//! the logic, what may change the execution order and what is only comments or drawing. The
//! contents of each part come from [`super::parts`].

use super::model::{ProjectDoc, SectionDef, Variable};
use super::parts::{Part, PartKind};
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

/// One part of the project that is not the same in both files.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PartChange {
    /// `section`, `dfb`, `ddt`, `variable`, `task`, `configuration`, `settings`, `screen`,
    /// `animation_table`, `functional_module` or `library_block`.
    pub kind: String,
    pub name: String,
    /// `added`, `removed` or `modified`.
    pub change: String,
    /// What was there (`- `) and what is there now (`+ `).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DiffSummary {
    /// Nothing differs, not even a comment or the drawing. Dates are not compared.
    pub identical: bool,
    /// `identical`, `same_logic`, `order_may_change` or `different_logic`.
    pub verdict: String,
    /// The verdict in words, with what else changed.
    pub explanation: String,
    pub logic_changed: usize,
    pub order_changed: usize,
    pub comments_changed: usize,
    pub drawing_changed: usize,
    pub configuration_changed: usize,
    pub operator_changed: usize,
    pub organization_changed: usize,
    pub library_changed: usize,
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
    /// Sections, DFBs, DDTs, variables and tasks that do something different.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logic_changes: Vec<PartChange>,
    /// FBD sections with the same blocks and wires where a network that writes a variable moved
    /// past another that uses it. Unconnected networks run from top to bottom.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order_changes: Vec<PartChange>,
    /// Hardware, network and project settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configuration_changes: Vec<PartChange>,
    /// Operator screens and animation tables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operator_changes: Vec<PartChange>,
    /// Functional modules and the sections in each one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organization_changes: Vec<PartChange>,
    /// Same logic, different comments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comment_changes: Vec<String>,
    /// Same logic, blocks or texts in another place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_changes: Vec<String>,
    /// Definitions of library blocks, which Control Expert adds, removes and updates by itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_changes: Vec<String>,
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

    let parts = compare_parts(a, b);
    let names = |group: &[PartChange], kind: PartKind, change: &str| -> Vec<String> {
        group
            .iter()
            .filter(|c| c.kind == kind.as_str() && c.change == change)
            .map(|c| c.name.clone())
            .collect()
    };
    let logic = |kind, change| names(&parts.logic, kind, change);

    let variables_modified: Vec<VarChange> = parts
        .logic
        .iter()
        .filter(|c| c.kind == PartKind::Variable.as_str() && c.change == "modified")
        .map(|c| describe_variable(a, b, c))
        .collect();
    let mut changed_sections: Vec<&PartChange> = parts
        .logic
        .iter()
        .chain(&parts.order)
        .filter(|c| c.kind == PartKind::Section.as_str() && c.change == "modified")
        .collect();
    changed_sections.sort_by(|x, y| x.name.cmp(&y.name));
    let sections_modified: Vec<SectionChange> = changed_sections
        .into_iter()
        .filter_map(|c| describe_section(a, b, &c.name))
        .collect();
    let screens = |change| names(&parts.operator, PartKind::Screen, change);

    let order_only = parts.logic.is_empty() && !parts.order.is_empty();
    let identical = metadata_changes.is_empty() && parts.is_empty();
    let verdict = if identical {
        "identical"
    } else if !parts.logic.is_empty() {
        "different_logic"
    } else if order_only {
        "order_may_change"
    } else {
        "same_logic"
    };
    let summary = DiffSummary {
        identical,
        verdict: verdict.to_owned(),
        explanation: explain(verdict, &parts, metadata_changes.len()),
        logic_changed: parts.logic.len(),
        order_changed: parts.order.len(),
        comments_changed: parts.comments.len(),
        drawing_changed: parts.drawing.len(),
        configuration_changed: parts.configuration.len(),
        operator_changed: parts.operator.len(),
        organization_changed: parts.organization.len(),
        library_changed: parts.library.len(),
        variables_added: logic(PartKind::Variable, "added").len(),
        variables_removed: logic(PartKind::Variable, "removed").len(),
        variables_modified: variables_modified.len(),
        ddts_added: logic(PartKind::Ddt, "added").len(),
        ddts_removed: logic(PartKind::Ddt, "removed").len(),
        ddts_modified: logic(PartKind::Ddt, "modified").len(),
        dfbs_added: logic(PartKind::Dfb, "added").len(),
        dfbs_removed: logic(PartKind::Dfb, "removed").len(),
        dfbs_modified: logic(PartKind::Dfb, "modified").len(),
        sections_added: logic(PartKind::Section, "added").len(),
        sections_removed: logic(PartKind::Section, "removed").len(),
        sections_modified: sections_modified.len(),
        screens_added: screens("added").len(),
        screens_removed: screens("removed").len(),
        screens_modified: screens("modified").len(),
        hardware_changed: !hardware_changes.is_empty()
            || parts
                .configuration
                .iter()
                .any(|c| c.kind == PartKind::Configuration.as_str()),
    };
    let mut diff = ProjectDiff {
        summary,
        metadata_changes,
        hardware_changes,
        logic_changes: Vec::new(),
        order_changes: Vec::new(),
        configuration_changes: Vec::new(),
        operator_changes: Vec::new(),
        organization_changes: Vec::new(),
        comment_changes: Vec::new(),
        drawing_changes: Vec::new(),
        library_changes: Vec::new(),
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
    if summary_only {
        return diff;
    }
    diff.variables_added = logic(PartKind::Variable, "added");
    diff.variables_removed = logic(PartKind::Variable, "removed");
    diff.variables_modified = variables_modified;
    diff.ddts_added = logic(PartKind::Ddt, "added");
    diff.ddts_removed = logic(PartKind::Ddt, "removed");
    diff.ddts_modified = logic(PartKind::Ddt, "modified");
    diff.dfbs_added = logic(PartKind::Dfb, "added");
    diff.dfbs_removed = logic(PartKind::Dfb, "removed");
    diff.dfbs_modified = logic(PartKind::Dfb, "modified");
    diff.sections_added = logic(PartKind::Section, "added");
    diff.sections_removed = logic(PartKind::Section, "removed");
    diff.sections_modified = sections_modified;
    diff.screens_added = screens("added");
    diff.screens_removed = screens("removed");
    diff.screens_modified = screens("modified");
    // Variables have their own lists above.
    diff.logic_changes = parts.logic;
    diff.logic_changes
        .retain(|c| c.kind != PartKind::Variable.as_str());
    diff.order_changes = parts.order;
    diff.configuration_changes = parts.configuration;
    diff.operator_changes = parts.operator;
    diff.organization_changes = parts.organization;
    diff.comment_changes = parts.comments;
    diff.drawing_changes = parts.drawing;
    diff.library_changes = parts.library;
    diff
}

#[derive(Default)]
struct PartChanges {
    logic: Vec<PartChange>,
    order: Vec<PartChange>,
    configuration: Vec<PartChange>,
    operator: Vec<PartChange>,
    organization: Vec<PartChange>,
    comments: Vec<String>,
    drawing: Vec<String>,
    library: Vec<String>,
}

impl PartChanges {
    fn is_empty(&self) -> bool {
        self.logic.is_empty()
            && self.order.is_empty()
            && self.configuration.is_empty()
            && self.operator.is_empty()
            && self.organization.is_empty()
            && self.comments.is_empty()
            && self.drawing.is_empty()
            && self.library.is_empty()
    }

    fn push(&mut self, part: &Part, change: &str, details: Vec<String>) {
        let group = match part.kind {
            k if k.is_program() => &mut self.logic,
            PartKind::Screen | PartKind::AnimationTable => &mut self.operator,
            PartKind::Module => &mut self.organization,
            PartKind::Library => {
                self.library.push(format!("{} {change}", part.name));
                return;
            }
            _ => &mut self.configuration,
        };
        group.push(PartChange {
            kind: part.kind.as_str().to_owned(),
            name: part.name.clone(),
            change: change.to_owned(),
            details,
        });
    }
}

/// Parts by kind and name; a repeated name keeps its number.
fn by_key(doc: &ProjectDoc) -> BTreeMap<(PartKind, String, usize), &Part> {
    let mut map = BTreeMap::new();
    for p in &doc.parts {
        let name = p.name.to_ascii_uppercase();
        let mut n = 0;
        while map.contains_key(&(p.kind, name.clone(), n)) {
            n += 1;
        }
        map.insert((p.kind, name, n), p);
    }
    map
}

fn compare_parts(a: &ProjectDoc, b: &ProjectDoc) -> PartChanges {
    let (old, new) = (by_key(a), by_key(b));
    let mut out = PartChanges::default();
    for (key, pa) in &old {
        let Some(pb) = new.get(key) else {
            out.push(pa, "removed", Vec::new());
            continue;
        };
        let label = format!("{} {}", pb.kind.as_str(), pb.name);
        if pa.logic != pb.logic {
            out.push(pb, "modified", line_changes(&pa.lines, &pb.lines));
        } else if pa.order != pb.order {
            out.order.push(PartChange {
                kind: pb.kind.as_str().to_owned(),
                name: pb.name.clone(),
                change: "modified".into(),
                details: line_changes(&pa.order_lines, &pb.order_lines),
            });
        }
        if pa.comments != pb.comments {
            out.comments.push(label.clone());
        }
        if pa.drawing != pb.drawing {
            out.drawing.push(label);
        }
    }
    for (key, pb) in &new {
        if !old.contains_key(key) {
            out.push(pb, "added", Vec::new());
        }
    }
    out
}

/// Lines only in `old` (`- `) and only in `new` (`+ `).
fn line_changes(old: &[String], new: &[String]) -> Vec<String> {
    const MAX_LINES: usize = 20;
    const MAX_CHARS: usize = 240;
    let count = |lines: &[String]| {
        let mut n: BTreeMap<String, usize> = BTreeMap::new();
        for l in lines {
            *n.entry(l.clone()).or_default() += 1;
        }
        n
    };
    let only = |lines: &[String], other: &[String], sign: char| -> Vec<String> {
        let mut other = count(other);
        lines
            .iter()
            .filter(|l| match other.get_mut(*l) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    false
                }
                _ => true,
            })
            .map(|l| {
                let short: String = l.chars().take(MAX_CHARS).collect();
                let more = if short.len() < l.len() { "..." } else { "" };
                format!("{sign} {short}{more}")
            })
            .collect()
    };
    let removed = only(old, new, '-');
    let added = only(new, old, '+');
    if removed.is_empty() && added.is_empty() {
        return vec!["The same elements are there, in another order or wired differently.".into()];
    }
    let total = removed.len() + added.len();
    let half = MAX_LINES / 2;
    let keep_removed = removed
        .len()
        .min(half.max(MAX_LINES.saturating_sub(added.len())));
    let mut out: Vec<String> = removed.into_iter().take(keep_removed).collect();
    let room = MAX_LINES - out.len();
    out.extend(added.into_iter().take(room));
    if out.len() < total {
        out.push(format!("... and {} more lines", total - out.len()));
    }
    out
}

fn explain(verdict: &str, parts: &PartChanges, metadata: usize) -> String {
    let main = match verdict {
        "identical" => return "Both files are the same. Dates are not compared.".into(),
        "different_logic" => "The program does something different",
        "order_may_change" => {
            "Same blocks and wires, but a network that writes a variable moved past another that uses it: they may run in another order"
        }
        _ => "Same logic",
    };
    let mut also = Vec::new();
    for (n, what) in [
        (parts.comments.len(), "comments"),
        (parts.drawing.len(), "drawing"),
        (parts.configuration.len(), "configuration"),
        (parts.operator.len(), "screens or animation tables"),
        (parts.organization.len(), "functional modules"),
        (parts.library.len(), "library block definitions"),
        (metadata, "project name or version"),
    ] {
        if n > 0 {
            also.push(what);
        }
    }
    if also.is_empty() {
        format!("{main}.")
    } else {
        format!("{main}. Also changed: {}.", also.join(", "))
    }
}

fn describe_variable(a: &ProjectDoc, b: &ProjectDoc, change: &PartChange) -> VarChange {
    let find = |doc: &ProjectDoc| -> Option<Variable> {
        doc.variables
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case(&change.name))
            .cloned()
    };
    let mut changes = Vec::new();
    if let (Some(va), Some(vb)) = (find(a), find(b)) {
        if va.type_name != vb.type_name {
            changes.push(format!("type: {} -> {}", va.type_name, vb.type_name));
        }
        if va.topological_address != vb.topological_address {
            changes.push(format!(
                "address: {:?} -> {:?}",
                va.topological_address, vb.topological_address
            ));
        }
        if va.initial_value != vb.initial_value {
            changes.push(format!(
                "init: {:?} -> {:?}",
                va.initial_value, vb.initial_value
            ));
        }
    }
    changes.extend(
        change
            .details
            .iter()
            .filter(|d| {
                !["type: ", "address: ", "value: "]
                    .iter()
                    .any(|p| d[1..].trim_start().starts_with(p))
            })
            .cloned(),
    );
    VarChange {
        name: change.name.clone(),
        changes,
    }
}

fn describe_section(a: &ProjectDoc, b: &ProjectDoc, name: &str) -> Option<SectionChange> {
    let find = |doc: &'_ ProjectDoc| -> Option<SectionDef> {
        doc.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .cloned()
    };
    let (sa, sb) = (find(a)?, find(b)?);
    let text = |s: &SectionDef| s.body.text.clone().unwrap_or_default();
    let (ta, tb) = (text(&sa), text(&sb));
    Some(SectionChange {
        name: sb.name,
        language_a: sa.language,
        language_b: sb.language,
        lines_a: ta.lines().count(),
        lines_b: tb.lines().count(),
        diff_preview: line_diff_preview(&ta, &tb, 20),
    })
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
