//! Pure-Rust offline XML/ZEF editor, CSV import/export, and atomic multi-step batch engine.

use super::model::ProjectDoc;
use super::parse::{
    load_xml_from_path, normalize_xml_prolog_to_utf8, parse_file, parse_xml,
    validate_zef_entry_name,
};
use super::st_lint::{is_valid_iec_identifier, length_note};
use super::validate::{ValidateOptions, ValidationDiff, diff_validations, validate_project};
use super::xref::build_cross_references;
use crate::config::check_write_allowed;
use crate::error::{Error, Result};
use crate::suggest::format_suggestions;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum VariableEditOp {
    /// Add a new variable to `<dataBlock>`.
    Add {
        name: String,
        type_name: String,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        initial_value: Option<String>,
        #[serde(default)]
        is_constant: bool,
        #[serde(default)]
        attributes: BTreeMap<String, String>,
    },
    /// Modify an existing variable's type, address, comment, initial value, or attributes.
    Set {
        name: String,
        #[serde(default)]
        type_name: Option<String>,
        #[serde(default)]
        address: Option<Option<String>>,
        #[serde(default)]
        comment: Option<Option<String>>,
        #[serde(default)]
        initial_value: Option<Option<String>>,
        #[serde(default)]
        is_constant: Option<bool>,
    },
    /// Delete a variable (refuses if still referenced unless `force: true`).
    Delete {
        name: String,
        #[serde(default)]
        force: bool,
    },
    /// Rename a variable and optionally update its references across ST code, FBD/LD, animation tables, and screens.
    Rename {
        name: String,
        new_name: String,
        #[serde(default = "default_true")]
        update_references: bool,
    },
    /// Clone an existing variable with optional overrides.
    Clone {
        source: String,
        new_name: String,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        initial_value: Option<String>,
    },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct DdtFieldInput {
    pub name: String,
    pub type_name: String,
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DdtEditOp {
    /// Add a new structured or array DDT (`<DDTSource>`).
    Add {
        name: String,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        array_def: Option<String>,
        #[serde(default)]
        fields: Vec<DdtFieldInput>,
    },
    /// Delete a DDT (refuses if referenced by any variable unless `force: true`).
    Delete {
        name: String,
        #[serde(default)]
        force: bool,
    },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SectionEditOp {
    /// Add a new ST or IL section to a task (default `MAST`).
    Add {
        name: String,
        #[serde(default = "default_mast")]
        task: String,
        #[serde(default = "default_st")]
        language: String,
        #[serde(default)]
        comment: Option<String>,
        source: String,
    },
    /// Replace the ST or IL source code of an existing section.
    Update { name: String, source: String },
    /// Delete a section and its `<sectionDesc>` from `<logicConf>`.
    Delete { name: String },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AnimTableEditOp {
    /// Add a new `<animationTable>` with optional comment and variable element names.
    Add {
        name: String,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        elements: Vec<String>,
    },
    /// Replace the elements of an existing `<animationTable>` (preserving comment and FMId).
    Update { name: String, elements: Vec<String> },
    /// Delete an existing `<animationTable>`.
    Delete { name: String },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DfbSectionEditOp {
    /// Replace the ST or IL source code of an existing `<FBProgram>` inside a `<FBSource>` DFB.
    Update {
        dfb: String,
        section: String,
        source: String,
    },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ScreenEditOp {
    /// Replace text inside `<object description="...">` text segments of `<IOScreen>`.
    ReplaceText {
        #[serde(default)]
        screen: Option<String>,
        from: String,
        to: String,
    },
    /// Rebind variable references in `<varAnim name="...">` and `<varPilot name="...">` inside `<IOScreen>`.
    RebindVariable {
        #[serde(default)]
        screen: Option<String>,
        from: String,
        to: String,
    },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum BatchStep {
    Variables {
        operations: Vec<VariableEditOp>,
    },
    Ddts {
        operations: Vec<DdtEditOp>,
    },
    Sections {
        operations: Vec<SectionEditOp>,
    },
    #[serde(alias = "animation_tables")]
    AnimTables {
        operations: Vec<AnimTableEditOp>,
    },
    DfbSections {
        operations: Vec<DfbSectionEditOp>,
    },
    Screens {
        operations: Vec<ScreenEditOp>,
    },
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EditOutcome {
    pub path: String,
    pub written: bool,
    pub dry_run: bool,
    pub changes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation_diff: Option<ValidationDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation_ok: Option<bool>,
}

fn default_true() -> bool {
    true
}
fn default_mast() -> String {
    "MAST".into()
}
fn default_st() -> String {
    "ST".into()
}

pub fn xml_escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn xml_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn render_variable_xml(
    name: &str,
    type_name: &str,
    address: Option<&str>,
    comment: Option<&str>,
    initial_value: Option<&str>,
    attrs: &BTreeMap<String, String>,
) -> String {
    let mut xml = format!(
        "\t\t<variables name=\"{}\" typeName=\"{}\"",
        xml_escape_attr(name),
        xml_escape_attr(type_name)
    );
    if let Some(addr) = address.filter(|a| !a.trim().is_empty()) {
        xml.push_str(&format!(
            " topologicalAddress=\"{}\"",
            xml_escape_attr(addr)
        ));
    }
    let has_children = comment.is_some() || initial_value.is_some() || !attrs.is_empty();
    if !has_children {
        xml.push_str("/>\n");
        return xml;
    }
    xml.push_str(">\n");
    if let Some(c) = comment {
        xml.push_str(&format!(
            "\t\t\t<comment>{}</comment>\n",
            xml_escape_text(c)
        ));
    }
    for (k, v) in attrs {
        xml.push_str(&format!(
            "\t\t\t<attribute name=\"{}\" value=\"{}\"/>\n",
            xml_escape_attr(k),
            xml_escape_attr(v)
        ));
    }
    if let Some(init) = initial_value {
        xml.push_str(&format!(
            "\t\t\t<variableInit value=\"{}\"/>\n",
            xml_escape_attr(init)
        ));
    }
    xml.push_str("\t\t</variables>\n");
    xml
}

/// Applies variable operations in-memory to `xml`, returning updated XML and change summary.
pub fn apply_variable_ops(xml: &str, ops: &[VariableEditOp]) -> Result<(String, Vec<String>)> {
    let mut current = xml.to_owned();
    let mut changes = Vec::new();

    for op in ops {
        let proj = parse_xml(&current)?;
        match op {
            VariableEditOp::Add {
                name,
                type_name,
                address,
                comment,
                initial_value,
                is_constant,
                attributes,
            } => {
                if !is_valid_iec_identifier(name) {
                    return Err(Error::invalid(format!(
                        "`{name}` is not a valid IEC 61131-3 identifier{}",
                        length_note(name)
                    )));
                }
                if proj
                    .variables
                    .iter()
                    .any(|v| v.name.eq_ignore_ascii_case(name))
                {
                    return Err(Error::invalid(format!("Variable `{name}` already exists")));
                }
                let mut attrs = attributes.clone();
                if *is_constant {
                    attrs.insert("IsConstant".into(), "-1".into());
                }
                let snippet = render_variable_xml(
                    name,
                    type_name,
                    address.as_deref(),
                    comment.as_deref(),
                    initial_value.as_deref(),
                    &attrs,
                );
                current = insert_into_data_block(&current, &snippet)?;
                changes.push(format!("Added variable `{name}` ({type_name})"));
            }
            VariableEditOp::Set {
                name,
                type_name,
                address,
                comment,
                initial_value,
                is_constant,
            } => {
                let existing = proj
                    .variables
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            proj.variables.iter().map(|v| v.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Variable `{name}` not found{sug}"))
                    })?;
                // Patch in place: only the requested fields change; `<instanceElementDesc>`,
                // unknown attributes/children and comments of the node are preserved verbatim.
                let patch = VarPatch {
                    name: None,
                    type_name: type_name.as_deref(),
                    address: address.as_ref().map(|o| o.as_deref()),
                    comment: comment.as_ref().map(|o| o.as_deref()),
                    init: initial_value.as_ref().map(|o| o.as_deref()),
                    is_constant: *is_constant,
                };
                current = patch_variable_node(&current, &existing.name, &patch)?;
                changes.push(format!("Updated variable `{}`", existing.name));
            }
            VariableEditOp::Delete { name, force } => {
                let existing = proj
                    .variables
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            proj.variables.iter().map(|v| v.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Variable `{name}` not found{sug}"))
                    })?;
                if !force {
                    let xref = build_cross_references(&proj);
                    if let Some(r) = xref
                        .references
                        .iter()
                        .find(|r| r.variable.eq_ignore_ascii_case(&existing.name))
                    {
                        return Err(Error::new(
                            "variable_in_use",
                            format!(
                                "Refusing to delete `{}`: still referenced {} time(s). Pass force=true to override.",
                                existing.name, r.total_uses
                            ),
                        ));
                    }
                    if let Some(owner) = structural_owner(&current, &existing.name)? {
                        return Err(Error::new(
                            "variable_in_use",
                            format!(
                                "Refusing to delete `{}`: {owner}. Pass force=true to override.",
                                existing.name
                            ),
                        ));
                    }
                }
                current = remove_variable_node(&current, &existing.name)?;
                changes.push(format!("Deleted variable `{}`", existing.name));
            }
            VariableEditOp::Rename {
                name,
                new_name,
                update_references,
            } => {
                if !is_valid_iec_identifier(new_name) {
                    return Err(Error::invalid(format!(
                        "`{new_name}` is not a valid IEC 61131-3 identifier{}",
                        length_note(new_name)
                    )));
                }
                let existing = proj
                    .variables
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            proj.variables.iter().map(|v| v.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Variable `{name}` not found{sug}"))
                    })?;
                if !existing.name.eq_ignore_ascii_case(new_name)
                    && proj
                        .variables
                        .iter()
                        .any(|v| v.name.eq_ignore_ascii_case(new_name))
                {
                    return Err(Error::invalid(format!(
                        "Cannot rename to `{new_name}`: already exists"
                    )));
                }
                let patch = VarPatch {
                    name: Some(new_name),
                    ..VarPatch::default()
                };
                current = patch_variable_node(&current, &existing.name, &patch)?;
                if *update_references {
                    current = rewrite_variable_references(&current, &existing.name, new_name)?;
                }
                changes.push(format!(
                    "Renamed variable `{}` -> `{new_name}`{}",
                    existing.name,
                    if *update_references {
                        " (references updated)"
                    } else {
                        ""
                    }
                ));
            }
            VariableEditOp::Clone {
                source,
                new_name,
                address,
                comment,
                initial_value,
            } => {
                if !is_valid_iec_identifier(new_name) {
                    return Err(Error::invalid(format!(
                        "`{new_name}` is not a valid IEC 61131-3 identifier{}",
                        length_note(new_name)
                    )));
                }
                if proj
                    .variables
                    .iter()
                    .any(|v| v.name.eq_ignore_ascii_case(new_name))
                {
                    return Err(Error::invalid(format!(
                        "Variable `{new_name}` already exists"
                    )));
                }
                let existing = proj
                    .variables
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(source))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            proj.variables.iter().map(|v| v.name.as_str()).collect();
                        let sug = format_suggestions(source, names);
                        Error::invalid(format!("Source variable `{source}` not found{sug}"))
                    })?;
                let patch = VarPatch {
                    name: Some(new_name),
                    address: address.as_deref().map(Some),
                    comment: comment.as_deref().map(Some),
                    init: initial_value.as_deref().map(Some),
                    ..VarPatch::default()
                };
                let cloned = clone_variable_snippet(&current, &existing.name, &patch)?;
                current = insert_into_data_block(&current, &format!("\t\t{cloned}\n"))?;
                changes.push(format!("Cloned `{}` -> `{new_name}`", existing.name));
            }
        }
    }

    Ok((current, changes))
}

pub fn apply_ddt_ops(xml: &str, ops: &[DdtEditOp]) -> Result<(String, Vec<String>)> {
    let mut current = xml.to_owned();
    let mut changes = Vec::new();

    for op in ops {
        let proj = parse_xml(&current)?;
        match op {
            DdtEditOp::Add {
                name,
                comment,
                array_def,
                fields,
            } => {
                if !is_valid_iec_identifier(name) {
                    return Err(Error::invalid(format!(
                        "`{name}` is not a valid IEC 61131-3 identifier{}",
                        length_note(name)
                    )));
                }
                if proj.ddts.iter().any(|d| d.name.eq_ignore_ascii_case(name)) {
                    return Err(Error::invalid(format!("DDT `{name}` already exists")));
                }
                let mut block = format!(
                    "\t<DDTSource DDTName=\"{}\" version=\"0.01\">\n",
                    xml_escape_attr(name)
                );
                if let Some(c) = comment {
                    block.push_str(&format!("\t\t<comment>{}</comment>\n", xml_escape_text(c)));
                }
                if let Some(arr) = array_def {
                    block.push_str(&format!("\t\t<array>{}</array>\n", xml_escape_text(arr)));
                } else {
                    block.push_str("\t\t<structure>\n");
                    for f in fields {
                        if !is_valid_iec_identifier(&f.name) {
                            return Err(Error::invalid(format!(
                                "Invalid DDT field name `{}`",
                                f.name
                            )));
                        }
                        block.push_str(&format!(
                            "\t\t\t<variables name=\"{}\" typeName=\"{}\"",
                            xml_escape_attr(&f.name),
                            xml_escape_attr(&f.type_name)
                        ));
                        if let Some(c) = &f.comment {
                            block.push_str(&format!(
                                ">\n\t\t\t\t<comment>{}</comment>\n\t\t\t</variables>\n",
                                xml_escape_text(c)
                            ));
                        } else {
                            block.push_str("/>\n");
                        }
                    }
                    block.push_str("\t\t</structure>\n");
                }
                block.push_str("\t</DDTSource>\n");
                current = insert_root_child(&current, "DDTSource", &block)?;
                changes.push(format!("Added DDT `{name}`"));
            }
            DdtEditOp::Delete { name, force } => {
                let existing = proj
                    .ddts
                    .iter()
                    .find(|d| d.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> = proj.ddts.iter().map(|d| d.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("DDT `{name}` not found{sug}"))
                    })?;
                if !force {
                    let in_use: Vec<&str> = proj
                        .variables
                        .iter()
                        .filter(|v| {
                            v.type_name.eq_ignore_ascii_case(&existing.name)
                                || v.type_name.to_ascii_uppercase().contains(&format!(
                                    " OF {}",
                                    existing.name.to_ascii_uppercase()
                                ))
                        })
                        .map(|v| v.name.as_str())
                        .collect();
                    if !in_use.is_empty() {
                        return Err(Error::new(
                            "type_in_use",
                            format!(
                                "Refusing to delete DDT `{}`: used by {}. Pass force=true to override.",
                                existing.name,
                                in_use.join(", ")
                            ),
                        ));
                    }
                }
                current =
                    remove_root_child_by_attr(&current, "DDTSource", "DDTName", &existing.name)?;
                changes.push(format!("Deleted DDT `{}`", existing.name));
            }
        }
    }

    Ok((current, changes))
}

pub fn apply_section_ops(xml: &str, ops: &[SectionEditOp]) -> Result<(String, Vec<String>)> {
    let mut current = xml.to_owned();
    let mut changes = Vec::new();

    for op in ops {
        let proj = parse_xml(&current)?;
        match op {
            SectionEditOp::Add {
                name,
                task,
                language,
                comment,
                source,
            } => {
                if !is_valid_iec_identifier(name) {
                    return Err(Error::invalid(format!(
                        "`{name}` is not a valid IEC 61131-3 section name{}",
                        length_note(name)
                    )));
                }
                if proj
                    .sections
                    .iter()
                    .any(|s| s.name.eq_ignore_ascii_case(name))
                {
                    return Err(Error::invalid(format!("Section `{name}` already exists")));
                }
                let lang_up = language.trim().to_ascii_uppercase();
                let source_tag = match lang_up.as_str() {
                    "ST" => "STSource",
                    "IL" => "ILSource",
                    other => {
                        return Err(Error::invalid(format!(
                            "Offline section creation supports ST or IL, got `{other}`"
                        )));
                    }
                };
                let task_up = task.trim().to_ascii_uppercase();
                let mut prog = format!(
                    "\t<program>\n\t\t<identProgram name=\"{}\" type=\"section\" task=\"{}\"",
                    xml_escape_attr(name),
                    xml_escape_attr(&task_up)
                );
                if let Some(c) = comment {
                    prog.push_str(&format!(
                        ">\n\t\t\t<comment>{}</comment>\n\t\t</identProgram>\n",
                        xml_escape_text(c)
                    ));
                } else {
                    prog.push_str("/>\n");
                }
                prog.push_str(&format!(
                    "\t\t<{source_tag}>{}</{source_tag}>\n\t</program>\n",
                    xml_escape_text(source)
                ));
                current = insert_root_child(&current, "program", &prog)?;
                current = ensure_task_section_desc(&current, &task_up, name)?;
                changes.push(format!(
                    "Added {lang_up} section `{name}` in task {task_up}"
                ));
            }
            SectionEditOp::Update { name, source } => {
                let existing = proj
                    .sections
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            proj.sections.iter().map(|s| s.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Section `{name}` not found{sug}"))
                    })?;
                if !matches!(existing.language.as_str(), "ST" | "IL") {
                    return Err(Error::invalid(format!(
                        "Section `{}` uses language {}; offline source update only supports ST and IL",
                        existing.name, existing.language
                    )));
                }
                let tag = if existing.language == "ST" {
                    "STSource"
                } else {
                    "ILSource"
                };
                current = replace_section_source(&current, &existing.name, tag, source)?;
                changes.push(format!(
                    "Updated {} section `{}`",
                    existing.language, existing.name
                ));
            }
            SectionEditOp::Delete { name } => {
                let existing = proj
                    .sections
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            proj.sections.iter().map(|s| s.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Section `{name}` not found{sug}"))
                    })?;
                current = remove_section_node(&current, &existing.name)?;
                current = remove_task_section_desc(&current, &existing.name)?;
                changes.push(format!("Deleted section `{}`", existing.name));
            }
        }
    }

    Ok((current, changes))
}

