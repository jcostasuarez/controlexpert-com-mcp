//! Takes an exchange file through Control Expert and back, to know what it
//! makes of it: validate, import, analyze, build, export and compare.
//!
//! It works in a session of its own, which it closes, and never connects to a
//! PLC or to the simulator.

use crate::{
    com_scope::ComScope,
    config::is_strictly_absolute,
    error::{Error, ErrorCode, Result},
    messages::{Message, read_messages},
    session::ComSession,
    xef::{
        diff::diff_projects,
        parse::parse_file,
        query::validation_page,
        validate::{ValidateOptions, validate_project},
    },
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

const IMPORT: &str = "UnityProServer.IApplication.ImportProject:method";
const ANALYZE: &str = "UnityProServer.IProject.Analyze:method";
const BUILD: &str = "UnityProServer.IProject.BuildAll:method";
const EXPORT: &str = "UnityProServer.IProject.Export:method";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectCheckParams {
    /// Absolute path of the .ZEF or .XEF project file to check. It is only read.
    #[serde(alias = "path")]
    pub file_path: String,
    /// Also build the project (default: true). Skipped, and told, when builds are not allowed.
    #[serde(default = "default_true")]
    pub build: bool,
    /// Keep the file Control Expert exports: absolute path of a new .ZEF. Without it the export is deleted.
    #[serde(default)]
    pub export_to: Option<String>,
    /// Allow overwriting an existing `export_to` (default: false).
    #[serde(default)]
    pub overwrite: bool,
}

fn default_true() -> bool {
    true
}

/// Deletes the export that nobody asked to keep.
struct Exported {
    path: PathBuf,
    keep: bool,
}

impl Drop for Exported {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// What happened, step by step.
#[derive(Default)]
struct Steps(Vec<Value>);

impl Steps {
    fn done(&mut self, step: &str, since: Instant) {
        self.push(step, "ok", since, None);
    }
    fn push(&mut self, step: &str, result: &str, since: Instant, reason: Option<String>) {
        let seconds = (since.elapsed().as_secs_f64() * 10.0).round() / 10.0;
        let mut entry = json!({"step": step, "result": result, "seconds": seconds});
        if let Some(reason) = reason {
            entry["reason"] = json!(reason);
        }
        self.0.push(entry);
    }
    /// Records the outcome of `step` and tells whether it went well.
    fn outcome(&mut self, step: &str, since: Instant, result: Result<Value>) -> bool {
        match result {
            Ok(_) => {
                self.done(step, since);
                true
            }
            Err(e) => {
                self.push(step, "failed", since, Some(e.message));
                false
            }
        }
    }
}

pub async fn project_check(session: &ComSession, p: ProjectCheckParams) -> Result<Value> {
    session.require_runtime()?;
    let source = PathBuf::from(&p.file_path);
    let known = source
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zef") || e.eq_ignore_ascii_case("xef"));
    if !is_strictly_absolute(&source) || !known {
        return Err(Error::invalid(
            "file_path must be the absolute path of a .ZEF or .XEF project file",
        ));
    }
    let exported = match &p.export_to {
        Some(raw) => Exported {
            path: session
                .path_policy
                .resolve_write(raw, &["zef"], p.overwrite)?,
            keep: true,
        },
        None => Exported {
            path: {
                let unique = crate::files::temp_sibling(&std::env::temp_dir().join("ce-check"))?;
                // Not `with_extension`: it would replace the part that makes the name unique.
                let mut name = unique.into_os_string();
                name.push(".zef");
                name.into()
            },
            keep: false,
        },
    };
    if exported.path == source {
        return Err(Error::invalid("export_to must differ from file_path"));
    }

    let mut steps = Steps::default();
    let since = Instant::now();
    let (project, _) = session.xef_cache.load(&source)?;
    let report = validate_project(&project, ValidateOptions::full());
    let valid = report.ok;
    let validation = validation_page(report, None, 0, 50)?["report"].take();
    let errors = validation["errors"].as_u64().unwrap_or_default();
    steps.push(
        "validate",
        if valid { "ok" } else { "failed" },
        since,
        (!valid).then(|| format!("{errors} error(s) in the file; see validation")),
    );

    let mut scope = ComScope::new(session);
    let outcome = control_expert(&mut scope, &source, &exported.path, p.build, &mut steps).await;
    scope.release().await;
    let (messages, runs, was_exported) = outcome?;

    let since = Instant::now();
    let mut comparison = Value::Null;
    let mut survives = false;
    if was_exported {
        let back = parse_file(&exported.path)?;
        session.xef_cache.invalidate(&exported.path);
        let diff = diff_projects(&project, &back, false);
        survives = matches!(diff.summary.verdict.as_str(), "identical" | "same_logic");
        steps.push(
            "compare",
            if survives { "ok" } else { "failed" },
            since,
            (!survives).then(|| {
                "What Control Expert exports is not what the file says; see comparison".to_owned()
            }),
        );
        comparison = json!(diff);
        // The counters are in the lists, and these always change with the editor version.
        comparison["summary"] =
            json!({"verdict": diff.summary.verdict, "explanation": diff.summary.explanation});
        if let Some(map) = comparison.as_object_mut() {
            map.retain(|k, _| k != "library_changes" && k != "metadata_changes");
        }
    } else {
        steps.push(
            "compare",
            "skipped",
            since,
            Some("There is no export to compare with".into()),
        );
    }

    let ok = valid && runs && survives;
    let count = |s: &str| messages.iter().filter(|m| m.severity == s).count();
    let mut out = json!({
        "ok": ok,
        "file_path": source.to_string_lossy(),
        "steps": steps.0,
        "message_errors": count("error"),
        "message_warnings": count("warning"),
        "messages": messages,
        "validation": validation,
        "comparison": comparison
    });
    if exported.keep && was_exported {
        out["export_path"] = json!(exported.path.to_string_lossy());
    }
    Ok(out)
}

/// The steps inside Control Expert: its messages, whether everything it ran went well, and
/// whether there is an export.
async fn control_expert(
    scope: &mut ComScope<'_>,
    source: &Path,
    export: &Path,
    build: bool,
    steps: &mut Steps,
) -> Result<(Vec<Message>, bool, bool)> {
    let text = |p: &Path| {
        let s = p.to_string_lossy();
        if cfg!(windows) {
            json!(s.replace('/', "\\"))
        } else {
            json!(s)
        }
    };
    let since = Instant::now();
    let app = scope.start().await?;
    steps.done("start", since);

    let since = Instant::now();
    let imported = scope
        .call(&app, IMPORT, &[("sourceFilename", text(source))])
        .await;
    if !steps.outcome("import", since, imported) {
        let messages = read_messages(scope, &app).await.unwrap_or_default();
        return Ok((messages, false, false));
    }
    let project = scope.project(&app, None, true).await?;

    let since = Instant::now();
    let analyzed = scope.call(&project, ANALYZE, &[]).await;
    let mut runs = steps.outcome("analyze", since, analyzed);

    let since = Instant::now();
    if !build {
        steps.push("build", "skipped", since, Some("build=false".into()));
    } else if !runs {
        let why = "The analysis found errors".to_owned();
        steps.push("build", "skipped", since, Some(why));
    } else {
        match scope.call(&project, BUILD, &[]).await {
            Err(e) if e.code == ErrorCode::OperationBlocked => {
                steps.push("build", "skipped", since, Some(e.message));
            }
            built => runs = steps.outcome("build", since, built),
        }
    }
    let messages = read_messages(scope, &app).await?;

    let since = Instant::now();
    let exported = scope
        .call(&project, EXPORT, &[("FileNameToExport", text(export))])
        .await;
    let exported = steps.outcome("export", since, exported) && export.is_file();
    Ok((messages, runs && exported, exported))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        runtime::{Action, Runtime},
        server::Server,
    };
    use std::sync::{Arc, Mutex};

    const PROJECT: &str = include_str!("../tests/fixtures/fbd_pins.xef");

    /// How the pretended Control Expert behaves.
    #[derive(Clone, Default)]
    struct Editor {
        /// Text it changes in the project on import.
        drops: Option<(&'static str, &'static str)>,
        import_fails: bool,
        analysis_fails: bool,
        build_blocked: bool,
        export_fails: bool,
    }

    struct Run {
        out: Result<Value>,
        calls: Vec<String>,
        released: Vec<String>,
        folder: PathBuf,
    }

    impl Drop for Run {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    async fn run(tag: &str, editor: Editor, change: impl FnOnce(&mut ProjectCheckParams)) -> Run {
        let folder =
            std::env::temp_dir().join(format!("ce-check-test-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let source = folder.join("demo.xef");
        std::fs::write(&source, PROJECT).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(Mutex::new(Vec::new()));
        let (calls_cb, released_cb) = (calls.clone(), released.clone());
        let failed = |text: &str| Err(Error::new(ErrorCode::ComError, text));
        let mock = Runtime::start_mock(move |action| match action {
            Action::SessionStart { .. } => {
                Ok(json!({"broker": {"$object": "broker"}, "application": {"$object": "app"}}))
            }
            Action::Release { handle } => {
                released_cb.lock().unwrap().push(handle.clone());
                Ok(json!({"released": handle}))
            }
            Action::Call {
                operation,
                arguments,
                ..
            } => {
                calls_cb.lock().unwrap().push(operation.name.clone());
                let ok = |v: Value| Ok(json!({"return": v, "outputs": {}}));
                match operation.name.as_str() {
                    "ImportProject" if editor.import_fails => failed("not a project"),
                    "Project" => ok(json!({"$object": "project"})),
                    "OutputWindow" => ok(json!({"$object": "window"})),
                    "Analyze" if editor.analysis_fails => failed("Failed: 1 error"),
                    "BuildAll" if editor.build_blocked => Err(Error::new(
                        ErrorCode::OperationBlocked,
                        "Building is blocked",
                    )),
                    "GetContentsAsArray" if editor.analysis_fails => Ok(
                        json!({"return": null, "outputs": {"pContentAsArray": {"$array": [
                            [-1610611675, "(l: 1, c: 6) E1061 Undefined symbol", 386, null],
                            [0, "{Pines : [MAST]} : 1 errors, 0 warnings", 386, null]
                        ]}}}),
                    ),
                    "Export" if editor.export_fails => failed("could not export"),
                    "Export" => {
                        let file = arguments["FileNameToExport"].as_str().unwrap();
                        let (from, to) = editor.drops.unwrap_or(("", ""));
                        let text = if from.is_empty() {
                            PROJECT.to_owned()
                        } else {
                            assert!(PROJECT.contains(from));
                            PROJECT.replace(from, to)
                        };
                        let mut zip = zip::ZipWriter::new(std::fs::File::create(file).unwrap());
                        let options = zip::write::SimpleFileOptions::default();
                        zip.start_file("unitpro.xef", options).unwrap();
                        std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
                        zip.finish().unwrap();
                        ok(Value::Null)
                    }
                    _ => ok(Value::Null),
                }
            }
            _ => Ok(json!({})),
        });
        let mut server = Server::new("15.1").unwrap();
        let initial = server.session.runtime.replace(mock);
        initial.unwrap().shutdown().await.unwrap();
        let mut params = ProjectCheckParams {
            file_path: source.to_string_lossy().into_owned(),
            build: true,
            export_to: None,
            overwrite: false,
        };
        change(&mut params);
        let out = project_check(&server.session, params).await;
        let runtime = server.session.runtime.as_ref().unwrap();
        runtime.shutdown().await.unwrap();
        let (calls, released) = (
            calls.lock().unwrap().clone(),
            released.lock().unwrap().clone(),
        );
        Run {
            out,
            calls,
            released,
            folder,
        }
    }

    fn result<'a>(out: &'a Value, step: &str) -> &'a str {
        let steps = out["steps"].as_array().unwrap();
        let found = steps.iter().find(|s| s["step"] == step);
        found.unwrap_or_else(|| panic!("no step {step}: {steps:?}"))["result"]
            .as_str()
            .unwrap()
    }

    #[tokio::test]
    async fn a_file_that_survives_the_round_trip_is_ok_and_leaves_nothing_behind() {
        let run = run("ok", Editor::default(), |_| {}).await;
        let out = run.out.as_ref().unwrap();
        assert_eq!(out["ok"], true, "{out:#}");
        for step in [
            "validate", "start", "import", "analyze", "build", "export", "compare",
        ] {
            assert_eq!(result(out, step), "ok", "{step}");
        }
        assert_eq!(run.released.last().unwrap(), "broker");
        assert!(run.released.contains(&"app".to_owned()));
        assert!(out.get("export_path").is_none());
        // Nothing that reaches a PLC.
        assert!(
            !run.calls
                .iter()
                .any(|c| c.contains("Target") || c.contains("PLC"))
        );
    }

    #[tokio::test]
    async fn what_the_import_drops_without_an_error_is_told() {
        let editor = Editor {
            drops: Some((r#" effectiveParameter="T1""#, "")),
            ..Editor::default()
        };
        let run = run("drop", editor, |_| {}).await;
        let out = run.out.as_ref().unwrap();
        assert_eq!(out["ok"], false);
        assert_eq!(result(out, "analyze"), "ok");
        assert_eq!(result(out, "compare"), "failed");
        assert_eq!(out["comparison"]["summary"]["verdict"], "different_logic");
        assert!(out["comparison"]["logic_changes"][0]["details"].is_array());
    }

    #[tokio::test]
    async fn analysis_errors_come_with_their_place_and_skip_the_build() {
        let editor = Editor {
            analysis_fails: true,
            ..Editor::default()
        };
        let run = run("analysis", editor, |_| {}).await;
        let out = run.out.as_ref().unwrap();
        assert_eq!(out["ok"], false);
        assert_eq!(out["message_errors"], 1);
        assert_eq!(out["messages"][0]["place"], "Pines : [MAST]");
        assert_eq!(result(out, "build"), "skipped");
        assert_eq!(result(out, "compare"), "ok");
        assert!(!run.calls.contains(&"BuildAll".to_owned()));
    }

    #[tokio::test]
    async fn a_build_that_is_not_allowed_or_not_wanted_is_skipped_and_told() {
        let editor = Editor {
            build_blocked: true,
            ..Editor::default()
        };
        let blocked = run("blocked", editor, |_| {}).await;
        let out = blocked.out.as_ref().unwrap();
        assert_eq!(result(out, "build"), "skipped");
        assert_eq!(out["ok"], true);
        let unwanted = run("nobuild", Editor::default(), |p| p.build = false).await;
        assert!(!unwanted.calls.contains(&"BuildAll".to_owned()));
        assert_eq!(result(unwanted.out.as_ref().unwrap(), "build"), "skipped");
    }

    #[tokio::test]
    async fn a_failed_import_or_export_is_not_ok_and_closes_the_session() {
        let editor = Editor {
            import_fails: true,
            ..Editor::default()
        };
        let import = run("import", editor, |_| {}).await;
        let out = import.out.as_ref().unwrap();
        assert_eq!(out["ok"], false);
        assert_eq!(result(out, "import"), "failed");
        assert!(!import.calls.contains(&"Analyze".to_owned()));
        assert!(import.released.contains(&"app".to_owned()));
        let editor = Editor {
            export_fails: true,
            ..Editor::default()
        };
        let export = run("export", editor, |_| {}).await;
        let out = export.out.as_ref().unwrap();
        assert_eq!(
            (&out["ok"], result(out, "compare")),
            (&json!(false), "skipped")
        );
    }

    #[tokio::test]
    async fn the_export_is_kept_only_when_asked_and_never_over_the_source() {
        let kept = run("keep", Editor::default(), |p| {
            p.export_to = Some(p.file_path.replace("demo.xef", "back.zef"));
        })
        .await;
        let path = kept.out.as_ref().unwrap()["export_path"].as_str().unwrap();
        assert!(Path::new(path).is_file());
        let wrong = run("wrong", Editor::default(), |p| {
            p.file_path = "demo.stu".into()
        })
        .await;
        assert_eq!(
            wrong.out.as_ref().unwrap_err().code,
            ErrorCode::InvalidArguments
        );
        assert!(wrong.calls.is_empty());
    }
}
