//! MCP resources (reference guides) to keep tool descriptions and instructions compact.

use crate::{config::ToolProfile, error::ErrorCode};
use rmcp::ErrorData as McpError;
use rmcp::model::{
    ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate,
};

struct Guide {
    uri: &'static str,
    name: &'static str,
    title: &'static str,
    description: &'static str,
    requires_com: bool,
    content: &'static str,
}

const GUIDES: &[Guide] = &[
    Guide {
        uri: "ce://guide/offline-xef",
        name: "offline-xef",
        title: "Offline .XEF / .ZEF / .XSY / .XFM tools guide",
        description: "Fast pure-Rust offline inspection, ST linting, cross-references, static validation, diff, docs, CSV, and atomic batch editing without launching Control Expert.",
        requires_com: false,
        content: r#"# Offline Control Expert Tools (.XEF / .ZEF / .XSY / .XFM)

All `ce_xef_*` and `ce_screens_inspect` / `ce_screens_render` tools run in pure Rust in milliseconds — **without starting Control Expert or using COM**, backed by an mtime/size-keyed in-memory cache (`XefCache`).
They support `.XEF` (full project XML), `.ZEF` (ZIP archive with `.xef` + DTM files preserved on write), `.XSY` (variables), `.XVM`, `.XFM` (functional modules & screens), `.XDD`, `.XDB`, `.XST`/`.XBD`/`.XLD`/`.XTB`.

## Recommended Read Workflow
1. **`ce_xef_overview`**: Orient yourself in 1 call (PLC CPU/modules, Ethernet/comms networks, counts of variables/DDTs/DFBs/tasks/sections/screens, languages).
2. **`ce_xef_hardware`**: Inspect racks, slots, module part numbers, and communication networks.
3. **`ce_xef_variables`** / **`ce_xef_variable_lookup`**: Search/paginate variables with filters (`text`, `type_name`, `address`, `has_address`, `is_constant`, `limit`, `offset`).
4. **`ce_xef_ddts`** / **`ce_xef_dfbs`**: Inspect Derived Data Types and Derived Function Blocks (pins, locals, and internal code).
5. **`ce_xef_sections`** / **`ce_xef_section_read`**: List tasks & sections, then read ST/IL source, FBD blocks+links, LD rungs+contacts/coils, or SFC steps+actions/transitions.

## Auditing, Linting, Cross-References & Validation
- **`ce_xef_validate`**: Fast static pre-build checker detecting invalid IEC identifiers, duplicate names (case-insensitive), `%MW`/`%MD`/`%MF` memory word overlaps, broken variable references across ST/FBD/LD/SFC/animation tables/screens, missing task sections, broken `FMId`s, and ST syntax/constant-write errors.
- **`ce_xef_validate_diff`**: Compares validation results between two `.XEF`/`.ZEF` files (`added`, `resolved`, `regression`).
- **`ce_xef_xsd_validate`**: Validates `.XEF`/`.ZEF`/`.XFM`/`.XSY`/`.XDD`/`.XDB` XML against the official Control Expert `.xsd` schemas in `<install_dir>\SrcXmlSchema\` (auto-discovered on Windows, or override via `schema_dir`).
- **`ce_xef_st_lint`**: Lints all ST sections in a file, a specific section, or a standalone ST `code` snippet.
- **`ce_xef_cross_references`**: Maps reads/writes/calls across ST/FBD/LD/SFC/animation tables/screens, plus `only_unused` and `only_broken`.
- **`ce_xef_unused_audit`**: Lists unused variables, unused DDTs, unused DFBs, and empty sections.
- **`ce_xef_rename_preview`**: Previews identifier validity, collisions, and every affected container before renaming a variable.

## Atomic Offline Editing, Diff, CSV & Documentation
- **`ce_xef_batch`**: Executes multiple steps (`variables`, `ddts`, `sections`, `anim_tables`, `dfb_sections`, `screens`) atomically in memory — including animation table CRUD, DFB internal ST/IL section updates, and `<IOScreen>` text replacement/variable rebinding. Optionally validates with `validate_after: true` (`fail_on_validation_errors: true` rolls back on any new error), verifies full roundtrip parse, and writes atomically to disk. Always test complex edits with `dry_run: true` first.
- **`ce_xef_variables_csv`**: Exports variables to CSV or bulk-imports CSV into a `.XEF`/`.ZEF`/`.XSY` file (`replace_existing`, `dry_run`, `save_as`, `overwrite`).
- **`ce_xef_diff`**: Semantic comparison between two `.XEF`/`.ZEF` files (`summary_only: true` for quick triage).
- **`ce_xef_doc_export`**: Generates Markdown technical documentation (with optional `save_to` so large docs don't consume context tokens).
"#,
    },
    Guide {
        uri: "ce://guide/com-automation",
        name: "com-automation",
        title: "COM / UDE automation guide (Control Expert)",
        description: "Multi-version profile selection, headless COM sessions, high-level ce_project_* wrappers, catalog discovery, handles, VARIANT/enum encoding, and lifecycle cleanup.",
        requires_com: true,
        content: r#"# Control Expert COM / UDE Automation Guide

## Multi-Version Profile Architecture
- Start with `--ce-version auto|<x.y>` (default: `auto`, e.g. `--ce-version 15.1`):
  - `auto` inspects locally installed Control Expert versions and selects the highest matching registered profile (`profile_match: "exact"`). If no matching local installation is present, it falls back to the default profile (`profile_match: "offline_fallback"`) so pure-Rust offline `.XEF`/`.ZEF` workflows still run cleanly.
  - Passing an explicit `<x.y>` version (such as `--ce-version 15.1`) strictly selects that registered profile and fails fast with `unsupported_version` if unknown.
- Each version profile encapsulates its `(major, minor)` runtime version check, COM broker ProgID, default install directory, and embedded API catalog without modifying the MCP server or COM transport. Call `ce_info` to view `supported_versions`, `selected_version`, and `profile_match`.

## High-Level Session Workflow (Preferred)
1. Call `ce_probe` to verify the installed Control Expert `pserver.dll` against the selected profile.
2. Start a headless session: `ce_session_start({"file_path": "C:\\path\\MyProject.stu"})` (or `{}` for an empty application). Returns `application.$object` and `broker.$object`.
3. Use high-level wrappers (they manage and release all intermediate COM handles automatically):
   - **`ce_project_info`**: One-call summary of the open project (name, file path, version, build state, signature, counts).
   - **`ce_project_export_xef`**: Exports the live `.STU` project to `.XEF` and returns its offline executive overview — immediately unlocking all millisecond `ce_xef_*` analysis tools!
   - **`ce_project_analyze`**: Runs `IProject.Analyze` (always allowed by policy) and reads build state.
   - **`ce_project_save`**: Saves via `IProject.Save` or `IProject.SaveAs`.
   - **`ce_viewer_open`**: Opens a read-only HMI R/O view of the agent's headless session on user request.
4. Always call **`ce_reset`** in a cleanup step when finished so Control Expert can release COM references cleanly.

## Low-Level Catalog-Driven COM Calls
1. **`ce_api_search`** / **`ce_catalog_list`**: Discover exact operation IDs (`library.interface.member:method|get|put|putref`).
2. **`ce_api_describe`** / **`ce_enum_describe`**: Inspect exact argument names, directions, optionals, and execution policy before calling.
3. **`ce_api_call`**: Invoke on any retained `$object` handle.
   - Pass handles as `{"$object": "ce:..."}`.
   - Omit `[out]` parameters (allocated automatically and returned in `outputs`).
   - For typed enum params, pass symbolic names; for `VARIANT` params (like `ITasks.Item`), pass the numeric value from `ce_enum_describe` (e.g. `4` for `PSR_MAST_TASK`).
   - Explicit VARIANT tags: `{"$variant":"bytes|array|empty|null|missing|i2|i4|ui4|i8|r8","value":...}`.
4. If an open takes long, call **`ce_runtime_status`** (bypasses the COM queue) — never launch a second open concurrently.
"#,
    },
    Guide {
        uri: "ce://guide/screens-and-policy",
        name: "screens-and-policy",
        title: "Operator screens and execution policy guide",
        description: "Offline SVG rendering and inspection of <IOScreen>, safe roundtrip XFM replacement, CE_MCP_ALLOW_* policy controls, and diagnostic/error code reference.",
        requires_com: false,
        content: r#"# Operator Screens & Execution Policy

## Operator Screens (`<IOScreen>`)
Control Expert has no COM API for operator screens; they travel as `<IOScreen>` XML inside `.XFM` and `.XEF`/`.ZEF` files.

### Offline Inspection, Visual SVG & Multimodal PNG Rendering
- **`ce_screens_inspect`**: Parses `<IOScreen>` from any `.XFM`, `.XEF`, or `.ZEF` without COM, decoding object geometry, widget types, text labels, and linked `varAnim`/`varPilot` variables.
- **`ce_screens_render`**: Renders any screen to SVG 1.1 with widget bounding boxes, captions, linked variable titles, and automatic `layout_issues` (`out_of_bounds`, `overlap`). Use `save_svg` or `save_png` to write vector/raster outputs to disk, or `include_image: true` to return a rasterized PNG inline as a multimodal MCP image block (omitting raw SVG unless `include_svg: true`).

### Safe Online Replacement (`ce_screens_export` / `ce_screens_import`)
- Keep operator screens in a dedicated top-level screens-only functional module (e.g. `HMI_SCREENS`).
- `ce_screens_export` writes `.XFM` and checks `importable`.
- `ce_screens_import` backs up the existing module, verifies both backup and incoming `.XFM` hold only screens, deletes and re-imports (restoring backup on failure), re-exports to verify exact match, and saves only with `save: true`. Always test with `dry_run: true` first.

## Execution Policy (`CE_MCP_ALLOW_*`)
Policy is locked at MCP startup and cannot be changed by tools:
- `CE_MCP_ALLOW_BUILD=1`: unlocks `Build` / `BuildAll` (`Analyze` is always allowed).
- `CE_MCP_ALLOW_PLC_CONNECTION=1`: unlocks non-simulator PLC connections (simulator connections are always allowed).
- `CE_MCP_ALLOW_PLC_WRITE=1`: unlocks PLC transfers/run/stop commands to non-simulator targets (simulator writes are allowed after live verification).
- `CE_MCP_ALLOW_SECURITY_ADMIN=1`: unlocks `UnitySecurityServer` / `CsConfigMgr` and password-checking APIs.
- `CE_MCP_ALLOW_PRIVATE_APIS=1`: unlocks `private` / `internal` / `tests` categories.
- Process termination (`KillProcess`, `ExitPServer`) and editable UI viewers (`HMI R/W`) are **always blocked**.

## Error & Diagnostic Codes
Read `ce://guide/codes` (alias: `ce://guide/policy-and-errors`) via `resources/read` for the complete MCP error-code table and Control Expert static validation / ST-lint diagnostic code catalog (`CE1001`–`CE4001`).
"#,
    },
];

