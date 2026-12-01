//! Pure-Rust offline XML/ZEF editor, CSV import/export, and atomic multi-step batch engine.

use super::model::ProjectDoc;
use super::parse::{load_xml_from_path, parse_file, parse_xml};
use super::st_lint::is_valid_iec_identifier;
use super::validate::{ValidateOptions, ValidationDiff, diff_validations, validate_project};
use super::xref::build_cross_references;
use crate::config::check_write_allowed;
use crate::error::{Error, Result};
use crate::suggest::format_suggestions;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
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
                        "`{name}` is not a valid IEC 61131-3 identifier"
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
                let new_type = type_name
                    .as_deref()
                    .unwrap_or(&existing.type_name)
                    .to_owned();
                let new_addr = match address {
                    Some(opt) => opt.clone(),
                    None => existing.topological_address.clone(),
                };
                let new_comment = match comment {
                    Some(opt) => opt.clone(),
                    None => existing.comment.clone(),
                };
                let new_init = match initial_value {
                    Some(opt) => opt.clone(),
                    None => existing.initial_value.clone(),
                };
                let mut attrs = existing.attributes.clone();
                if let Some(c) = is_constant {
                    if *c {
                        attrs.insert("IsConstant".into(), "-1".into());
                    } else {
                        attrs.remove("IsConstant");
                    }
                }
                let snippet = render_variable_xml(
                    &existing.name,
                    &new_type,
                    new_addr.as_deref(),
                    new_comment.as_deref(),
                    new_init.as_deref(),
                    &attrs,
                );
                current = replace_variable_node(&current, &existing.name, &snippet)?;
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
                }
                current = replace_variable_node(&current, &existing.name, "")?;
                changes.push(format!("Deleted variable `{}`", existing.name));
            }
            VariableEditOp::Rename {
                name,
                new_name,
                update_references,
            } => {
                if !is_valid_iec_identifier(new_name) {
                    return Err(Error::invalid(format!(
                        "`{new_name}` is not a valid IEC 61131-3 identifier"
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
                let snippet = render_variable_xml(
                    new_name,
                    &existing.type_name,
                    existing.topological_address.as_deref(),
                    existing.comment.as_deref(),
                    existing.initial_value.as_deref(),
                    &existing.attributes,
                );
                current = replace_variable_node(&current, &existing.name, &snippet)?;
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
                        "`{new_name}` is not a valid IEC 61131-3 identifier"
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
                let snippet = render_variable_xml(
                    new_name,
                    &existing.type_name,
                    address
                        .as_deref()
                        .or(existing.topological_address.as_deref()),
                    comment.as_deref().or(existing.comment.as_deref()),
                    initial_value
                        .as_deref()
                        .or(existing.initial_value.as_deref()),
                    &existing.attributes,
                );
                current = insert_into_data_block(&current, &snippet)?;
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
                        "`{name}` is not a valid IEC 61131-3 identifier"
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
                current = insert_before_closing_root(&current, &block)?;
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
                        "`{name}` is not a valid IEC 61131-3 section name"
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
                current = insert_before_closing_root(&current, &prog)?;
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
                current = insert_before_closing_root(&current, &block)?;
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

/// Parses CSV rows (`Name,Type,Address,InitialValue,Constant,Comment` or semicolon-separated) into `VariableEditOp`s.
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
    let mut ops = Vec::new();
    let mut first = true;
    for (line_no, raw_line) in csv_text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let sep = if line.contains(';') && !line.contains(',') {
            ';'
        } else {
            ','
        };
        let cols = split_csv_line(line, sep);
        if first {
            first = false;
            if cols.first().is_some_and(|h| {
                h.eq_ignore_ascii_case("name") || h.eq_ignore_ascii_case("variable")
            }) {
                continue;
            }
        }
        if cols.len() < 2 {
            return Err(Error::invalid(format!(
                "CSV line {} requires at least Name and Type columns",
                line_no + 1
            )));
        }
        let name = cols[0].trim().to_owned();
        let type_name = cols[1].trim().to_owned();
        let address = cols
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let init = cols
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let is_const = cols
            .get(4)
            .is_some_and(|s| matches!(s.trim(), "1" | "-1" | "true" | "TRUE" | "yes"));
        let comment = cols
            .get(5)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if existing_upper.contains(&name.to_ascii_uppercase()) {
            if replace_existing {
                ops.push(VariableEditOp::Set {
                    name,
                    type_name: Some(type_name),
                    address: Some(address),
                    comment: Some(comment),
                    initial_value: Some(init),
                    is_constant: Some(is_const),
                });
            }
        } else {
            ops.push(VariableEditOp::Add {
                name,
                type_name,
                address,
                comment,
                initial_value: init,
                is_constant: is_const,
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

fn split_csv_line(line: &str, sep: char) -> Vec<String> {
    let mut cols = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == sep {
            cols.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    cols.push(cur);
    cols
}

/// Atomically writes XML (or repacked `.ZEF` preserving extra DTM/FDT entries), verifies roundtrip parse, and renames.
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

    let write_res = if dest_is_zef {
        write_zef_file(source_path, &tmp_path, new_xml, from_zef, zef_xml_entry)
    } else {
        std::fs::write(&tmp_path, new_xml.as_bytes()).map_err(|e| {
            Error::new(
                "file_error",
                format!("Could not write temporary file {}: {e}", tmp_path.display()),
            )
        })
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

    // On Windows std::fs::rename fails if target exists; remove target only after tmp verified.
    if dest_path.exists() {
        if let Err(e) = std::fs::rename(&tmp_path, dest_path) {
            // Fallback: copy + replace safely
            let copy_res = std::fs::copy(&tmp_path, dest_path);
            let _ = std::fs::remove_file(&tmp_path);
            copy_res.map_err(|e2| {
                Error::new(
                    "file_error",
                    format!(
                        "Could not replace {} ({e}; fallback failed: {e2})",
                        dest_path.display()
                    ),
                )
            })?;
        }
    } else {
        std::fs::rename(&tmp_path, dest_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            Error::new(
                "file_error",
                format!("Could not rename to {}: {e}", dest_path.display()),
            )
        })?;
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
    writer
        .start_file(xml_name, opts)
        .map_err(|e| Error::new("file_error", format!("ZEF write error: {e}")))?;
    writer
        .write_all(new_xml.as_bytes())
        .map_err(|e| Error::new("file_error", format!("ZEF write error: {e}")))?;

    if from_zef
        && let Ok(src_bytes) = std::fs::read(source_path)
        && let Ok(mut src_archive) = zip::ZipArchive::new(std::io::Cursor::new(src_bytes))
    {
        for i in 0..src_archive.len() {
            if let Ok(mut entry) = src_archive.by_index(i) {
                if entry.name() == xml_name {
                    continue;
                }
                let name = entry.name().to_owned();
                let mut buf = Vec::new();
                if entry.read_to_end(&mut buf).is_ok() {
                    writer
                        .start_file(&name, opts)
                        .map_err(|e| Error::new("file_error", format!("ZEF copy error: {e}")))?;
                    writer
                        .write_all(&buf)
                        .map_err(|e| Error::new("file_error", format!("ZEF copy error: {e}")))?;
                }
            }
        }
    }

    writer
        .finish()
        .map_err(|e| Error::new("file_error", format!("ZEF finalize error: {e}")))?;
    Ok(())
}

// ---------- Low-level structural XML splice helpers ----------

fn insert_into_data_block(xml: &str, snippet: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    if let Some(db) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "dataBlock")
    {
        let range = db.range();
        let slice = &xml[range.clone()];
        if let Some(close_pos) = slice.rfind("</dataBlock>") {
            let insert_at = range.start + close_pos;
            let mut out = String::with_capacity(xml.len() + snippet.len());
            out.push_str(&xml[..insert_at]);
            out.push_str(snippet);
            out.push_str(&xml[insert_at..]);
            return Ok(out);
        }
        // Self-closing <dataBlock/>
        let expanded = format!("<dataBlock>\n{snippet}\t</dataBlock>");
        let mut out = String::with_capacity(xml.len() + expanded.len());
        out.push_str(&xml[..range.start]);
        out.push_str(&expanded);
        out.push_str(&xml[range.end..]);
        return Ok(out);
    }
    let block = format!("\t<dataBlock>\n{snippet}\t</dataBlock>\n");
    insert_before_closing_root(xml, &block)
}

fn replace_variable_node(xml: &str, name: &str, replacement: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    for db in root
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
                let range = v.range();
                let mut out = String::with_capacity(xml.len() + replacement.len());
                out.push_str(&xml[..range.start]);
                out.push_str(replacement.trim_end_matches('\n'));
                out.push_str(&xml[range.end..]);
                return Ok(out);
            }
        }
    }
    Err(Error::invalid(format!(
        "Variable node `{name}` not found in <dataBlock>"
    )))
}

fn insert_before_closing_root(xml: &str, snippet: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    let close_tag = format!("</{}>", root.tag_name().name());
    let pos = xml
        .rfind(&close_tag)
        .ok_or_else(|| Error::new("invalid_xef", format!("Missing closing {close_tag}")))?;
    let mut out = String::with_capacity(xml.len() + snippet.len());
    out.push_str(&xml[..pos]);
    out.push_str(snippet);
    out.push_str(&xml[pos..]);
    Ok(out)
}

fn remove_root_child_by_attr(xml: &str, tag: &str, attr: &str, expected: &str) -> Result<String> {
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
            let mut out = String::with_capacity(xml.len());
            out.push_str(&xml[..r.start]);
            out.push_str(&xml[r.end..]);
            return Ok(out);
        }
    }
    Err(Error::invalid(format!(
        "<{tag} {attr}=\"{expected}\"> not found"
    )))
}

fn ensure_task_section_desc(xml: &str, task: &str, section: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let root = doc.root_element();
    for node in root.descendants().filter(|n| n.is_element()) {
        if node.tag_name().name() == "taskDesc"
            && node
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
            let r = node.range();
            let slice = &xml[r.clone()];
            let desc = format!(
                "\t\t\t<sectionDesc name=\"{}\"/>\n",
                xml_escape_attr(section)
            );
            if let Some(close) = slice.rfind("</taskDesc>") {
                let pos = r.start + close;
                let mut out = String::with_capacity(xml.len() + desc.len());
                out.push_str(&xml[..pos]);
                out.push_str(&desc);
                out.push_str(&xml[pos..]);
                return Ok(out);
            }
        }
    }
    Ok(xml.to_owned())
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
            let r = prog.range();
            let mut out = String::with_capacity(xml.len());
            out.push_str(&xml[..r.start]);
            out.push_str(&xml[r.end..]);
            return Ok(out);
        }
    }
    Err(Error::invalid(format!(
        "Section `{section_name}` not found"
    )))
}