/// Applies animation table operations (`Add`, `Update`, `Delete`) in-memory to `xml`.
pub fn apply_anim_table_ops(xml: &str, ops: &[AnimTableEditOp]) -> Result<(String, Vec<String>)> {
    let mut current = xml.to_owned();
    let mut changes = Vec::new();

    for op in ops {
        let proj = parse_xml(&current)?;
        match op {
            AnimTableEditOp::Add {
                name,
                comment,
                elements,
            } => {
                if name.trim().is_empty() {
                    return Err(Error::invalid("Animation table name cannot be empty"));
                }
                if proj
                    .animation_tables
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(name))
                {
                    return Err(Error::invalid(format!(
                        "Animation table `{name}` already exists"
                    )));
                }
                let block =
                    render_anim_table_xml(name, None, comment.as_deref(), elements, &[], &proj)?;
                current = insert_root_child(&current, "animationTable", &block)?;
                changes.push(format!(
                    "Added animation table `{name}` ({} element(s))",
                    elements.len()
                ));
            }
            AnimTableEditOp::Update { name, elements } => {
                let existing = proj
                    .animation_tables
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> = proj
                            .animation_tables
                            .iter()
                            .map(|t| t.name.as_str())
                            .collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Animation table `{name}` not found{sug}"))
                    })?;
                let block = render_anim_table_xml(
                    &existing.name,
                    existing.fm_id.as_deref(),
                    existing.comment.as_deref(),
                    elements,
                    &existing.elements,
                    &proj,
                )?;
                current = replace_root_child_by_attr(
                    &current,
                    "animationTable",
                    "name",
                    &existing.name,
                    &block,
                )?;
                changes.push(format!(
                    "Updated animation table `{}` ({} element(s))",
                    existing.name,
                    elements.len()
                ));
            }
            AnimTableEditOp::Delete { name } => {
                let existing = proj
                    .animation_tables
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> = proj
                            .animation_tables
                            .iter()
                            .map(|t| t.name.as_str())
                            .collect();
                        let sug = format_suggestions(name, names);
                        Error::invalid(format!("Animation table `{name}` not found{sug}"))
                    })?;
                current =
                    remove_root_child_by_attr(&current, "animationTable", "name", &existing.name)?;
                changes.push(format!("Deleted animation table `{}`", existing.name));
            }
        }
    }

    Ok((current, changes))
}

