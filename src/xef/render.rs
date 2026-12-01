//! Pure-Rust SVG 1.1 renderer and layout checker for Control Expert `<IOScreen>` operator screens.

use super::edit::xml_escape_text;
use super::model::ScreenDef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutIssue {
    /// `out_of_bounds` or `overlap`
    pub kind: String,
    pub message: String,
    pub object_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScreenRenderResult {
    pub screen: String,
    pub width: u32,
    pub height: u32,
    pub object_count: usize,
    pub rendered_geometry_count: usize,
    pub layout_issues: Vec<LayoutIssue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_svg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_png: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
}

pub fn render_screen_svg(screen: &ScreenDef) -> ScreenRenderResult {
    let w = screen.width.filter(|&v| v > 0).unwrap_or(800);
    let h = screen.height.filter(|&v| v > 0).unwrap_or(600);
    let bg = color_from_win32_bgr(screen.bk_color.unwrap_or(0x00F0F0F0));

    let mut boxes: Vec<(usize, i32, i32, i32, i32, &str)> = Vec::new();
    let mut layout_issues: Vec<LayoutIssue> = Vec::new();
    let mut svg = String::with_capacity(2048);

    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">"
    );
    let _ = writeln!(
        svg,
        "  <rect x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" fill=\"{bg}\" stroke=\"#334155\" stroke-width=\"1\"/>"
    );
    let _ = writeln!(
        svg,
        "  <text x=\"8\" y=\"16\" font-family=\"sans-serif\" font-size=\"11\" fill=\"#475569\">Screen: {} ({w}x{h})</text>",
        xml_escape_text(&screen.name)
    );

    let mut rendered_geometry_count = 0usize;
    for obj in &screen.objects {
        let (Some(x), Some(y), Some(ow), Some(oh)) = (obj.x, obj.y, obj.width, obj.height) else {
            continue;
        };
        rendered_geometry_count += 1;
        let rw = ow.max(4);
        let rh = oh.max(4);

        if x < 0 || y < 0 || x + rw > w as i32 || y + rh > h as i32 {
            layout_issues.push(LayoutIssue {
                kind: "out_of_bounds".into(),
                message: format!(
                    "Object #{} ({}) at ({x},{y} {rw}x{rh}) exceeds screen bounds ({w}x{h})",
                    obj.index, obj.kind
                ),
                object_indices: vec![obj.index],
            });
        }

        let (fill, stroke) = style_for_kind(&obj.kind);
        let _ = writeln!(
            svg,
            "  <g data-index=\"{}\" data-kind=\"{}\">",
            obj.index, obj.kind
        );
        if obj.kind == "ellipse" {
            let cx = x + rw / 2;
            let cy = y + rh / 2;
            let _ = writeln!(
                svg,
                "    <ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{}\" ry=\"{}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1.5\"/>",
                rw / 2,
                rh / 2
            );
        } else {
            let _ = writeln!(
                svg,
                "    <rect x=\"{x}\" y=\"{y}\" width=\"{rw}\" height=\"{rh}\" rx=\"2\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1.5\"/>"
            );
        }

        let label = if let Some(t) = obj.texts.first() {
            t.clone()
        } else if let Some(l) = obj.links.first() {
            format!("[{}]", l.name)
        } else {
            format!("{}#{}", obj.kind, obj.index)
        };
        let tx = x + 4;
        let ty = y + (rh / 2).max(12);
        let _ = writeln!(
            svg,
            "    <text x=\"{tx}\" y=\"{ty}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"#0f172a\">{}</text>",
            xml_escape_text(&label)
        );
        if !obj.links.is_empty() {
            let vars: Vec<&str> = obj.links.iter().map(|l| l.name.as_str()).collect();
            let _ = writeln!(
                svg,
                "    <title>{}</title>",
                xml_escape_text(&format!("{} | vars: {}", obj.kind, vars.join(", ")))
            );
        }
        let _ = writeln!(svg, "  </g>");
        boxes.push((obj.index, x, y, x + rw, y + rh, obj.kind.as_str()));
    }

    // Pairwise overlap detection for non-background widgets
    for i in 0..boxes.len() {
        for j in (i + 1)..boxes.len() {
            let (ia, ax1, ay1, ax2, ay2, ka) = boxes[i];
            let (ib, bx1, by1, bx2, by2, kb) = boxes[j];
            if ka == "rectangle" || kb == "rectangle" || ka == "group" || kb == "group" {
                continue;
            }
            let ox = ax2.min(bx2) - ax1.max(bx1);
            let oy = ay2.min(by2) - ay1.max(by1);
            if ox > 2 && oy > 2 {
                layout_issues.push(LayoutIssue {
                    kind: "overlap".into(),
                    message: format!(
                        "Object #{ia} ({ka}) overlaps object #{ib} ({kb}) by {ox}x{oy} px"
                    ),
                    object_indices: vec![ia, ib],
                });
            }
        }
    }

    let _ = writeln!(svg, "</svg>");
    ScreenRenderResult {
        screen: screen.name.clone(),
        width: w,
        height: h,
        object_count: screen.objects.len(),
        rendered_geometry_count,
        layout_issues,
        saved_svg: None,
        saved_png: None,
        svg: Some(svg),
    }
}

fn color_from_win32_bgr(bgr: i64) -> String {
    let v = (bgr as u32) & 0x00FF_FFFF;
    let r = v & 0xFF;
    let g = (v >> 8) & 0xFF;
    let b = (v >> 16) & 0xFF;
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn style_for_kind(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "button" => ("#dbeafe", "#2563eb"),
        "lamp" => ("#dcfce7", "#16a34a"),
        "numeric_display" => ("#fef9c3", "#ca8a04"),
        "bargraph" | "trend" => ("#ede9fe", "#7c3aed"),
        "text" => ("none", "#64748b"),
        "rectangle" | "rounded_rectangle" => ("#f8fafc", "#94a3b8"),
        _ => ("#e2e8f0", "#475569"),
    }
}
