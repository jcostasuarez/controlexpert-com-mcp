//! Pure-Rust offline engine for Control Expert exchange files (`.XEF`, `.ZEF`, `.XFM`, `.XSY`, `.XVM`, `.XDD`, `.XDB`, etc.).

pub mod cache;
pub mod diff;
pub mod doc;
pub mod edit;
pub mod model;
pub mod parse;
pub mod parts;
pub mod pins;
pub mod query;
pub mod references;
pub mod render;
pub mod render_png;
pub mod screen;
pub mod st_lint;
pub mod st_scope;
pub mod validate;
pub mod xml;
pub mod xref;
pub mod xsd;

pub use cache::XefCache;
pub use model::ProjectDoc;

use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Produces a concise one-call executive overview of a parsed Control Expert project/exchange file.
pub fn overview(doc: &ProjectDoc) -> Value {
    let mut vars_by_type: BTreeMap<&str, usize> = BTreeMap::new();
    let mut addressed_vars = 0usize;
    let mut constant_vars = 0usize;
    for v in &doc.variables {
        *vars_by_type.entry(v.type_name.as_str()).or_default() += 1;
        if v.topological_address.is_some() {
            addressed_vars += 1;
        }
        if v.is_constant() {
            constant_vars += 1;
        }
    }

    let mut sections_by_lang: BTreeMap<&str, usize> = BTreeMap::new();
    let mut st_lines_total = 0usize;
    for s in &doc.sections {
        *sections_by_lang.entry(s.language.as_str()).or_default() += 1;
        if let Some(t) = &s.body.text {
            st_lines_total += t.lines().count();
        }
    }

    let screen_objects: usize = doc.screens.iter().map(|s| s.objects.len()).sum();

    json!({
        "kind": doc.kind,
        "header": doc.header,
        "hardware": {
            "plc_family": doc.hardware.plc_family,
            "cpu_part_number": doc.hardware.cpu_part_number,
            "cpu_version": doc.hardware.cpu_version,
            "resource_name": doc.hardware.resource_name,
            "comm_driver": doc.hardware.comm_driver,
            "comm_address": doc.hardware.comm_address,
            "module_count": doc.hardware.modules.len(),
            "network_count": doc.hardware.networks.len(),
            "networks": doc.hardware.networks.iter().map(|n| json!({
                "name": n.name, "kind": n.kind, "ip_address": n.ip_address, "subnet_mask": n.subnet_mask, "gateway": n.gateway
            })).collect::<Vec<_>>()
        },
        "counts": {
            "variables": doc.variables.len(),
            "addressed_variables": addressed_vars,
            "constant_variables": constant_vars,
            "ddts": doc.ddts.len(),
            "dfbs": doc.dfbs.len(),
            "tasks": doc.tasks.len(),
            "sections": doc.sections.len(),
            "st_il_lines": st_lines_total,
            "functional_modules": doc.functional_modules.len(),
            "animation_tables": doc.animation_tables.len(),
            "operator_screens": doc.screens.len(),
            "screen_objects": screen_objects,
            "settings": doc.settings.len()
        },
        "variables_by_type": vars_by_type,
        "sections_by_language": sections_by_lang,
        "tasks": doc.tasks.iter().map(|t| json!({
            "name": t.name,
            "task_type": t.task_type,
            "period_ms": t.period_ms,
            "watchdog_ms": t.watchdog_ms,
            "section_count": t.sections.len()
        })).collect::<Vec<_>>(),
        "functional_modules": doc.functional_modules.iter().map(|m| json!({
            "name": m.name, "fm_id": m.fm_id, "parent": m.parent
        })).collect::<Vec<_>>(),
        "operator_screens": doc.screens.iter().map(|s| json!({
            "name": s.name, "family": s.family, "width": s.width, "height": s.height, "objects": s.objects.len()
        })).collect::<Vec<_>>()
    })
}
