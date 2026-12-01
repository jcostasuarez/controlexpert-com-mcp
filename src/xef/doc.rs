//! Markdown technical documentation generator for Control Expert projects.

use super::model::ProjectDoc;
use super::validate::{ValidateOptions, validate_project};
use std::fmt::Write;

#[derive(Debug, Clone, Copy)]
pub struct DocOptions {
    pub include_code: bool,
    pub include_xrefs: bool,
    pub include_validation: bool,
}

impl Default for DocOptions {
    fn default() -> Self {
        Self {
            include_code: false,
            include_xrefs: true,
            include_validation: true,
        }
    }
}

pub fn generate_markdown(doc: &ProjectDoc, opts: DocOptions) -> String {
    let mut md = String::with_capacity(4096);
    let title = sanitize_single_line(
        doc.header
            .project_name
            .as_deref()
            .unwrap_or("Control Expert Project"),
    );

    let _ = writeln!(md, "# {title}\n");
    let _ = writeln!(md, "## 1. Project Overview\n");
    let _ = writeln!(md, "| Property | Value |");
    let _ = writeln!(md, "|---|---|");
    let _ = writeln!(
        md,
        "| Exchange Kind | `{:?}` ({}) |",
        doc.kind,
        escape_md_code_cell(&doc.header.root_tag)
    );
    if let Some(p) = &doc.header.product {
        let _ = writeln!(md, "| Product | {} |", escape_md_cell(p));
    }
    if let Some(v) = &doc.header.project_version {
        let _ = writeln!(md, "| Project Version | {} |", escape_md_code_cell(v));
    }
    if let Some(dt) = &doc.header.project_date_time {
        let _ = writeln!(md, "| Date | {} |", escape_md_code_cell(dt));
    }
    if let Some(cpu) = &doc.hardware.cpu_part_number {
        let _ = writeln!(md, "| PLC CPU | {} |", escape_md_code_cell(cpu));
    }
    let _ = writeln!(
        md,
        "| Counts | {} variables · {} DDTs · {} DFBs · {} tasks · {} sections · {} screens |",
        doc.variables.len(),
        doc.ddts.len(),
        doc.dfbs.len(),
        doc.tasks.len(),
        doc.sections.len(),
        doc.screens.len()
    );
    if let Some(c) = &doc.header.comment {
        let trimmed = c.trim();
        if !trimmed.is_empty() {
            let _ = writeln!(md);
            for line in trimmed.lines() {
                let line = line.trim_end_matches('\r');
                if line.is_empty() {
                    let _ = writeln!(md, ">");
                } else {
                    let _ = writeln!(md, "> {line}");
                }
            }
            let _ = writeln!(md);
        }
    }

    // Hardware & Comms
    if !doc.hardware.modules.is_empty() || !doc.hardware.networks.is_empty() {
        let _ = writeln!(md, "\n## 2. Hardware & Communications\n");
        if !doc.hardware.modules.is_empty() {
            let _ = writeln!(md, "### Modules\n");
            let _ = writeln!(md, "| Rack | Slot | Part Number | Family | Version |");
            let _ = writeln!(md, "|---|---|---|---|---|");
            for m in &doc.hardware.modules {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} |",
                    escape_md_cell(&m.rack),
                    escape_md_cell(&m.slot),
                    escape_md_code_cell(&m.part_number),
                    escape_md_cell(m.family.as_deref().unwrap_or("-")),
                    escape_md_cell(m.version.as_deref().unwrap_or("-"))
                );
            }
        }
        if !doc.hardware.networks.is_empty() {
            let _ = writeln!(md, "\n### Networks\n");
            let _ = writeln!(md, "| Name | Kind | IP Address | Subnet Mask | Gateway |");
            let _ = writeln!(md, "|---|---|---|---|---|");
            for n in &doc.hardware.networks {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} |",
                    escape_md_cell(&n.name),
                    escape_md_code_cell(&n.kind),
                    escape_md_code_cell(n.ip_address.as_deref().unwrap_or("-")),
                    escape_md_code_cell(n.subnet_mask.as_deref().unwrap_or("-")),
                    escape_md_code_cell(n.gateway.as_deref().unwrap_or("-"))
                );
            }
        }
    }

    // Tasks & Sections
    if !doc.tasks.is_empty() || !doc.sections.is_empty() {
        let _ = writeln!(md, "\n## 3. Tasks & Program Structure\n");
        if !doc.tasks.is_empty() {
            let _ = writeln!(
                md,
                "| Task | Type | Period (ms) | Watchdog (ms) | Sections |"
            );
            let _ = writeln!(md, "|---|---|---|---|---|");
            for t in &doc.tasks {
                let secs: Vec<&str> = t.sections.iter().map(|s| s.name.as_str()).collect();
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} |",
                    escape_md_code_cell(&t.name),
                    escape_md_code_cell(&t.task_type),
                    t.period_ms.map_or("-".into(), |v| v.to_string()),
                    t.watchdog_ms.map_or("-".into(), |v| v.to_string()),
                    escape_md_cell(&secs.join(", "))
                );
            }
        }
        if !doc.sections.is_empty() {
            let _ = writeln!(md, "\n### Sections\n");
            let _ = writeln!(md, "| Name | Task | Kind | Language | Size | Comment |");
            let _ = writeln!(md, "|---|---|---|---|---|---|");
            for s in &doc.sections {
                let size = match s.language.as_str() {
                    "ST" | "IL" => format!(
                        "{} lines",
                        s.body.text.as_deref().map_or(0, |t| t.lines().count())
                    ),
                    "FBD" => format!(
                        "{} blocks, {} links",
                        s.body.fbd_blocks.len(),
                        s.body.fbd_links.len()
                    ),
                    "LD" => format!(
                        "{} rungs, {} elements",
                        s.body.rung_count,
                        s.body.ld_elements.len()
                    ),
                    "SFC" => format!(
                        "{} steps, {} actions/trans",
                        s.body.sfc_steps.len(),
                        s.body.sfc_parts.len()
                    ),
                    _ => format!("{} rungs", s.body.rung_count),
                };
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} | {} |",
                    escape_md_code_cell(&s.name),
                    escape_md_code_cell(s.task.as_deref().unwrap_or("-")),
                    escape_md_code_cell(&s.kind),
                    escape_md_code_cell(&s.language),
                    escape_md_cell(&size),
                    escape_md_cell(s.comment.as_deref().unwrap_or(""))
                );
            }
            if opts.include_code {
                for s in &doc.sections {
                    if let Some(code) = &s.body.text {
                        let trimmed_code = code.trim();
                        let fence = code_fence_for(trimmed_code);
                        let _ = writeln!(
                            md,
                            "\n#### Section {} ({})\n",
                            escape_md_inline_code(&sanitize_single_line(&s.name)),
                            sanitize_single_line(&s.language)
                        );
                        let _ = writeln!(md, "{fence}iecst\n{trimmed_code}\n{fence}");
                    }
                }
            }
        }
    }

    // DDTs & DFBs
    if !doc.ddts.is_empty() {
        let _ = writeln!(md, "\n## 4. Derived Data Types (DDTs)\n");
        for d in &doc.ddts {
            let _ = writeln!(
                md,
                "### {}",
                escape_md_inline_code(&sanitize_single_line(&d.name))
            );
            if let Some(c) = &d.comment {
                let _ = writeln!(md, "{c}");
            }
            if let Some(arr) = &d.array_def {
                let _ = writeln!(
                    md,
                    "- Array: {}\n",
                    escape_md_inline_code(&sanitize_single_line(arr))
                );
            } else if !d.fields.is_empty() {
                let _ = writeln!(md, "\n| Field | Type | Comment |");
                let _ = writeln!(md, "|---|---|---|");
                for f in &d.fields {
                    let _ = writeln!(
                        md,
                        "| {} | {} | {} |",
                        escape_md_code_cell(&f.name),
                        escape_md_code_cell(&f.type_name),
                        escape_md_cell(f.comment.as_deref().unwrap_or(""))
                    );
                }
                let _ = writeln!(md);
            }
        }
    }

    if !doc.dfbs.is_empty() {
        let _ = writeln!(md, "\n## 5. Derived Function Blocks (DFBs)\n");
        for d in &doc.dfbs {
            let _ = writeln!(
                md,
                "### {} (inputs: {}, inouts: {}, outputs: {}, sections: {})",
                escape_md_inline_code(&sanitize_single_line(&d.name)),
                d.inputs.len(),
                d.inouts.len(),
                d.outputs.len(),
                d.sections.len()
            );
            if let Some(c) = &d.comment {
                let _ = writeln!(md, "{c}");
            }
            let _ = writeln!(md);
        }
    }

    // Variables
    if !doc.variables.is_empty() {
        let _ = writeln!(md, "\n## 6. Variables ({})\n", doc.variables.len());
        let _ = writeln!(md, "| Name | Type | Address | Init | Const | Comment |");
        let _ = writeln!(md, "|---|---|---|---|---|---|");
        for v in &doc.variables {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                escape_md_code_cell(&v.name),
                escape_md_code_cell(&v.type_name),
                escape_md_code_cell(v.topological_address.as_deref().unwrap_or("-")),
                escape_md_code_cell(v.initial_value.as_deref().unwrap_or("-")),
                if v.is_constant() { "Yes" } else { "-" },
                escape_md_cell(v.comment.as_deref().unwrap_or(""))
            );
        }
    }

    // Operator screens
    if !doc.screens.is_empty() {
        let _ = writeln!(md, "\n## 7. Operator Screens ({})\n", doc.screens.len());
        let _ = writeln!(
            md,
            "| Screen | Family | Size | Objects | Linked Variables |"
        );
        let _ = writeln!(md, "|---|---|---|---|---|");
        for s in &doc.screens {
            let mut vars: Vec<&str> = s
                .objects
                .iter()
                .flat_map(|o| o.links.iter().map(|l| l.name.as_str()))
                .collect();
            vars.sort_unstable();
            vars.dedup();
            let _ = writeln!(
                md,
                "| {} | {} | {}x{} | {} | {} |",
                escape_md_code_cell(&s.name),
                escape_md_cell(s.family.as_deref().unwrap_or("-")),
                s.width.unwrap_or(0),
                s.height.unwrap_or(0),
                s.objects.len(),
                escape_md_cell(&vars.join(", "))
            );
        }
    }

    // Cross-references (cached on ProjectDoc so repeated lookups/sections share one report).
    let shared_xref =
        if (opts.include_xrefs || opts.include_validation) && !doc.variables.is_empty() {
            Some(doc.cross_references())
        } else {
            None
        };

    if opts.include_xrefs
        && let Some(xref) = shared_xref
    {
        let _ = writeln!(md, "\n## 8. Cross-Reference Summary\n");
        let _ = writeln!(
            md,
            "- Referenced variables: **{} / {}**\n- Unused variables: **{}**\n- Broken references: **{}**\n",
            xref.referenced_variables, xref.total_variables, xref.unused_count, xref.broken_count
        );
        if !xref.references.is_empty() {
            let _ = writeln!(md, "| Variable | Reads | Writes | Used In |");
            let _ = writeln!(md, "|---|---|---|---|");
            for r in &xref.references {
                let mut containers: Vec<&str> =
                    r.sites.iter().map(|s| s.container.as_str()).collect();
                containers.sort_unstable();
                containers.dedup();
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} |",
                    escape_md_code_cell(&r.variable),
                    r.reads,
                    r.writes,
                    escape_md_cell(&containers.join(", "))
                );
            }
        }
    }

    // Validation status
    if opts.include_validation {
        let report = validate_project(doc, ValidateOptions::full());
        let _ = writeln!(md, "\n## 9. Static Validation Status\n");
        let _ = writeln!(
            md,
            "- Status: **{}** ({} error(s), {} warning(s))\n",
            if report.ok { "PASS" } else { "FAIL" },
            report.errors,
            report.warnings
        );
        if !report.diagnostics.is_empty() {
            let _ = writeln!(md, "| Code | Severity | Location | Message |");
            let _ = writeln!(md, "|---|---|---|---|");
            for d in &report.diagnostics {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} |",
                    escape_md_code_cell(&d.code),
                    escape_md_code_cell(&d.severity),
                    escape_md_code_cell(&d.location),
                    escape_md_cell(&d.message)
                );
            }
        }
    }

    md
}

fn sanitize_single_line(s: &str) -> String {
    s.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

fn escape_md_cell(s: &str) -> String {
    sanitize_single_line(s).replace('|', "\\|")
}

fn escape_md_inline_code(s: &str) -> String {
    let max_run = longest_backtick_run(s);
    let fence = "`".repeat(max_run + 1);
    if s.starts_with('`')
        || s.ends_with('`')
        || (s.starts_with(' ') && s.ends_with(' ') && !s.trim().is_empty())
    {
        format!("{fence} {s} {fence}")
    } else {
        format!("{fence}{s}{fence}")
    }
}

fn escape_md_code_cell(s: &str) -> String {
    let escaped = escape_md_cell(s);
    escape_md_inline_code(&escaped)
}

fn longest_backtick_run(s: &str) -> usize {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for b in s.bytes() {
        if b == b'`' {
            cur += 1;
            if cur > max_run {
                max_run = cur;
            }
        } else {
            cur = 0;
        }
    }
    max_run
}

fn code_fence_for(code: &str) -> String {
    "`".repeat(longest_backtick_run(code).max(2) + 1)
}