/// Applies DFB section source updates in-memory to `xml`.
pub fn apply_dfb_section_ops(xml: &str, ops: &[DfbSectionEditOp]) -> Result<(String, Vec<String>)> {
    let mut current = xml.to_owned();
    let mut changes = Vec::new();

    for op in ops {
        let proj = parse_xml(&current)?;
        match op {
            DfbSectionEditOp::Update {
                dfb,
                section,
                source,
            } => {
                let existing_dfb = proj
                    .dfbs
                    .iter()
                    .find(|d| d.name.eq_ignore_ascii_case(dfb))
                    .ok_or_else(|| {
                        let names: Vec<&str> = proj.dfbs.iter().map(|d| d.name.as_str()).collect();
                        let sug = format_suggestions(dfb, names);
                        Error::invalid(format!("DFB `{dfb}` not found{sug}"))
                    })?;
                if existing_dfb.encrypted {
                    return Err(Error::invalid(format!(
                        "DFB `{}` is encrypted; offline source update is not supported",
                        existing_dfb.name
                    )));
                }
                let existing_sec = existing_dfb
                    .sections
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(section))
                    .ok_or_else(|| {
                        let names: Vec<&str> = existing_dfb
                            .sections
                            .iter()
                            .map(|s| s.name.as_str())
                            .collect();
                        let sug = format_suggestions(section, names);
                        Error::invalid(format!(
                            "Section `{section}` not found in DFB `{}`{sug}",
                            existing_dfb.name
                        ))
                    })?;
                if !matches!(existing_sec.language.as_str(), "ST" | "IL") {
                    return Err(Error::invalid(format!(
                        "DFB `{}` section `{}` uses language {}; offline source update only supports ST and IL",
                        existing_dfb.name, existing_sec.name, existing_sec.language
                    )));
                }
                let tag = if existing_sec.language == "ST" {
                    "STSource"
                } else {
                    "ILSource"
                };
                current = replace_dfb_section_source(
                    &current,
                    &existing_dfb.name,
                    &existing_sec.name,
                    tag,
                    source,
                )?;
                changes.push(format!(
                    "Updated {} section `{}` in DFB `{}`",
                    existing_sec.language, existing_sec.name, existing_dfb.name
                ));
            }
        }
    }

    Ok((current, changes))
}

/// Applies operator screen text and variable-binding edits in-memory to `xml`.
pub fn apply_screen_ops(xml: &str, ops: &[ScreenEditOp]) -> Result<(String, Vec<String>)> {
    let mut current = xml.to_owned();
    let mut changes = Vec::new();

    for op in ops {
        let proj = parse_xml(&current)?;
        match op {
            ScreenEditOp::ReplaceText { screen, from, to } => {
                if from.is_empty() {
                    return Err(Error::invalid("`from` text cannot be empty"));
                }
                if to.contains('|') {
                    return Err(Error::invalid(
                        "`to` text cannot contain `|` (it is the object description field delimiter)",
                    ));
                }
                let target_screen = resolve_optional_screen(&proj, screen.as_deref())?;
                let (next_xml, count) =
                    replace_screen_text(&current, target_screen.as_deref(), from, to)?;
                current = next_xml;
                let scope = target_screen
                    .as_deref()
                    .map(|s| format!(" on screen `{s}`"))
                    .unwrap_or_default();
                changes.push(format!(
                    "Replaced text `{from}` -> `{to}` in {count} object(s){scope}"
                ));
            }
            ScreenEditOp::RebindVariable { screen, from, to } => {
                if from.trim().is_empty() || to.trim().is_empty() {
                    return Err(Error::invalid(
                        "`from` and `to` variable names cannot be empty",
                    ));
                }
                let target_screen = resolve_optional_screen(&proj, screen.as_deref())?;
                let (next_xml, count) =
                    rebind_screen_variable(&current, target_screen.as_deref(), from, to)?;
                current = next_xml;
                let scope = target_screen
                    .as_deref()
                    .map(|s| format!(" on screen `{s}`"))
                    .unwrap_or_default();
                changes.push(format!(
                    "Rebound variable `{from}` -> `{to}` in {count} binding(s){scope}"
                ));
            }
        }
    }

    Ok((current, changes))
}

/// Executes an atomic multi-step batch in memory, optionally validates, and writes once on success.
#[allow(clippy::too_many_arguments)]
pub fn run_batch(
    source_path: &Path,
    steps: &[BatchStep],
    save_as: Option<&Path>,
    overwrite: bool,
    dry_run: bool,
    validate_after: bool,
    fail_on_validation_errors: bool,
    protected_dirs: &[PathBuf],
    install_dir: &str,
) -> Result<EditOutcome> {
    let dest = save_as.unwrap_or(source_path);
    if !dry_run {
        check_write_allowed(dest, protected_dirs, install_dir).map_err(Error::protected)?;
        if save_as.is_some() && dest != source_path && dest.exists() && !overwrite {
            return Err(Error::invalid(format!(
                "Destination {} already exists; pass overwrite=true to replace it",
                dest.display()
            )));
        }
    }

    let loaded = load_xml_from_path(source_path)?;
    let before_doc = parse_xml(&loaded.xml)?;
    let before_val = if validate_after {
        Some(validate_project(&before_doc, ValidateOptions::full()))
    } else {
        None
    };

    let mut current_xml = loaded.xml.clone();
    let mut all_changes = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        let step_result = match step {
            BatchStep::Variables { operations } => apply_variable_ops(&current_xml, operations),
            BatchStep::Ddts { operations } => apply_ddt_ops(&current_xml, operations),
            BatchStep::Sections { operations } => apply_section_ops(&current_xml, operations),
            BatchStep::AnimTables { operations } => apply_anim_table_ops(&current_xml, operations),
            BatchStep::DfbSections { operations } => {
                apply_dfb_section_ops(&current_xml, operations)
            }
            BatchStep::Screens { operations } => apply_screen_ops(&current_xml, operations),
        };
        let (next_xml, step_changes) = step_result.map_err(|mut e| {
            e.message = format!("Step #{}: {}", idx + 1, e.message);
            e
        })?;
        current_xml = next_xml;
        all_changes.extend(step_changes);
    }

    let after_doc = parse_xml(&current_xml)?;
    let (validation_diff, validation_ok) = if let Some(before) = before_val {
        let after = validate_project(&after_doc, ValidateOptions::full());
        let diff = diff_validations(&before, &after);
        if fail_on_validation_errors && diff.regression {
            let mut err = Error::new(
                "validation_failed",
                format!(
                    "Batch aborted (rolled back): introduced {} new error(s)",
                    diff.added.iter().filter(|d| d.severity == "error").count()
                ),
            );
            err.details = Some(serde_json::json!({ "validation_diff": diff }));
            return Err(err);
        }
        (Some(diff), Some(after.ok))
    } else {
        (None, None)
    };

    let written = if dry_run {
        false
    } else {
        write_exchange_atomic(
            source_path,
            dest,
            &current_xml,
            loaded.from_zef,
            loaded.zef_xml_entry.as_deref(),
        )?;
        true
    };

    Ok(EditOutcome {
        path: dest.display().to_string(),
        written,
        dry_run,
        changes: all_changes,
        validation_diff,
        validation_ok,
    })
}

/// Exports variables to a CSV compatible with Control Expert / Vijeo Designer imports.
pub fn export_variables_csv(doc: &ProjectDoc) -> String {
    let mut out = String::from("Name,Type,Address,InitialValue,Constant,Comment\n");
    for v in &doc.variables {
        let row = [
            csv_field(&v.name),
            csv_field(&v.type_name),
            csv_field(v.topological_address.as_deref().unwrap_or("")),
            csv_field(v.initial_value.as_deref().unwrap_or("")),
            if v.is_constant() {
                "1".to_owned()
            } else {
                "0".to_owned()
            },
            csv_field(v.comment.as_deref().unwrap_or("")),
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// One CSV record with the 1-based line number where it starts.
struct CsvRecord {
    line: usize,
    cells: Vec<String>,
}

/// Picks the file-level delimiter from the first non-blank, non-comment physical line
/// (separators inside quotes are ignored): `;` wins only if it is more frequent than `,`.
fn detect_csv_delimiter(text: &str) -> char {
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let (mut commas, mut semis, mut in_quotes) = (0usize, 0usize, false);
        for c in t.chars() {
            match c {
                '"' => in_quotes = !in_quotes,
                ',' if !in_quotes => commas += 1,
                ';' if !in_quotes => semis += 1,
                _ => {}
            }
        }
        return if semis > commas { ';' } else { ',' };
    }
    ','
}

/// RFC 4180 record parser: quoted fields may contain delimiters, doubled quotes and line breaks.
/// Blank records and records starting with an unquoted `#` are skipped.
fn parse_csv_records(text: &str, sep: char) -> Result<Vec<CsvRecord>> {
    let mut records = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut field_quoted = false;
    let mut in_quotes = false;
    let mut line = 1usize;
    let mut record_line = 1usize;
    let mut chars = text.chars().peekable();

    let finish_record = |cells: &mut Vec<String>,
                         cur: &mut String,
                         field_quoted: &mut bool,
                         record_line: usize,
                         records: &mut Vec<CsvRecord>| {
        cells.push(std::mem::take(cur));
        let blank = cells.len() == 1 && !*field_quoted && cells[0].trim().is_empty();
        *field_quoted = false;
        let taken = std::mem::take(cells);
        if !blank {
            records.push(CsvRecord {
                line: record_line,
                cells: taken.into_iter().map(|c| c.trim().to_owned()).collect(),
            });
        }
    };

    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    cur.push('"');
                    chars.next();
                }
                '"' => in_quotes = false,
                '\r' if chars.peek() == Some(&'\n') => {}
                '\n' => {
                    line += 1;
                    cur.push('\n');
                }
                _ => cur.push(c),
            }
            continue;
        }
        match c {
            '"' if cur.trim().is_empty() && !field_quoted => {
                cur.clear();
                in_quotes = true;
                field_quoted = true;
            }
            '#' if cells.is_empty() && cur.is_empty() && !field_quoted => {
                // Comment record: skip to end of line.
                while let Some(&n) = chars.peek() {
                    if n == '\n' || n == '\r' {
                        break;
                    }
                    chars.next();
                }
            }
            c if c == sep => {
                cells.push(std::mem::take(&mut cur));
                field_quoted = false;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                finish_record(
                    &mut cells,
                    &mut cur,
                    &mut field_quoted,
                    record_line,
                    &mut records,
                );
                line += 1;
                record_line = line;
            }
            _ => cur.push(c),
        }
    }
    if in_quotes {
        return Err(Error::invalid(format!(
            "CSV record starting at line {record_line} has an unterminated quoted field"
        )));
    }
    if !cells.is_empty() || !cur.is_empty() || field_quoted {
        finish_record(
            &mut cells,
            &mut cur,
            &mut field_quoted,
            record_line,
            &mut records,
        );
    }
    Ok(records)
}