/// Dynamic reference guide for all MCP error codes and Control Expert validation/ST-lint codes.
pub fn render_codes_and_policy_guide() -> String {
    let mut md = String::from(
        "# Control Expert MCP Error, Validation & ST-Lint Code Reference\n\n\
         ## Static Validation & ST-Lint Codes (`CE1001`–`CE4001`)\n\n\
         | Code | Area | Severity | Meaning |\n\
         | --- | --- | --- | --- |\n\
         | `CE1001` | Identifiers | Error | Invalid IEC 61131-3 identifier on a DDT or DFB name |\n\
         | `CE1002` | Identifiers | Error | Invalid IEC 61131-3 identifier on a variable name |\n\
         | `CE1010` | Identifiers | Error | Case-insensitive duplicate name (DDT, DFB, variable, or section) |\n\
         | `CE1020` | Types | Error | Unknown or undefined data type referenced by a variable or DDT/DFB field |\n\
         | `CE1030` | Memory | Error | Exact duplicate topological address (`%I`, `%Q`, `%M`, `%MW`, `%MD`, `%MF`) |\n\
         | `CE1031` | Memory | Warning | Malformed or unrecognized topological address syntax |\n\
         | `CE1032` | Memory | Error | Overlapping 32-bit/16-bit `%MW`/`%MD`/`%MF` memory word allocation |\n\
         | `CE2001` | ST Lint | Error | Unterminated ST comment (`(* ... *)`) |\n\
         | `CE2002` | ST Lint | Error | Unterminated ST string literal |\n\
         | `CE2003` | ST Lint | Error | Unbalanced or mismatched ST control block (`IF`/`FOR`/`WHILE`/`CASE`/`REPEAT`/`END_*`) |\n\
         | `CE2004` | ST Lint | Error | Write assignment (`:=` or `=>`) to a constant (`IsConstant=-1`) variable |\n\
         | `CE2005` | ST / Program | Warning/Error | Undeclared or broken variable reference in program logic |\n\
         | `CE2010` | Tasks | Error | Task schedule references a section that does not exist in `<program>` |\n\
         | `CE2011` | Tasks | Warning | Program section is not scheduled in any task (`MAST`, `FAST`, `AUX*`, `SAFE`) |\n\
         | `CE3001` | Animation Tables | Warning | Broken variable reference inside an animation table |\n\
         | `CE3010` | Operator Screens | Warning | Broken `varAnim`/`varPilot` variable reference inside an `<IOScreen>` |\n\
         | `CE3020` | Functional Modules | Warning | Missing or broken `FMId` reference |\n\
         | `CE4001` | Audit | Info/Warning | Unused variable detected (when `include_unused: true`) |\n\n\
         ## MCP Error Codes (`error.code`)\n\n\
         | Code | Actionable Recovery Hint |\n\
         | --- | --- |\n",
    );
    for &code in ErrorCode::ALL {
        md.push_str(&format!("| `{}` | {} |\n", code.as_str(), code.hint()));
    }
    md.push_str(
        "\n## Runtime Environment Knobs\n\
         - `CE_MCP_ALLOW_BUILD=1`, `CE_MCP_ALLOW_PLC_CONNECTION=1`, `CE_MCP_ALLOW_PLC_WRITE=1`, `CE_MCP_ALLOW_SECURITY_ADMIN=1`, `CE_MCP_ALLOW_PRIVATE_APIS=1`\n\
         - `CE_MCP_PROTECT`, `CE_MCP_ALLOW_ROOTS`, `CE_MCP_READ_ONLY=1`\n\
         - `CE_MCP_MAX_RESPONSE_BYTES`: overrides the default 60 KiB global response byte budget.\n",
    );
    md
}

