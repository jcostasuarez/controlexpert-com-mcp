//! Online COM/UDE session, project helper, and generic API invocation MCP tools.

use crate::{
    check::{ProjectCheckParams, project_check},
    config::is_strictly_absolute,
    error::Error,
    project_ops::{
        self, ProjectAnalyzeParams, ProjectExportXefParams, ProjectInfoParams, ProjectSaveParams,
    },
    runtime::Action,
    server::Server,
    server_params::{Call, Create, Handle, Query, Session},
    tools::run_async_with_ctx,
};
use rmcp::{
    RoleServer, handler::server::wrapper::Parameters, model::CallToolResult,
    service::RequestContext,
};
use std::path::Path;

#[rmcp::tool_router(router = com_tool_router, vis = "pub(crate)")]
impl Server {
    #[rmcp::tool(
        description = "High-level COM helper: returns a one-call summary of the open Control Expert project (name, file path, version, signature, build state, and counts of variables, DDTs, DFBs, tasks, and functional modules). Automatically releases all intermediate COM handles.",
        annotations(read_only_hint = true)
    )]
    async fn ce_project_info(
        &self,
        Parameters(p): Parameters<ProjectInfoParams>,
    ) -> CallToolResult {
        self.result(project_ops::project_info(&self.session, p).await)
    }

    #[rmcp::tool(
        description = "High-level COM helper: exports the open Control Expert project (.STU) to a .ZEF or .XEF file (an M580 project only exports to .ZEF) via IProject.Export (enforcing PathPolicy and overwrite=false by default) and returns its offline executive overview — bridging live COM sessions into instant offline ce_xef_* analysis.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true
        )
    )]
    async fn ce_project_export_xef(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectExportXefParams>,
    ) -> CallToolResult {
        self.result(
            run_async_with_ctx(
                &ctx,
                "ce_project_export_xef",
                project_ops::project_export_xef(&self.session, p),
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "High-level COM helper: runs IProject.Analyze on the open project (always allowed by policy) and returns ok, the errors and warnings of Control Expert with their section, line and code, and the updated build state. Takes write access and gives it back; pass `project` if you already hold a write-access IProject handle.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_project_analyze(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectAnalyzeParams>,
    ) -> CallToolResult {
        self.result(
            run_async_with_ctx(
                &ctx,
                "ce_project_analyze",
                project_ops::project_analyze(&self.session, p),
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "Takes a .ZEF/.XEF project file through Control Expert and back in one call: validates it, imports it in a new headless session, analyzes, builds, exports it again and compares the export with the file. ok=true means no errors and the same logic; otherwise steps, messages (section, line, code) and comparison say what failed or what Control Expert dropped. Only reads the file, closes its session and never connects to a PLC or the simulator. Takes about 20 to 60 seconds.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn ce_project_check(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectCheckParams>,
    ) -> CallToolResult {
        self.result(
            run_async_with_ctx(&ctx, "ce_project_check", project_check(&self.session, p)).await,
        )
    }

    #[rmcp::tool(
        description = "High-level COM helper: saves the open project via IProject.Save or IProject.SaveAs (enforcing PathPolicy write guards on both save_as and in-place saves). Requires write access; pass `project` if you already hold a write-access IProject handle.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn ce_project_save(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ProjectSaveParams>,
    ) -> CallToolResult {
        if let Err(e) = self.session.path_policy.require_writable("ce_project_save") {
            return self.result(Err(e));
        }
        self.result(
            run_async_with_ctx(
                &ctx,
                "ce_project_save",
                project_ops::project_save(&self.session, p),
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "Checks the installation and version of the Control Expert pserver.dll against the selected profile. compatible=true only confirms that version; it does not test that the COM server starts. Opens no project and connects to no PLC.",
        annotations(read_only_hint = true)
    )]
    async fn ce_probe(&self) -> CallToolResult {
        self.result(match self.session.require_runtime() {
            Ok(rt) => rt.execute(Action::Probe).await,
            Err(e) => Err(e),
        })
    }

    #[rmcp::tool(
        description = "Immediate runtime status: phase and duration of the active COM operation, queue and shutdown. Does not call COM and answers even while an open is blocked. A long wait does not cancel the operation.",
        annotations(read_only_hint = true)
    )]
    fn ce_runtime_status(&self) -> CallToolResult {
        self.result(self.session.require_runtime().map(|rt| rt.status()))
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
            let rt = self.session.require_runtime()?;
            if p.file_path
                .as_ref()
                .is_some_and(|raw| !is_strictly_absolute(Path::new(raw)))
            {
                return Err(Error::invalid("file_path must be absolute"));
            }
            rt.execute(Action::SessionStart {
                file_path: p.file_path,
            })
            .await
        })
        .await;
        self.result(r)
    }

    #[rmcp::tool(
        description = "Opens, on request, a read-only view of the agent's own headless session to watch its changes. handle must be application.$object. Uses DisplayStart(psrHmiReadOnly) without a command line; it does not load a copy of the file or enable editing in the UI.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn ce_viewer_open(&self, Parameters(p): Parameters<Handle>) -> CallToolResult {
        self.result(match self.session.require_runtime() {
            Ok(rt) => rt.execute(Action::ViewerOpen { handle: p.handle }).await,
            Err(e) => Err(e),
        })
    }

    #[rmcp::tool(
        description = "Creates a catalog coclass by ID and returns a COM handle. Without a validated IApplication only PServerBroker and PServerBrokerContext are allowed; others return application_not_ready. Coclasses of restricted categories (security, private, internal, tests) need their unlock. To open Control Expert use ce_session_start.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn ce_object_create(&self, Parameters(p): Parameters<Create>) -> CallToolResult {
        if let Err(e) = self
            .session
            .path_policy
            .require_writable("ce_object_create")
        {
            return self.result(Err(e));
        }
        self.result(match self.session.require_runtime() {
            Ok(rt) => {
                rt.execute(Action::Create {
                    class_id: p.class_id,
                })
                .await
            }
            Err(e) => Err(e),
        })
    }

    #[rmcp::tool(
        description = "Invokes a catalogued API and may modify the project or a controller. Enforces PathPolicy on write/export/save/put path arguments. Requires a validated IApplication, except broker startup and diagnostics. Blocked unless unlocked at MCP startup: Build/BuildAll (CE_MCP_ALLOW_BUILD), connections to a PLC (CE_MCP_ALLOW_PLC_CONNECTION), transfers and PLC commands to a non-simulator target (CE_MCP_ALLOW_PLC_WRITE), security administration (CE_MCP_ALLOW_SECURITY_ADMIN) and private/internal/test interfaces (CE_MCP_ALLOW_PRIVATE_APIS). Process termination is always blocked. Check ce_info and ce_api_describe for the effective policy.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn ce_api_call(&self, Parameters(p): Parameters<Call>) -> CallToolResult {
        self.result(
            self.session
                .invoke_api_call(p.handle, &p.api_id, p.arguments)
                .await,
        )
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
        self.result(match self.session.require_runtime() {
            Ok(rt) => {
                rt.execute(Action::Query {
                    handle: p.handle,
                    interface: p.interface,
                })
                .await
            }
            Err(e) => Err(e),
        })
    }

    #[rmcp::tool(
        description = "Lists the handles retained by this process; does not query the project or the PLC.",
        annotations(read_only_hint = true)
    )]
    async fn ce_objects(&self) -> CallToolResult {
        self.result(match self.session.require_runtime() {
            Ok(rt) => rt.execute(Action::Objects).await,
            Err(e) => Err(e),
        })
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
        self.result(match self.session.require_runtime() {
            Ok(rt) => rt.execute(Action::Release { handle: p.handle }).await,
            Err(e) => Err(e),
        })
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
        self.result(match self.session.require_runtime() {
            Ok(rt) => rt.execute(Action::Reset).await,
            Err(e) => Err(e),
        })
    }
}
