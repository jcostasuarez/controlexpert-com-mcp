//! Operator screen inspection/rendering (offline) and COM screen export/import tools.

use crate::{
    config::write_file_checked,
    error::{Error, ErrorCode},
    screens::{self, ScreensExport, ScreensImport},
    server::Server,
    server_params::{ScreensInspectParams, ScreensRenderParams},
    suggest::format_suggestions,
    tools::{
        check_cancelled, load_xef_from_cache, result, run_async_with_ctx, run_blocking_with_ctx,
    },
    xef::{query, render::render_screen_svg, render_png},
};
use rmcp::{
    RoleServer,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    service::RequestContext,
};
use serde_json::json;

#[rmcp::tool_router(router = screens_tool_router, vis = "pub(crate)")]
impl Server {
    #[rmcp::tool(
        description = "Inspects Control Expert operator screens (<IOScreen>) offline from any .XFM, .XEF, or .ZEF file without COM: dimensions, object counts, decoded geometry/texts, and linked varAnim/varPilot variables.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_screens_inspect(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ScreensInspectParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_screens_inspect", move |_| {
                let (doc, _, path) = load_xef_from_cache(&cache, &p.path)?;
                Ok(query::inspect_screens(
                    &doc,
                    &path,
                    p.screen.as_deref(),
                    p.include_objects,
                ))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Renders a Control Expert operator screen (<IOScreen>) from a .XFM, .XEF, or .ZEF file to SVG 1.1 offline, detecting out-of-bounds and overlapping objects (`layout_issues`). Optionally writes vector SVG (`save_svg`) or rasterized PNG (`save_png`) to disk (overwrite=false by default), or returns an inline multimodal PNG image (`include_image: true`).",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ce_screens_render(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ScreensRenderParams>,
    ) -> CallToolResult {
        let cache = self.xef_cache.clone();
        let path_policy = self.path_policy.clone();
        let outcome = run_blocking_with_ctx(
            &self.blocking_sem,
            &ctx,
            "ce_screens_render",
            move |cancel| {
                let svg_dest = match &p.save_svg {
                    Some(raw) => Some(path_policy.resolve_write(raw, &["svg"], p.overwrite)?),
                    None => None,
                };
                let png_dest = match &p.save_png {
                    Some(raw) => Some(path_policy.resolve_write(raw, &["png"], p.overwrite)?),
                    None => None,
                };

                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                check_cancelled(&cancel)?;
                if doc.screens.is_empty() {
                    return Err(Error::from_code(
                        ErrorCode::ScreenNotFound,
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
                            Error::from_code(
                                ErrorCode::ScreenNotFound,
                                format!("Operator screen `{name}` not found{sug}"),
                            )
                        })?,
                    None if doc.screens.len() == 1 => &doc.screens[0],
                    None => {
                        let names: Vec<&str> =
                            doc.screens.iter().map(|s| s.name.as_str()).collect();
                        return Err(Error::invalid(format!(
                            "Multiple screens exist ({}); specify `screen`",
                            names.join(", ")
                        )));
                    }
                };
                let mut rendered = render_screen_svg(target);
                let svg_str = rendered.svg.clone().unwrap_or_default();

                if let Some(dest) = svg_dest {
                    write_file_checked(&dest, svg_str.as_bytes(), p.overwrite, Some(&cancel))?;
                    rendered.saved_svg = Some(dest.to_string_lossy().into_owned());
                }

                if let Some(dest) = png_dest {
                    let png_bytes = render_png::svg_to_png_bytes(&svg_str)?;
                    write_file_checked(&dest, &png_bytes, p.overwrite, Some(&cancel))?;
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
            },
        )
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

    #[rmcp::tool(
        description = "Exports the operator screens of a top-level functional module to an .XFM file (IFctModule.Export) and returns their structure: screens, object counts and linked variables. importable says whether ce_screens_import can replace the module with that file. Does not modify the project.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true
        )
    )]
    async fn ce_screens_export(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ScreensExport>,
    ) -> CallToolResult {
        result(run_async_with_ctx(&ctx, "ce_screens_export", screens::export(self, p)).await)
    }

    #[rmcp::tool(
        description = "Replaces the operator screens of a top-level functional module with an edited .XFM. Importing over a module never replaces its screens, so this backs up the module, checks that it and the file hold only operator screens, deletes the module (IFctModule.Delete) and imports the file (IFctModules.ImportWithStrategy, Overwrite); on import failure it restores the backup. Then it re-exports and verifies the screens. Needs write access; does not save unless save=true. Use dry_run=true to only check.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn ce_screens_import(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<ScreensImport>,
    ) -> CallToolResult {
        if let Err(e) = self.path_policy.require_writable("ce_screens_import") {
            return result(Err(e));
        }
        result(run_async_with_ctx(&ctx, "ce_screens_import", screens::import(self, p)).await)
    }
}