#[derive(Clone, Copy)]
struct CsvLayout {
    name: usize,
    type_name: Option<usize>,
    address: Option<usize>,
    init: Option<usize>,
    constant: Option<usize>,
    comment: Option<usize>,
}

impl CsvLayout {
    const POSITIONAL: CsvLayout = CsvLayout {
        name: 0,
        type_name: Some(1),
        address: Some(2),
        init: Some(3),
        constant: Some(4),
        comment: Some(5),
    };

    /// Maps a header row by column names; `None` unless every header cell is a known column.
    fn from_header(cells: &[String]) -> Option<CsvLayout> {
        let mut layout = CsvLayout {
            name: usize::MAX,
            type_name: None,
            address: None,
            init: None,
            constant: None,
            comment: None,
        };
        for (i, cell) in cells.iter().enumerate() {
            let key: String = cell
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            match key.as_str() {
                "name" | "variable" | "variablename" => layout.name = i,
                "type" | "typename" | "datatype" => layout.type_name = Some(i),
                "address" | "topologicaladdress" | "topoaddress" => layout.address = Some(i),
                "initialvalue" | "initvalue" | "init" | "initial" | "value" => {
                    layout.init = Some(i)
                }
                "constant" | "isconstant" | "const" => layout.constant = Some(i),
                "comment" | "description" => layout.comment = Some(i),
                _ => return None,
            }
        }
        (layout.name != usize::MAX).then_some(layout)
    }
}

fn is_csv_header(cells: &[String]) -> bool {
    cells
        .first()
        .is_some_and(|h| h.eq_ignore_ascii_case("name") || h.eq_ignore_ascii_case("variable"))
}

fn csv_truthy(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "-1" | "true" | "yes" | "y" | "x"
    )
}

/// Parses CSV rows (`Name,Type,Address,InitialValue,Constant,Comment`, comma- or semicolon-separated,
/// RFC 4180 quoting) into `VariableEditOp`s.
///
/// * The delimiter is detected once for the whole file.
/// * A header row naming known columns (`Name,Comment`, ...) selects/reorders columns; otherwise the
///   default column order is used.
/// * For existing variables (`replace_existing`), columns that are absent from the CSV or the row are
///   left untouched (`None`); a present-but-empty cell clears the field.
/// * Duplicate variable names inside one CSV are rejected.
pub fn parse_variables_csv(
    csv_text: &str,
    existing_doc: &ProjectDoc,
    replace_existing: bool,
) -> Result<Vec<VariableEditOp>> {
    let existing_upper: HashSet<String> = existing_doc
        .variables
        .iter()
        .map(|v| v.name.to_ascii_uppercase())
        .collect();
    let text = csv_text.strip_prefix('\u{feff}').unwrap_or(csv_text);
    let sep = detect_csv_delimiter(text);
    let records = parse_csv_records(text, sep)?;

    let mut ops = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut layout = CsvLayout::POSITIONAL;
    for (idx, rec) in records.iter().enumerate() {
        if idx == 0 && is_csv_header(&rec.cells) {
            if let Some(l) = CsvLayout::from_header(&rec.cells) {
                layout = l;
            }
            continue;
        }
        let cell = |col: Option<usize>| -> Option<&str> {
            col.and_then(|i| rec.cells.get(i)).map(String::as_str)
        };
        let name = cell(Some(layout.name)).unwrap_or_default().to_owned();
        if name.is_empty() {
            return Err(Error::invalid(format!(
                "CSV line {} requires at least Name and Type columns",
                rec.line
            )));
        }
        if !seen.insert(name.to_ascii_uppercase()) {
            return Err(Error::invalid(format!(
                "CSV line {}: duplicate variable `{name}` (names must be unique within the file)",
                rec.line
            )));
        }
        let non_empty = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_owned);
        let clearable = |s: Option<&str>| s.map(|s| (!s.is_empty()).then(|| s.to_owned()));

        if existing_upper.contains(&name.to_ascii_uppercase()) {
            if replace_existing {
                ops.push(VariableEditOp::Set {
                    name,
                    type_name: non_empty(cell(layout.type_name)),
                    address: clearable(cell(layout.address)),
                    comment: clearable(cell(layout.comment)),
                    initial_value: clearable(cell(layout.init)),
                    is_constant: cell(layout.constant)
                        .filter(|s| !s.is_empty())
                        .map(csv_truthy),
                });
            }
        } else {
            let Some(type_name) = non_empty(cell(layout.type_name)) else {
                return Err(Error::invalid(format!(
                    "CSV line {} requires at least Name and Type columns (new variable `{name}` has no Type)",
                    rec.line
                )));
            };
            ops.push(VariableEditOp::Add {
                name,
                type_name,
                address: non_empty(cell(layout.address)),
                comment: non_empty(cell(layout.comment)),
                initial_value: non_empty(cell(layout.init)),
                is_constant: cell(layout.constant).is_some_and(csv_truthy),
                attributes: BTreeMap::new(),
            });
        }
    }
    Ok(ops)
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r', ';']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// Writes `bytes` to `path` and flushes them to stable storage.
fn write_file_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    let werr = |e: std::io::Error| {
        Error::new(
            "file_error",
            format!("Could not write temporary file {}: {e}", path.display()),
        )
    };
    let mut file = std::fs::File::create(path).map_err(werr)?;
    file.write_all(bytes).map_err(werr)?;
    file.sync_all().map_err(werr)
}

/// Atomically replaces `to` with `from` (same directory). Never falls back to a non-atomic copy.
#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let wide = |p: &Path| -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (src, dst) = (wide(from), wide(to));
    // SAFETY: both buffers are NUL-terminated UTF-16 strings that outlive the call.
    unsafe {
        MoveFileExW(
            PCWSTR(src.as_ptr()),
            PCWSTR(dst.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(std::io::Error::other)
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Atomically writes XML (or repacked `.ZEF` preserving extra DTM/FDT entries), verifies roundtrip parse, and renames.
///
/// Text is always written as UTF-8; a non-UTF-8 `encoding="..."` in the XML declaration is rewritten
/// to `UTF-8` so the saved file matches its bytes.
pub fn write_exchange_atomic(
    source_path: &Path,
    dest_path: &Path,
    new_xml: &str,
    from_zef: bool,
    zef_xml_entry: Option<&str>,
) -> Result<()> {
    let parent = dest_path.parent().ok_or_else(|| {
        Error::invalid(format!(
            "Destination has no parent folder: {}",
            dest_path.display()
        ))
    })?;
    if !parent.is_dir() {
        return Err(Error::invalid(format!(
            "Destination folder does not exist: {}",
            parent.display()
        )));
    }
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.mcp-tmp-{}-{seq}",
        dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("exchange"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);

    let dest_is_zef = dest_path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zef"))
        || (dest_path == source_path && from_zef);

    let xml_text = normalize_xml_prolog_to_utf8(new_xml);
    let write_res = if dest_is_zef {
        write_zef_file(source_path, &tmp_path, &xml_text, from_zef, zef_xml_entry)
    } else {
        write_file_synced(&tmp_path, xml_text.as_bytes())
    };
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    // Roundtrip verification before atomic rename
    if let Err(e) = parse_file(&tmp_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::new(
            "verification_failed",
            format!("Roundtrip verification failed; original file untouched: {e}"),
        ));
    }

    // Atomic replace; on failure the original destination is left intact.
    if let Err(e) = replace_file(&tmp_path, dest_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::new(
            "file_error",
            format!(
                "Could not replace {} (original left untouched): {e}",
                dest_path.display()
            ),
        ));
    }

    Ok(())
}

fn write_zef_file(
    source_path: &Path,
    tmp_path: &Path,
    new_xml: &str,
    from_zef: bool,
    zef_xml_entry: Option<&str>,
) -> Result<()> {
    let zerr = |what: &str, e: &dyn std::fmt::Display| {
        Error::new("file_error", format!("ZEF {what} error: {e}"))
    };
    let file = std::fs::File::create(tmp_path).map_err(|e| {
        Error::new(
            "file_error",
            format!("Could not create {}: {e}", tmp_path.display()),
        )
    })?;
    let mut writer = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let xml_name = zef_xml_entry.unwrap_or("unitpro.xef");
    validate_zef_entry_name(xml_name)?;
    writer
        .start_file(xml_name, opts)
        .map_err(|e| zerr("write", &e))?;
    writer
        .write_all(new_xml.as_bytes())
        .map_err(|e| zerr("write", &e))?;

    if from_zef {
        // Stream-copy every other entry (DTM/FDT binaries, ...) without decompressing it.
        let src = std::fs::File::open(source_path).map_err(|e| {
            Error::new(
                "file_error",
                format!(
                    "Could not re-open source archive {} to preserve extra entries: {e}",
                    source_path.display()
                ),
            )
        })?;
        let mut archive = zip::ZipArchive::new(std::io::BufReader::new(src)).map_err(|e| {
            Error::new(
                "file_error",
                format!(
                    "Could not read source archive {} to preserve extra entries: {e}",
                    source_path.display()
                ),
            )
        })?;
        for i in 0..archive.len() {
            let entry = archive
                .by_index_raw(i)
                .map_err(|e| zerr(&format!("read entry #{i}"), &e))?;
            let name = entry.name().to_owned();
            validate_zef_entry_name(&name)?;
            if name == xml_name {
                continue;
            }
            writer
                .raw_copy_file(entry)
                .map_err(|e| zerr(&format!("copy `{name}`"), &e))?;
        }
    }

    let file = writer.finish().map_err(|e| zerr("finalize", &e))?;
    file.sync_all().map_err(|e| zerr("sync", &e))?;
    Ok(())
}

// ---------- Low-level structural XML splice helpers ----------

fn parse_doc(xml: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))
}

