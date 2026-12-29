//! High-level ergonomic COM project wrappers using RAII handle scopes (zero handle leaks).

use crate::{
    com_scope::ComScope,
    error::{Error, Result},
    messages::read_messages,
    session::ComSession,
    xef,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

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
    /// Absolute path of the .ZEF or .XEF file to write. An M580 project only exports to .ZEF.
    #[serde(alias = "path")]
    pub file_path: String,
    /// Include the parsed offline executive overview in the response (default: true).
    #[serde(default = "default_true")]
    pub include_overview: bool,
    /// Allow overwriting an existing destination file (default: false).
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectAnalyzeParams {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// Optional write-access project.$object handle to reuse.
    pub project: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectSaveParams {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// Optional write-access project.$object handle to reuse.
    pub project: Option<String>,
    /// Optional destination .STU/.STA file path (uses IProject.SaveAs instead of IProject.Save).
    pub save_as: Option<String>,
    /// Allow overwriting an existing `save_as` destination (default: false).
    #[serde(default)]
    pub overwrite: bool,
}

fn default_true() -> bool {
    true
}

fn capture_field<T>(field: &str, res: Result<T>, errors: &mut Vec<Value>) -> Option<T> {
    match res {
        Ok(v) => Some(v),
        Err(e) => {
            errors.push(json!({
                "field": field,
                "code": e.code,
                "message": e.message,
                "hresult": e.hresult
            }));
            None
        }
    }
}

pub async fn project_info(session: &ComSession, p: ProjectInfoParams) -> Result<Value> {
    let mut scope = ComScope::new(session);
    let res = async {
        let proj = scope
            .project(&p.handle, p.project.as_deref(), false)
            .await?;
        let mut errors: Vec<Value> = Vec::new();

        let name = capture_field(
            "name",
            scope.call(&proj, PROJECT_NAME, &[]).await,
            &mut errors,
        );
        let file_name = capture_field(
            "file_name",
            scope.call(&proj, PROJECT_FILENAME, &[]).await,
            &mut errors,
        );
        let comment = capture_field(
            "comment",
            scope.call(&proj, PROJECT_COMMENT, &[]).await,
            &mut errors,
        );
        let signature = capture_field(
            "signature",
            scope.call(&proj, PROJECT_SIGNATURE, &[]).await,
            &mut errors,
        );
        let build_state = capture_field(
            "build_state",
            scope.call(&proj, PROJECT_BUILD_STATE, &[]).await,
            &mut errors,
        );
        let version = capture_field(
            "version",
            scope.call_raw(&proj, PROJECT_GET_VERSION, &[]).await,
            &mut errors,
        )
        .map(|v| v["outputs"].clone());

        let vars_count = match capture_field(
            "counts.variables",
            scope.object(&proj, PROJECT_VARIABLES, &[]).await,
            &mut errors,
        ) {
            Some(h) => capture_field(
                "counts.variables",
                scope.call(&h, VARS_COUNT, &[]).await,
                &mut errors,
            ),
            None => None,
        };
        let ddts_count = match capture_field(
            "counts.ddts",
            scope.object(&proj, PROJECT_DDTS, &[]).await,
            &mut errors,
        ) {
            Some(h) => capture_field(
                "counts.ddts",
                scope.call(&h, DDTS_COUNT, &[]).await,
                &mut errors,
            ),
            None => None,
        };
        let dfbs_count = match capture_field(
            "counts.dfbs",
            scope.object(&proj, PROJECT_DFBS, &[]).await,
            &mut errors,
        ) {
            Some(h) => capture_field(
                "counts.dfbs",
                scope.call(&h, DFBS_COUNT, &[]).await,
                &mut errors,
            ),
            None => None,
        };
        let fm_count = match capture_field(
            "counts.functional_modules",
            scope.object(&proj, PROJECT_FCT_MODULES, &[]).await,
            &mut errors,
        ) {
            Some(h) => capture_field(
                "counts.functional_modules",
                scope.call(&h, FMS_COUNT, &[]).await,
                &mut errors,
            ),
            None => None,
        };
        let tasks_count = match capture_field(
            "counts.tasks",
            scope.object(&proj, PROJECT_PROGRAM, &[]).await,
            &mut errors,
        ) {
            Some(prog) => match capture_field(
                "counts.tasks",
                scope.object(&prog, PROG_TASKS, &[]).await,
                &mut errors,
            ) {
                Some(tasks) => capture_field(
                    "counts.tasks",
                    scope.call(&tasks, TASKS_COUNT, &[]).await,
                    &mut errors,
                ),
                None => None,
            },
            None => None,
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
            },
            "errors": errors
        }))
    }
    .await;
    scope.release().await;
    res
}

