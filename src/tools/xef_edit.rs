//! Pure-Rust offline `.XEF`/`.ZEF`/`.XSY` export and atomic batch-edit MCP tools
//! enforcing [`PathPolicy`] and cooperative cancellation.

use crate::{
    config::is_strictly_absolute,
    error::{Error, ErrorCode, Result as CeResult},
    files::write_file_checked,
    server::Server,
    server_params::{CsvMode, XefBatchParams, XefDocExportParams, XefVariablesCsvParams},
    tools::{EXCHANGE_WRITE_EXTS, check_cancelled, load_xef_from_cache, run_blocking_with_ctx},
    xef::{
        doc::{DocOptions, generate_markdown},
        edit::{BatchStep, export_variables_csv, parse_variables_csv, run_batch},
    },
};
use rmcp::{
    RoleServer, handler::server::wrapper::Parameters, model::CallToolResult,
    service::RequestContext,
};
use serde_json::json;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

const MAX_CSV_READ_BYTES: u64 = 64 * 1024 * 1024;

fn read_csv_bounded(raw_path: &str) -> CeResult<String> {
    let path = PathBuf::from(raw_path);
    if !is_strictly_absolute(&path) {
        return Err(Error::invalid(format!(
            "csv_path must be absolute: {raw_path}"
        )));
    }
    let f = std::fs::File::open(&path).map_err(|e| {
        Error::new(
            ErrorCode::FileError,
            format!("Could not read CSV {raw_path}: {e}"),
        )
    })?;
    let mut buf = Vec::new();
    f.take(MAX_CSV_READ_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| {
            Error::new(
                ErrorCode::FileError,
                format!("Could not read CSV {raw_path}: {e}"),
            )
        })?;
    if buf.len() as u64 > MAX_CSV_READ_BYTES {
        return Err(Error::invalid(format!(
            "CSV file {raw_path} exceeds maximum allowed size ({MAX_CSV_READ_BYTES} bytes)"
        )));
    }
    String::from_utf8(buf).map_err(|e| {
        Error::new(
            ErrorCode::FileError,
            format!("CSV file {raw_path} is not valid UTF-8: {e}"),
        )
    })
}