fn remove_task_section_desc(xml: &str, section_name: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let mut ranges: Vec<std::ops::Range<usize>> = doc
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
    ranges.sort_by_key(|r| std::cmp::Reverse(r.start));
    let mut out = xml.to_owned();
    for r in ranges {
        out.replace_range(r, "");
    }
    Ok(out)
}

/// Rewrites identifier references inside `<STSource>`, `<ILSource>`, FBD/LD attributes,
/// animation tables, and `<IOScreen>` variable bindings.
fn rewrite_variable_references(xml: &str, old_name: &str, new_name: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::new("invalid_xef", format!("XML error: {e}")))?;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();

    for node in doc.root_element().descendants().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "STSource" | "ILSource" | "expression" | "statement" => {
                if let Some(text) = node.text() {
                    let replaced = replace_ident_case_insensitive(text, old_name, new_name);
                    if replaced != text {
                        let tag = node.tag_name().name();
                        edits.push((
                            node.range(),
                            format!("<{tag}>{}</{tag}>", xml_escape_text(&replaced)),
                        ));
                    }
                }
            }
            "inputVariable" | "outputVariable" | "contact" | "coil" | "elementDescription"
            | "varAnim" | "varPilot" => {
                let slice = &xml[node.range()];
                let mut updated = slice.to_owned();
                for attr in [
                    "effectiveParameter",
                    "contactVariableName",
                    "coilVariableName",
                    "name",
                ] {
                    if let Some(val) = node.attribute(attr) {
                        let replaced = replace_ident_case_insensitive(val, old_name, new_name);
                        if replaced != val {
                            let from = format!("{attr}=\"{}\"", xml_escape_attr(val));
                            let to = format!("{attr}=\"{}\"", xml_escape_attr(&replaced));
                            updated = updated.replacen(&from, &to, 1);
                        }
                    }
                }
                if updated != slice {
                    edits.push((node.range(), updated));
                }
            }
            _ => {}
        }
    }

    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = xml.to_owned();
    for (r, repl) in edits {
        out.replace_range(r, &repl);
    }
    Ok(out)
}

/// Replaces whole-word identifier occurrences (case-insensitive) while respecting ST comments and strings.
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
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let prev_is_dot = i > 0 && bytes[i - 1] == b'.';
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let tok = &src[start..i];
            if !prev_is_dot && tok.eq_ignore_ascii_case(old) {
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
