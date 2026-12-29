//! Pure-Rust offline `.XEF`/`.ZEF`/`.XSY`/`.XFM` read, query, lint, diff, and
//! validation MCP tools (bounded blocking pool + cooperative cancellation).

use crate::{
    config::is_strictly_absolute,
    error::Error,
    server::Server,
    server_params::{
        XefDiffParams, XefFilterParams, XefPathParam, XefRenamePreviewParams, XefSectionReadParams,
        XefStLintParams, XefValidateParams, XefVariableLookupParams, XefXsdValidateParams,
    },
    tools::{load_xef_from_cache, parse_limit, run_blocking_with_ctx},
    xef::{
        self,
        diff::diff_projects,
        query::{self, XefCrossRefParams, XefSectionsParams, XefVariablesParams},
        validate::{ValidateOptions, diff_validations, validate_project},
        xref::{rename_preview, unused_audit},
        xsd::validate_against_xsd,
    },
};
use rmcp::{
    RoleServer, handler::server::wrapper::Parameters, model::CallToolResult,
    service::RequestContext,
};
use serde_json::json;
use std::path::PathBuf;

#[rmcp::tool_router(router = xef_read_tool_router, vis = "pub(crate)")]
impl Server {
    #[rmcp::tool(
        description = "One-call executive summary of any Control Expert .XEF, .ZEF, .XSY, .XFM, .XDD, or .XDB file in milliseconds (no COM/Control Expert required): header, PLC CPU/modules, Ethernet/comms networks, variable/DDT/DFB/task/section/screen counts and languages.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_overview(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefPathParam>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_overview", move |_| {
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
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_hardware(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefPathParam>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_hardware", move |_| {
                let (doc, cached, path) = load_xef_from_cache(&cache, &p.path)?;
                Ok(json!({
                    "path": path.to_string_lossy(),
                    "cache_hit": cached,
                    "hardware": doc.hardware
                }))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Lists and filters variables from a .XEF, .ZEF, .XSY, or .XVM file offline with filters (text, type_name, address, has_address, is_constant) and pagination (limit/offset).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_variables(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefVariablesParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_variables", move |_| {
                let limit = parse_limit(p.limit, 100, 500)?;
                let (doc, cached, _) = load_xef_from_cache(&cache, &p.path)?;
                Ok(query::query_variables(&doc, &p, limit, cached))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Looks up a variable by name (case-insensitive) in a .XEF/.ZEF/.XSY file, returning its full definition and cross-reference sites (or Levenshtein suggestions if not found).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_variable_lookup(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefVariableLookupParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(
                &self.blocking_sem,
                &ctx,
                "ce_xef_variable_lookup",
                move |_| {
                    let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                    Ok(query::lookup_variable(&doc, &p.name, p.include_references))
                },
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "Lists Derived Data Types (DDTs / structures / arrays) from a .XEF, .ZEF, .XSY, or .XDD file offline with pagination.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_ddts(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefFilterParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_ddts", move |_| {
                let limit = parse_limit(p.limit, 100, 500)?;
                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                Ok(query::query_ddts(&doc, p.text.as_deref(), p.offset, limit))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Lists Derived Function Blocks (DFBs: pins, local vars, and internal sections) from a .XEF, .ZEF, or .XDB file offline with pagination. Pass include_source=true to include full internal ST/IL code.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_dfbs(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefFilterParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_dfbs", move |_| {
                let limit = parse_limit(p.limit, 100, 500)?;
                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                Ok(query::query_dfbs(
                    &doc,
                    p.text.as_deref(),
                    p.include_source,
                    p.offset,
                    limit,
                ))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Lists tasks and program sections (ST, IL, FBD, LD, SFC, LL984) from a .XEF/.ZEF/.XFM file with task/language/text filters and pagination.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_sections(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefSectionsParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_sections", move |_| {
                let limit = parse_limit(p.limit, 100, 500)?;
                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                Ok(query::query_sections(&doc, &p, limit))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Reads the complete content of a PLC section from a .XEF/.ZEF/.XST/.XBD/.XLD file: full ST/IL source code, FBD blocks and links, LD contacts/coils/expressions, or SFC steps/actions/transitions.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_section_read(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefSectionReadParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_section_read", move |_| {
                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                query::read_section(&doc, &p.name)
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "IEC 61131-3 Structured Text (ST) static linter: checks block balance (IF/FOR/WHILE/CASE/REPEAT), comments/strings, constant assignments, and undeclared variables on a .XEF/.ZEF file (paginated), a specific section, or a standalone ST snippet.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_st_lint(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefStLintParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_st_lint", move |_| {
                let limit = parse_limit(p.limit, 100, 500)?;
                let doc = match &p.path {
                    Some(raw) => Some(load_xef_from_cache(&cache, raw)?.0),
                    None => None,
                };
                query::lint_project_st(
                    doc.as_deref(),
                    p.section.as_deref(),
                    p.code.as_deref(),
                    p.include_clean,
                    p.offset,
                    limit,
                )
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Builds a project-wide cross-reference map across ST/IL/FBD/LD/SFC sections, DFB bodies, animation tables, and operator screens. Supports variable filter, only_unused, only_broken, and pagination.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_cross_references(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefCrossRefParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(
                &self.blocking_sem,
                &ctx,
                "ce_xef_cross_references",
                move |_| {
                    let limit = parse_limit(p.limit, 100, 500)?;
                    let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                    Ok(query::query_cross_references(&doc, &p, limit))
                },
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "Fast offline audit of unused variables, unused DDTs, unused DFBs, and empty sections in a .XEF/.ZEF/.XSY file.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_unused_audit(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefPathParam>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_unused_audit", move |_| {
                let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                Ok(json!(unused_audit(&doc)))
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Previews the full impact of renaming a PLC variable before editing: IEC identifier validity, collisions, affected sections/tables/screens, and warnings.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_rename_preview(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefRenamePreviewParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(
                &self.blocking_sem,
                &ctx,
                "ce_xef_rename_preview",
                move |_| {
                    let (doc, _, _) = load_xef_from_cache(&cache, &p.path)?;
                    Ok(json!(rename_preview(&doc, &p.old_name, &p.new_name)))
                },
            )
            .await,
        )
    }

    #[rmcp::tool(
        description = "Fast offline pre-build static validator for .XEF/.ZEF/.XSY/.XFM files: checks IEC identifiers, case-insensitive duplicates, %MW/%MD/%MF memory word overlaps, broken variable references across ST/FBD/LD/SFC/screens/tables, task schedule integrity, FMIds, ST syntax, and pins or wires a block does not have (Control Expert drops them without an error).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_validate(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefValidateParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_validate", move |_| {
                let (doc, cached, path) = load_xef_from_cache(&cache, &p.path)?;
                let report = validate_project(
                    &doc,
                    ValidateOptions {
                        include_st_lint: p.include_st_lint,
                        include_unused: p.include_unused,
                    },
                );
                let limit = parse_limit(p.limit, 200, 1000)?;
                let mut out =
                    query::validation_page(report, p.severity.as_deref(), p.offset, limit)?;
                out["path"] = json!(path.to_string_lossy());
                out["cache_hit"] = json!(cached);
                Ok(out)
            })
            .await,
        )
    }

    #[rmcp::tool(
        description = "Compares static validation diagnostics before vs. after between two .XEF/.ZEF files, returning added, resolved, unchanged_count, and regression.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_validate_diff(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefDiffParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_validate_diff", move |_| {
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
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_xsd_validate(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefXsdValidateParams>,
    ) -> CallToolResult {
        let default_schema_dir = self.resolved_install_dir.join("SrcXmlSchema");
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_xsd_validate", move |_| {
                let path = PathBuf::from(&p.path);
                if !is_strictly_absolute(&path) {
                    return Err(Error::invalid(format!("path must be absolute: {}", p.path)));
                }
                let schema_dir = match &p.schema_dir {
                    Some(dir) => {
                        let d = PathBuf::from(dir);
                        if !is_strictly_absolute(&d) {
                            return Err(Error::invalid(format!(
                                "schema_dir must be absolute: {dir}"
                            )));
                        }
                        d
                    }
                    None => default_schema_dir,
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
        description = "Compares two .XEF/.ZEF/.XSY files and says whether the program does the same: summary.verdict is identical, same_logic (only comments, drawing, configuration, screens...), order_may_change (an FBD network that writes a variable moved past another that uses it) or different_logic, with what changed in each part. Ignores dates, block numbers and the order Control Expert writes the file in. Pass summary_only=true for the verdict and counts.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ce_xef_diff(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<XefDiffParams>,
    ) -> CallToolResult {
        let cache = self.session.xef_cache.clone();
        self.result(
            run_blocking_with_ctx(&self.blocking_sem, &ctx, "ce_xef_diff", move |_| {
                let (doc_a, _, _) = load_xef_from_cache(&cache, &p.path_a)?;
                let (doc_b, _, _) = load_xef_from_cache(&cache, &p.path_b)?;
                Ok(json!(diff_projects(&doc_a, &doc_b, p.summary_only)))
            })
            .await,
        )
    }
}
