//! Pure-Rust SVG to PNG rasterization using `resvg`.

use super::render::{MAX_CANVAS_PIXELS, MAX_CANVAS_SIDE, validate_canvas_bounds};
use crate::error::{Error, ErrorCode, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::sync::{Arc, OnceLock};

fn system_fontdb() -> &'static Arc<resvg::usvg::fontdb::Database> {
    static FONTDB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONTDB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        if db.is_empty() {
            eprintln!(
                "render_png: warning: no system fonts found; SVG <text> labels may be omitted in rasterized PNGs"
            );
        }
        Arc::new(db)
    })
}

/// Rasterizes an SVG document into PNG-encoded bytes, enforcing canvas dimension and pixel limits
/// before allocating a `Pixmap`.
pub fn svg_to_png_bytes(svg: &str) -> Result<Vec<u8>> {
    let opts = resvg::usvg::Options {
        fontdb: Arc::clone(system_fontdb()),
        ..resvg::usvg::Options::default()
    };

    let tree = resvg::usvg::Tree::from_str(svg, &opts)
        .map_err(|e| Error::new(ErrorCode::RenderError, format!("Failed to parse SVG: {e}")))?;

    let raw_size = tree.size();
    if !raw_size.width().is_finite()
        || !raw_size.height().is_finite()
        || raw_size.width() <= 0.0
        || raw_size.height() <= 0.0
        || raw_size.width() > MAX_CANVAS_SIDE as f32
        || raw_size.height() > MAX_CANVAS_SIDE as f32
    {
        return Err(Error::new(
            ErrorCode::RenderError,
            format!(
                "Canvas size {}x{} exceeds maximum allowed bounds ({MAX_CANVAS_SIDE}px per side, {MAX_CANVAS_PIXELS} total pixels)",
                raw_size.width(),
                raw_size.height()
            ),
        ));
    }

    let size = raw_size.to_int_size();
    validate_canvas_bounds(size.width(), size.height())?;

    let mut pixmap =
        resvg::tiny_skia::Pixmap::new(size.width(), size.height()).ok_or_else(|| {
            Error::new(
                ErrorCode::RenderError,
                format!(
                    "Failed to allocate PNG pixmap for size {}x{}",
                    size.width(),
                    size.height()
                ),
            )
        })?;

    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::default(),
        &mut pixmap.as_mut(),
    );

    pixmap
        .encode_png()
        .map_err(|e| Error::new(ErrorCode::RenderError, format!("Failed to encode PNG: {e}")))
}

/// Rasterizes an SVG document and returns its PNG bytes as a standard base64 string.
pub fn svg_to_png_base64(svg: &str) -> Result<String> {
    let bytes = svg_to_png_bytes(svg)?;
    Ok(STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_simple_svg_to_valid_png() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32" viewBox="0 0 64 32">
  <rect x="0" y="0" width="64" height="32" fill="#f0f0f0" stroke="#334155" stroke-width="1"/>
  <text x="8" y="20" font-family="sans-serif" font-size="12" fill="#0f172a">OK</text>
</svg>"##;
        let bytes = svg_to_png_bytes(svg).expect("SVG should rasterize to PNG");
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "PNG output must start with PNG signature"
        );

        let b64 = svg_to_png_base64(svg).expect("SVG should encode to base64 PNG");
        assert!(!b64.is_empty());
        let decoded = STANDARD.decode(&b64).expect("base64 output must decode");
        assert_eq!(decoded, bytes);
    }
}
