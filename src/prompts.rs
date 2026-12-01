//! Reusable MCP prompts for common EcoStruxure Control Expert workflows.

use rmcp::ErrorData as McpError;
use rmcp::model::{
    GetPromptRequestParams, GetPromptResult, JsonObject, ListPromptsResult, Prompt, PromptArgument,
    PromptMessage, Role,
};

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

pub fn list_prompts() -> ListPromptsResult {
    let prompts = vec![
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
        Prompt::new(
            "document_plc_project",
            Some("Generate complete Markdown technical documentation for a Control Expert .XEF/.ZEF project."),
            Some(vec![
                arg("path", "Absolute path to the .XEF or .ZEF file.", true),
                arg(
                    "output_path",
                    "Optional .md file path where the documentation should be saved.",
                    false,
                ),
            ]),
        )
        .with_title("Document PLC project"),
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
        Prompt::new(
            "analyze_section_logic",
            Some("Deep-dive review of a PLC program section (ST/FBD/LD/SFC): logic, ST lint diagnostics, variable reads/writes, and side effects."),
            Some(vec![
                arg("path", "Absolute path to the .XEF or .ZEF file.", true),
                arg("section", "Name of the section to analyze.", true),
            ]),
        )
        .with_title("Analyze section logic"),
        Prompt::new(
            "refactor_variable",
            Some("Safely preview and atomically rename a PLC variable across all sections, animation tables, and screens using ce_xef_rename_preview and ce_xef_batch."),
            Some(vec![
                arg("path", "Absolute path to the .XEF or .ZEF file.", true),
                arg("old_name", "Current variable name.", true),
                arg("new_name", "New IEC 61131-3 variable name.", true),
            ]),
        )
        .with_title("Refactor PLC variable"),
    ];
    ListPromptsResult::with_all_items(prompts)
}

pub fn get_prompt(request: &GetPromptRequestParams) -> Result<GetPromptResult, McpError> {
    let args = request.arguments.as_ref();
    let result = match request.name.as_str() {
        "audit_plc_project" => {
            let path = req_arg(args, "path")?;
            let text = format!(
                "Perform a complete offline technical audit of the Control Expert project at `{path}`.\n\n\
                 Follow these steps in order without launching Control Expert:\n\
                 1. Run `ce_xef_overview` with `path: \"{path}\"` to inspect CPU/hardware, comms, tasks, sections, variables, DDTs, DFBs, and screens.\n\
                 2. Run `ce_xef_validate` with `path: \"{path}\"`, `include_st_lint: true`, `include_unused: false` to find errors, `%MW/%MD/%MF` memory overlaps, broken references, and ST syntax issues.\n\
                 3. Run `ce_xef_cross_references` with `path: \"{path}\"`, `only_broken: true` to inspect any broken variable links.\n\
                 4. Run `ce_xef_unused_audit` with `path: \"{path}\"` to list unused variables, DDTs, DFBs, and empty sections.\n\
                 5. Present findings grouped by severity (Error / Warning / Recommendation) with exact locations and concrete fixes."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Offline static audit of a Control Expert project")
        }
        "document_plc_project" => {
            let path = req_arg(args, "path")?;
            let output_path = opt_arg(args, "output_path");
            let save_hint = match output_path.as_deref() {
                Some(out) => {
                    format!("with `save_to: \"{out}\"` to write the Markdown directly to disk")
                }
                None => {
                    "inline (or propose a `save_to` path next to the file if the project is large)"
                        .to_owned()
                }
            };
            let text = format!(
                "Generate complete technical documentation for the Control Expert project at `{path}`.\n\n\
                 Steps:\n\
                 1. Run `ce_xef_doc_export` with `path: \"{path}\"`, `include_xrefs: true`, `include_validation: true`, {save_hint}.\n\
                 2. Run `ce_xef_overview` with `path: \"{path}\"` to include an executive summary of hardware, tasks, variables, DDTs, DFBs, and screens.\n\
                 3. Summarize key architecture highlights, validation status, and the saved file path if written to disk."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Markdown technical documentation generation for a PLC project")
        }
        "review_io_and_addresses" => {
            let path = req_arg(args, "path")?;
            let text = format!(
                "Review hardware configuration, communication networks, and located memory/I/O addresses in `{path}`.\n\n\
                 Steps:\n\
                 1. Run `ce_xef_hardware` with `path: \"{path}\"` to list PLC CPU, rack/slot modules, and Ethernet/Modbus networks.\n\
                 2. Run `ce_xef_variables` with `path: \"{path}\"`, `has_address: true`, `limit: 100` (paginate if truncated) to list all located variables (`%I`, `%Q`, `%M`, `%MW`, `%MD`, `%MF`).\n\
                 3. Run `ce_xef_validate` with `path: \"{path}\"` to identify address duplicates (`CE1030`) and 32-bit word overlaps (`CE1032`).\n\
                 4. Deliver an organized I/O & memory map table highlighting any collisions, gaps, or undocumented addresses."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Hardware and %I/%Q/%M/%MW/%MD/%MF address audit")
        }
        "analyze_section_logic" => {
            let path = req_arg(args, "path")?;
            let section = req_arg(args, "section")?;
            let text = format!(
                "Analyze the logic of section `{section}` in `{path}`.\n\n\
                 Steps:\n\
                 1. Run `ce_xef_section_read` with `path: \"{path}\"`, `name: \"{section}\"` to retrieve the full section source/blocks/rungs.\n\
                 2. If it is ST, run `ce_xef_st_lint` with `path: \"{path}\"`, `section: \"{section}\"` to check syntax and constant writes.\n\
                 3. Use `ce_xef_variable_lookup` and `ce_xef_dfbs` for key variables and DFBs used in `{section}` to confirm types, addresses, and initial values.\n\
                 4. Explain the control logic step by step, list inputs/outputs/side effects, and flag any edge cases or safety concerns."
            );
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("Logic review of a PLC program section")
        }
        "refactor_variable" => {
            let path = req_arg(args, "path")?;
            let old_name = req_arg(args, "old_name")?;
            let new_name = req_arg(args, "new_name")?;
            let text = format!(
                "Safely rename PLC variable `{old_name}` to `{new_name}` in `{path}`.\n\n\
                 Steps:\n\
                 1. Run `ce_xef_rename_preview` with `path: \"{path}\"`, `old_name: \"{old_name}\"`, `new_name: \"{new_name}\"` to verify IEC identifier validity, collisions, and every affected section/table/screen.\n\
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
