//! Markdown technical documentation generator for Control Expert projects.

use super::model::ProjectDoc;
use super::validate::{ValidateOptions, validate_project};
use super::xref::build_cross_references;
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
    let title = doc
        .header
        .project_name
        .as_deref()
        .unwrap_or("Control Expert Project");

    let _ = writeln!(md, "# {title}\n");
    let _ = writeln!(md, "## 1. Project Overview\n");
    let _ = writeln!(md, "| Property | Value |");
    let _ = writeln!(md, "|---|---|");
    let _ = writeln!(
        md,
        "| Exchange Kind | `{:?}` (`{}`) |",
        doc.kind, doc.header.root_tag
    );
    if let Some(p) = &doc.header.product {
        let _ = writeln!(md, "| Product | {p} |");
    }
    if let Some(v) = &doc.header.project_version {
        let _ = writeln!(md, "| Project Version | `{v}` |");
    }
    if let Some(dt) = &doc.header.project_date_time {
        let _ = writeln!(md, "| Date | `{dt}` |");
    }
    if let Some(cpu) = &doc.hardware.cpu_part_number {
        let _ = writeln!(md, "| PLC CPU | `{cpu}` |");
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
    if let Some(c) = &doc.header.comment
        && !c.trim().is_empty()
    {
        let _ = writeln!(md, "\n> {}\n", c.trim());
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
                    "| {} | {} | `{}` | {} | {} |",
                    m.rack,
                    m.slot,
                    m.part_number,
                    m.family.as_deref().unwrap_or("-"),
                    m.version.as_deref().unwrap_or("-")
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
                    "| {} | `{}` | `{}` | `{}` | `{}` |",
                    n.name,
                    n.kind,
                    n.ip_address.as_deref().unwrap_or("-"),
                    n.subnet_mask.as_deref().unwrap_or("-"),
                    n.gateway.as_deref().unwrap_or("-")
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
                    "| `{}` | `{}` | {} | {} | {} |",
                    t.name,
                    t.task_type,
                    t.period_ms.map_or("-".into(), |v| v.to_string()),
                    t.watchdog_ms.map_or("-".into(), |v| v.to_string()),
                    secs.join(", ")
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
                    "| `{}` | `{}` | `{}` | `{}` | {} | {} |",
                    s.name,
                    s.task.as_deref().unwrap_or("-"),
                    s.kind,
                    s.language,
                    size,
                    escape_md_cell(s.comment.as_deref().unwrap_or(""))
                );
            }
            if opts.include_code {
                for s in &doc.sections {
                    if let Some(code) = &s.body.text {
                        let _ = writeln!(md, "\n#### Section `{}` ({})\n", s.name, s.language);
                        let _ = writeln!(md, "```iecst\n{}\n```", code.trim());
                    }
                }
            }
        }
    }

    // DDTs & DFBs
    if !doc.ddts.is_empty() {
        let _ = writeln!(md, "\n## 4. Derived Data Types (DDTs)\n");
        for d in &doc.ddts {
            let _ = writeln!(md, "### `{}`", d.name);
            if let Some(c) = &d.comment {
                let _ = writeln!(md, "{c}");
            }
            if let Some(arr) = &d.array_def {
                let _ = writeln!(md, "- Array: `{arr}`\n");
            } else if !d.fields.is_empty() {
                let _ = writeln!(md, "\n| Field | Type | Comment |");
                let _ = writeln!(md, "|---|---|---|");
                for f in &d.fields {
                    let _ = writeln!(
                        md,
                        "| `{}` | `{}` | {} |",
                        f.name,
                        f.type_name,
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
                "### `{}` (inputs: {}, inouts: {}, outputs: {}, sections: {})",
                d.name,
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
                "| `{}` | `{}` | `{}` | `{}` | {} | {} |",
                v.name,
                v.type_name,
                v.topological_address.as_deref().unwrap_or("-"),
                v.initial_value.as_deref().unwrap_or("-"),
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
                "| `{}` | {} | {}x{} | {} | {} |",
                s.name,
                s.family.as_deref().unwrap_or("-"),
                s.width.unwrap_or(0),
                s.height.unwrap_or(0),
                s.objects.len(),
                vars.join(", ")
            );
        }
    }

    // Cross-references
    if opts.include_xrefs && !doc.variables.is_empty() {
        let xref = build_cross_references(doc);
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
                    "| `{}` | {} | {} | {} |",
                    r.variable,
                    r.reads,
                    r.writes,
                    containers.join(", ")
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
                    "| `{}` | `{}` | `{}` | {} |",
                    d.code,
                    d.severity,
                    d.location,
                    escape_md_cell(&d.message)
                );
            }
        }
    }

    md
}

fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}