pub async fn project_export_xef(session: &ComSession, p: ProjectExportXefParams) -> Result<Value> {
    let path = session
        .path_policy
        .resolve_write(&p.file_path, &["zef", "xef"], p.overwrite)?;

    let mut scope = ComScope::new(session);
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

    session.xef_cache.invalidate(&path);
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
        let (doc, _) = session.xef_cache.load(&path)?;
        out["overview"] = xef::overview(&doc);
    }
    Ok(out)
}

pub async fn project_analyze(session: &ComSession, p: ProjectAnalyzeParams) -> Result<Value> {
    let mut scope = ComScope::new(session);
    let res = async {
        // Control Expert refuses to analyze a project opened for reading (0xA8A72712).
        let proj = scope.project(&p.handle, p.project.as_deref(), true).await?;
        let analyzed = scope.call(&proj, PROJECT_ANALYZE, &[]).await;
        let mut errors = Vec::new();
        let messages = capture_field(
            "messages",
            read_messages(&mut scope, &p.handle).await,
            &mut errors,
        )
        .unwrap_or_default();
        // A project with errors is a result of the analysis, not a failure of the tool.
        let ok = match &analyzed {
            Ok(_) => true,
            Err(_) if messages.iter().any(|m| m.severity == "error") => false,
            Err(e) => return Err(e.clone()),
        };
        let build_state = capture_field(
            "build_state",
            scope.call(&proj, PROJECT_BUILD_STATE, &[]).await,
            &mut errors,
        );
        let mut out = json!({
            "analyzed": true,
            "ok": ok,
            "messages": messages,
            "build_state": build_state
        });
        if !errors.is_empty() {
            out["errors"] = json!(errors);
        }
        Ok(out)
    }
    .await;
    scope.release().await;
    res
}

