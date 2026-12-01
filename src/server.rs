use crate::{
    catalog::Catalog,
    config::{Config, ToolProfile, check_write_allowed},
    error::{Error, Result as CeResult},
    project_ops::{
        self, ProjectAnalyzeParams, ProjectExportXefParams, ProjectInfoParams, ProjectSaveParams,
    },
    prompts, resources,
    runtime::{Action, Runtime},
    screens::{self, ScreensExport, ScreensImport},
    server_params::*,
    suggest::format_suggestions,
    versions::{Profile, ProfileMatch},
    xef::{
        self, XefCache,
        diff::diff_projects,
        doc::{DocOptions, generate_markdown},
        edit::{BatchStep, export_variables_csv, parse_variables_csv, run_batch},
        render::render_screen_svg,
        render_png,
        st_lint::lint_st,
        validate::{ValidateOptions, diff_validations, validate_project},
        xref::{build_cross_references, rename_preview, unused_audit},
        xsd::validate_against_xsd,
    },
};
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, ContentBlock, GetPromptRequestParams, GetPromptResponse, Implementation,
        ListPromptsResult, ListResourcesResult, PaginatedRequestParams, ProgressNotificationParam,
        ReadResourceRequestParams, ReadResourceResponse, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub const SERVER_NAME: &str = "controlexpert-com-mcp";
const DISCLAIMER: &str = "Unofficial project; not affiliated with, endorsed by or supported by Schneider Electric. EcoStruxure and Control Expert are trademarks of their respective owners.";

/// Tools that require a live Windows Control Expert COM/UDE session (hidden in `--profile offline`).
pub const ONLINE_ONLY_TOOLS: &[&str] = &[
    "ce_probe",
    "ce_runtime_status",
    "ce_session_start",
    "ce_viewer_open",
    "ce_object_create",
    "ce_api_call",
    "ce_screens_export",
    "ce_screens_import",
    "ce_object_query",
    "ce_objects",
    "ce_object_release",
    "ce_reset",
    "ce_project_info",
    "ce_project_export_xef",
    "ce_project_analyze",
    "ce_project_save",
];

/// Compact core tool set exposed in `--profile compact` (17 essential tools).
pub const COMPACT_TOOLS: &[&str] = &[
    "ce_info",
    "ce_xef_overview",
    "ce_xef_variables",
    "ce_xef_sections",
    "ce_xef_section_read",
    "ce_xef_cross_references",
    "ce_xef_validate",
    "ce_xef_xsd_validate",
    "ce_xef_diff",
    "ce_xef_doc_export",
    "ce_xef_batch",
    "ce_screens_inspect",
    "ce_screens_render",
    "ce_api_search",
    "ce_session_start",
    "ce_project_export_xef",
    "ce_reset",
];

#[derive(Clone)]
pub struct Server {
    pub catalog: Arc<Catalog>,
    pub runtime: Runtime,
    pub xef_cache: XefCache,
    pub protected_dirs: Vec<PathBuf>,
    pub profile: ToolProfile,
    pub profile_match: ProfileMatch,
    pub tool_router: ToolRouter<Self>,
}

impl Server {
    pub fn new(version: &str) -> CeResult<Self> {
        Self::with_options(version, Duration::from_secs(10))
    }

    pub fn with_options(version: &str, slow_call_after: Duration) -> CeResult<Self> {
        let cfg = Config {
            ce_version: version.to_owned(),
            slow_call_after,
            ..Config::default()
        };
        Self::from_config(&cfg)
    }

    pub fn from_config(cfg: &Config) -> CeResult<Self> {
        let (ce_profile, profile_match) = Profile::resolve(&cfg.ce_version)?;
        let catalog = Arc::new(Catalog::load(ce_profile)?);
        let runtime = Runtime::start_with_options(catalog.clone(), cfg.slow_call_after)?;
        let mut router = Self::tool_router();
        match cfg.profile {
            ToolProfile::Full => {}
            ToolProfile::Offline => {
                for tool in ONLINE_ONLY_TOOLS {
                    router = router.with_disabled(*tool);
                }
            }
            ToolProfile::Compact => {
                let all_names: Vec<String> = router
                    .list_all()
                    .into_iter()
                    .map(|t| t.name.to_string())
                    .collect();
                for name in all_names {
                    if !COMPACT_TOOLS.contains(&name.as_str()) {
                        router = router.with_disabled(name);
                    }
                }
            }
        }
        Ok(Self {
            catalog,
            runtime,
            xef_cache: XefCache::new(),
            protected_dirs: cfg.protected_dirs.clone(),
            profile: cfg.profile,
            profile_match,
            tool_router: router,
        })
    }

    pub(crate) async fn invoke(
        &self,
        handle: String,
        api_id: &str,
        args: BTreeMap<String, Value>,
    ) -> CeResult<Value> {
        let operation = self.catalog.prepare(api_id, &args)?;
        self.runtime
            .execute(Action::Call {
                handle,
                operation: Box::new(operation),
                arguments: args,
            })
            .await
    }

    fn load_xef(&self, raw_path: &str) -> CeResult<(Arc<xef::ProjectDoc>, bool, PathBuf)> {
        load_xef_from_cache(&self.xef_cache, raw_path)
    }
}

fn load_xef_from_cache(
    cache: &XefCache,
    raw_path: &str,
) -> CeResult<(Arc<xef::ProjectDoc>, bool, PathBuf)> {
    let path = PathBuf::from(raw_path);
    if !path.is_absolute() {
        return Err(Error::invalid(format!("path must be absolute: {raw_path}")));
    }
    let (doc, cached) = cache.load(&path)?;
    Ok((doc, cached, path))
}

async fn run_blocking_with_ctx<F, T>(
    ctx: &RequestContext<RoleServer>,
    label: &'static str,
    f: F,
) -> CeResult<T>
where
    F: FnOnce() -> CeResult<T> + Send + 'static,
    T: Send + 'static,
{
    if ctx.ct.is_cancelled() {
        return Err(Error::new("cancelled", "Operation cancelled by MCP client"));
    }
    let progress_token = ctx.meta.get_progress_token();
    if let Some(token) = progress_token.clone() {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 0.0)
                    .with_total(1.0)
                    .with_message(format!("Starting {label}")),
            )
            .await;
    }
    let mut handle = tokio::task::spawn_blocking(f);
    let outcome = tokio::select! {
        biased;
        _ = ctx.ct.cancelled() => {
            handle.abort();
            return Err(Error::new("cancelled", "Operation cancelled by MCP client"));
        }
        joined = &mut handle => match joined {
            Ok(res) => res,
            Err(e) => Err(Error::new("internal_error", format!("{label} task failed: {e}"))),
        },
    };
    if let Some(token) = progress_token {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 1.0)
                    .with_total(1.0)
                    .with_message(format!("Completed {label}")),
            )
            .await;
    }
    outcome
}

