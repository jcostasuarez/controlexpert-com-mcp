//! Offline catalog discovery and server metadata MCP tools.

use crate::{
    catalog::SearchOptions,
    error::{Error, ErrorCode},
    prompts, resources,
    server::{DISCLAIMER, RMCP_SDK_VERSION, SERVER_NAME, Server},
    server_params::{CatalogList, Id, Search},
    suggest::format_suggestions,
    tools::{EXCHANGE_WRITE_EXTS, parse_limit},
    versions::Profile,
};
use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult};
use serde_json::json;

impl Server {
    /// Builds the structured JSON payload returned by `ce_info`.
    pub fn info_payload(&self) -> serde_json::Value {
        let callable = self.session.catalog.invocable_count();
        let (cached_files, cache_hits, cache_misses) = self.session.xef_cache.stats();
        let enabled_tools = self.enabled_tool_names();
        let exposed_tools = enabled_tools.len();
        let read_only = self.session.path_policy.is_read_only();
        let resource_uris: Vec<String> = resources::list_resources_for_profile(self.profile)
            .resources
            .into_iter()
            .map(|r| r.uri.clone())
            .collect();
        let resource_templates: Vec<String> = resources::list_resource_templates()
            .resource_templates
            .into_iter()
            .map(|t| t.uri_template.clone())
            .collect();
        let prompt_names: Vec<String> = prompts::list_prompts_for_tools(&enabled_tools, read_only)
            .prompts
            .into_iter()
            .map(|p| p.name)
            .collect();
        let runtime_status = self.session.runtime.as_ref().map(|r| r.status());
        let execution_policy = self
            .session
            .runtime
            .as_ref()
            .map(|r| r.execution_policy())
            .unwrap_or_else(|| self.execution_policy.snapshot());

        let mut workflow = Vec::new();
        let mut offline_chain = Vec::new();
        for t in [
            "ce_xef_overview",
            "ce_xef_variables",
            "ce_xef_sections",
            "ce_xef_validate",
            "ce_xef_batch",
        ] {
            if enabled_tools.contains(t) {
                offline_chain.push(t);
            }
        }
        if !offline_chain.is_empty() {
            workflow.push(format!("Offline: {}", offline_chain.join(" -> ")));
        }
        if enabled_tools.contains("ce_session_start") {
            let mut online_chain = vec!["ce_session_start"];
            for t in ["ce_project_export_xef", "ce_project_info", "ce_api_call"] {
                if enabled_tools.contains(t) {
                    online_chain.push(t);
                }
            }
            if enabled_tools.contains("ce_reset") {
                online_chain.push("ce_reset");
            }
            workflow.push(format!("Online: {}", online_chain.join(" -> ")));
        }

        let status_tool = enabled_tools
            .contains("ce_runtime_status")
            .then_some("ce_runtime_status");

        json!({
            "server": SERVER_NAME,
            "server_version": env!("CARGO_PKG_VERSION"),
            "sdk": RMCP_SDK_VERSION,
            "profile": self.profile.as_str(),
            "read_only": read_only,
            "exposed_tools": exposed_tools,
            "max_response_bytes": self.max_response_bytes,
            "disclaimer": DISCLAIMER,
            "offline_engine": {
                "formats": EXCHANGE_WRITE_EXTS.iter().map(|e| format!(".{}", e.to_uppercase())).collect::<Vec<_>>(),
                "requires_control_expert": false,
                "cache": { "entries": cached_files, "hits": cache_hits, "misses": cache_misses }
            },
            "resources": resource_uris,
            "resource_templates": resource_templates,
            "prompts": prompt_names,
            "lifecycle": {
                "com_runtime_started": self.session.runtime.is_some(),
                "atomic_session_start": true,
                "application_gate": true,
                "application_ready": runtime_status.as_ref().map(|s| s["application_ready"].clone()).unwrap_or(json!(false)),
                "orphan_reference_cleanup": true,
                "graceful_sta_shutdown": true,
                "status_tool": status_tool,
                "diagnostics": "JSON on stderr, without argument values",
                "slow_call_after_ms": runtime_status.as_ref().map(|s| s["slow_call_after_ms"].clone()).unwrap_or(json!(null))
            },
            "supported_versions": Profile::supported_versions(),
            "selected_version": self.session.catalog.profile.version,
            "profile_match": self.profile_match,
            "catalog": self.session.catalog.document["summary"],
            "execution_policy": execution_policy,
            "path_policy": self.session.path_policy.snapshot(),
            "dispatch_operations": callable,
            "limitations": [
                "Does not implement COM event subscriptions or calls to vtable interfaces without IDispatch.",
                "VARIANT with specific contracts may need explicit encoding; unsupported types are rejected.",
                "Presence in the catalog does not guarantee a supported public API. Private interfaces keep their classification.",
                "Cancelling an MCP call does not interrupt a COM operation that already started. Nothing is retried automatically.",
                "Installation probing checks the installation and DLL version; compatible=true does not guarantee that Control Expert can start."
            ],
            "workflow": workflow,
            "coverage_note": "Signatures come from the catalog; object availability and preconditions are checked when invoking."
        })
    }
}

