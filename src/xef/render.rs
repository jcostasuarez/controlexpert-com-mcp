//! Pure-Rust SVG 1.1 renderer and layout checker for Control Expert `<IOScreen>` operator screens.

use super::edit::{xml_escape_attr, xml_escape_text};
use super::model::ScreenDef;
use crate::error::{Error, ErrorCode, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

/// Maximum allowed canvas width or height in pixels for SVG/PNG rendering.
pub const MAX_CANVAS_SIDE: u32 = 8192;

/// Maximum allowed total canvas pixel count (`width * height`) for SVG/PNG rendering.
pub const MAX_CANVAS_PIXELS: u64 = 24_000_000;

/// Maximum number of layout issues emitted per rendered screen (including a truncation note if exceeded).
pub const MAX_LAYOUT_ISSUES: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutIssue {
    /// `out_of_bounds`, `overlap`, `canvas_clamped`, or `truncated`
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
    /// Objects of the screen that the picture does not show.
    pub unrendered_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub layout_issues: Vec<LayoutIssue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_svg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_png: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
}

/// Validates that canvas dimensions are non-zero and within `MAX_CANVAS_SIDE` and `MAX_CANVAS_PIXELS`.
pub fn validate_canvas_bounds(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(Error::new(
            ErrorCode::RenderError,
            format!("Canvas dimensions must be non-zero (got {width}x{height})"),
        ));
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width > MAX_CANVAS_SIDE || height > MAX_CANVAS_SIDE || pixels > MAX_CANVAS_PIXELS {
        return Err(Error::new(
            ErrorCode::RenderError,
            format!(
                "Canvas size {width}x{height} ({pixels} pixels) exceeds maximum allowed bounds ({MAX_CANVAS_SIDE}px per side, {MAX_CANVAS_PIXELS} total pixels)"
            ),
        ));
    }
    Ok(())
}

/// Renders an operator screen to SVG, returning `render_error` if screen dimensions exceed
/// `MAX_CANVAS_SIDE` or `MAX_CANVAS_PIXELS`.
pub fn try_render_screen_svg(screen: &ScreenDef) -> Result<ScreenRenderResult> {
    let raw_w = screen.width.filter(|&v| v > 0).unwrap_or(800);
    let raw_h = screen.height.filter(|&v| v > 0).unwrap_or(600);
    validate_canvas_bounds(raw_w, raw_h)?;
    Ok(render_screen_svg_with_dims(screen, raw_w, raw_h, None))
}

/// Renders an operator screen to SVG. Oversized canvas dimensions are clamped to safe bounds
/// (`MAX_CANVAS_SIDE`, `MAX_CANVAS_PIXELS`) and reported in `layout_issues`.
pub fn render_screen_svg(screen: &ScreenDef) -> ScreenRenderResult {
    let raw_w = screen.width.filter(|&v| v > 0).unwrap_or(800);
    let raw_h = screen.height.filter(|&v| v > 0).unwrap_or(600);
    if validate_canvas_bounds(raw_w, raw_h).is_ok() {
        render_screen_svg_with_dims(screen, raw_w, raw_h, None)
    } else {
        let (w, h) = clamp_canvas_dimensions(raw_w, raw_h);
        let note = LayoutIssue {
            kind: "canvas_clamped".into(),
            message: format!(
                "Screen dimensions {raw_w}x{raw_h} exceed render limits ({MAX_CANVAS_SIDE}px per side, {MAX_CANVAS_PIXELS} total pixels); clamped to {w}x{h}"
            ),
            object_indices: Vec::new(),
        };
        render_screen_svg_with_dims(screen, w, h, Some(note))
    }
}

fn clamp_canvas_dimensions(raw_w: u32, raw_h: u32) -> (u32, u32) {
    let rw = raw_w.max(1) as f64;
    let rh = raw_h.max(1) as f64;
    let side_scale = (MAX_CANVAS_SIDE as f64 / rw)
        .min(MAX_CANVAS_SIDE as f64 / rh)
        .min(1.0);
    let mut w = (rw * side_scale).floor().max(1.0);
    let mut h = (rh * side_scale).floor().max(1.0);
    let pixels = w * h;
    if pixels > MAX_CANVAS_PIXELS as f64 {
        let px_scale = (MAX_CANVAS_PIXELS as f64 / pixels).sqrt();
        w = (w * px_scale).floor().max(1.0);
        h = (h * px_scale).floor().max(1.0);
    }
    let mut wi = (w as u32).clamp(1, MAX_CANVAS_SIDE);
    let mut hi = (h as u32).clamp(1, MAX_CANVAS_SIDE);
    while u64::from(wi).saturating_mul(u64::from(hi)) > MAX_CANVAS_PIXELS {
        if wi >= hi && wi > 1 {
            wi -= 1;
        } else if hi > 1 {
            hi -= 1;
        } else {
            break;
        }
    }
    (wi, hi)
}

fn push_layout_issue(issues: &mut Vec<LayoutIssue>, truncated: &mut bool, issue: LayoutIssue) {
    if *truncated {
        return;
    }
    if issues.len() < MAX_LAYOUT_ISSUES {
        issues.push(issue);
    } else {
        *truncated = true;
        issues.pop();
        issues.push(LayoutIssue {
            kind: "truncated".into(),
            message: format!(
                "Layout issue limit ({MAX_LAYOUT_ISSUES}) reached; additional issues were omitted"
            ),
            object_indices: Vec::new(),
        });
    }
}

fn render_screen_svg_with_dims(
    screen: &ScreenDef,
    w: u32,
    h: u32,
    initial_issue: Option<LayoutIssue>,
) -> ScreenRenderResult {
    let bg = color_from_win32_bgr(screen.bk_color.unwrap_or(0x00F0F0F0));
    let w_i64 = i64::from(w);
    let h_i64 = i64::from(h);

    let mut boxes: Vec<(usize, i64, i64, i64, i64, &str)> = Vec::new();
    let mut layout_issues: Vec<LayoutIssue> = Vec::new();
    let mut truncated = false;
    if let Some(issue) = initial_issue {
        push_layout_issue(&mut layout_issues, &mut truncated, issue);
    }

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
    let mut missing: Vec<&str> = Vec::new();
    for obj in &screen.objects {
        let (Some(raw_x), Some(raw_y), Some(raw_ow), Some(raw_oh)) =
            (obj.x, obj.y, obj.width, obj.height)
        else {
            missing.push(obj.object_id.as_str());
            continue;
        };
        rendered_geometry_count += 1;
        let x = i64::from(raw_x);
        let y = i64::from(raw_y);
        let ow = i64::from(raw_ow);
        let oh = i64::from(raw_oh);
        let rw = ow.max(4);
        let rh = oh.max(4);
        let x2 = x.saturating_add(rw);
        let y2 = y.saturating_add(rh);

        let check_x2 = if obj.kind == "line" {
            x.saturating_add(ow.max(0))
        } else {
            x2
        };
        let check_y2 = if obj.kind == "line" {
            y.saturating_add(oh.max(0))
        } else {
            y2
        };

        if x < 0 || y < 0 || check_x2 > w_i64 || check_y2 > h_i64 {
            push_layout_issue(
                &mut layout_issues,
                &mut truncated,
                LayoutIssue {
                    kind: "out_of_bounds".into(),
                    message: format!(
                        "Object #{} ({}) at ({x},{y} {rw}x{rh}) exceeds screen bounds ({w}x{h})",
                        obj.index, obj.kind
                    ),
                    object_indices: vec![obj.index],
                },
            );
        }

        let (fill, stroke) = style_for_kind(&obj.kind);
        let escaped_kind = xml_escape_attr(&obj.kind);
        let _ = writeln!(
            svg,
            "  <g data-index=\"{}\" data-kind=\"{escaped_kind}\">",
            obj.index
        );
        match obj.kind.as_str() {
            "ellipse" => {
                let cx = x.saturating_add(rw / 2);
                let cy = y.saturating_add(rh / 2);
                let _ = writeln!(
                    svg,
                    "    <ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{}\" ry=\"{}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1.5\"/>",
                    rw / 2,
                    rh / 2
                );
            }
            "line" => {
                let dx = ow.max(0);
                let dy = oh.max(0);
                let (lx2, ly2) = if dx == 0 && dy == 0 {
                    (x.saturating_add(4), y)
                } else {
                    (x.saturating_add(dx), y.saturating_add(dy))
                };
                let _ = writeln!(
                    svg,
                    "    <line x1=\"{x}\" y1=\"{y}\" x2=\"{lx2}\" y2=\"{ly2}\" stroke=\"{stroke}\" stroke-width=\"2\"/>"
                );
            }
            "rounded_rectangle" => {
                let _ = writeln!(
                    svg,
                    "    <rect x=\"{x}\" y=\"{y}\" width=\"{rw}\" height=\"{rh}\" rx=\"10\" ry=\"10\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1.5\"/>"
                );
            }
            _ => {
                let _ = writeln!(
                    svg,
                    "    <rect x=\"{x}\" y=\"{y}\" width=\"{rw}\" height=\"{rh}\" rx=\"2\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1.5\"/>"
                );
            }
        }

        let label = if let Some(t) = obj.texts.first() {
            Some(t.clone())
        } else if let Some(l) = obj.links.first() {
            Some(format!("[{}]", l.name))
        } else if obj.kind == "line" {
            None
        } else {
            Some(format!("{}#{}", obj.kind, obj.index))
        };
        if let Some(label) = label {
            let tx = x.saturating_add(4);
            let ty = y.saturating_add((rh / 2).max(12));
            let _ = writeln!(
                svg,
                "    <text x=\"{tx}\" y=\"{ty}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"#0f172a\">{}</text>",
                xml_escape_text(&label)
            );
        }
        if !obj.links.is_empty() {
            let vars: Vec<&str> = obj.links.iter().map(|l| l.name.as_str()).collect();
            let _ = writeln!(
                svg,
                "    <title>{}</title>",
                xml_escape_text(&format!("{} | vars: {}", obj.kind, vars.join(", ")))
            );
        }
        let _ = writeln!(svg, "  </g>");
        boxes.push((obj.index, x, y, x2, y2, obj.kind.as_str()));
    }

    // Pairwise overlap detection for interactive/non-background widgets.
    'overlap: for i in 0..boxes.len() {
        let (ia, ax1, ay1, ax2, ay2, ka) = boxes[i];
        if is_background_or_divider(ka) {
            continue;
        }
        for &(ib, bx1, by1, bx2, by2, kb) in &boxes[(i + 1)..] {
            if is_background_or_divider(kb) {
                continue;
            }
            // Drawings of alternative states are stacked on the same spot.
            if (ax1, ay1, ax2, ay2) == (bx1, by1, bx2, by2)
                && [ka, kb]
                    .iter()
                    .all(|k| matches!(*k, "text" | "ellipse" | "polygon"))
            {
                continue;
            }
            let ox = ax2.min(bx2).saturating_sub(ax1.max(bx1));
            let oy = ay2.min(by2).saturating_sub(ay1.max(by1));
            if ox > 2 && oy > 2 {
                push_layout_issue(
                    &mut layout_issues,
                    &mut truncated,
                    LayoutIssue {
                        kind: "overlap".into(),
                        message: format!(
                            "Object #{ia} ({ka}) overlaps object #{ib} ({kb}) by {ox}x{oy} px"
                        ),
                        object_indices: vec![ia, ib],
                    },
                );
                if truncated {
                    break 'overlap;
                }
            }
        }
    }

    let _ = writeln!(svg, "</svg>");
    let warning = (!missing.is_empty()).then(|| {
        let mut ids = missing.clone();
        ids.sort_unstable();
        ids.dedup();
        format!(
            "The picture is incomplete: {} of {} objects are not drawn because their description has no readable position (objectID {})",
            missing.len(),
            screen.objects.len(),
            ids.join(", ")
        )
    });
    ScreenRenderResult {
        screen: screen.name.clone(),
        width: w,
        height: h,
        object_count: screen.objects.len(),
        rendered_geometry_count,
        unrendered_count: missing.len(),
        warning,
        layout_issues,
        saved_svg: None,
        saved_png: None,
        svg: Some(svg),
    }
}