/// Converts `\n` in an inserted snippet to `\r\n` when the target document uses CRLF line endings.
fn fit_eol(xml: &str, text: &str) -> String {
    if xml.contains("\r\n") {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

fn splice(xml: &str, range: Range<usize>, text: &str) -> String {
    let mut out = String::with_capacity(xml.len() + text.len());
    out.push_str(&xml[..range.start]);
    out.push_str(text);
    out.push_str(&xml[range.end..]);
    out
}

/// Extends `range` backwards over the indentation and the preceding line break so removing the
/// node does not leave a blank line behind.
fn expand_removal(xml: &str, range: &Range<usize>) -> Range<usize> {
    let b = xml.as_bytes();
    let mut s = range.start;
    while s > 0 && (b[s - 1] == b' ' || b[s - 1] == b'\t') {
        s -= 1;
    }
    if s > 0 && b[s - 1] == b'\n' {
        s -= 1;
        if s > 0 && b[s - 1] == b'\r' {
            s -= 1;
        }
    }
    s..range.end
}

fn line_indent(xml: &str, pos: usize) -> &str {
    let b = xml.as_bytes();
    let mut s = pos;
    while s > 0 && (b[s - 1] == b' ' || b[s - 1] == b'\t') {
        s -= 1;
    }
    &xml[s..pos]
}

fn trim_snippet(s: &str) -> &str {
    s.trim_matches(['\t', ' ', '\n', '\r'])
}

/// Builds the edit that appends `child` as the last content of `node`, expanding a self-closing
/// tag (`<a b="c"/>` -> `<a b="c">child</a>`) while preserving its attributes.
fn append_child_edit(
    xml: &str,
    node: roxmltree::Node,
    child: &str,
    indent: &str,
) -> (Range<usize>, String) {
    let r = node.range();
    let tag_text = &xml[r.clone()];
    let body = trim_snippet(child);
    let b = xml.as_bytes();
    if tag_text.ends_with("/>") {
        let mut s = r.end - 2;
        while s > r.start && b[s - 1].is_ascii_whitespace() {
            s -= 1;
        }
        let rest = &tag_text[1..];
        let qlen = rest
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(rest.len());
        let qname = &rest[..qlen];
        let text = format!(">\n{indent}\t{body}\n{indent}</{qname}>");
        (s..r.end, fit_eol(xml, &text))
    } else {
        let close = r.start + tag_text.rfind("</").unwrap_or(tag_text.len());
        let mut s = close;
        while s > r.start && b[s - 1].is_ascii_whitespace() {
            s -= 1;
        }
        let text = format!("\n{indent}\t{body}");
        (s..s, fit_eol(xml, &text))
    }
}

/// Canonical order of the direct children of `<FEFExchangeFile>` used for first-time insertion.
const ROOT_ORDER: &[&str] = &[
    "fileHeader",
    "contentHeader",
    "commParameters",
    "IOConf",
    "comm",
    "logicConf",
    "dataBlock",
    "DDTSource",
    "FBSource",
    "EFBSource",
    "EFSource",
    "Motion",
    "program",
    "SFCProgram",
    "LL984Program",
    "animationTable",
    "IOScreen",
    "Documentation",
    "settings",
    "hyperLink",
    "userDirectory",
];

/// Inserts `snippet` as a direct child of the root element at its schema-correct position:
/// after the last sibling with the same tag, otherwise before the first sibling that must follow it
/// (or after the last one that must precede it). Self-closing / empty roots are expanded.
fn insert_root_child(xml: &str, tag: &str, snippet: &str) -> Result<String> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    let rank = |n: &str| ROOT_ORDER.iter().position(|t| *t == n);
    let new_rank = rank(tag).unwrap_or(ROOT_ORDER.len());
    let body = trim_snippet(snippet);
    let kids: Vec<roxmltree::Node> = root.children().filter(|c| c.is_element()).collect();

    let after = |n: &roxmltree::Node| -> (Range<usize>, String) {
        let end = n.range().end;
        (end..end, fit_eol(xml, &format!("\n\t{body}")))
    };
    let before = |n: &roxmltree::Node| -> (Range<usize>, String) {
        let start = n.range().start;
        (start..start, fit_eol(xml, &format!("{body}\n\t")))
    };

    let (range, text) = if let Some(same) = kids.iter().rev().find(|k| k.tag_name().name() == tag) {
        after(same)
    } else {
        let last_before = kids
            .iter()
            .rev()
            .find(|k| rank(k.tag_name().name()).is_some_and(|r| r < new_rank));
        let first_after = kids
            .iter()
            .find(|k| rank(k.tag_name().name()).is_some_and(|r| r > new_rank));
        match (last_before, first_after) {
            (Some(l), Some(f)) if f.range().start > l.range().start => before(f),
            (None, Some(f)) => before(f),
            (Some(l), _) => after(l),
            (None, None) => append_child_edit(xml, root, body, ""),
        }
    };
    Ok(splice(xml, range, &text))
}

fn insert_into_data_block(xml: &str, snippet: &str) -> Result<String> {
    let doc = parse_doc(xml)?;
    if let Some(db) = doc
        .root_element()
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "dataBlock")
    {
        let indent = line_indent(xml, db.range().start);
        let (range, text) = append_child_edit(xml, db, snippet, indent);
        return Ok(splice(xml, range, &text));
    }
    drop(doc);
    let block = format!("\t<dataBlock>\n{snippet}\t</dataBlock>\n");
    insert_root_child(xml, "dataBlock", &block)
}

fn find_variable_range(xml: &str, name: &str) -> Result<Range<usize>> {
    let doc = parse_doc(xml)?;
    for db in doc
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "dataBlock")
    {
        for v in db
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "variables")
        {
            if v.attribute("name")
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
            {
                return Ok(v.range());
            }
        }
    }
    Err(Error::invalid(format!(
        "Variable node `{name}` not found in <dataBlock>"
    )))
}

/// Field-level changes applied to a `<variables>` element. `None` means "leave untouched";
/// `Some(None)` removes the attribute/child.
#[derive(Default)]
struct VarPatch<'a> {
    name: Option<&'a str>,
    type_name: Option<&'a str>,
    address: Option<Option<&'a str>>,
    comment: Option<Option<&'a str>>,
    init: Option<Option<&'a str>>,
    is_constant: Option<bool>,
}

fn patch_variable_node(xml: &str, name: &str, patch: &VarPatch) -> Result<String> {
    let range = find_variable_range(xml, name)?;
    let patched = patch_variable_snippet(&xml[range.clone()], patch)?;
    Ok(splice(xml, range, &patched))
}

fn remove_variable_node(xml: &str, name: &str) -> Result<String> {
    let range = find_variable_range(xml, name)?;
    Ok(splice(xml, expand_removal(xml, &range), ""))
}

fn clone_variable_snippet(xml: &str, source: &str, patch: &VarPatch) -> Result<String> {
    let range = find_variable_range(xml, source)?;
    patch_variable_snippet(&xml[range], patch)
}

fn has_child(s: &str, tag: &str) -> Result<bool> {
    let doc = parse_doc(s)?;
    Ok(doc
        .root_element()
        .children()
        .any(|c| c.is_element() && c.tag_name().name() == tag))
}

/// Patches a standalone `<variables ...>...</variables>` element textually so untouched
/// attributes and children (`<instanceElementDesc>`, `<variableInit displayBase=...>`, unknown
/// attributes/elements, comments) survive byte-for-byte.
fn patch_variable_snippet(snippet: &str, patch: &VarPatch) -> Result<String> {
    let mut s = snippet.to_owned();
    if let Some(n) = patch.name {
        s = set_attr_at(&s, None, "name", Some(n))?;
    }
    if let Some(t) = patch.type_name {
        s = set_attr_at(&s, None, "typeName", Some(t))?;
    }
    if let Some(a) = patch.address {
        s = set_attr_at(
            &s,
            None,
            "topologicalAddress",
            a.filter(|a| !a.trim().is_empty()),
        )?;
    }
    if let Some(c) = patch.comment {
        let xml = c.map(|c| format!("<comment>{}</comment>", xml_escape_text(c)));
        s = set_child(&s, "comment", |_| true, xml)?;
    }
    if let Some(flag) = patch.is_constant {
        let xml = flag.then(|| "<attribute name=\"IsConstant\" value=\"-1\"/>".to_owned());
        s = set_child(
            &s,
            "attribute",
            |n| n.attribute("name") == Some("IsConstant"),
            xml,
        )?;
    }
    if let Some(init) = patch.init {
        match init {
            Some(v) => {
                if has_child(&s, "instanceElementDesc")? {
                    return Err(Error::invalid(
                        "Cannot set a scalar initial value on a variable that has \
                         <instanceElementDesc> (structured/array) initialisation",
                    ));
                }
                if has_child(&s, "variableInit")? {
                    s = set_attr_at(&s, Some("variableInit"), "value", Some(v))?;
                } else {
                    let xml = format!("<variableInit value=\"{}\"/>", xml_escape_attr(v));
                    s = set_child(&s, "variableInit", |_| true, Some(xml))?;
                }
            }
            None => s = set_child(&s, "variableInit", |_| true, None)?,
        }
    }
    Ok(s)
}

/// Sets, replaces or removes an attribute of the root element (or of its first `child_tag` child)
/// of the standalone element text `s`, using exact byte ranges.
fn set_attr_at(
    s: &str,
    child_tag: Option<&str>,
    attr: &str,
    value: Option<&str>,
) -> Result<String> {
    let doc = parse_doc(s)?;
    let root = doc.root_element();
    let node = match child_tag {
        None => Some(root),
        Some(t) => root
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == t),
    };
    let Some(node) = node else {
        return Ok(s.to_owned());
    };
    match (node.attribute_node(attr), value) {
        (Some(a), Some(v)) => Ok(splice(s, a.range_value(), &xml_escape_attr(v))),
        (Some(a), None) => {
            let r = a.range();
            let b = s.as_bytes();
            let mut st = r.start;
            while st > 0 && b[st - 1].is_ascii_whitespace() {
                st -= 1;
            }
            Ok(splice(s, st..r.end, ""))
        }
        (None, Some(v)) => {
            let start = node.range().start;
            let rest = &s[start + 1..];
            let qlen = rest
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .unwrap_or(rest.len());
            let pos = start + 1 + qlen;
            Ok(splice(
                s,
                pos..pos,
                &format!(" {attr}=\"{}\"", xml_escape_attr(v)),
            ))
        }
        (None, None) => Ok(s.to_owned()),
    }
}