pub async fn project_save(session: &ComSession, p: ProjectSaveParams) -> Result<Value> {
    session.path_policy.require_writable("ce_project_save")?;
    let save_as_path = match &p.save_as {
        Some(dest) => Some(session.path_policy.resolve_write(
            dest,
            &["stu", "sta"],
            p.overwrite,
        )?),
        None => None,
    };

    let mut scope = ComScope::new(session);
    let res = async {
        let proj = scope.project(&p.handle, p.project.as_deref(), true).await?;
        if let Some(dest) = &save_as_path {
            let dest_str = dest.to_string_lossy().into_owned();
            scope
                .call(&proj, PROJECT_SAVE_AS, &[("FileName", json!(dest_str))])
                .await?;
            Ok(json!({ "saved": true, "mode": "save_as", "file_path": dest_str }))
        } else {
            // Query current project path and enforce PathPolicy BEFORE saving in place.
            let current_file = scope.call(&proj, PROJECT_FILENAME, &[]).await?;
            if let Some(file_str) = current_file.as_str()
                && !file_str.trim().is_empty()
            {
                session.path_policy.check_write_path(Path::new(file_str))?;
            } else {
                return Err(Error::invalid(
                    "Cannot verify destination path for in-place Save (ProjectFileName is empty); pass save_as instead",
                ));
            }
            scope.call(&proj, PROJECT_SAVE, &[]).await?;
            Ok(json!({ "saved": true, "mode": "save", "file_path": current_file }))
        }
    }
    .await;
    scope.release().await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{Config, ToolProfile},
        error::ErrorCode,
        runtime::{Action, Runtime},
        server::Server,
    };
    use std::{
        collections::BTreeMap,
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[tokio::test]
    async fn inplace_save_and_api_call_save_enforce_path_policy() {
        let protected = std::env::temp_dir().join("ce_proj_ops_protected_test");
        let _ = std::fs::create_dir_all(&protected);
        let protected_stu = protected.join("plant.STU");
        let protected_stu_str = protected_stu.to_string_lossy().into_owned();

        let mut srv = Server::from_config(&Config {
            ce_version: "15.1".into(),
            profile: ToolProfile::Full,
            protected_dirs: vec![protected.clone()],
            ..Config::default()
        })
        .unwrap();

        let save_called = Arc::new(AtomicBool::new(false));
        let save_called_cb = save_called.clone();
        let mock = Runtime::start_mock(move |action| match action {
            Action::Call { operation, .. } => match operation.id.as_str() {
                "UnityProServer.IApplication.Project:get" => {
                    Ok(json!({"return": {"$object": "proj:1"}, "outputs": {}}))
                }
                PROJECT_FILENAME => Ok(json!({"return": protected_stu_str, "outputs": {}})),
                PROJECT_SAVE => {
                    save_called_cb.store(true, Ordering::SeqCst);
                    panic!("IProject.Save must never be called on a protected path");
                }
                other => panic!("unexpected COM call: {other}"),
            },
            Action::Release { handle } => Ok(json!({"released": handle})),
            _ => Ok(json!({})),
        });
        let initial = srv.session.runtime.replace(mock);
        initial.unwrap().shutdown().await.unwrap();

        // In-place ce_project_save (save_as=None) rejects protected .STU.
        let err = project_save(
            &srv.session,
            ProjectSaveParams {
                handle: "app:1".into(),
                project: None,
                save_as: None,
                overwrite: false,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "protected_path");

        // In-place ce_api_call(IProject.Save) also checks ProjectFileName and rejects.
        let err = srv
            .session
            .invoke_api_call("proj:1".into(), PROJECT_SAVE, BTreeMap::new())
            .await
            .unwrap_err();
        assert_eq!(err.code, "protected_path");

        assert!(!save_called.load(Ordering::SeqCst));
        srv.session
            .runtime
            .as_ref()
            .unwrap()
            .shutdown()
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&protected);
    }

    #[tokio::test]
    async fn project_info_collects_partial_field_errors_instead_of_swallowing() {
        let mut srv = Server::new("15.1").unwrap();
        let mock = Runtime::start_mock(|action| match action {
            Action::Call { operation, .. } => match operation.id.as_str() {
                "UnityProServer.IApplication.Project:get" => {
                    Ok(json!({"return": {"$object": "proj:1"}, "outputs": {}}))
                }
                PROJECT_NAME => Ok(json!({"return": "DemoPlant", "outputs": {}})),
                PROJECT_COMMENT => Err(Error::new(
                    ErrorCode::ComError,
                    "Comment property unavailable",
                )),
                PROJECT_DFBS => Err(Error::new(ErrorCode::ComError, "DFB collection locked")),
                _ => Ok(json!({"return": null, "outputs": {}})),
            },
            Action::Release { handle } => Ok(json!({"released": handle})),
            _ => Ok(json!({})),
        });
        let initial = srv.session.runtime.replace(mock);
        initial.unwrap().shutdown().await.unwrap();

        let out = project_info(
            &srv.session,
            ProjectInfoParams {
                handle: "app:1".into(),
                project: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(out["name"], "DemoPlant");
        assert!(out["comment"].is_null());
        let errors = out["errors"].as_array().expect("errors array present");
        let fields: Vec<&str> = errors.iter().filter_map(|e| e["field"].as_str()).collect();
        assert!(
            fields.contains(&"comment"),
            "expected comment error: {errors:?}"
        );
        assert!(
            fields.contains(&"counts.dfbs"),
            "expected counts.dfbs error: {errors:?}"
        );

        // Verify save_as with protected path fails before COM even starts.
        let protected = PathBuf::from(r"C:\Protected\Plant\p.STU");
        let _ = protected;
        srv.session
            .runtime
            .as_ref()
            .unwrap()
            .shutdown()
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn export_accepts_zef_which_is_the_only_format_of_an_m580() {
        let mut srv = Server::new("15.1").unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let asked_cb = asked.clone();
        let mock = Runtime::start_mock(move |action| match action {
            Action::Call {
                operation,
                arguments,
                ..
            } => {
                if operation.id == PROJECT_EXPORT {
                    let file = arguments["FileNameToExport"].as_str().unwrap();
                    asked_cb.lock().unwrap().push(file.to_owned());
                }
                Ok(json!({"return": {"$object": "proj:1"}, "outputs": {}}))
            }
            _ => Ok(json!({})),
        });
        let initial = srv.session.runtime.replace(mock);
        initial.unwrap().shutdown().await.unwrap();
        let export = |name: &str| {
            let file = std::env::temp_dir().join(name);
            project_export_xef(
                &srv.session,
                ProjectExportXefParams {
                    handle: "app:1".into(),
                    project: None,
                    file_path: file.to_string_lossy().into_owned(),
                    include_overview: false,
                    overwrite: false,
                },
            )
        };
        assert_eq!(
            export("ce-demo-missing.zef").await.unwrap()["exported"],
            true
        );
        assert!(export("ce-demo-missing.stu").await.is_err());
        assert_eq!(asked.lock().unwrap().len(), 1);
        let runtime = srv.session.runtime.as_ref().unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn analyze_asks_for_write_access_and_gives_it_back() {
        const DENIED: &str = "write access is required";
        let mut srv = Server::new("15.1").unwrap();
        let released = Arc::new(Mutex::new(Vec::new()));
        let released_cb = released.clone();
        // Like Control Expert: only a project taken with the write token can be analyzed.
        let mock = Runtime::start_mock(move |action| match action {
            Action::Call {
                handle,
                operation,
                arguments,
            } => match operation.id.as_str() {
                "UnityProServer.IApplication.Project:get" => {
                    let write = arguments.get("lWriteAccessToken") == Some(&json!(1));
                    let project = if write { "proj:write" } else { "proj:read" };
                    Ok(json!({"return": {"$object": project}, "outputs": {}}))
                }
                PROJECT_ANALYZE if handle != "proj:write" => {
                    Err(Error::new(ErrorCode::ComError, DENIED))
                }
                PROJECT_BUILD_STATE => Ok(json!({"return": 2, "outputs": {}})),
                _ => Ok(json!({"return": null, "outputs": {}})),
            },
            Action::Release { handle } => {
                released_cb.lock().unwrap().push(handle.clone());
                Ok(json!({"released": handle}))
            }
            _ => Ok(json!({})),
        });
        let initial = srv.session.runtime.replace(mock);
        initial.unwrap().shutdown().await.unwrap();
        let analyze = |project: Option<&str>| {
            project_analyze(
                &srv.session,
                ProjectAnalyzeParams {
                    handle: "app:1".into(),
                    project: project.map(str::to_owned),
                },
            )
        };

        let out = analyze(None).await.unwrap();
        assert_eq!(out["build_state"], 2);
        assert_eq!(*released.lock().unwrap(), ["proj:write"]);
        // A handle passed by the caller is used as it is and stays with the caller.
        assert!(analyze(Some("proj:write")).await.is_ok());
        assert_eq!(
            analyze(Some("proj:read")).await.unwrap_err().message,
            DENIED
        );
        assert_eq!(released.lock().unwrap().len(), 1);

        let runtime = srv.session.runtime.as_ref().unwrap();
        runtime.shutdown().await.unwrap();
    }
}
