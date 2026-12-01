//! Compacts embedded Control Expert API catalog JSON at build time by stripping
//! insignificant RFC 8259 whitespace outside JSON string literals.

use std::env;
use std::fs;
use std::path::PathBuf;

fn minify_json(input: &str) -> Vec<u8> {
    let bytes = input.strip_prefix('\u{feff}').unwrap_or(input).as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut in_string = false;
    let mut escaped = false;

    for &b in bytes {
        if in_string {
            out.push(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => {}
                b'"' => {
                    in_string = true;
                    out.push(b);
                }
                _ => out.push(b),
            }
        }
    }

    assert!(
        !in_string && !escaped,
        "Malformed JSON in control_expert_api_catalog.json: unterminated string literal"
    );
    std::str::from_utf8(&out)
        .expect("Minified control_expert_api_catalog.json must remain valid UTF-8");
    out
}

fn main() {
    println!("cargo:rerun-if-changed=control_expert_api_catalog.json");

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let src_path = manifest_dir.join("control_expert_api_catalog.json");
    let raw = fs::read_to_string(&src_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", src_path.display()));

    let minified = minify_json(&raw);

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    let dst_path = out_dir.join("control_expert_api_catalog.min.json");
    fs::write(&dst_path, minified)
        .unwrap_or_else(|e| panic!("Failed to write {}: {e}", dst_path.display()));
}