/// Replaces, removes or inserts (in `comment`, `attribute`, `variableInit`, other order) a direct
/// child element of the standalone `<variables>` element text `s`.
fn set_child<F: Fn(roxmltree::Node) -> bool>(
    s: &str,
    tag: &str,
    matches: F,
    new_xml: Option<String>,
) -> Result<String> {
    const ORDER: [&str; 3] = ["comment", "attribute", "variableInit"];
    let doc = parse_doc(s)?;
    let root = doc.root_element();
    let existing = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == tag && matches(*c));
    match (existing, new_xml) {
        (Some(e), Some(x)) => Ok(splice(s, e.range(), &x)),
        (Some(e), None) => Ok(splice(s, expand_removal(s, &e.range()), "")),
        (None, None) => Ok(s.to_owned()),
        (None, Some(x)) => {
            let rank = |n: &str| ORDER.iter().position(|t| *t == n).unwrap_or(ORDER.len());
            let new_rank = rank(tag);
            let prev = root
                .children()
                .rfind(|c| c.is_element() && rank(c.tag_name().name()) <= new_rank);
            if let Some(p) = prev {
                let end = p.range().end;
                Ok(splice(s, end..end, &fit_eol(s, &format!("\n\t\t\t{x}"))))
            } else if let Some(first) = root.children().find(|c| c.is_element()) {
                let start = first.range().start;
                Ok(splice(
                    s,
                    start..start,
                    &fit_eol(s, &format!("{x}\n\t\t\t")),
                ))
            } else {
                let (range, text) = append_child_edit(s, root, &x, "\t\t");
                Ok(splice(s, range, &text))
            }
        }
    }
}

fn remove_root_child_by_attr(xml: &str, tag: &str, attr: &str, expected: &str) -> Result<String> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    for child in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == tag)
    {
        if child
            .attribute(attr)
            .is_some_and(|v| v.eq_ignore_ascii_case(expected))
        {
            return Ok(splice(xml, expand_removal(xml, &child.range()), ""));
        }
    }
    Err(Error::invalid(format!(
        "<{tag} {attr}=\"{expected}\"> not found"
    )))
}

fn ensure_task_section_desc(xml: &str, task: &str, section: &str) -> Result<String> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    let tasks: Vec<roxmltree::Node> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "taskDesc")
        .collect();
    for &node in &tasks {
        if node
            .attribute("task")
            .is_some_and(|t| t.eq_ignore_ascii_case(task))
        {
            let already = node.children().any(|c| {
                c.is_element()
                    && c.tag_name().name() == "sectionDesc"
                    && c.attribute("name")
                        .is_some_and(|n| n.eq_ignore_ascii_case(section))
            });
            if already {
                return Ok(xml.to_owned());
            }
            let order = node
                .children()
                .filter_map(|c| c.attribute("SectionOrder")?.trim().parse::<u32>().ok())
                .max()
                .map(|last| format!(" SectionOrder=\"{}\"", last.saturating_add(1)))
                .unwrap_or_default();
            let desc = format!(
                "<sectionDesc name=\"{}\"{order}/>",
                xml_escape_attr(section)
            );
            let indent = line_indent(xml, node.range().start);
            let (range, text) = append_child_edit(xml, node, &desc, indent);
            return Ok(splice(xml, range, &text));
        }
    }
    // Without its entry in the task, Control Expert never runs the section and
    // says nothing. A partial file with no task at all has nowhere to put it.
    if tasks.is_empty() {
        return Ok(xml.to_owned());
    }
    let names: Vec<&str> = tasks.iter().filter_map(|t| t.attribute("task")).collect();
    Err(Error::invalid(format!(
        "Task `{task}` does not exist in this project; its tasks are {}",
        names.join(", ")
    )))
}

fn replace_section_source(
    xml: &str,
    section_name: &str,
    source_tag: &str,
    new_source: &str,
) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    for prog in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "program")
    {
        let matches = prog.children().any(|c| {
            c.is_element()
                && c.tag_name().name() == "identProgram"
                && c.attribute("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case(section_name))
        });
        if !matches {
            continue;
        }
        if let Some(src) = prog
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == source_tag)
        {
            let r = src.range();
            let replacement = format!(
                "<{source_tag}>{}</{source_tag}>",
                xml_escape_text(new_source)
            );
            let mut out = String::with_capacity(xml.len() + replacement.len());
            out.push_str(&xml[..r.start]);
            out.push_str(&replacement);
            out.push_str(&xml[r.end..]);
            return Ok(out);
        }
    }
    Err(Error::invalid(format!(
        "Section `{section_name}` with <{source_tag}> not found"
    )))
}

fn remove_section_node(xml: &str, section_name: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    for prog in root.children().filter(|n| {
        n.is_element()
            && matches!(
                n.tag_name().name(),
                "program" | "SFCProgram" | "LL984Program"
            )
    }) {
        let matches = prog.children().any(|c| {
            c.is_element()
                && c.tag_name().name() == "identProgram"
                && c.attribute("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case(section_name))
        });
        if matches {
            return Ok(splice(xml, expand_removal(xml, &prog.range()), ""));
        }
    }
    Err(Error::invalid(format!(
        "Section `{section_name}` not found"
    )))
}

fn remove_task_section_desc(xml: &str, section_name: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let ranges: Vec<Range<usize>> = doc
        .root_element()
        .descendants()
        .filter(|n| {
            n.is_element()
                && matches!(n.tag_name().name(), "sectionDesc" | "SRDesc")
                && n.attribute("name")
                    .is_some_and(|s| s.eq_ignore_ascii_case(section_name))
        })
        .map(|n| n.range())
        .collect();
    let edits: Vec<(Range<usize>, String)> = ranges
        .iter()
        .map(|r| (expand_removal(xml, r), String::new()))
        .collect();
    Ok(apply_edits(xml, edits))
}

/// `<attribute name="Alias" value="..."/>` of a structure or array element: the
/// value is the name of the variable mapped onto that element.
fn is_alias(node: roxmltree::Node) -> bool {
    node.tag_name().name() == "attribute"
        && node
            .attribute("name")
            .is_some_and(|n| n.eq_ignore_ascii_case("Alias"))
        && node
            .parent()
            .is_some_and(|p| p.tag_name().name() == "instanceElementDesc")
}

/// What else holds the variable besides the logic: an element that has it as
/// alias, or the hardware module whose Device DDT it is.
fn structural_owner(xml: &str, name: &str) -> Result<Option<String>> {
    let doc = parse_doc(xml)?;
    let is = |v: Option<&str>| v.is_some_and(|v| v.eq_ignore_ascii_case(name));
    Ok(doc.root_element().descendants().find_map(|n| {
        if is_alias(n) && is(n.attribute("value")) {
            let owner = n
                .ancestors()
                .find(|a| a.tag_name().name() == "variables")
                .and_then(|a| a.attribute("name"))
                .unwrap_or("another variable");
            Some(format!("it is the alias of an element of `{owner}`"))
        } else if n.tag_name().name() == "deviceDDT" && is(n.attribute("implInstName")) {
            Some("it is the Device DDT of a hardware module".to_owned())
        } else {
            None
        }
    }))
}

/// Attributes holding global-variable references, per element tag.
fn reference_attrs_for(tag: &str) -> &'static [&'static str] {
    match tag {
        "inputVariable" | "outputVariable" => &["effectiveParameter"],
        "contact" => &["contactVariableName", "transVarName"],
        "coil" => &["coilVariableName", "transVarName"],
        "elementDescription" | "varAnim" | "varPilot" => &["name"],
        "FFBBlock" => &["instanceName", "execAfter"],
        "sectionDesc" | "SRDesc" | "PouProgramDesc" => &["activationCondition"],
        "deviceDDT" => &["implInstName"],
        "linkSource" | "linkDestination" => &["parentObjectName"],
        _ => &[],
    }
}

/// Rewrites identifier references inside `<STSource>`, `<ILSource>`, FBD/LD attributes,
/// animation tables, and `<IOScreen>` variable bindings. Content of `<FBSource>` (DFB definitions)
/// is skipped because DFB locals/parameters live in their own scope.
fn rewrite_variable_references(xml: &str, old_name: &str, new_name: &str) -> Result<String> {
    let doc = parse_doc(xml)?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();

    for node in doc.root_element().descendants().filter(|n| n.is_element()) {
        if node
            .ancestors()
            .any(|a| a.is_element() && a.tag_name().name() == "FBSource")
        {
            continue;
        }
        let tag = node.tag_name().name();
        match tag {
            "STSource" | "ILSource" | "expression" | "statement" | "variableName" | "tVariable"
            | "varName" => {
                // Rewrite only the element content (raw text, CDATA sections and everything after
                // XML comments) so the open/close tags and attributes stay byte-identical.
                if let Some(content) = element_content_range(xml, node) {
                    let raw = &xml[content.clone()];
                    let rewritten = rewrite_raw_content(raw, &|text| {
                        replace_ident_case_insensitive(text, old_name, new_name)
                    });
                    if rewritten != raw {
                        edits.push((content, rewritten));
                    }
                }
            }
            _ => {
                let attrs = if is_alias(node) {
                    &["value"][..]
                } else {
                    reference_attrs_for(tag)
                };
                for attr_name in attrs {
                    let Some(attr) = node.attribute_node(*attr_name) else {
                        continue;
                    };
                    let val = attr.value();
                    let replaced = replace_ident_case_insensitive(val, old_name, new_name);
                    if replaced != val {
                        edits.push((attr.range_value(), xml_escape_attr(&replaced)));
                    }
                }
            }
        }
    }

    Ok(apply_edits(xml, edits))
}

