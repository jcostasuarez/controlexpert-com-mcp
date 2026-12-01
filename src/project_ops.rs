//! High-level ergonomic COM project wrappers using RAII handle scopes (zero handle leaks).

use crate::{
    com_scope::ComScope,
    config::check_write_allowed,
    error::{Error, Result},
    server::Server,
    xef,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

const PROJECT_NAME: &str = "UnityProServer.IProject.Name:get";
const PROJECT_FILENAME: &str = "UnityProServer.IProject.ProjectFileName:get";
const PROJECT_COMMENT: &str = "UnityProServer.IProject.Comment:get";
const PROJECT_SIGNATURE: &str = "UnityProServer.IProject.CurrentSignature:get";
const PROJECT_BUILD_STATE: &str = "UnityProServer.IProject.InfoBuildState:get";
const PROJECT_GET_VERSION: &str = "UnityProServer.IProject.GetVersion:method";
const PROJECT_VARIABLES: &str = "UnityProServer.IProject.Variables:get";
const PROJECT_DDTS: &str = "UnityProServer.IProject.Ddts:get";
const PROJECT_DFBS: &str = "UnityProServer.IProject.Dfbs:get";
const PROJECT_FCT_MODULES: &str = "UnityProServer.IProject.FctModules:get";
const PROJECT_PROGRAM: &str = "UnityProServer.IProject.Program:get";
const PROJECT_EXPORT: &str = "UnityProServer.IProject.Export:method";
const PROJECT_ANALYZE: &str = "UnityProServer.IProject.Analyze:method";
const PROJECT_SAVE: &str = "UnityProServer.IProject.Save:method";
const PROJECT_SAVE_AS: &str = "UnityProServer.IProject.SaveAs:method";
const VARS_COUNT: &str = "UnityProServer.IVariables.Count:get";
const DDTS_COUNT: &str = "UnityProServer.IDdts.Count:get";
const DFBS_COUNT: &str = "UnityProServer.IDfbs.Count:get";
const FMS_COUNT: &str = "UnityProServer.IFctModules.Count:get";
const PROG_TASKS: &str = "UnityProServer.IProgram.Tasks:get";
const TASKS_COUNT: &str = "UnityProServer.ITasks.Count:get";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectInfoParams {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// Optional project.$object handle to reuse instead of querying IApplication.Project.
    pub project: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectExportXefParams {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// Optional project.$object handle to reuse.
    pub project: Option<String>,
    /// Absolute path of the .XEF file to write.
    #[serde(alias = "path")]
    pub file_path: String,
    /// Include the parsed offline executive overview in the response (default: true).
    #[serde(default = "default_true")]
    pub include_overview: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectAnalyzeParams {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// Optional project.$object handle to reuse.
    pub project: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectSaveParams {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// Optional write-access project.$object handle to reuse.
    pub project: Option<String>,
    /// Optional destination .STU file path (uses IProject.SaveAs instead of IProject.Save).
    pub save_as: Option<String>,
}

fn default_true() -> bool {
    true
}

pub async fn project_info(server: &Server, p: ProjectInfoParams) -> Result<Value> {
    let mut scope = ComScope::new(server);
    let res = async {
        let proj = scope
            .project(&p.handle, p.project.as_deref(), false)
            .await?;
        let name = scope.call(&proj, PROJECT_NAME, &[]).await.ok();
        let file_name = scope.call(&proj, PROJECT_FILENAME, &[]).await.ok();
        let comment = scope.call(&proj, PROJECT_COMMENT, &[]).await.ok();
        let signature = scope.call(&proj, PROJECT_SIGNATURE, &[]).await.ok();
        let build_state = scope.call(&proj, PROJECT_BUILD_STATE, &[]).await.ok();
        let version = scope
            .call_raw(&proj, PROJECT_GET_VERSION, &[])
            .await
            .ok()
            .map(|v| v["outputs"].clone());

        let vars_count = match scope.object(&proj, PROJECT_VARIABLES, &[]).await {
            Ok(h) => scope.call(&h, VARS_COUNT, &[]).await.ok(),
            Err(_) => None,
        };
        let ddts_count = match scope.object(&proj, PROJECT_DDTS, &[]).await {
            Ok(h) => scope.call(&h, DDTS_COUNT, &[]).await.ok(),
            Err(_) => None,
        };
        let dfbs_count = match scope.object(&proj, PROJECT_DFBS, &[]).await {
            Ok(h) => scope.call(&h, DFBS_COUNT, &[]).await.ok(),
            Err(_) => None,
        };
        let fm_count = match scope.object(&proj, PROJECT_FCT_MODULES, &[]).await {
            Ok(h) => scope.call(&h, FMS_COUNT, &[]).await.ok(),
            Err(_) => None,
        };
        let tasks_count = match scope.object(&proj, PROJECT_PROGRAM, &[]).await {
            Ok(prog) => match scope.object(&prog, PROG_TASKS, &[]).await {
                Ok(tasks) => scope.call(&tasks, TASKS_COUNT, &[]).await.ok(),
                Err(_) => None,
            },
            Err(_) => None,
        };

        Ok(json!({
            "name": name,
            "file_name": file_name,
            "comment": comment,
            "signature": signature,
            "build_state": build_state,
            "version": version,
            "counts": {
                "variables": vars_count,
                "ddts": ddts_count,
                "dfbs": dfbs_count,
                "functional_modules": fm_count,
                "tasks": tasks_count
            }
        }))
    }
    .await;
    scope.release().await;
    res
}

pub async fn project_export_xef(server: &Server, p: ProjectExportXefParams) -> Result<Value> {
    let path = PathBuf::from(&p.file_path);
    if !path.is_absolute() {
        return Err(Error::invalid("file_path must be an absolute path"));
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xef"))
    {
        return Err(Error::invalid("file_path must have the .XEF extension"));
    }
    if !path.parent().is_some_and(|d| d.is_dir()) {
        return Err(Error::invalid("The destination folder does not exist"));
    }
    check_write_allowed(
        &path,
        &server.protected_dirs,
        server.catalog.profile.install_dir,
    )
    .map_err(Error::protected)?;

    let mut scope = ComScope::new(server);
    let exported = async {
        let proj = scope
            .project(&p.handle, p.project.as_deref(), false)
            .await?;
        scope
            .call(
                &proj,
                PROJECT_EXPORT,
                &[("FileNameToExport", json!(path.to_string_lossy()))],
            )
            .await
    }
    .await;
    scope.release().await;
    exported?;

    server.xef_cache.invalidate(&path);
    let mut out = json!({
        "file_path": path.to_string_lossy(),
        "exported": true,
        "next_steps": [
            "ce_xef_validate",
            "ce_xef_cross_references",
            "ce_xef_variables",
            "ce_xef_sections",
            "ce_xef_doc_export"
        ]
    });
    if p.include_overview {
        let (doc, _) = server.xef_cache.load(&path)?;
        out["overview"] = xef::overview(&doc);
    }
    Ok(out)
}

pub async fn project_analyze(server: &Server, p: ProjectAnalyzeParams) -> Result<Value> {
    let mut scope = ComScope::new(server);
    let res = async {
        let proj = scope
            .project(&p.handle, p.project.as_deref(), false)
            .await?;
        let analyze_return = scope.call(&proj, PROJECT_ANALYZE, &[]).await?;
        let build_state = scope.call(&proj, PROJECT_BUILD_STATE, &[]).await.ok();
        Ok(json!({
            "analyzed": true,
            "return": analyze_return,
            "build_state": build_state
        }))
    }
    .await;
    scope.release().await;
    res
}

pub async fn project_save(server: &Server, p: ProjectSaveParams) -> Result<Value> {
    if let Some(dest) = &p.save_as {
        let path = PathBuf::from(dest);
        if !path.is_absolute() {
            return Err(Error::invalid("save_as must be an absolute path"));
        }
        check_write_allowed(
            &path,
            &server.protected_dirs,
            server.catalog.profile.install_dir,
        )
        .map_err(Error::protected)?;
    }
    let mut scope = ComScope::new(server);
    let res = async {
        let proj = scope.project(&p.handle, p.project.as_deref(), true).await?;
        if let Some(dest) = &p.save_as {
            scope
                .call(&proj, PROJECT_SAVE_AS, &[("FileName", json!(dest))])
                .await?;
            Ok(json!({ "saved": true, "mode": "save_as", "file_path": dest }))
        } else {
            scope.call(&proj, PROJECT_SAVE, &[]).await?;
            let current_file = scope.call(&proj, PROJECT_FILENAME, &[]).await.ok();
            Ok(json!({ "saved": true, "mode": "save", "file_path": current_file }))
        }
    }
    .await;
    scope.release().await;
    res
}
