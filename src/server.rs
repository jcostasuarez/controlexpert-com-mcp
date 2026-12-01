//! Core MCP server state, profile & read-only router assembly, and `ServerHandler`.
//!
//! Individual tool implementations live in [`crate::tools`].

use crate::{
    catalog::Catalog,
    config::{Config, PathPolicy, ToolProfile},
    error::{Error, Result as CeResult},
    policy::ExecutionPolicy,
    prompts, resources,
    runtime::{Action, Runtime},
    tools::{
        MAX_CONCURRENT_BLOCKING_JOBS, MIN_MAX_RESPONSE_BYTES, combined_tool_router,
        format_tool_result, format_tool_result_with_image, max_response_bytes_from_env,
    },
    versions::{Profile, ProfileMatch},
    xef::XefCache,
};
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{
        CallToolResult, GetPromptRequestParams, GetPromptResponse, Implementation,
        ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult,
        PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
        ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Semaphore;

pub const SERVER_NAME: &str = "controlexpert-com-mcp";
/// Single source of truth for the pinned RMCP SDK version reported in `ce_info`.
pub const RMCP_SDK_VERSION: &str = "RMCP 3.12.0";
pub(crate) const DISCLAIMER: &str = "Unofficial project; not affiliated with, endorsed by or supported by Schneider Electric. EcoStruxure and Control Expert are trademarks of their respective owners.";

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

/// Mutating tools hidden from the tool router when `--read-only` / `CE_MCP_READ_ONLY=1` is active.
///
/// Tools that have both read-only inline modes and optional file-write/import modes
/// (`ce_xef_variables_csv`, `ce_xef_doc_export`, `ce_screens_render`) remain visible
/// for inline reads while rejecting disk writes / import mode via [`PathPolicy`].
pub const READ_ONLY_HIDDEN_TOOLS: &[&str] = &[
    "ce_xef_batch",
    "ce_project_save",
    "ce_screens_import",
    "ce_api_call",
    "ce_object_create",
];

const PROJECT_FILENAME_GET: &str = "UnityProServer.IProject.ProjectFileName:get";

#[derive(Clone)]
pub struct Server {
    pub catalog: Arc<Catalog>,
    pub runtime: Option<Runtime>,
    pub xef_cache: XefCache,
    pub path_policy: Arc<PathPolicy>,
    pub execution_policy: ExecutionPolicy,
    pub max_response_bytes: usize,
    pub protected_dirs: Vec<PathBuf>,
    pub resolved_install_dir: PathBuf,
    pub profile: ToolProfile,
    pub profile_match: ProfileMatch,
    pub tool_router: ToolRouter<Self>,
    pub(crate) blocking_sem: Arc<Semaphore>,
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
        Self::from_config_with_profile(cfg, ce_profile, profile_match)
    }

    pub fn from_config_with_profile(
        cfg: &Config,
        ce_profile: Profile,
        profile_match: ProfileMatch,
    ) -> CeResult<Self> {
        let resolved_install_dir = ce_profile.resolved_install_dir();
        let path_policy = Arc::new(cfg.build_effective_path_policy(&resolved_install_dir)?);
        let protected_dirs = path_policy.protected_dirs().to_vec();
        let catalog = Arc::new(Catalog::load(ce_profile)?);

        // Skip spawning the Windows COM STA thread entirely when running offline.
        let runtime = if cfg.profile == ToolProfile::Offline {
            None
        } else {
            Some(Runtime::start_with_options(
                catalog.clone(),
                cfg.slow_call_after,
            )?)
        };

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
        if path_policy.is_read_only() {
            for tool in READ_ONLY_HIDDEN_TOOLS {
                router = router.with_disabled(*tool);
            }
        }

        Ok(Self {
            catalog,
            runtime,
            xef_cache: XefCache::new(),
            path_policy,
            execution_policy: ExecutionPolicy::from_env(),
            max_response_bytes: max_response_bytes_from_env(),
            protected_dirs,
            resolved_install_dir,
            profile: cfg.profile,
            profile_match,
            tool_router: router,
            blocking_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_BLOCKING_JOBS)),
        })
    }

    pub fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes.max(MIN_MAX_RESPONSE_BYTES);
        self
    }

    pub fn with_execution_policy(mut self, policy: ExecutionPolicy) -> Self {
        self.execution_policy = policy;
        self
    }

    pub fn enabled_tool_names(&self) -> HashSet<String> {
        self.tool_router
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect()
    }

    pub fn result(&self, r: CeResult<Value>) -> CallToolResult {
        format_tool_result(r, self.max_response_bytes)
    }

    pub fn result_with_image(&self, r: CeResult<(Value, Option<String>)>) -> CallToolResult {
        format_tool_result_with_image(r, self.max_response_bytes)
    }

    pub fn tool_router() -> ToolRouter<Self> {
        combined_tool_router()
    }

    pub fn require_runtime(&self) -> CeResult<&Runtime> {
        self.runtime
            .as_ref()
            .ok_or_else(|| Error::offline("COM runtime is disabled under --profile offline"))
    }

    pub(crate) async fn invoke(
        &self,
        handle: String,
        api_id: &str,
        args: BTreeMap<String, Value>,
    ) -> CeResult<Value> {
        let runtime = self.require_runtime()?;
        let operation = self.catalog.prepare(api_id, &args)?;
        runtime
            .execute(Action::Call {
                handle,
                operation: Box::new(operation),
                arguments: args,
            })
            .await
    }

    /// Invokes a catalogued COM API through `ce_api_call`, enforcing read-only
    /// mode, write-path [`PathPolicy`] checks on all write/export/save/put path
    /// parameters, and in-place `IProject*.Save` path protection.
    pub async fn invoke_api_call(
        &self,
        handle: String,
        api_id: &str,
        args: BTreeMap<String, Value>,
    ) -> CeResult<Value> {
        self.path_policy
            .require_writable(&format!("ce_api_call({api_id})"))?;
        let operation = self.catalog.prepare(api_id, &args)?;
        self.path_policy.check_api_call(&operation, &args)?;

        if operation.name.eq_ignore_ascii_case("Save")
            && operation.interface.contains("IProject")
            && operation.kind == "method"
        {
            self.guard_inplace_project_save(&handle).await?;
        }

        let runtime = self.require_runtime()?;
        runtime
            .execute(Action::Call {
                handle,
                operation: Box::new(operation),
                arguments: args,
            })
            .await
    }

    /// Queries `ProjectFileName` on `project_handle` and checks it against
    /// [`PathPolicy`] before allowing an in-place `IProject.Save`.
    pub(crate) async fn guard_inplace_project_save(&self, project_handle: &str) -> CeResult<()> {
        let out = self
            .invoke(
                project_handle.to_owned(),
                PROJECT_FILENAME_GET,
                BTreeMap::new(),
            )
            .await?;
        if let Some(file_name) = out["return"].as_str()
            && !file_name.trim().is_empty()
        {
            self.path_policy.check_write_path(Path::new(file_name))?;
        }
        Ok(())
    }

    fn build_instructions(&self) -> String {
        let enabled = self.enabled_tool_names();
        let has = |name: &str| enabled.contains(name);

        let mut lines = vec![format!(
            "EcoStruxure Control Expert (profile {}, tool_profile={}, read_only={}) offline-first & COM/UDE MCP server. {DISCLAIMER}",
            self.catalog.profile.version,
            self.profile.as_str(),
            self.path_policy.is_read_only()
        )];

        if self.path_policy.is_read_only() {
            lines.push(
                "- Running in --read-only mode: all mutating tools and disk writes are disabled."
                    .into(),
            );
        }

        // Offline workflow line dynamically derived from enabled tools.
        let mut offline_steps = Vec::new();
        if has("ce_xef_overview") {
            offline_steps.push("start with `ce_xef_overview`");
        }
        if has("ce_xef_validate") {
            offline_steps.push("validate with `ce_xef_validate`");
        }
        if !self.path_policy.is_read_only() && has("ce_xef_batch") {
            offline_steps.push("edit atomically with `ce_xef_batch(dry_run=true)`");
        }
        let mut screen_tools = Vec::new();
        if has("ce_screens_inspect") {
            screen_tools.push("`ce_screens_inspect`");
        }
        if has("ce_screens_render") {
            screen_tools.push("`ce_screens_render`");
        }
        if !offline_steps.is_empty() || !screen_tools.is_empty() {
            let screen_part = if screen_tools.is_empty() {
                String::new()
            } else {
                format!(" and {}", screen_tools.join("/"))
            };
            let steps_part = if offline_steps.is_empty() {
                String::new()
            } else {
                format!(" ({})", offline_steps.join(", "))
            };
            lines.push(format!(
                "- For .XEF/.ZEF/.XSY/.XFM files, prefer the instant offline `ce_xef_*`{screen_part} tools{steps_part}."
            ));
        }

        // Live COM workflow line dynamically derived ONLY from enabled COM tools.
        if has("ce_session_start") {
            let project_tools: Vec<&str> = [
                "ce_project_info",
                "ce_project_export_xef",
                "ce_project_analyze",
                "ce_project_save",
            ]
            .into_iter()
            .filter(|t| has(t))
            .collect();

            let api_tools: Vec<&str> = ["ce_api_search", "ce_api_describe", "ce_api_call"]
                .into_iter()
                .filter(|t| has(t))
                .collect();

            let mut com_parts = vec!["start with `ce_session_start`".to_owned()];
            if !project_tools.is_empty() {
                let formatted: Vec<String> =
                    project_tools.iter().map(|t| format!("`{t}`")).collect();
                com_parts.push(format!("use {}", formatted.join("/")));
            }
            if !api_tools.is_empty() {
                let formatted: Vec<String> = api_tools.iter().map(|t| format!("`{t}`")).collect();
                com_parts.push(format!("catalog/API tools: {}", formatted.join(" + ")));
            }
            if has("ce_reset") {
                com_parts.push("always call `ce_reset` when done".to_owned());
            }
            lines.push(format!(
                "- For live .STU projects via COM: {}.",
                com_parts.join("; ")
            ));

            if has("ce_runtime_status") {
                lines.push(
                    "- If a COM open takes long, query `ce_runtime_status` instead of retrying."
                        .into(),
                );
            }
        }

        let uris: Vec<String> = resources::list_resources_for_profile(self.profile)
            .resources
            .into_iter()
            .map(|r| format!("`{}`", r.uri))
            .collect();
        if !uris.is_empty() {
            lines.push(format!(
                "- Read detailed guides via `resources/read`: {} (plus `ce://guide/codes` for error & validation codes).",
                uris.join(", ")
            ));
        }
        lines.join("\n")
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
        .with_instructions(self.build_instructions())
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourcesResult, McpError>> + Send + '_ {
        std::future::ready(Ok(resources::list_resources_for_profile(self.profile)))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourceTemplatesResult, McpError>> + Send + '_
    {
        std::future::ready(Ok(resources::list_resource_templates()))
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
        let enabled = self.enabled_tool_names();
        let ro = self.path_policy.is_read_only();
        std::future::ready(Ok(prompts::list_prompts_for_tools(&enabled, ro)))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<GetPromptResponse, McpError>> + Send + '_ {
        let enabled = self.enabled_tool_names();
        let ro = self.path_policy.is_read_only();
        std::future::ready(prompts::get_prompt_for_tools(&request, &enabled, ro).map(Into::into))
    }
}
