//! Offline catalog discovery and server metadata MCP tools.

use crate::{
    error::{Error, ErrorCode},
    policy::ExecutionPolicy,
    prompts, resources,
    server::{DISCLAIMER, SERVER_NAME, Server},
    server_params::{CatalogList, Id, Search},
    suggest::format_suggestions,
    tools::{parse_limit, result},
    versions::Profile,
};
use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult};
use serde_json::json;

#[rmcp::tool_router(router = catalog_tool_router, vis = "pub(crate)")]
impl Server {
    #[rmcp::tool(
        description = "Lists catalog libraries, interfaces, coclasses or enumerations. Discovers IDs without reading the whole file.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_catalog_list(&self, Parameters(p): Parameters<CatalogList>) -> CallToolResult {
        let limit = match parse_limit(p.limit, 20, 100) {
            Ok(v) => v,
            Err(e) => return result(Err(e)),
        };
        let query = p.query.to_lowercase();
        let items: Vec<_> = self.catalog.document[p.section.key()]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v.to_string().to_lowercase().contains(&query))
            .collect();
        result(Ok(json!({
            "total": items.len(),
            "offset": p.offset,
            "limit": limit,
            "items": items.iter().skip(p.offset).take(limit).map(|v| json!({
                "id": v["id"],
                "name": v["name"],
                "description": if v["description"].is_null() { &v["original_description"] } else { &v["description"] },
                "category": v["category"],
                "guid": v["guid"],
                "clsid": v["clsid"],
                "registration": v["registration"]
            })).collect::<Vec<_>>()
        })))
    }

    #[rmcp::tool(
        description = "Supported versions, selected profile, coverage, active tool profile, offline engine capabilities, execution policy, path policy, and limits of the MCP. Offline query; does not open Control Expert.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_info(&self) -> CallToolResult {
        let callable = self
            .catalog
            .operations
            .values()
            .filter(|o| self.catalog.invocation_reason(o).is_none())
            .count();
        let (cached_files, cache_hits, cache_misses) = self.xef_cache.stats();
        let exposed_tools = self.tool_router.list_all().len();
        let resource_uris: Vec<String> = resources::list_resources()
            .resources
            .into_iter()
            .map(|r| r.uri.clone())
            .collect();
        let prompt_names: Vec<String> = prompts::list_prompts()
            .prompts
            .into_iter()
            .map(|p| p.name)
            .collect();
        let runtime_status = self.runtime.as_ref().map(|r| r.status());
        let execution_policy = self
            .runtime
            .as_ref()
            .map(|r| r.execution_policy())
            .unwrap_or_else(|| ExecutionPolicy::from_env().snapshot());
        result(Ok(json!({
            "server": SERVER_NAME,
            "server_version": env!("CARGO_PKG_VERSION"),
            "sdk": "RMCP 3.12.0",
            "profile": self.profile.as_str(),
            "read_only": self.path_policy.is_read_only(),
            "exposed_tools": exposed_tools,
            "disclaimer": DISCLAIMER,
            "offline_engine": {
                "formats": [".XEF", ".ZEF", ".XSY", ".XVM", ".XFM", ".XDD", ".XDB", ".XST", ".XBD", ".XLD", ".XIL", ".XSC", ".XTB"],
                "requires_control_expert": false,
                "cache": { "entries": cached_files, "hits": cache_hits, "misses": cache_misses }
            },
            "resources": resource_uris,
            "prompts": prompt_names,
            "lifecycle": {
                "com_runtime_started": self.runtime.is_some(),
                "atomic_session_start": true,
                "application_gate": true,
                "application_ready": runtime_status.as_ref().map(|s| s["application_ready"].clone()).unwrap_or(json!(false)),
                "orphan_reference_cleanup": true,
                "graceful_sta_shutdown": true,
                "status_tool": "ce_runtime_status",
                "diagnostics": "JSON on stderr, without argument values",
                "slow_call_after_ms": runtime_status.as_ref().map(|s| s["slow_call_after_ms"].clone()).unwrap_or(json!(null))
            },
            "supported_versions": Profile::supported_versions(),
            "selected_version": self.catalog.profile.version,
            "profile_match": self.profile_match,
            "catalog": self.catalog.document["summary"],
            "execution_policy": execution_policy,
            "path_policy": self.path_policy.snapshot(),
            "dispatch_operations": callable,
            "limitations": [
                "Does not implement COM event subscriptions or calls to vtable interfaces without IDispatch.",
                "VARIANT with specific contracts may need explicit encoding; unsupported types are rejected.",
                "Presence in the catalog does not guarantee a supported public API. Private interfaces keep their classification.",
                "Cancelling an MCP call does not interrupt a COM operation that already started. Nothing is retried automatically.",
                "ce_probe checks the installation and DLL version; compatible=true does not guarantee that Control Expert can start."
            ],
            "workflow": [
                "Offline: ce_xef_overview -> ce_xef_variables / ce_xef_sections / ce_xef_validate / ce_xef_batch",
                "Online: ce_session_start -> ce_project_export_xef or ce_project_info / ce_api_call -> ce_reset"
            ],
            "coverage_note": "Signatures come from the catalog; object availability and preconditions are checked when invoking."
        })))
    }

    #[rmcp::tool(
        description = "Searches methods, properties and events in the selected Control Expert API catalog. Paginated results with signature, category and transport availability.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_api_search(&self, Parameters(p): Parameters<Search>) -> CallToolResult {
        let limit = match parse_limit(p.limit, 20, 100) {
            Ok(v) => v,
            Err(e) => return result(Err(e)),
        };
        result(Ok(self.catalog.search(
            &p.query,
            p.interface.as_deref(),
            p.offset,
            limit,
        )))
    }

    #[rmcp::tool(
        description = "Full contract of an API: description, inputs, outputs, optionals, DISPID, type library location and execution policy.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_api_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        result(self.catalog.operation(&p.id).map(|op| {
            let policy_info = self
                .runtime
                .as_ref()
                .map(|r| r.operation_policy(op))
                .unwrap_or_else(|| ExecutionPolicy::from_env().describe(op));
            json!({
                "contract": op.original,
                "invocable": self.catalog.invocation_reason(op).is_none(),
                "limitation": self.catalog.invocation_reason(op),
                "execution_policy": policy_info
            })
        }))
    }

    #[rmcp::tool(
        description = "Describes an interface by ID: GUID, members, location and indicative access path.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_interface_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        result(self.catalog.interface(&p.id).map(|i| i.original.clone()))
    }

    #[rmcp::tool(
        description = "Exact values of an enumeration. Use the library.alias ID, for example UnityProServer.epsrLanguage.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_enum_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        result(self.catalog.enums.get(&p.id).cloned().ok_or_else(|| {
            let sug = format_suggestions(&p.id, self.catalog.enums.keys());
            Error::from_code(
                ErrorCode::EnumNotFound,
                format!("Unknown enumeration: {}{sug}", p.id),
            )
        }))
    }
}