#[rmcp::tool_router(router = xef_edit_tool_router, vis = "pub(crate)")]
impl Server {
    #[rmcp::tool(
        description = "Generates complete Markdown technical documentation for a Control Expert .XEF/.ZEF/.XSY file (hardware, comms, tasks, sections, DDTs, DFBs, variables, screens, cross-references, and validation status). Pass save_to to write directly to disk without dumping large text into tokens (defaults to overwrite=false).",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ce_xef_doc_export(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefDocExportParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        let path_policy = self.session.path_policy.clone();
        self.result(
            run_blocking_with_ctx(
                &self.blocking_sem,
                &ctx,
                "ce_xef_doc_export",
                move |cancel| {
                    let dest = match &p.save_to {
                        Some(save_to) => Some(path_policy.resolve_write(
                            save_to,
                            &["md", "markdown", "txt"],
                            p.overwrite,
                        )?),
                        None => None,
                    };
                    let (doc, _, path) = load_xef_from_cache(&cache, &p.path)?;
                    check_cancelled(&cancel)?;
                    let md = generate_markdown(
                        &doc,
                        DocOptions {
                            include_code: p.include_code,
                            include_xrefs: p.include_xrefs,
                            include_validation: p.include_validation,
                        },
                    );
                    if let Some(dest) = dest {
                        write_file_checked(&dest, md.as_bytes(), p.overwrite, Some(&cancel))?;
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
                },
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "Atomic multi-step offline transaction on a .XEF, .ZEF, or .XSY file: chains `variables` (add/set/delete/rename/clone), `ddts` (add/delete), `sections` (add/update/delete ST/IL), `anim_tables` (add/update/delete), `dfb_sections` (update ST/IL), and `screens` (replace_text/rebind_variable) in memory, runs pre-write validation with rollback on regressions, verifies roundtrip parse, and writes atomically once. Use dry_run=true to preview.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn ce_xef_batch(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefBatchParams>,
    ) -> CallToolResult {
        if let Err(e) = self.session.path_policy.require_writable("ce_xef_batch") {
            return self.result(Err(e));
        }
        let cache = self.session.xef_cache.clone();
        let path_policy = self.session.path_policy.clone();
        let install_dir = self.resolved_install_dir.to_string_lossy().into_owned();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_batch", move |cancel| {
                let src = PathBuf::from(&p.path);
                if !is_strictly_absolute(&src) {
                    return Err(Error::invalid("path must be absolute"));
                }
                let save_as = p.save_as.as_deref().map(PathBuf::from);
                if let Some(dest) = &save_as
                    && !is_strictly_absolute(dest)
                {
                    return Err(Error::invalid("save_as must be absolute"));
                }
                if !p.dry_run {
                    let target_raw = p.save_as.as_deref().unwrap_or(&p.path);
                    let allow_overwrite = p.save_as.is_none() || p.overwrite;
                    let _ = path_policy.resolve_write(
                        target_raw,
                        EXCHANGE_WRITE_EXTS,
                        allow_overwrite,
                    )?;
                }
                check_cancelled(&cancel)?;
                let outcome = run_batch(
                    &src,
                    &p.steps,
                    save_as.as_deref(),
                    p.overwrite,
                    p.dry_run,
                    p.validate_after,
                    p.fail_on_validation_errors,
                    path_policy.protected_dirs(),
                    &install_dir,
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
        description = "Exports variables from a .XEF/.ZEF/.XSY file to CSV (mode='export', overwrite=false by default when csv_path is set) or bulk-imports variables from a CSV file/text (mode='import', with dry_run, replace_existing, save_as, and atomic write).",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn ce_xef_variables_csv(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefVariablesCsvParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        let path_policy = self.session.path_policy.clone();
        let install_dir = self.resolved_install_dir.to_string_lossy().into_owned();
        self.result(
            run_blocking_with_ctx(
                &self.blocking_sem,
                &ctx,
                "ce_xef_variables_csv",
                move |cancel| match p.mode {
                    CsvMode::Export => {
                        let dest = match &p.csv_path {
                            Some(out_path) => Some(path_policy.resolve_write(
                                out_path,
                                &["csv", "txt"],
                                p.overwrite,
                            )?),
                            None => None,
                        };
                        let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                        check_cancelled(&cancel)?;
                        let csv = export_variables_csv(&doc);
                        if let Some(dest) = dest {
                            write_file_checked(&dest, csv.as_bytes(), p.overwrite, Some(&cancel))?;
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
                        path_policy.require_writable("ce_xef_variables_csv(mode='import')")?;
                        let (doc, _, src_path) = load_xef_from_cache(&cache, &p.path)?;
                        let csv_body = match (&p.csv_text, &p.csv_path) {
                            (Some(t), _) => t.clone(),
                            (None, Some(cp)) => read_csv_bounded(cp)?,
                            (None, None) => {
                                return Err(Error::invalid(
                                    "Provide `csv_path` or `csv_text` when mode='import'",
                                ));
                            }
                        };
                        if !p.dry_run {
                            let target_raw = p.save_as.as_deref().unwrap_or(&p.path);
                            let allow_overwrite = p.save_as.is_none() || p.overwrite;
                            let _ = path_policy.resolve_write(
                                target_raw,
                                EXCHANGE_WRITE_EXTS,
                                allow_overwrite,
                            )?;
                        }
                        check_cancelled(&cancel)?;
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
                            path_policy.protected_dirs(),
                            &install_dir,
                        )?;
                        if outcome.written {
                            cache.invalidate(Path::new(&outcome.path));
                        }
                        Ok(json!(outcome))
                    }
                },
            )
            .await,
        )
    }
}