async fn run_async_with_ctx<Fut, T>(
    ctx: &RequestContext<RoleServer>,
    label: &'static str,
    fut: Fut,
) -> CeResult<T>
where
    Fut: std::future::Future<Output = CeResult<T>>,
{
    if ctx.ct.is_cancelled() {
        return Err(Error::new("cancelled", "Operation cancelled by MCP client"));
    }
    let progress_token = ctx.meta.get_progress_token();
    if let Some(token) = progress_token.clone() {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 0.0)
                    .with_total(1.0)
                    .with_message(format!("Starting {label}")),
            )
            .await;
    }
    let outcome = tokio::select! {
        biased;
        _ = ctx.ct.cancelled() => {
            return Err(Error::new("cancelled", "Operation cancelled by MCP client"));
        }
        res = fut => res,
    };
    if let Some(token) = progress_token {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 1.0)
                    .with_total(1.0)
                    .with_message(format!("Completed {label}")),
            )
            .await;
    }
    outcome
}

fn result(r: CeResult<Value>) -> CallToolResult {
    match r {
        Ok(v) => CallToolResult::structured(v),
        Err(e) => {
            let payload = json!({"error": e});
            let mut r = CallToolResult::error(vec![ContentBlock::text(payload.to_string())]);
            r.structured_content = Some(payload);
            r
        }
    }
}

fn parse_limit(limit: Option<usize>, default: usize, max: usize) -> CeResult<usize> {
    let v = limit.unwrap_or(default);
    if !(1..=max).contains(&v) {
        return Err(Error::invalid(format!("limit must be between 1 and {max}")));
    }
    Ok(v)
}

#[rmcp::tool_router]
impl Server {
    // =========================================================================
    // Catalog & Server Metadata Tools (Offline)
    // =========================================================================

