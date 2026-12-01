//! Reusable MCP prompts for common EcoStruxure Control Expert workflows.
//!
//! Prompts adapt dynamically to the server's active enabled tool set and
//! `--read-only` mode so disabled tools are never advertised or referenced.

use rmcp::ErrorData as McpError;
use rmcp::model::{
    GetPromptRequestParams, GetPromptResult, JsonObject, ListPromptsResult, Prompt, PromptArgument,
    PromptMessage, Role,
};
use std::collections::HashSet;

fn arg(name: &str, description: &str, required: bool) -> PromptArgument {
    PromptArgument::new(name)
        .with_description(description)
        .with_required(required)
}

fn req_arg(args: Option<&JsonObject>, key: &str) -> Result<String, McpError> {
    let val = args
        .and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match val {
        Some(s) => Ok(s.to_owned()),
        None => Err(McpError::invalid_params(
            format!("missing required argument '{key}'"),
            None,
        )),
    }
}

fn opt_arg(args: Option<&JsonObject>, key: &str) -> Option<String> {
    args.and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// JSON-escapes a user-supplied string for safe interpolation inside JSON-like tool snippets.
fn json_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{}\"", s.replace('"', "\\\"")))
}

/// Default full tool set used by the legacy zero-arg [`list_prompts`] / [`get_prompt`] helpers.
fn default_full_tools() -> HashSet<String> {
    [
        "ce_xef_overview",
        "ce_xef_hardware",
        "ce_xef_variables",
        "ce_xef_variable_lookup",
        "ce_xef_dfbs",
        "ce_xef_section_read",
        "ce_xef_st_lint",
        "ce_xef_cross_references",
        "ce_xef_unused_audit",
        "ce_xef_rename_preview",
        "ce_xef_validate",
        "ce_xef_doc_export",
        "ce_xef_batch",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

pub fn list_prompts() -> ListPromptsResult {
    list_prompts_for_tools(&default_full_tools(), false)
}

pub fn list_prompts_for_tools(
    enabled_tools: &HashSet<String>,
    read_only: bool,
) -> ListPromptsResult {
    let mut prompts = Vec::new();

    if enabled_tools.contains("ce_xef_overview") && enabled_tools.contains("ce_xef_validate") {
        prompts.push(
            Prompt::new(
                "audit_plc_project",
                Some("Audit a Control Expert .XEF/.ZEF project offline: overview, static validation, memory overlap check, ST lint, cross-references, and unused audit."),
                Some(vec![arg(
                    "path",
                    "Absolute path to the .XEF, .ZEF, or .XSY file to audit.",
                    true,
                )]),
            )
            .with_title("Audit PLC project"),
        );
    }

    if enabled_tools.contains("ce_xef_doc_export") && enabled_tools.contains("ce_xef_overview") {
        let mut doc_args = vec![arg("path", "Absolute path to the .XEF or .ZEF file.", true)];
        if !read_only {
            doc_args.push(arg(
                "output_path",
                "Optional .md file path where the documentation should be saved.",
                false,
            ));
        }
        prompts.push(
            Prompt::new(
                "document_plc_project",
                Some("Generate complete Markdown technical documentation for a Control Expert .XEF/.ZEF project."),
                Some(doc_args),
            )
            .with_title("Document PLC project"),
        );
    }

    if enabled_tools.contains("ce_xef_variables")
        && enabled_tools.contains("ce_xef_validate")
        && (enabled_tools.contains("ce_xef_hardware") || enabled_tools.contains("ce_xef_overview"))
    {
        prompts.push(
            Prompt::new(
                "review_io_and_addresses",
                Some("Audit hardware rack modules, communication networks, and %I/%Q/%M/%MW/%MD/%MF addressing in a .XEF/.ZEF project."),
                Some(vec![arg(
                    "path",
                    "Absolute path to the .XEF or .ZEF file.",
                    true,
                )]),
            )
            .with_title("Review I/O and memory addresses"),
        );
    }

    if enabled_tools.contains("ce_xef_section_read") {
        prompts.push(
            Prompt::new(
                "analyze_section_logic",
                Some("Deep-dive review of a PLC program section (ST/FBD/LD/SFC): logic, ST lint diagnostics, variable reads/writes, and side effects."),
                Some(vec![
                    arg("path", "Absolute path to the .XEF or .ZEF file.", true),
                    arg("section", "Name of the section to analyze.", true),
                ]),
            )
            .with_title("Analyze section logic"),
        );
    }

    if !read_only && enabled_tools.contains("ce_xef_batch") {
        let desc = if enabled_tools.contains("ce_xef_rename_preview") {
            "Safely preview and atomically rename a PLC variable across all sections, animation tables, and screens using ce_xef_rename_preview and ce_xef_batch."
        } else {
            "Safely preview and atomically rename a PLC variable across all sections, animation tables, and screens using ce_xef_cross_references and ce_xef_batch."
        };
        prompts.push(
            Prompt::new(
                "refactor_variable",
                Some(desc),
                Some(vec![
                    arg("path", "Absolute path to the .XEF or .ZEF file.", true),
                    arg("old_name", "Current variable name.", true),
                    arg("new_name", "New IEC 61131-3 variable name.", true),
                ]),
            )
            .with_title("Refactor PLC variable"),
        );
    }

    ListPromptsResult::with_all_items(prompts)
}

pub fn get_prompt(request: &GetPromptRequestParams) -> Result<GetPromptResult, McpError> {
    get_prompt_for_tools(request, &default_full_tools(), false)
}

pub fn get_prompt_for_tools(
    request: &GetPromptRequestParams,
    enabled_tools: &HashSet<String>,
    read_only: bool,
) -> Result<GetPromptResult, McpError> {
    let args = request.arguments.as_ref();
    let result = match request.name.as_str() {
        "audit_plc_project" => {
            if !enabled_tools.contains("ce_xef_overview")
                || !enabled_tools.contains("ce_xef_validate")
            {
                return Err(McpError::invalid_params(
                    "prompt 'audit_plc_project' is unavailable in the active tool profile",
                    None,
                ));
            }
            let path = req_arg(args, "path")?;
            let qpath = json_quote(&path);
            let mut steps = vec![
                format!(
                    "1. Run `ce_xef_overview` with `path: {qpath}` to inspect CPU/hardware, comms, tasks, sections, variables, DDTs, DFBs, and screens."
                ),
                format!(
                    "2. Run `ce_xef_validate` with `path: {qpath}`, `include_st_lint: true`, `include_unused: false` to find errors, `%MW/%MD/%MF` memory overlaps, broken references, and ST syntax issues."
                ),
            ];
            let mut next_num = 3;
            if enabled_tools.contains("ce_xef_cross_references") {
                steps.push(format!(
                    "{next_num}. Run `ce_xef_cross_references` with `path: {qpath}`, `only_broken: true` to inspect any broken variable links."
                ));
                next_num += 1;
            }
            if enabled_tools.contains("ce_xef_unused_audit") {
                steps.push(format!(
                    "{next_num}. Run `ce_xef_unused_audit` with `path: {qpath}` to list unused variables, DDTs, DFBs, and empty sections."
                ));
                next_num += 1;
            } else if enabled_tools.contains("ce_xef_cross_references") {
                steps.push(format!(
                    "{next_num}. Run `ce_xef_cross_references` with `path: {qpath}`, `only_unused: true` to list unused variables."
                ));
                next_num += 1;
            }
            steps.push(format!(
                "{next_num}. Present findings grouped by severity (Error / Warning / Recommendation) with exact locations and concrete fixes."
            ));
            let text = format!(
                "Perform a complete offline technical audit of the Control Expert project at `{path}`.\n\n\
                 Follow these steps in order without launching Control Expert:\n{}",
                steps.join("\n")
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Offline static audit of a Control Expert project")
        }
        "document_plc_project" => {
            if !enabled_tools.contains("ce_xef_doc_export")
                || !enabled_tools.contains("ce_xef_overview")
            {
                return Err(McpError::invalid_params(
                    "prompt 'document_plc_project' is unavailable in the active tool profile",
                    None,
                ));
            }
            let path = req_arg(args, "path")?;
            let qpath = json_quote(&path);
            let output_path = opt_arg(args, "output_path");
            let save_hint = if read_only {
                "inline (do not pass `save_to` because the server is running in `--read-only` mode)"
                    .to_owned()
            } else {
                match output_path.as_deref() {
                    Some(out) => {
                        let qout = json_quote(out);
                        format!("with `save_to: {qout}` to write the Markdown directly to disk")
                    }
                    None => {
                        "inline (or propose a `save_to` path next to the file if the project is large)"
                            .to_owned()
                    }
                }
            };
            let text = format!(
                "Generate complete technical documentation for the Control Expert project at `{path}`.\n\n\
                 Steps:\n\
                 1. Run `ce_xef_doc_export` with `path: {qpath}`, `include_xrefs: true`, `include_validation: true`, {save_hint}.\n\
                 2. Run `ce_xef_overview` with `path: {qpath}` to include an executive summary of hardware, tasks, variables, DDTs, DFBs, and screens.\n\
                 3. Summarize key architecture highlights, validation status, and the saved file path if written to disk."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Markdown technical documentation generation for a PLC project")
        }
        "review_io_and_addresses" => {
            if !enabled_tools.contains("ce_xef_variables")
                || !enabled_tools.contains("ce_xef_validate")
            {
                return Err(McpError::invalid_params(
                    "prompt 'review_io_and_addresses' is unavailable in the active tool profile",
                    None,
                ));
            }
            let path = req_arg(args, "path")?;
            let qpath = json_quote(&path);
            let hw_step = if enabled_tools.contains("ce_xef_hardware") {
                format!(
                    "1. Run `ce_xef_hardware` with `path: {qpath}` to list PLC CPU, rack/slot modules, and Ethernet/Modbus networks."
                )
            } else {
                format!(
                    "1. Run `ce_xef_overview` with `path: {qpath}` to inspect PLC CPU, hardware modules, and Ethernet/Modbus networks."
                )
            };
            let text = format!(
                "Review hardware configuration, communication networks, and located memory/I/O addresses in `{path}`.\n\n\
                 Steps:\n\
                 {hw_step}\n\
                 2. Run `ce_xef_variables` with `path: {qpath}`, `has_address: true`, `limit: 100` (paginate if truncated) to list all located variables (`%I`, `%Q`, `%M`, `%MW`, `%MD`, `%MF`).\n\
                 3. Run `ce_xef_validate` with `path: {qpath}` to identify address duplicates (`CE1030`) and 32-bit word overlaps (`CE1032`).\n\
                 4. Deliver an organized I/O & memory map table highlighting any collisions, gaps, or undocumented addresses."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Hardware and %I/%Q/%M/%MW/%MD/%MF address audit")
        }
        "analyze_section_logic" => {
            if !enabled_tools.contains("ce_xef_section_read") {
                return Err(McpError::invalid_params(
                    "prompt 'analyze_section_logic' is unavailable in the active tool profile",
                    None,
                ));
            }
            let path = req_arg(args, "path")?;
            let section = req_arg(args, "section")?;
            let qpath = json_quote(&path);
            let qsection = json_quote(&section);
            let mut steps = vec![format!(
                "1. Run `ce_xef_section_read` with `path: {qpath}`, `name: {qsection}` to retrieve the full section source/blocks/rungs."
            )];
            let mut next_num = 2;
            if enabled_tools.contains("ce_xef_st_lint") {
                steps.push(format!(
                    "{next_num}. If it is ST, run `ce_xef_st_lint` with `path: {qpath}`, `section: {qsection}` to check syntax and constant writes."
                ));
                next_num += 1;
            } else if enabled_tools.contains("ce_xef_validate") {
                steps.push(format!(
                    "{next_num}. Run `ce_xef_validate` with `path: {qpath}`, `include_st_lint: true` to check ST syntax, constant writes, and broken references."
                ));
                next_num += 1;
            }
            if enabled_tools.contains("ce_xef_variable_lookup")
                && enabled_tools.contains("ce_xef_dfbs")
            {
                steps.push(format!(
                    "{next_num}. Use `ce_xef_variable_lookup` and `ce_xef_dfbs` for key variables and DFBs used in `{section}` to confirm types, addresses, and initial values."
                ));
                next_num += 1;
            } else if enabled_tools.contains("ce_xef_variables")
                && enabled_tools.contains("ce_xef_cross_references")
            {
                steps.push(format!(
                    "{next_num}. Use `ce_xef_variables` and `ce_xef_cross_references` for key variables used in `{section}` to confirm types, addresses, and read/write usage."
                ));
                next_num += 1;
            }
            steps.push(format!(
                "{next_num}. Explain the control logic step by step, list inputs/outputs/side effects, and flag any edge cases or safety concerns."
            ));
            let text = format!(
                "Analyze the logic of section `{section}` in `{path}`.\n\n\
                 Steps:\n{}",
                steps.join("\n")
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Logic review of a PLC program section")
        }
        "refactor_variable" => {
            if read_only || !enabled_tools.contains("ce_xef_batch") {
                return Err(McpError::invalid_params(
                    "prompt 'refactor_variable' is unavailable because mutating tools are disabled",
                    None,
                ));
            }
            let path = req_arg(args, "path")?;
            let old_name = req_arg(args, "old_name")?;
            let new_name = req_arg(args, "new_name")?;
            let qpath = json_quote(&path);
            let qold = json_quote(&old_name);
            let qnew = json_quote(&new_name);
            let step1 = if enabled_tools.contains("ce_xef_rename_preview") {
                format!(
                    "1. Run `ce_xef_rename_preview` with `path: {qpath}`, `old_name: {qold}`, `new_name: {qnew}` to verify IEC identifier validity, collisions, and every affected section/table/screen."
                )
            } else {
                format!(
                    "1. Run `ce_xef_cross_references` with `path: {qpath}`, `variable: {qold}` and `ce_xef_variables` with `text: {qnew}` to inspect all affected usage sites and verify there is no name collision."
                )
            };
            let text = format!(
                "Safely rename PLC variable `{old_name}` to `{new_name}` in `{path}`.\n\n\
                 Steps:\n\
                 {step1}\n\
                 2. If clean, preview the change with `ce_xef_batch` using `dry_run: true`, `validate_after: true`, and a `variables` step with `op: \"rename\"`, `update_references: true`.\n\
                 3. Confirm the `validation_diff` shows zero regressions before applying without `dry_run` (or writing to a `save_as` path)."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Safe variable rename workflow with impact preview")
        }
        other => {
            return Err(McpError::invalid_params(
                format!("unknown prompt: {other}"),
                None,
            ));
        }
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value, json};

    fn args_obj(v: Value) -> Option<JsonObject> {
        match v {
            Value::Object(m) => Some(m),
            _ => Some(Map::new()),
        }
    }

    #[test]
    fn lists_and_renders_all_five_prompts() {
        let listed = list_prompts();
        let names: Vec<&str> = listed.prompts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "audit_plc_project",
                "document_plc_project",
                "review_io_and_addresses",
                "analyze_section_logic",
                "refactor_variable"
            ]
        );
        let mut req = GetPromptRequestParams::new("audit_plc_project");
        req.arguments = args_obj(json!({"path": "C:\\proj\\Plant.xef"}));
        let res = get_prompt(&req).expect("prompt ok");
        let txt = res.messages[0].content.as_text().unwrap().text.as_str();
        assert!(txt.contains("ce_xef_overview"));

        assert!(get_prompt(&GetPromptRequestParams::new("nope")).is_err());
        assert!(get_prompt(&GetPromptRequestParams::new("audit_plc_project")).is_err());
    }
}