#[rmcp::tool_router(router = catalog_tool_router, vis = "pub(crate)")]
impl Server {
    #[rmcp::tool(
        description = "Lists catalog libraries, interfaces, coclasses or enumerations. Discovers IDs without reading the whole file.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_catalog_list(&self, Parameters(p): Parameters<CatalogList>) -> CallToolResult {
        let limit = match parse_limit(p.limit, 20, 100) {
            Ok(v) => v,
            Err(e) => return self.result(Err(e)),
        };
        self.result(Ok(self.session.catalog.list_section(
            p.section.key(),
            &p.query,
            p.offset,
            limit,
        )))
    }

    #[rmcp::tool(
        description = "Supported versions, selected profile, coverage, active tool profile, offline engine capabilities, execution policy, path policy, and limits of the MCP. Offline query; does not open Control Expert.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_info(&self) -> CallToolResult {
        self.result(Ok(self.info_payload()))
    }

    #[rmcp::tool(
        description = "Searches methods, properties and events in the selected Control Expert API catalog with relevance ranking, category/kind/invocable filters, live execution policy annotations, and pagination.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_api_search(&self, Parameters(p): Parameters<Search>) -> CallToolResult {
        let limit = match parse_limit(p.limit, 20, 100) {
            Ok(v) => v,
            Err(e) => return self.result(Err(e)),
        };
        let opts = SearchOptions {
            query: &p.query,
            interface: p.interface.as_deref(),
            category: p.category.as_deref(),
            kind: p.kind.as_deref(),
            invocable_only: p.invocable_only,
            include_restricted: p.include_restricted,
            offset: p.offset,
            limit,
        };
        self.result(Ok(self
            .session
            .catalog
            .search_with_options(&opts, self.execution_policy)))
    }

    #[rmcp::tool(
        description = "Full contract of an API: description, inputs, outputs, optionals, DISPID, type library location and execution policy.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_api_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        self.result(self.session.catalog.operation(&p.id).map(|op| {
            let policy_info = self
                .session
                .runtime
                .as_ref()
                .map(|r| r.operation_policy(op))
                .unwrap_or_else(|| self.execution_policy.describe(op));
            json!({
                "contract": op.original.as_ref(),
                "invocable": self.session.catalog.invocation_reason(op).is_none(),
                "limitation": self.session.catalog.invocation_reason(op),
                "execution_policy": policy_info
            })
        }))
    }

    #[rmcp::tool(
        description = "Describes an interface by ID: GUID, members, location and indicative access path.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_interface_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        self.result(
            self.session
                .catalog
                .interface(&p.id)
                .map(|i| (*i.original).clone()),
        )
    }

    #[rmcp::tool(
        description = "Exact values of an enumeration. Use the library.alias ID, for example UnityProServer.epsrLanguage.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ce_enum_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        self.result(
            self.session
                .catalog
                .enums
                .get(&p.id)
                .cloned()
                .ok_or_else(|| {
                    let sug = format_suggestions(&p.id, self.session.catalog.enums.keys());
                    Error::new(
                        ErrorCode::EnumNotFound,
                        format!("Unknown enumeration: {}{sug}", p.id),
                    )
                }),
        )
    }
}