fn is_background_or_divider(kind: &str) -> bool {
    matches!(kind, "rectangle" | "rounded_rectangle" | "line" | "group")
}

/// Converts a Win32 `COLORREF` (`0x00BBGGRR`) or OLE/Win32 system color constant (`0x800000xx`,
/// whether serialized as unsigned `u32` or signed negative 32-bit integer) to a CSS `#rrggbb` hex color.
pub fn color_from_win32_bgr(bgr: i64) -> String {
    let raw = bgr as u32;
    if (raw & 0xFF00_0000) == 0x8000_0000 {
        let hex = match raw & 0x0000_00FF {
            0 => "#c8c8c8",  // COLOR_SCROLLBAR
            1 => "#e2e8f0",  // COLOR_BACKGROUND / COLOR_DESKTOP (light UI safe)
            2 => "#99b4d1",  // COLOR_ACTIVECAPTION
            3 => "#bfcddb",  // COLOR_INACTIVECAPTION
            4 => "#f0f0f0",  // COLOR_MENU
            5 => "#ffffff",  // COLOR_WINDOW
            6 => "#646464",  // COLOR_WINDOWFRAME
            7 => "#000000",  // COLOR_MENUTEXT
            8 => "#000000",  // COLOR_WINDOWTEXT
            9 => "#000000",  // COLOR_CAPTIONTEXT
            10 => "#b4b4b4", // COLOR_ACTIVEBORDER
            11 => "#f4f7fc", // COLOR_INACTIVEBORDER
            12 => "#ababab", // COLOR_APPWORKSPACE
            13 => "#0078d7", // COLOR_HIGHLIGHT
            14 => "#ffffff", // COLOR_HIGHLIGHTTEXT
            15 => "#f0f0f0", // COLOR_BTNFACE / COLOR_3DFACE
            16 => "#a0a0a0", // COLOR_BTNSHADOW / COLOR_3DSHADOW
            17 => "#6d6d6d", // COLOR_GRAYTEXT
            18 => "#000000", // COLOR_BTNTEXT
            19 => "#000000", // COLOR_INACTIVECAPTIONTEXT
            20 => "#ffffff", // COLOR_BTNHIGHLIGHT / COLOR_3DHIGHLIGHT
            21 => "#696969", // COLOR_3DDKSHADOW
            22 => "#e3e3e3", // COLOR_3DLIGHT
            23 => "#000000", // COLOR_INFOTEXT
            24 => "#ffffe1", // COLOR_INFOBK
            26 => "#0066cc", // COLOR_HOTLIGHT
            27 => "#b9d1ea", // COLOR_GRADIENTACTIVECAPTION
            28 => "#d7e4f2", // COLOR_GRADIENTINACTIVECAPTION
            29 => "#3399ff", // COLOR_MENUHILIGHT
            30 => "#f0f0f0", // COLOR_MENUBAR
            _ => "#f0f0f0",  // Safe light UI fallback for unknown system colors
        };
        return hex.to_owned();
    }

    let v = raw & 0x00FF_FFFF;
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
        "line" => ("none", "#64748b"),
        _ => ("#e2e8f0", "#475569"),
    }
}