/// Byte range between the end of the start tag and the start of the end tag (`None` for
/// self-closing elements).
fn element_content_range(xml: &str, node: roxmltree::Node) -> Option<Range<usize>> {
    let r = node.range();
    let tag_text = &xml[r.clone()];
    if tag_text.ends_with("/>") {
        return None;
    }
    let search_from = node
        .attributes()
        .map(|a| a.range().end)
        .max()
        .unwrap_or_else(|| {
            let rest = &tag_text[1..];
            r.start
                + 1
                + rest
                    .find(|c: char| c.is_whitespace() || c == '>')
                    .unwrap_or(rest.len())
        });
    let open_end = search_from + xml[search_from..r.end].find('>')? + 1;
    let close_start = r.start + tag_text.rfind("</")?;
    (open_end <= close_start).then_some(open_end..close_start)
}

fn decode_xml_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let decoded = rest.find(';').and_then(|end| {
            let ent = &rest[1..end];
            let ch = match ent {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => ent.strip_prefix('#').and_then(|n| {
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => n.parse::<u32>().ok(),
                    };
                    code.and_then(char::from_u32)
                }),
            };
            ch.map(|c| (c, end + 1))
        });
        match decoded {
            Some((c, consumed)) => {
                out.push(c);
                rest = &rest[consumed..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Applies `f` to the text of raw element content, segment by segment: character data is
/// entity-decoded, rewritten and re-escaped (only when changed), CDATA sections are rewritten
/// verbatim, and XML comments / processing instructions are copied untouched.
fn rewrite_raw_content(raw: &str, f: &dyn Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    let text_segment = |seg: &str, out: &mut String| {
        let decoded = decode_xml_entities(seg);
        let replaced = f(&decoded);
        if replaced == decoded {
            out.push_str(seg);
        } else {
            out.push_str(&xml_escape_text(&replaced));
        }
    };
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            text_segment(rest, &mut out);
            break;
        };
        text_segment(&rest[..lt], &mut out);
        rest = &rest[lt..];
        let (open, close) = if rest.starts_with("<!--") {
            ("<!--", "-->")
        } else if rest.starts_with("<![CDATA[") {
            ("<![CDATA[", "]]>")
        } else if rest.starts_with("<?") {
            ("<?", "?>")
        } else {
            // Unexpected child element: leave the remainder untouched.
            out.push_str(rest);
            break;
        };
        let body_start = open.len();
        let Some(end_rel) = rest[body_start..].find(close) else {
            out.push_str(rest);
            break;
        };
        let body_end = body_start + end_rel;
        out.push_str(open);
        if open == "<![CDATA[" {
            out.push_str(&f(&rest[body_start..body_end]));
        } else {
            out.push_str(&rest[body_start..body_end]);
        }
        out.push_str(close);
        rest = &rest[body_end + close.len()..];
    }
    out
}

/// Applies non-overlapping `(range, replacement)` edits (in any order) to `xml`.
fn apply_edits(xml: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = xml.to_owned();
    for (r, repl) in edits {
        out.replace_range(r, &repl);
    }
    out
}

fn prev_non_ws(bytes: &[u8], mut i: usize) -> Option<usize> {
    while i > 0 {
        i -= 1;
        if !bytes[i].is_ascii_whitespace() {
            return Some(i);
        }
    }
    None
}

fn next_non_ws(bytes: &[u8], mut i: usize) -> Option<usize> {
    while i < bytes.len() {
        if !bytes[i].is_ascii_whitespace() {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `rec.Field` / `rec . Field` (but not the `..` of an array range such as `0..Size`).
fn is_field_access(bytes: &[u8], start: usize) -> bool {
    match prev_non_ws(bytes, start) {
        Some(p) if bytes[p] == b'.' => !(p > 0 && bytes[p - 1] == b'.'),
        _ => false,
    }
}

/// Formal parameter in a call: `FB(Name := x)`, `FB(a, Name := x)` or `FB(Name => y)`.
fn is_formal_parameter(bytes: &[u8], start: usize, end: usize) -> bool {
    let Some(n) = next_non_ws(bytes, end) else {
        return false;
    };
    let arrow = bytes[n] == b'=' && bytes.get(n + 1) == Some(&b'>');
    let assign = bytes[n] == b':' && bytes.get(n + 1) == Some(&b'=');
    if !(arrow || assign) {
        return false;
    }
    prev_non_ws(bytes, start).is_some_and(|p| bytes[p] == b'(' || bytes[p] == b',')
}

/// Replaces whole-word identifier occurrences (case-insensitive) while respecting ST comments and
/// strings, record field accesses (`s.Name`, `s . Name`) and call formal parameters (`Name :=`).
fn replace_ident_case_insensitive(src: &str, old: &str, new_name: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // Preserve (* ... *) comments
        if bytes[i] == b'(' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            let mut depth = 1usize;
            i += 2;
            while i < len && depth > 0 {
                if bytes[i] == b'(' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b')' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push_str(&src[start..i]);
            continue;
        }
        // Preserve // line comments
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        // Preserve string literals
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'$' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&src[start..i.min(len)]);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let tok = &src[start..i];
            if tok.eq_ignore_ascii_case(old)
                && !is_field_access(bytes, start)
                && !is_formal_parameter(bytes, start, i)
            {
                out.push_str(new_name);
            } else {
                out.push_str(tok);
            }
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn render_anim_table_xml(
    name: &str,
    fm_id: Option<&str>,
    comment: Option<&str>,
    elements: &[String],
    existing_elements: &[super::model::AnimTableElement],
    proj: &ProjectDoc,
) -> Result<String> {
    let mut xml = format!("\t<animationTable name=\"{}\"", xml_escape_attr(name));
    if let Some(fm) = fm_id.filter(|s| !s.trim().is_empty()) {
        xml.push_str(&format!(" FMId=\"{}\"", xml_escape_attr(fm)));
    }
    let has_children = comment.is_some() || !elements.is_empty();
    if !has_children {
        xml.push_str("/>\n");
        return Ok(xml);
    }
    xml.push_str(">\n");
    if let Some(c) = comment {
        xml.push_str(&format!("\t\t<comment>{}</comment>\n", xml_escape_text(c)));
    }
    for raw_el in elements {
        let el = raw_el.trim();
        if el.is_empty() {
            return Err(Error::invalid(
                "Animation table element name cannot be empty",
            ));
        }
        let prev = existing_elements
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(el));
        let type_name = prev.and_then(|e| e.type_name.as_deref()).or_else(|| {
            proj.variables
                .iter()
                .find(|v| v.name.eq_ignore_ascii_case(el))
                .map(|v| v.type_name.as_str())
        });
        let display_base = prev.and_then(|e| e.display_base.as_deref());

        xml.push_str(&format!(
            "\t\t<elementDescription name=\"{}\"",
            xml_escape_attr(el)
        ));
        if let Some(ty) = type_name {
            xml.push_str(&format!(" typeName=\"{}\"", xml_escape_attr(ty)));
        }
        if let Some(base) = display_base {
            xml.push_str(&format!(" displayBase=\"{}\"", xml_escape_attr(base)));
        }
        xml.push_str("/>\n");
    }
    xml.push_str("\t</animationTable>\n");
    Ok(xml)
}

fn replace_root_child_by_attr(
    xml: &str,
    tag: &str,
    attr: &str,
    expected: &str,
    replacement: &str,
) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    for child in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == tag)
    {
        if child
            .attribute(attr)
            .is_some_and(|v| v.eq_ignore_ascii_case(expected))
        {
            let r = child.range();
            let clean = replacement.trim_start_matches('\t').trim_end_matches('\n');
            let mut out = String::with_capacity(xml.len() + clean.len());
            out.push_str(&xml[..r.start]);
            out.push_str(clean);
            out.push_str(&xml[r.end..]);
            return Ok(out);
        }
    }
    Err(Error::invalid(format!(
        "<{tag} {attr}=\"{expected}\"> not found"
    )))
}

fn replace_dfb_section_source(
    xml: &str,
    dfb_name: &str,
    section_name: &str,
    source_tag: &str,
    new_source: &str,
) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    for fb in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "FBSource")
    {
        let fb_matches = fb
            .attribute("nameOfFBType")
            .is_some_and(|n| n.eq_ignore_ascii_case(dfb_name));
        if !fb_matches {
            continue;
        }
        for prog in fb
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "FBProgram")
        {
            let prog_name = prog.attribute("name").unwrap_or(dfb_name);
            if !prog_name.eq_ignore_ascii_case(section_name) {
                continue;
            }
            if let Some(src) = prog
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == source_tag)
            {
                let r = src.range();
                let replacement = format!(
                    "<{source_tag}>{}</{source_tag}>",
                    xml_escape_text(new_source)
                );
                let mut out = String::with_capacity(xml.len() + replacement.len());
                out.push_str(&xml[..r.start]);
                out.push_str(&replacement);
                out.push_str(&xml[r.end..]);
                return Ok(out);
            }
        }
    }
    Err(Error::invalid(format!(
        "DFB `{dfb_name}` section `{section_name}` with <{source_tag}> not found"
    )))
}

fn resolve_optional_screen(proj: &ProjectDoc, screen: Option<&str>) -> Result<Option<String>> {
    let Some(name) = screen.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let existing = proj
        .screens
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let names: Vec<&str> = proj.screens.iter().map(|s| s.name.as_str()).collect();
            let sug = format_suggestions(name, names);
            Error::invalid(format!("Screen `{name}` not found{sug}"))
        })?;
    Ok(Some(existing.name.clone()))
}

fn collect_matching_screens<'a, 'i>(
    root: roxmltree::Node<'a, 'i>,
    target_screen: Option<&str>,
) -> Vec<roxmltree::Node<'a, 'i>> {
    let mut screens = Vec::new();
    for io_screen in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "IOScreen")
    {
        for child in io_screen.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "screen" => screens.push(child),
                "family" => {
                    for s in child
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "screen")
                    {
                        screens.push(s);
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(target) = target_screen {
        screens.retain(|s| {
            s.attribute("name")
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        });
    }
    screens
}

fn replace_screen_text(
    xml: &str,
    target_screen: Option<&str>,
    from: &str,
    to: &str,
) -> Result<(String, usize)> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();

    for screen in collect_matching_screens(doc.root_element(), target_screen) {
        for obj in screen
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "object")
        {
            let Some(attr) = obj.attribute_node("description") else {
                continue;
            };
            let orig = attr.value();
            let updated = replace_desc_text_segments(orig, from, to);
            if updated != orig {
                edits.push((attr.range_value(), xml_escape_attr(&updated)));
            }
        }
    }

    let count = edits.len();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = xml.to_owned();
    for (r, repl) in edits {
        out.replace_range(r, &repl);
    }
    Ok((out, count))
}