    #[rmcp::tool(
        description = "Lists catalog libraries, interfaces, coclasses or enumerations. Discovers IDs without reading the whole file.",
        annotations(read_only_hint = true)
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
        description = "Supported versions, selected profile, coverage, active tool profile, offline engine capabilities, execution policy and limits of the MCP. Offline query; does not open Control Expert.",
        annotations(read_only_hint = true)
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
        result(Ok(json!({
            "server": SERVER_NAME,
            "server_version": env!("CARGO_PKG_VERSION"),
            "sdk": "RMCP 3.12.0",
            "profile": self.profile.as_str(),
            "exposed_tools": exposed_tools,
            "disclaimer": DISCLAIMER,
            "offline_engine": {
                "formats": [".XEF", ".ZEF", ".XSY", ".XVM", ".XFM", ".XDD", ".XDB", ".XST", ".XBD", ".XLD", ".XIL", ".XSC", ".XTB"],
                "requires_control_expert": false,
                "cache": { "entries": cached_files, "hits": cache_hits, "misses": cache_misses }
            },
            "resources": ["ce://guide/offline-xef", "ce://guide/com-automation", "ce://guide/screens-and-policy"],
            "prompts": ["audit_plc_project", "document_plc_project", "review_io_and_addresses", "analyze_section_logic", "refactor_variable"],
            "lifecycle": {
                "atomic_session_start": true,
                "application_gate": true,
                "application_ready": self.runtime.status()["application_ready"],
                "orphan_reference_cleanup": true,
                "graceful_sta_shutdown": true,
                "status_tool": "ce_runtime_status",
                "diagnostics": "JSON on stderr, without argument values",
                "slow_call_after_ms": self.runtime.status()["slow_call_after_ms"]
            },
            "supported_versions": Profile::supported_versions(),
            "selected_version": self.catalog.profile.version,
            "profile_match": self.profile_match,
            "catalog": self.catalog.document["summary"],
            "execution_policy": self.runtime.execution_policy(),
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
        annotations(read_only_hint = true)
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
        annotations(read_only_hint = true)
    )]
    fn ce_api_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        result(self.catalog.operation(&p.id).map(|op| {
            json!({
                "contract": op.original,
                "invocable": self.catalog.invocation_reason(op).is_none(),
                "limitation": self.catalog.invocation_reason(op),
                "execution_policy": self.runtime.operation_policy(op)
            })
        }))
    }

    #[rmcp::tool(
        description = "Describes an interface by ID: GUID, members, location and indicative access path.",
        annotations(read_only_hint = true)
    )]
    fn ce_interface_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        result(self.catalog.interface(&p.id).map(|i| i.original.clone()))
    }

    #[rmcp::tool(
        description = "Exact values of an enumeration. Use the library.alias ID, for example UnityProServer.epsrLanguage.",
        annotations(read_only_hint = true)
    )]
    fn ce_enum_describe(&self, Parameters(p): Parameters<Id>) -> CallToolResult {
        result(self.catalog.enums.get(&p.id).cloned().ok_or_else(|| {
            let sug = format_suggestions(&p.id, self.catalog.enums.keys());
            Error::new(
                "enum_not_found",
                format!("Unknown enumeration: {}{sug}", p.id),
            )
        }))
    }

    // =========================================================================
    // Pure-Rust Offline .XEF / .ZEF / .XSY / .XFM Tools (No COM Required!)
    // =========================================================================

    #[rmcp::tool(
        description = "One-call executive summary of any Control Expert .XEF, .ZEF, .XSY, .XFM, .XDD, or .XDB file in milliseconds (no COM/Control Expert required): header, PLC CPU/modules, Ethernet/comms networks, variable/DDT/DFB/task/section/screen counts and languages.",
        annotations(read_only_hint = true)
    )]
    async fn ce_xef_overview(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefPathParam>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_overview", move || {
                let (doc, cached, path) = load_xef_from_cache(&cache, &p.path)?;
                let mut out = xef::overview(&doc);
                out["path"] = json!(path.to_string_lossy());
                out["cache_hit"] = json!(cached);
                Ok(out)
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Inspects PLC hardware configuration (CPU part number, rack/drop/slot modules) and communication networks (Ethernet IPs, subnets, gateways) directly from a .XEF or .ZEF file.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_hardware(&self, Parameters(p): Parameters<XefPathParam>) -> CallToolResult {
        result((|| {
            let (doc, cached, path) = self.load_xef(&p.path)?;
            Ok(json!({
                "path": path.to_string_lossy(),
                "cache_hit": cached,
                "hardware": doc.hardware
            }))
        })())
    }

    #[rmcp::tool(
        description = "Lists and filters variables from a .XEF, .ZEF, .XSY, or .XVM file offline with filters (text, type_name, address, has_address, is_constant) and pagination (limit/offset).",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_variables(&self, Parameters(p): Parameters<XefVariablesParams>) -> CallToolResult {
        result((|| {
            let limit = parse_limit(p.limit, 100, 500)?;
            let (doc, cached, _) = self.load_xef(&p.path)?;
            let text_q = p.text.as_deref().map(str::to_lowercase);
            let type_q = p.type_name.as_deref().map(str::to_lowercase);
            let addr_q = p.address.as_deref().map(str::to_lowercase);

            let filtered: Vec<_> = doc
                .variables
                .iter()
                .filter(|v| {
                    if let Some(q) = &text_q {
                        let hit = v.name.to_lowercase().contains(q)
                            || v.comment
                                .as_deref()
                                .is_some_and(|c| c.to_lowercase().contains(q))
                            || v.topological_address
                                .as_deref()
                                .is_some_and(|a| a.to_lowercase().contains(q));
                        if !hit {
                            return false;
                        }
                    }
                    if let Some(tq) = &type_q
                        && !v.type_name.to_lowercase().contains(tq)
                    {
                        return false;
                    }
                    if let Some(aq) = &addr_q
                        && !v
                            .topological_address
                            .as_deref()
                            .is_some_and(|a| a.to_lowercase().contains(aq))
                    {
                        return false;
                    }
                    if let Some(want_addr) = p.has_address
                        && v.topological_address.is_some() != want_addr
                    {
                        return false;
                    }
                    if let Some(want_const) = p.is_constant
                        && v.is_constant() != want_const
                    {
                        return false;
                    }
                    true
                })
                .collect();

            let total = filtered.len();
            let items: Vec<_> = filtered.into_iter().skip(p.offset).take(limit).collect();
            let returned = items.len();
            Ok(json!({
                "total": total,
                "offset": p.offset,
                "limit": limit,
                "returned": returned,
                "truncated": p.offset + returned < total,
                "cache_hit": cached,
                "variables": items
            }))
        })())
    }

    #[rmcp::tool(
        description = "Looks up a variable by name (case-insensitive) in a .XEF/.ZEF/.XSY file, returning its full definition and cross-reference sites (or Levenshtein suggestions if not found).",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_variable_lookup(
        &self,
        Parameters(p): Parameters<XefVariableLookupParams>,
    ) -> CallToolResult {
        result((|| {
            let (doc, _, _) = self.load_xef(&p.path)?;
            let found = doc
                .variables
                .iter()
                .find(|v| v.name.eq_ignore_ascii_case(&p.name));
            let Some(var) = found else {
                let names: Vec<&str> = doc.variables.iter().map(|v| v.name.as_str()).collect();
                let suggestions = crate::suggest::suggest_similar(&p.name, names, 5);
                return Ok(json!({
                    "found": false,
                    "query": p.name,
                    "suggestions": suggestions
                }));
            };
            let refs = if p.include_references {
                let xref = build_cross_references(&doc);
                xref.references
                    .into_iter()
                    .find(|r| r.variable.eq_ignore_ascii_case(&var.name))
            } else {
                None
            };
            Ok(json!({
                "found": true,
                "variable": var,
                "references": refs
            }))
        })())
    }

    #[rmcp::tool(
        description = "Lists Derived Data Types (DDTs / structures / arrays) from a .XEF, .ZEF, .XSY, or .XDD file offline.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_ddts(&self, Parameters(p): Parameters<XefFilterParams>) -> CallToolResult {
        result((|| {
            let (doc, _, _) = self.load_xef(&p.path)?;
            let q = p.text.as_deref().map(str::to_lowercase);
            let ddts: Vec<_> = doc
                .ddts
                .iter()
                .filter(|d| {
                    q.as_ref().is_none_or(|q| {
                        d.name.to_lowercase().contains(q)
                            || d.comment
                                .as_deref()
                                .is_some_and(|c| c.to_lowercase().contains(q))
                    })
                })
                .collect();
            Ok(json!({ "count": ddts.len(), "ddts": ddts }))
        })())
    }

    #[rmcp::tool(
        description = "Lists Derived Function Blocks (DFBs: pins, local vars, and internal sections) from a .XEF, .ZEF, or .XDB file offline. Pass include_source=true to include full internal ST/IL code.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_dfbs(&self, Parameters(p): Parameters<XefFilterParams>) -> CallToolResult {
        result((|| {
            let (doc, _, _) = self.load_xef(&p.path)?;
            let q = p.text.as_deref().map(str::to_lowercase);
            let dfbs: Vec<Value> = doc
                .dfbs
                .iter()
                .filter(|d| {
                    q.as_ref().is_none_or(|q| {
                        d.name.to_lowercase().contains(q)
                            || d.comment
                                .as_deref()
                                .is_some_and(|c| c.to_lowercase().contains(q))
                    })
                })
                .map(|d| {
                    let sections: Vec<Value> = d
                        .sections
                        .iter()
                        .map(|s| {
                            let mut v = json!({
                                "name": s.name,
                                "language": s.language,
                                "comment": s.comment,
                                "lines": s.source.as_deref().map_or(0, |t| t.lines().count()),
                                "fbd_blocks": s.body.fbd_blocks.len(),
                                "ld_elements": s.body.ld_elements.len()
                            });
                            if p.include_source {
                                v["source"] = json!(s.source);
                            }
                            v
                        })
                        .collect();
                    json!({
                        "name": d.name,
                        "version": d.version,
                        "comment": d.comment,
                        "encrypted": d.encrypted,
                        "inputs": d.inputs,
                        "inouts": d.inouts,
                        "outputs": d.outputs,
                        "public_vars": d.public_vars,
                        "private_vars": d.private_vars,
                        "sections": sections
                    })
                })
                .collect();
            Ok(json!({ "count": dfbs.len(), "dfbs": dfbs }))
        })())
    }

    #[rmcp::tool(
        description = "Lists tasks and program sections (ST, IL, FBD, LD, SFC, LL984) from a .XEF/.ZEF/.XFM file with task/language/text filters and pagination.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_sections(&self, Parameters(p): Parameters<XefSectionsParams>) -> CallToolResult {
        result((|| {
            let limit = parse_limit(p.limit, 100, 500)?;
            let (doc, _, _) = self.load_xef(&p.path)?;
            let task_q = p.task.as_deref().map(str::to_lowercase);
            let lang_q = p.language.as_deref().map(str::to_lowercase);
            let text_q = p.text.as_deref().map(str::to_lowercase);

            let filtered: Vec<Value> = doc
                .sections
                .iter()
                .filter(|s| {
                    if let Some(tq) = &task_q
                        && !s.task.as_deref().is_some_and(|t| t.to_lowercase() == *tq)
                    {
                        return false;
                    }
                    if let Some(lq) = &lang_q
                        && s.language.to_lowercase() != *lq
                    {
                        return false;
                    }
                    if let Some(q) = &text_q {
                        let hit = s.name.to_lowercase().contains(q)
                            || s.comment
                                .as_deref()
                                .is_some_and(|c| c.to_lowercase().contains(q));
                        if !hit {
                            return false;
                        }
                    }
                    true
                })
                .map(|s| {
                    json!({
                        "name": s.name,
                        "kind": s.kind,
                        "task": s.task,
                        "language": s.language,
                        "fm_id": s.fm_id,
                        "protection": s.protection,
                        "comment": s.comment,
                        "encrypted": s.body.encrypted,
                        "lines": s.body.text.as_deref().map_or(0, |t| t.lines().count()),
                        "fbd_blocks": s.body.fbd_blocks.len(),
                        "fbd_links": s.body.fbd_links.len(),
                        "ld_rungs": s.body.rung_count,
                        "ld_elements": s.body.ld_elements.len(),
                        "sfc_steps": s.body.sfc_steps.len(),
                        "sfc_parts": s.body.sfc_parts.len()
                    })
                })
                .collect();

            let total = filtered.len();
            let items: Vec<_> = filtered.into_iter().skip(p.offset).take(limit).collect();
            let returned = items.len();
            Ok(json!({
                "tasks": doc.tasks,
                "total": total,
                "offset": p.offset,
                "limit": limit,
                "returned": returned,
                "truncated": p.offset + returned < total,
                "sections": items
            }))
        })())
    }

    #[rmcp::tool(
        description = "Reads the complete content of a PLC section from a .XEF/.ZEF/.XST/.XBD/.XLD file: full ST/IL source code, FBD blocks and links, LD contacts/coils/expressions, or SFC steps/actions/transitions.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_section_read(
        &self,
        Parameters(p): Parameters<XefSectionReadParams>,
    ) -> CallToolResult {
        result((|| {
            let (doc, _, _) = self.load_xef(&p.path)?;
            let sec = doc
                .sections
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&p.name))
                .ok_or_else(|| {
                    let names: Vec<&str> = doc.sections.iter().map(|s| s.name.as_str()).collect();
                    let sug = format_suggestions(&p.name, names);
                    Error::new(
                        "section_not_found",
                        format!("Section `{}` not found{sug}", p.name),
                    )
                })?;
            Ok(json!(sec))
        })())
    }

    #[rmcp::tool(
        description = "IEC 61131-3 Structured Text (ST) static linter: checks block balance (IF/FOR/WHILE/CASE/REPEAT), comments/strings, constant assignments, and undeclared variables on a .XEF/.ZEF file, a specific section, or a standalone ST snippet.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_st_lint(&self, Parameters(p): Parameters<XefStLintParams>) -> CallToolResult {
        result((|| {
            let doc = match &p.path {
                Some(raw) => Some(self.load_xef(raw)?.0),
                None => None,
            };
            let (scope_opt, consts_opt) = if let Some(d) = &doc {
                if d.variables.is_empty() {
                    (None, None)
                } else {
                    let mut scope: HashSet<String> = d
                        .variables
                        .iter()
                        .map(|v| v.name.to_ascii_uppercase())
                        .collect();
                    for dfb in &d.dfbs {
                        scope.insert(dfb.name.to_ascii_uppercase());
                    }
                    for s in &d.sections {
                        scope.insert(s.name.to_ascii_uppercase());
                    }
                    let consts: HashSet<String> = d
                        .variables
                        .iter()
                        .filter(|v| v.is_constant())
                        .map(|v| v.name.to_ascii_uppercase())
                        .collect();
                    (Some(scope), Some(consts))
                }
            } else {
                (None, None)
            };

            if let Some(code) = &p.code {
                let res = lint_st(code, scope_opt.as_ref(), consts_opt.as_ref());
                return Ok(json!({ "mode": "snippet", "result": res }));
            }

            let Some(d) = doc else {
                return Err(Error::invalid(
                    "Provide either `path` (a .XEF/.ZEF/.XST file) or `code` (an ST snippet)",
                ));
            };

            let mut checked = 0usize;
            let mut total_errors = 0usize;
            let mut total_warnings = 0usize;
            let mut reports = Vec::new();

            for sec in &d.sections {
                if sec.language != "ST" {
                    continue;
                }
                if let Some(want) = &p.section
                    && !sec.name.eq_ignore_ascii_case(want)
                {
                    continue;
                }
                if let Some(code) = &sec.body.text {
                    checked += 1;
                    let r = lint_st(code, scope_opt.as_ref(), consts_opt.as_ref());
                    total_errors += r.errors;
                    total_warnings += r.warnings;
                    if p.include_clean || !r.diagnostics.is_empty() {
                        reports.push(json!({
                            "container": sec.name,
                            "kind": "section",
                            "task": sec.task,
                            "result": r
                        }));
                    }
                }
            }

            if p.section.is_none() {
                for dfb in &d.dfbs {
                    let mut local_scope = scope_opt.clone().unwrap_or_default();
                    local_scope.insert(dfb.name.to_ascii_uppercase());
                    for v in dfb
                        .inputs
                        .iter()
                        .chain(&dfb.inouts)
                        .chain(&dfb.outputs)
                        .chain(&dfb.public_vars)
                        .chain(&dfb.private_vars)
                        .chain(&dfb.external_vars)
                    {
                        local_scope.insert(v.name.to_ascii_uppercase());
                    }
                    for sub in &dfb.sections {
                        if sub.language == "ST"
                            && let Some(code) = &sub.source
                        {
                            checked += 1;
                            let r = lint_st(code, Some(&local_scope), consts_opt.as_ref());
                            total_errors += r.errors;
                            total_warnings += r.warnings;
                            if p.include_clean || !r.diagnostics.is_empty() {
                                reports.push(json!({
                                    "container": format!("{}.{}", dfb.name, sub.name),
                                    "kind": "dfb",
                                    "result": r
                                }));
                            }
                        }
                    }
                }
            }

            Ok(json!({
                "sections_checked": checked,
                "errors": total_errors,
                "warnings": total_warnings,
                "reports": reports
            }))
        })())
    }

    #[rmcp::tool(
        description = "Builds a project-wide cross-reference map across ST/IL/FBD/LD/SFC sections, DFB bodies, animation tables, and operator screens. Supports variable filter, only_unused, only_broken, and pagination.",
        annotations(read_only_hint = true)
    )]
    async fn ce_xef_cross_references(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefCrossRefParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_cross_references", move || {
                let limit = parse_limit(p.limit, 100, 500)?;
                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                let report = build_cross_references(&doc);

                if p.only_unused {
                    let total = report.unused.len();
                    let slice: Vec<_> = report
                        .unused
                        .into_iter()
                        .skip(p.offset)
                        .take(limit)
                        .collect();
                    let returned = slice.len();
                    return Ok(json!({
                        "total_variables": report.total_variables,
                        "unused_count": total,
                        "offset": p.offset,
                        "returned": returned,
                        "truncated": p.offset + returned < total,
                        "unused": slice
                    }));
                }
                if p.only_broken {
                    let total = report.broken.len();
                    let slice: Vec<_> = report
                        .broken
                        .into_iter()
                        .skip(p.offset)
                        .take(limit)
                        .collect();
                    let returned = slice.len();
                    return Ok(json!({
                        "broken_count": total,
                        "offset": p.offset,
                        "returned": returned,
                        "truncated": p.offset + returned < total,
                        "broken": slice
                    }));
                }

                let var_q = p.variable.as_deref().map(str::to_lowercase);
                let filtered: Vec<_> = report
                    .references
                    .into_iter()
                    .filter(|r| {
                        var_q
                            .as_ref()
                            .is_none_or(|q| r.variable.to_lowercase().contains(q))
                    })
                    .collect();
                let total = filtered.len();
                let items: Vec<_> = filtered.into_iter().skip(p.offset).take(limit).collect();
                let returned = items.len();
                Ok(json!({
                    "total_variables": report.total_variables,
                    "referenced_variables": report.referenced_variables,
                    "unused_count": report.unused_count,
                    "broken_count": report.broken_count,
                    "total": total,
                    "offset": p.offset,
                    "returned": returned,
                    "truncated": p.offset + returned < total,
                    "references": items,
                    "broken": report.broken
                }))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Fast offline audit of unused variables, unused DDTs, unused DFBs, and empty sections in a .XEF/.ZEF/.XSY file.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_unused_audit(&self, Parameters(p): Parameters<XefPathParam>) -> CallToolResult {
        result((|| {
            let (doc, _, _) = self.load_xef(&p.path)?;
            Ok(json!(unused_audit(&doc)))
        })())
    }

    #[rmcp::tool(
        description = "Previews the full impact of renaming a PLC variable before editing: IEC identifier validity, collisions, affected sections/tables/screens, and warnings.",
        annotations(read_only_hint = true)
    )]
    fn ce_xef_rename_preview(
        &self,
        Parameters(p): Parameters<XefRenamePreviewParams>,
    ) -> CallToolResult {
        result((|| {
            let (doc, _, _) = self.load_xef(&p.path)?;
            Ok(json!(rename_preview(&doc, &p.old_name, &p.new_name)))
        })())
    }

    #[rmcp::tool(
        description = "Fast offline pre-build static validator for .XEF/.ZEF/.XSY/.XFM files: checks IEC identifiers, case-insensitive duplicates, %MW/%MD/%MF memory word overlaps, broken variable references across ST/FBD/LD/SFC/screens/tables, task schedule integrity, FMIds, and ST syntax.",
        annotations(read_only_hint = true)
    )]
    async fn ce_xef_validate(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefValidateParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_validate", move || {
                let (doc, cached, path) = load_xef_from_cache(&cache, &p.path)?;
                let report = validate_project(
                    &doc,
                    ValidateOptions {
                        include_st_lint: p.include_st_lint,
                        include_unused: p.include_unused,
                    },
                );
                Ok(json!({
                    "path": path.to_string_lossy(),
                    "cache_hit": cached,
                    "report": report
                }))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Compares static validation diagnostics before vs. after between two .XEF/.ZEF files, returning added, resolved, unchanged_count, and regression.",
        annotations(read_only_hint = true)
    )]
    async fn ce_xef_validate_diff(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefDiffParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_validate_diff", move || {
                let (doc_a, _, _) = load_xef_from_cache(&cache, &p.path_a)?;
                let (doc_b, _, _) = load_xef_from_cache(&cache, &p.path_b)?;
                let val_a = validate_project(&doc_a, ValidateOptions::full());
                let val_b = validate_project(&doc_b, ValidateOptions::full());
                let diff = diff_validations(&val_a, &val_b);
                Ok(json!({
                    "before": { "ok": val_a.ok, "errors": val_a.errors, "warnings": val_a.warnings },
                    "after": { "ok": val_b.ok, "errors": val_b.errors, "warnings": val_b.warnings },
                    "diff": diff
                }))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Validates a Control Expert exchange file (.XEF, .ZEF, .XFM, .XSY, .XVM, .XDD, .XDB, etc.) against the official Schneider Electric XSD schemas in `<install_dir>\\SrcXmlSchema\\` (Windows/.NET XmlSchemaSet). Pass `schema_dir` to override the auto-discovered schema directory.",
        annotations(read_only_hint = true)
    )]
    async fn ce_xef_xsd_validate(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefXsdValidateParams>,
    ) -> CallToolResult {
        let profile = self.catalog.profile.clone();
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_xsd_validate", move || {
                let path = PathBuf::from(&p.path);
                if !path.is_absolute() {
                    return Err(Error::invalid(format!("path must be absolute: {}", p.path)));
                }
                let schema_dir = match &p.schema_dir {
                    Some(dir) => {
                        let d = PathBuf::from(dir);
                        if !d.is_absolute() {
                            return Err(Error::invalid(format!(
                                "schema_dir must be absolute: {dir}"
                            )));
                        }
                        d
                    }
                    None => profile.resolved_install_dir().join("SrcXmlSchema"),
                };
                let report = validate_against_xsd(&path, &schema_dir)?;
                let mut out = json!(report);
                out["path"] = json!(path.to_string_lossy());
                Ok(out)
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Semantic comparison between two .XEF/.ZEF/.XSY files: metadata, hardware, DDTs, DFBs, variables, tasks, section code diffs, and operator screens. Pass summary_only=true for a compact summary.",
        annotations(read_only_hint = true)
    )]
    async fn ce_xef_diff(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefDiffParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_diff", move || {
                let (doc_a, _, _) = load_xef_from_cache(&cache, &p.path_a)?;
                let (doc_b, _, _) = load_xef_from_cache(&cache, &p.path_b)?;
                Ok(json!(diff_projects(&doc_a, &doc_b, p.summary_only)))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Generates complete Markdown technical documentation for a Control Expert .XEF/.ZEF/.XSY file (hardware, comms, tasks, sections, DDTs, DFBs, variables, screens, cross-references, and validation status). Pass save_to to write directly to disk without dumping large text into tokens.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_xef_doc_export(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefDocExportParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        let protected_dirs = self.protected_dirs.clone();
        let install_dir = self.catalog.profile.install_dir;
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_doc_export", move || {
                let (doc, _, path) = load_xef_from_cache(&cache, &p.path)?;
                let md = generate_markdown(
                    &doc,
                    DocOptions {
                        include_code: p.include_code,
                        include_xrefs: p.include_xrefs,
                        include_validation: p.include_validation,
                    },
                );
                if let Some(save_to) = &p.save_to {
                    let dest = PathBuf::from(save_to);
                    if !dest.is_absolute() {
                        return Err(Error::invalid("save_to must be an absolute path"));
                    }
                    check_write_allowed(&dest, &protected_dirs, install_dir)
                        .map_err(Error::protected)?;
                    std::fs::write(&dest, md.as_bytes()).map_err(|e| {
                        Error::new(
                            "file_error",
                            format!("Could not write {}: {e}", dest.display()),
                        )
                    })?;
                    return Ok(json!({
                        "source": path.to_string_lossy(),
                        "saved_to": dest.to_string_lossy(),
                        "bytes": md.len(),
                        "lines": md.lines().count()
                    }));
                }
                Ok(json!({
                    "source": path.to_string_lossy(),
                    "bytes": md.len(),
                    "lines": md.lines().count(),
                    "markdown": md
                }))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Atomic multi-step offline transaction on a .XEF, .ZEF, or .XSY file: chains `variables` (add/set/delete/rename/clone), `ddts` (add/delete), `sections` (add/update/delete ST/IL), `anim_tables` (add/update/delete), `dfb_sections` (update ST/IL), and `screens` (replace_text/rebind_variable) in memory, runs pre-write validation with rollback on regressions, verifies roundtrip parse, and writes atomically once. Use dry_run=true to preview.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn ce_xef_batch(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefBatchParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        let protected_dirs = self.protected_dirs.clone();
        let install_dir = self.catalog.profile.install_dir;
        result(
            run_blocking_with_ctx(&ctx, "ce_xef_batch", move || {
                let src = PathBuf::from(&p.path);
                if !src.is_absolute() {
                    return Err(Error::invalid("path must be absolute"));
                }
                let save_as = p.save_as.as_deref().map(PathBuf::from);
                if let Some(dest) = &save_as
                    && !dest.is_absolute()
                {
                    return Err(Error::invalid("save_as must be absolute"));
                }
                let outcome = run_batch(
                    &src,
                    &p.steps,
                    save_as.as_deref(),
                    p.overwrite,
                    p.dry_run,
                    p.validate_after,
                    p.fail_on_validation_errors,
                    &protected_dirs,
                    install_dir,
                )?;
                if outcome.written {
                    cache.invalidate(Path::new(&outcome.path));
                }
                Ok(json!(outcome))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Exports variables from a .XEF/.ZEF/.XSY file to CSV (mode='export') or bulk-imports variables from a CSV file/text (mode='import', with dry_run, replace_existing, save_as, and atomic write).",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    fn ce_xef_variables_csv(
        &self,
        Parameters(p): Parameters<XefVariablesCsvParams>,
    ) -> CallToolResult {
        result((|| {
            let (doc, _, src_path) = self.load_xef(&p.path)?;
            match p.mode {
                CsvMode::Export => {
                    let csv = export_variables_csv(&doc);
                    if let Some(out_path) = &p.csv_path {
                        let dest = PathBuf::from(out_path);
                        if !dest.is_absolute() {
                            return Err(Error::invalid("csv_path must be absolute"));
                        }
                        check_write_allowed(
                            &dest,
                            &self.protected_dirs,
                            self.catalog.profile.install_dir,
                        )
                        .map_err(Error::protected)?;
                        std::fs::write(&dest, csv.as_bytes()).map_err(|e| {
                            Error::new("file_error", format!("Could not write CSV: {e}"))
                        })?;
                        return Ok(json!({
                            "mode": "export",
                            "variables": doc.variables.len(),
                            "saved_to": dest.to_string_lossy()
                        }));
                    }
                    Ok(json!({
                        "mode": "export",
                        "variables": doc.variables.len(),
                        "csv": csv
                    }))
                }
                CsvMode::Import => {
                    let csv_body = match (&p.csv_text, &p.csv_path) {
                        (Some(t), _) => t.clone(),
                        (None, Some(cp)) => std::fs::read_to_string(cp).map_err(|e| {
                            Error::new("file_error", format!("Could not read CSV {cp}: {e}"))
                        })?,
                        (None, None) => {
                            return Err(Error::invalid(
                                "Provide `csv_path` or `csv_text` when mode='import'",
                            ));
                        }
                    };
                    let ops = parse_variables_csv(&csv_body, &doc, p.replace_existing)?;
                    let save_as = p.save_as.as_deref().map(PathBuf::from);
                    let outcome = run_batch(
                        &src_path,
                        &[BatchStep::Variables { operations: ops }],
                        save_as.as_deref(),
                        p.overwrite,
                        p.dry_run,
                        true,
                        true,
                        &self.protected_dirs,
                        self.catalog.profile.install_dir,
                    )?;
                    if outcome.written {
                        self.xef_cache.invalidate(Path::new(&outcome.path));
                    }
                    Ok(json!(outcome))
                }
            }
        })())
    }

    #[rmcp::tool(
        description = "Inspects Control Expert operator screens (<IOScreen>) offline from any .XFM, .XEF, or .ZEF file without COM: dimensions, object counts, decoded geometry/texts, and linked varAnim/varPilot variables.",
        annotations(read_only_hint = true)
    )]
    fn ce_screens_inspect(
        &self,
        Parameters(p): Parameters<ScreensInspectParams>,
    ) -> CallToolResult {
        result((|| {
            let (doc, _, path) = self.load_xef(&p.path)?;
            let filter = p.screen.as_deref().map(str::to_lowercase);
            let screens: Vec<Value> = doc
                .screens
                .iter()
                .filter(|s| {
                    filter
                        .as_ref()
                        .is_none_or(|q| s.name.to_lowercase().contains(q))
                })
                .map(|s| {
                    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
                    let mut vars: BTreeMap<(&str, &str), usize> = BTreeMap::new();
                    for o in &s.objects {
                        *by_kind.entry(o.kind.as_str()).or_default() += 1;
                        for l in &o.links {
                            *vars.entry((l.name.as_str(), l.role.as_str())).or_default() += 1;
                        }
                    }
                    let mut v = json!({
                        "name": s.name,
                        "family": s.family,
                        "fm_id": s.fm_id,
                        "width": s.width,
                        "height": s.height,
                        "val_screen": s.val_screen,
                        "comment": s.comment,
                        "object_count": s.objects.len(),
                        "objects_by_kind": by_kind,
                        "variables": vars.iter().map(|((n, r), c)| json!({"name": n, "role": r, "uses": c})).collect::<Vec<_>>()
                    });
                    if p.include_objects {
                        v["objects"] = json!(s.objects);
                    }
                    v
                })
                .collect();
            Ok(json!({
                "path": path.to_string_lossy(),
                "count": screens.len(),
                "screens": screens
            }))
        })())
    }

    #[rmcp::tool(
        description = "Renders a Control Expert operator screen (<IOScreen>) from a .XFM, .XEF, or .ZEF file to SVG 1.1 offline, detecting out-of-bounds and overlapping objects (`layout_issues`). Optionally writes vector SVG (`save_svg`) or rasterized PNG (`save_png`) to disk, or returns an inline multimodal PNG image (`include_image: true`).",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_screens_render(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ScreensRenderParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        let protected_dirs = self.protected_dirs.clone();
        let install_dir = self.catalog.profile.install_dir;
        let outcome = run_blocking_with_ctx(&ctx, "ce_screens_render", move || {
            let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
            if doc.screens.is_empty() {
                return Err(Error::new(
                    "screen_not_found",
                    "No <IOScreen> operator screens found in this file",
                ));
            }
            let target = match &p.screen {
                Some(name) => doc
                    .screens
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            doc.screens.iter().map(|s| s.name.as_str()).collect();
                        let sug = format_suggestions(name, names);
                        Error::new(
                            "screen_not_found",
                            format!("Operator screen `{name}` not found{sug}"),
                        )
                    })?,
                None if doc.screens.len() == 1 => &doc.screens[0],
                None => {
                    let names: Vec<&str> = doc.screens.iter().map(|s| s.name.as_str()).collect();
                    return Err(Error::invalid(format!(
                        "Multiple screens exist ({}); specify `screen`",
                        names.join(", ")
                    )));
                }
            };
            let mut rendered = render_screen_svg(target);
            let svg_str = rendered.svg.clone().unwrap_or_default();

            if let Some(save_svg) = &p.save_svg {
                let dest = PathBuf::from(save_svg);
                if !dest.is_absolute() {
                    return Err(Error::invalid("save_svg must be absolute"));
                }
                check_write_allowed(&dest, &protected_dirs, install_dir)
                    .map_err(Error::protected)?;
                std::fs::write(&dest, svg_str.as_bytes())
                    .map_err(|e| Error::new("file_error", format!("Could not write SVG: {e}")))?;
                rendered.saved_svg = Some(dest.to_string_lossy().into_owned());
            }

            if let Some(save_png) = &p.save_png {
                let dest = PathBuf::from(save_png);
                if !dest.is_absolute() {
                    return Err(Error::invalid("save_png must be absolute"));
                }
                check_write_allowed(&dest, &protected_dirs, install_dir)
                    .map_err(Error::protected)?;
                let png_bytes = render_png::svg_to_png_bytes(&svg_str)?;
                std::fs::write(&dest, &png_bytes)
                    .map_err(|e| Error::new("file_error", format!("Could not write PNG: {e}")))?;
                rendered.saved_png = Some(dest.to_string_lossy().into_owned());
            }

            let image_b64 = if p.include_image {
                Some(render_png::svg_to_png_base64(&svg_str)?)
            } else {
                None
            };

            let want_svg = if p.include_image {
                p.include_svg == Some(true)
            } else {
                p.include_svg
                    .unwrap_or(p.save_svg.is_none() && p.save_png.is_none())
            };
            if !want_svg {
                rendered.svg = None;
            }
            Ok((json!(rendered), image_b64))
        })
        .await;

        match outcome {
            Ok((json_val, Some(b64))) => {
                let mut res = CallToolResult::success(vec![
                    ContentBlock::text(json_val.to_string()),
                    ContentBlock::image(b64, "image/png"),
                ]);
                res.structured_content = Some(json_val);
                res
            }
            Ok((json_val, None)) => result(Ok(json_val)),
            Err(e) => result(Err(e)),
        }
    }

    // =========================================================================
    // High-Level Online COM Project Convenience Tools
    // =========================================================================

    #[rmcp::tool(
        description = "High-level COM helper: returns a one-call summary of the open Control Expert project (name, file path, version, signature, build state, and counts of variables, DDTs, DFBs, tasks, and functional modules). Automatically releases all intermediate COM handles.",
        annotations(read_only_hint = true)
    )]
    async fn ce_project_info(
        &self,
        Parameters(p): Parameters<ProjectInfoParams>,
    ) -> CallToolResult {
        result(project_ops::project_info(self, p).await)
    }

    #[rmcp::tool(
        description = "High-level COM helper: exports the open Control Expert project (.STU) to a .XEF file via IProject.Export and returns its offline executive overview — bridging live COM sessions into instant offline ce_xef_* analysis.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_project_export_xef(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectExportXefParams>,
    ) -> CallToolResult {
        result(
            run_async_with_ctx(
                &ctx,
                "ce_project_export_xef",
                project_ops::project_export_xef(self, p),
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "High-level COM helper: runs IProject.Analyze on the open project (always allowed by policy) and returns the updated build state. Automatically releases intermediate handles.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_project_analyze(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectAnalyzeParams>,
    ) -> CallToolResult {
        result(
            run_async_with_ctx(
                &ctx,
                "ce_project_analyze",
                project_ops::project_analyze(self, p),
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "High-level COM helper: saves the open project via IProject.Save or IProject.SaveAs (enforcing --protect write guards). Requires write access; pass `project` if you already hold a write-access IProject handle.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn ce_project_save(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectSaveParams>,
    ) -> CallToolResult {
        result(
            run_async_with_ctx(&ctx, "ce_project_save", project_ops::project_save(self, p)).await,
        )
    }

    // =========================================================================
    // Original COM / UDE Session, Call & Screen Tools (100% Backward Compatible)
    // =========================================================================

    #[rmcp::tool(
        description = "Checks the installation and version of the Control Expert pserver.dll against the selected profile. compatible=true only confirms that version; it does not test that the COM server starts. Opens no project and connects to no PLC.",
        annotations(read_only_hint = true)
    )]
    async fn ce_probe(&self) -> CallToolResult {
        result(self.runtime.execute(Action::Probe).await)
    }

    #[rmcp::tool(
        description = "Immediate runtime status: phase and duration of the active COM operation, queue and shutdown. Does not call COM and answers even while an open is blocked. A long wait does not cancel the operation.",
        annotations(read_only_hint = true)
    )]
    fn ce_runtime_status(&self) -> CallToolResult {
        result(Ok(self.runtime.status()))
    }

    #[rmcp::tool(
        description = "Always starts a headless Control Expert session (matching the selected profile) through the broker and verifies IsVisible=0. With file_path it opens the project; without a path it creates an empty application. To watch the changes, use ce_viewer_open afterwards (read-only, same session). If it takes long, query ce_runtime_status instead of retrying.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false
        )
    )]
    async fn ce_session_start(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<Session>,
    ) -> CallToolResult {
        let r = run_async_with_ctx(&ctx, "ce_session_start", async {
            if p.file_path
                .as_ref()
                .is_some_and(|p| !Path::new(p).is_absolute())
            {
                return Err(Error::invalid("file_path must be absolute"));
            }
            self.runtime
                .execute(Action::SessionStart {
                    file_path: p.file_path,
                })
                .await
        })
        .await;
        result(r)
    }

    #[rmcp::tool(
        description = "Opens, on request, a read-only view of the agent's own headless session to watch its changes. handle must be application.$object. Uses DisplayStart(psrHmiReadOnly) without a command line; it does not load a copy of the file or enable editing in the UI.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_viewer_open(&self, Parameters(p): Parameters<Handle>) -> CallToolResult {
        result(
            self.runtime
                .execute(Action::ViewerOpen { handle: p.handle })
                .await,
        )
    }

    #[rmcp::tool(
        description = "Creates a catalog coclass by ID and returns a COM handle. Without a validated IApplication only PServerBroker and PServerBrokerContext are allowed; others return application_not_ready. Coclasses of restricted categories (security, private, internal, tests) need their unlock. To open Control Expert use ce_session_start.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn ce_object_create(&self, Parameters(p): Parameters<Create>) -> CallToolResult {
        result(
            self.runtime
                .execute(Action::Create {
                    class_id: p.class_id,
                })
                .await,
        )
    }

    #[rmcp::tool(
        description = "Invokes a catalogued API and may modify the project or a controller. Requires a validated IApplication, except broker startup and diagnostics. Blocked unless unlocked at MCP startup: Build/BuildAll (CE_MCP_ALLOW_BUILD), connections to a PLC (CE_MCP_ALLOW_PLC_CONNECTION), transfers and PLC commands to a non-simulator target (CE_MCP_ALLOW_PLC_WRITE), security administration (CE_MCP_ALLOW_SECURITY_ADMIN) and private/internal/test interfaces (CE_MCP_ALLOW_PRIVATE_APIS). Process termination is always blocked. Check ce_info and ce_api_describe for the effective policy.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn ce_api_call(&self, Parameters(p): Parameters<Call>) -> CallToolResult {
        result(self.invoke(p.handle, &p.api_id, p.arguments).await)
    }

    #[rmcp::tool(
        description = "Exports the operator screens of a top-level functional module to an .XFM file (IFctModule.Export) and returns their structure: screens, object counts and linked variables. importable says whether ce_screens_import can replace the module with that file. Does not modify the project.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_screens_export(&self, Parameters(p): Parameters<ScreensExport>) -> CallToolResult {
        result(screens::export(self, p).await)
    }

    #[rmcp::tool(
        description = "Replaces the operator screens of a top-level functional module with an edited .XFM. Importing over a module never replaces its screens, so this backs up the module, checks that it and the file hold only operator screens, deletes the module (IFctModule.Delete) and imports the file (IFctModules.ImportWithStrategy, Overwrite); on import failure it restores the backup. Then it re-exports and verifies the screens. Needs write access; does not save unless save=true. Use dry_run=true to only check.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn ce_screens_import(&self, Parameters(p): Parameters<ScreensImport>) -> CallToolResult {
        result(screens::import(self, p).await)
    }

    #[rmcp::tool(
        description = "Gets another catalogued IDispatch interface of the same object and returns a new handle. Requires a validated and retained IApplication, except broker startup and diagnostic interfaces. Useful for IConfiguration2 and IProject3.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false
        )
    )]
    async fn ce_object_query(&self, Parameters(p): Parameters<Query>) -> CallToolResult {
        result(
            self.runtime
                .execute(Action::Query {
                    handle: p.handle,
                    interface: p.interface,
                })
                .await,
        )
    }

    #[rmcp::tool(
        description = "Lists the handles retained by this process; does not query the project or the PLC.",
        annotations(read_only_hint = true)
    )]
    async fn ce_objects(&self) -> CallToolResult {
        result(self.runtime.execute(Action::Objects).await)
    }

    #[rmcp::tool(
        description = "Releases one COM reference by handle. Does not save or explicitly close projects; when the last reference is released, Control Expert decides the session lifecycle and unsaved changes may be lost.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn ce_object_release(&self, Parameters(p): Parameters<Handle>) -> CallToolResult {
        result(
            self.runtime
                .execute(Action::Release { handle: p.handle })
                .await,
        )
    }

    #[rmcp::tool(
        description = "Releases every handle of this MCP client. Does not save projects; unsaved changes may be lost when Control Expert ends the session. Previous handles stop being valid.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true
        )
    )]
    async fn ce_reset(&self) -> CallToolResult {
        result(self.runtime.execute(Action::Reset).await)
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
        .with_instructions(format!(
            "EcoStruxure Control Expert (profile {}) offline-first & COM/UDE MCP server. {DISCLAIMER}\n\
             - For .XEF/.ZEF/.XSY/.XFM files, prefer the instant offline `ce_xef_*` and `ce_screens_inspect`/`ce_screens_render` tools (start with `ce_xef_overview`, validate with `ce_xef_validate`, edit atomically with `ce_xef_batch(dry_run=true)`).\n\
             - For live .STU projects via COM: start with `ce_session_start`, use high-level `ce_project_info`/`ce_project_export_xef`/`ce_project_analyze`/`ce_project_save` (or `ce_api_search` + `ce_api_describe` + `ce_api_call`), and always call `ce_reset` when done.\n\
             - If a COM open takes long, query `ce_runtime_status` instead of retrying. Read detailed guides via `resources/read`: `ce://guide/offline-xef`, `ce://guide/com-automation`, `ce://guide/screens-and-policy`.",
            self.catalog.profile.version
        ))
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourcesResult, McpError>> + Send + '_ {
        std::future::ready(Ok(resources::list_resources()))
    }

    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ReadResourceResponse, McpError>> + Send + '_ {
        std::future::ready(resources::read_resource(&request.uri).map(Into::into))
    }

    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListPromptsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(prompts::list_prompts()))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<GetPromptResponse, McpError>> + Send + '_ {
        std::future::ready(prompts::get_prompt(&request).map(Into::into))
    }
}