pub fn list_resources() -> ListResourcesResult {
    list_resources_for_profile(ToolProfile::Full)
}

pub fn list_resources_for_profile(profile: ToolProfile) -> ListResourcesResult {
    let resources = GUIDES
        .iter()
        .filter(|g| !(profile == ToolProfile::Offline && g.requires_com))
        .map(|g| {
            Resource::new(g.uri, g.name)
                .with_title(g.title)
                .with_description(g.description)
                .with_mime_type("text/markdown")
                .with_size(g.content.len() as u64)
        })
        .collect();
    ListResourcesResult::with_all_items(resources)
}

pub fn list_resource_templates() -> ListResourceTemplatesResult {
    let templates = vec![
        ResourceTemplate::new("ce://guide/codes", "codes")
            .with_title("Error, validation & ST-lint code reference")
            .with_description("Complete table of MCP error codes and Control Expert validation/ST-lint diagnostic codes (CE1001..CE4001). Alias: ce://guide/policy-and-errors.")
            .with_mime_type("text/markdown"),
    ];
    ListResourceTemplatesResult::with_all_items(templates)
}

pub fn read_resource(uri: &str) -> Result<ReadResourceResult, McpError> {
    if uri == "ce://guide/codes" || uri == "ce://guide/policy-and-errors" {
        return Ok(ReadResourceResult::new(vec![
            ResourceContents::text(render_codes_and_policy_guide(), uri)
                .with_mime_type("text/markdown"),
        ]));
    }
    let Some(g) = GUIDES.iter().find(|g| g.uri == uri) else {
        return Err(McpError::resource_not_found(
            format!("resource not found: {uri}"),
            None,
        ));
    };
    Ok(ReadResourceResult::new(vec![
        ResourceContents::text(g.content, g.uri).with_mime_type("text/markdown"),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_reads_all_guides() {
        let listed = list_resources();
        assert_eq!(listed.resources.len(), 3);
        for r in &listed.resources {
            let res = read_resource(&r.uri).expect("guide readable");
            assert_eq!(res.contents.len(), 1);
        }
        let offline = list_resources_for_profile(ToolProfile::Offline);
        assert_eq!(offline.resources.len(), 2);
        assert!(
            !offline
                .resources
                .iter()
                .any(|r| r.uri.contains("com-automation"))
        );

        for alias in ["ce://guide/codes", "ce://guide/policy-and-errors"] {
            let res = read_resource(alias).expect("codes guide readable");
            assert_eq!(res.contents.len(), 1);
        }
        assert!(read_resource("ce://guide/nonexistent").is_err());
    }
}