/// Replaces `from` with `to` in the text segments (after the first `|`) of an `<object description="...">`,
/// leaving the leading coordinate geometry segment and pure numeric parameter segments untouched.
fn replace_desc_text_segments(desc: &str, from: &str, to: &str) -> String {
    let mut parts = desc.split('|');
    let Some(head) = parts.next() else {
        return desc.to_owned();
    };
    let mut rebuilt = String::with_capacity(desc.len());
    rebuilt.push_str(head);
    for seg in parts {
        rebuilt.push('|');
        let is_pure_numeric = seg.is_empty()
            || seg
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-' || c == ' ');
        if is_pure_numeric {
            rebuilt.push_str(seg);
        } else {
            rebuilt.push_str(&seg.replace(from, to));
        }
    }
    rebuilt
}

fn rebind_screen_variable(
    xml: &str,
    target_screen: Option<&str>,
    from: &str,
    to: &str,
) -> Result<(String, usize)> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();

    for screen in collect_matching_screens(doc.root_element(), target_screen) {
        for node in screen
            .descendants()
            .filter(|n| n.is_element() && matches!(n.tag_name().name(), "varAnim" | "varPilot"))
        {
            let Some(attr) = node.attribute_node("name") else {
                continue;
            };
            let orig = attr.value();
            let updated = rebind_var_expr(orig, from, to);
            if updated != orig {
                edits.push((attr.range_value(), xml_escape_attr(&updated)));
            }
        }
    }

    let count = edits.len();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = xml.to_owned();
    for (r, repl) in edits {
        out.replace_range(r, &repl);
    }
    Ok((out, count))
}

fn rebind_var_expr(expr: &str, from: &str, to: &str) -> String {
    if expr.eq_ignore_ascii_case(from) {
        return to.to_owned();
    }
    if from.contains(['.', '[']) {
        if expr.len() > from.len()
            && expr
                .get(..from.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(from))
        {
            let rest = &expr[from.len()..];
            if rest.starts_with('.') || rest.starts_with('[') {
                return format!("{to}{rest}");
            }
        }
        return expr.to_owned();
    }
    replace_ident_case_insensitive(expr, from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<FBSource nameOfFBType="FB_PumpCtrl" version="0.01">
		<inputParameters>
			<variables name="StartCmd" typeName="BOOL"/>
		</inputParameters>
		<outputParameters>
			<variables name="Running" typeName="BOOL"/>
		</outputParameters>
		<FBProgram name="Main">
			<STSource>Running := StartCmd;</STSource>
		</FBProgram>
		<FBProgram name="LegacyIL">
			<ILSource>LD StartCmd
ST Running</ILSource>
		</FBProgram>
	</FBSource>
	<dataBlock>
		<variables name="Pump1_Cmd" typeName="BOOL"/>
		<variables name="Pump2_Cmd" typeName="BOOL"/>
		<variables name="Tank_Level" typeName="REAL"/>
	</dataBlock>
	<animationTable name="AT_Pumps" FMId="FM_1">
		<comment>Pump table</comment>
		<elementDescription name="Pump1_Cmd" typeName="BOOL" displayBase="10"/>
	</animationTable>
	<IOScreen version="V1.0">
		<screen name="MainHMI" screenX="800" screenY="600">
			<object objectID="9" description="20 30 140 80 0|Start Pump|">
				<varPilot name="Pump1_Cmd" typeName="BOOL" description="toggle"/>
			</object>
			<object objectID="10" description="100 50 220 100 0|Level|">
				<varAnim name="Tank_Level" typeName="REAL" description="display"/>
			</object>
		</screen>
		<family name="SubScreens">
			<screen name="AuxHMI" screenX="800" screenY="600">
				<object objectID="9" description="10 10 100 50 0|Start Pump|">
					<varPilot name="Pump1_Cmd" typeName="BOOL" description="Start Pump"/>
				</object>
			</screen>
		</family>
	</IOScreen>
</FEFExchangeFile>
"#;

    #[test]
    fn anim_table_add_update_delete_roundtrip() {
        let (xml1, ch1) = apply_anim_table_ops(
            TEST_XEF,
            &[AnimTableEditOp::Add {
                name: "AT_Tank".into(),
                comment: Some("Tank signals".into()),
                elements: vec!["Tank_Level".into(), "Pump2_Cmd".into()],
            }],
        )
        .unwrap();
        assert_eq!(ch1.len(), 1);
        let doc1 = parse_xml(&xml1).unwrap();
        assert_eq!(doc1.animation_tables.len(), 2);
        let added = doc1
            .animation_tables
            .iter()
            .find(|t| t.name == "AT_Tank")
            .unwrap();
        assert_eq!(added.comment.as_deref(), Some("Tank signals"));
        assert_eq!(added.elements.len(), 2);
        assert_eq!(added.elements[0].type_name.as_deref(), Some("REAL"));

        let (xml2, _) = apply_anim_table_ops(
            &xml1,
            &[
                AnimTableEditOp::Update {
                    name: "AT_Pumps".into(),
                    elements: vec!["Pump1_Cmd".into(), "Pump2_Cmd".into()],
                },
                AnimTableEditOp::Delete {
                    name: "AT_Tank".into(),
                },
            ],
        )
        .unwrap();
        let doc2 = parse_xml(&xml2).unwrap();
        assert_eq!(doc2.animation_tables.len(), 1);
        let pumps = &doc2.animation_tables[0];
        assert_eq!(pumps.name, "AT_Pumps");
        assert_eq!(pumps.fm_id.as_deref(), Some("FM_1"));
        assert_eq!(pumps.comment.as_deref(), Some("Pump table"));
        assert_eq!(pumps.elements.len(), 2);
        assert_eq!(pumps.elements[0].display_base.as_deref(), Some("10"));
        assert_eq!(pumps.elements[1].type_name.as_deref(), Some("BOOL"));
    }

    #[test]
    fn dfb_section_updates_st_and_il() {
        let (xml, changes) = apply_dfb_section_ops(
            TEST_XEF,
            &[
                DfbSectionEditOp::Update {
                    dfb: "FB_PumpCtrl".into(),
                    section: "Main".into(),
                    source: "Running := StartCmd AND TRUE;".into(),
                },
                DfbSectionEditOp::Update {
                    dfb: "fb_pumpctrl".into(),
                    section: "legacyil".into(),
                    source: "LDN StartCmd\nST Running".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(changes.len(), 2);
        let doc = parse_xml(&xml).unwrap();
        let dfb = &doc.dfbs[0];
        assert_eq!(
            dfb.sections[0].source.as_deref(),
            Some("Running := StartCmd AND TRUE;")
        );
        assert_eq!(
            dfb.sections[1].source.as_deref(),
            Some("LDN StartCmd\nST Running")
        );
    }

    #[test]
    fn screen_replace_text_and_rebind_variable() {
        let (xml1, _) = apply_screen_ops(
            TEST_XEF,
            &[
                ScreenEditOp::ReplaceText {
                    screen: Some("MainHMI".into()),
                    from: "Start Pump".into(),
                    to: "Run Pump 1".into(),
                },
                ScreenEditOp::RebindVariable {
                    screen: Some("MainHMI".into()),
                    from: "Pump1_Cmd".into(),
                    to: "Pump2_Cmd".into(),
                },
            ],
        )
        .unwrap();
        let doc1 = parse_xml(&xml1).unwrap();
        let main = doc1.screens.iter().find(|s| s.name == "MainHMI").unwrap();
        assert_eq!(main.objects[0].texts, vec!["Run Pump 1"]);
        assert_eq!(main.objects[0].x, Some(20));
        assert_eq!(main.objects[0].links[0].name, "Pump2_Cmd");
        // AuxHMI untouched when scoped to MainHMI
        let aux = doc1.screens.iter().find(|s| s.name == "AuxHMI").unwrap();
        assert_eq!(aux.objects[0].texts, vec!["Start Pump"]);
        assert_eq!(aux.objects[0].links[0].name, "Pump1_Cmd");

        // Unscoped updates family-nested AuxHMI too without touching child varPilot description
        let (xml2, _) = apply_screen_ops(
            &xml1,
            &[
                ScreenEditOp::ReplaceText {
                    screen: None,
                    from: "Start Pump".into(),
                    to: "Run Aux".into(),
                },
                ScreenEditOp::RebindVariable {
                    screen: None,
                    from: "Pump1_Cmd".into(),
                    to: "Pump2_Cmd".into(),
                },
            ],
        )
        .unwrap();
        let doc2 = parse_xml(&xml2).unwrap();
        let aux2 = doc2.screens.iter().find(|s| s.name == "AuxHMI").unwrap();
        assert_eq!(aux2.objects[0].texts, vec!["Run Aux"]);
        assert_eq!(aux2.objects[0].links[0].name, "Pump2_Cmd");
        assert_eq!(
            aux2.objects[0].links[0].description.as_deref(),
            Some("Start Pump")
        );
    }

    #[test]
    fn batch_step_deserializes_new_variants() {
        let json = r#"[
            {"step": "anim_tables", "operations": [{"op": "add", "name": "AT_New", "elements": ["Pump1_Cmd"]}]},
            {"step": "dfb_sections", "operations": [{"op": "update", "dfb": "FB_PumpCtrl", "section": "Main", "source": "Running := FALSE;"}]},
            {"step": "screens", "operations": [{"op": "replace_text", "from": "Start", "to": "Go"}, {"op": "rebind_variable", "screen": "MainHMI", "from": "Pump1_Cmd", "to": "Pump2_Cmd"}]}
        ]"#;
        let steps: Vec<BatchStep> = serde_json::from_str(json).unwrap();
        assert_eq!(steps.len(), 3);
    }
}
