use controlexpert_com_mcp::versions::Profile;
use controlexpert_com_mcp::xef::{
    XefCache,
    doc::{DocOptions, generate_markdown},
    model::{
        CommNetwork, DdtDef, HardwareModule, ScreenDef, ScreenObject, ScreenVarLink, SectionBody,
        SectionDef, Variable,
    },
    parse::{parse_file, parse_xml},
    render::{
        MAX_CANVAS_PIXELS, MAX_CANVAS_SIDE, MAX_LAYOUT_ISSUES, color_from_win32_bgr,
        render_screen_svg, try_render_screen_svg, validate_canvas_bounds,
    },
    render_png::svg_to_png_bytes,
    xml::normalize_prolog_to_utf8,
    xref::build_cross_references,
    xsd::{extract_root_tag, validate_against_xsd},
};
use std::borrow::Cow;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ce_cache_render_xsd_{tag}_{}_{seq}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn minimal_xef(project_name: &str, var_name: &str, extra_comment: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Schneider Automation" product="Control Expert V15.1" content="Project source file"/>
  <contentHeader name="{project_name}" version="1.0.0">
    <comment>{extra_comment}</comment>
  </contentHeader>
  <logicConf>
    <resource resName="Micro Basic" resIdent="BMX P34 2020">
      <taskDesc task="MAST" taskType="cyclic">
        <sectionDesc name="Main"/>
      </taskDesc>
    </resource>
  </logicConf>
  <dataBlock>
    <variables name="{var_name}" typeName="BOOL"/>
  </dataBlock>
  <program>
    <identProgram name="Main" type="section" task="MAST"/>
    <STSource>{var_name} := TRUE;</STSource>
  </program>
</FEFExchangeFile>
"#
    )
}

// =============================================================================================
// 1. XefCache v2 & ProjectDoc cached xref
// =============================================================================================

#[test]
fn cache_overwrites_canonical_key_in_place_and_detects_same_length_edits() {
    let dir = TempDirGuard::new("canonical_overwrite");
    let file = dir.join("proj.xef");
    let cache = XefCache::new();

    // Repeated equal-length edits to the same file must overwrite in-place, never accumulating stale versions.
    for i in 0..20 {
        let var = format!("Var_{i:02}");
        let xml = minimal_xef("ProjA", &var, "same_len_comment");
        std::fs::write(&file, &xml).unwrap();

        let (doc, hit) = cache.load(&file).unwrap();
        assert!(
            !hit,
            "edit #{i} must invalidate previous content via fingerprint"
        );
        assert_eq!(doc.variables[0].name, var);

        let (doc2, hit2) = cache.load(&file).unwrap();
        assert!(hit2, "second load without changes must hit");
        assert!(Arc::ptr_eq(&doc, &doc2));

        let (entries, _, _) = cache.stats();
        assert_eq!(
            entries, 1,
            "edits to one path must overwrite in-place instead of accumulating stale entries"
        );
    }
}

#[test]
fn cache_enforces_byte_budget_with_lru_eviction() {
    let dir = TempDirGuard::new("byte_budget_lru");
    let pad = "X".repeat(8192);
    let p1 = dir.join("p1.xef");
    let p2 = dir.join("p2.xef");
    let p3 = dir.join("p3.xef");
    std::fs::write(&p1, minimal_xef("P1", "V1", &pad)).unwrap();
    std::fs::write(&p2, minimal_xef("P2", "V2", &pad)).unwrap();
    std::fs::write(&p3, minimal_xef("P3", "V3", &pad)).unwrap();

    // Measure the approximate size of one parsed document, then set a budget fitting ~2 entries.
    let single_bytes = parse_file(&p1).unwrap().approx_memory_bytes();
    assert!(single_bytes >= 8192);
    let budget = single_bytes * 2 + single_bytes / 2;

    let cache = XefCache::with_limits(16, budget);
    let (_, hit1) = cache.load(&p1).unwrap();
    assert!(!hit1);
    let (_, hit2) = cache.load(&p2).unwrap();
    assert!(!hit2);
    assert_eq!(cache.stats().0, 2);
    assert!(cache.cached_bytes() <= budget);

    // Touch p1 so p2 becomes the least-recently-used entry.
    let (_, hit1_again) = cache.load(&p1).unwrap();
    assert!(hit1_again);

    // Loading p3 exceeds budget for 3 entries, so LRU entry p2 must be evicted while p1 remains.
    let (_, hit3) = cache.load(&p3).unwrap();
    assert!(!hit3);
    assert_eq!(cache.stats().0, 2);
    assert!(cache.cached_bytes() <= budget);

    let (_, p1_still_cached) = cache.load(&p1).unwrap();
    assert!(p1_still_cached, "MRU entry p1 should remain cached");
    let (_, p2_reloaded) = cache.load(&p2).unwrap();
    assert!(!p2_reloaded, "LRU entry p2 should have been evicted");
    assert!(cache.cached_bytes() <= budget);
}

#[test]
fn cache_invalidate_succeeds_after_file_and_dir_deletion() {
    let dir = TempDirGuard::new("invalidate_deleted");
    let sub = dir.join("nested");
    std::fs::create_dir_all(&sub).unwrap();
    let f1 = dir.join("deleted_file.xef");
    let f2 = sub.join("deleted_dir_file.xef");
    std::fs::write(&f1, minimal_xef("Del1", "A1", "c1")).unwrap();
    std::fs::write(&f2, minimal_xef("Del2", "A2", "c2")).unwrap();

    let cache = XefCache::new();
    cache.load(&f1).unwrap();
    cache.load(&f2).unwrap();
    assert_eq!(cache.stats().0, 2);
    assert!(cache.cached_bytes() > 0);

    // Delete f1 first, then invalidate.
    std::fs::remove_file(&f1).unwrap();
    cache.invalidate(&f1);
    assert_eq!(
        cache.stats().0,
        1,
        "invalidate() must remove cached entry even after file deletion"
    );

    // Delete entire parent directory of f2, then invalidate.
    std::fs::remove_dir_all(&sub).unwrap();
    cache.invalidate(&f2);
    assert_eq!(
        cache.stats().0,
        0,
        "invalidate() must remove cached entry even after parent directory deletion"
    );
    assert_eq!(cache.cached_bytes(), 0);
}

#[test]
fn cache_singleflight_deduplicates_concurrent_misses() {
    let dir = TempDirGuard::new("singleflight");
    let file = dir.join("shared.xef");
    std::fs::write(&file, minimal_xef("Shared", "Flag", "comment")).unwrap();

    let cache = XefCache::new();
    let parse_calls = Arc::new(AtomicUsize::new(0));
    let threads = 4usize;
    let barrier = Arc::new(Barrier::new(threads));

    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let cache = cache.clone();
            let file = file.clone();
            let parse_calls = Arc::clone(&parse_calls);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                cache
                    .load_with(&file, |p| {
                        parse_calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(80));
                        parse_file(p)
                    })
                    .unwrap()
            })
        })
        .collect();

    let mut docs = Vec::new();
    let mut hits = 0usize;
    let mut misses = 0usize;
    for h in handles {
        let (doc, hit) = h.join().unwrap();
        docs.push(doc);
        if hit {
            hits += 1;
        } else {
            misses += 1;
        }
    }

    assert_eq!(
        parse_calls.load(Ordering::SeqCst),
        1,
        "concurrent misses for the same canonical path must parse only once"
    );
    assert_eq!(misses, 1);
    assert_eq!(hits, threads - 1);
    for d in &docs[1..] {
        assert!(Arc::ptr_eq(&docs[0], d));
    }
}

#[test]
fn cache_recovers_from_poisoned_singleflight_mutex() {
    let dir = TempDirGuard::new("poison_recovery");
    let file = dir.join("poison.xef");
    std::fs::write(&file, minimal_xef("Poison", "P1", "ok")).unwrap();

    let cache = XefCache::new();
    let cache_clone = cache.clone();
    let file_clone = file.clone();

    // Panic inside load_with while holding the per-key singleflight mutex.
    let join_res = std::thread::spawn(move || {
        let _ = cache_clone.load_with(
            &file_clone,
            |_| -> controlexpert_com_mcp::error::Result<_> {
                panic!("simulated parser panic");
            },
        );
    })
    .join();
    assert!(join_res.is_err(), "worker thread should have panicked");

    // Subsequent loads on the same key must recover cleanly without propagating PoisonError.
    let (doc, hit) = cache.load(&file).expect("cache should recover from poison");
    assert!(!hit);
    assert_eq!(doc.variables[0].name, "P1");
    let (_, hit2) = cache.load(&file).unwrap();
    assert!(hit2);
}

#[test]
fn project_doc_caches_cross_references_in_once_lock() {
    let doc = parse_xml(&minimal_xef("XrefCache", "Pump_Run", "test")).unwrap();
    let first = doc.cross_references();
    let second = doc.cross_references();
    assert!(
        Arc::ptr_eq(first, second),
        "repeated cross_references() calls must return the same cached Arc"
    );
    let fresh = build_cross_references(&doc);
    assert_eq!(first.total_variables, fresh.total_variables);
    assert_eq!(first.referenced_variables, fresh.referenced_variables);
    assert_eq!(first.unused_count, fresh.unused_count);
    assert_eq!(first.broken_count, fresh.broken_count);
}

// =============================================================================================
// 2. Markdown Doc Escaping & Dynamic Code Fences
// =============================================================================================

#[test]
fn markdown_doc_escapes_all_table_cells_multiline_comment_and_backtick_fences() {
    let mut doc = parse_xml(&minimal_xef("Proj | One\nLine2", "V1", "")).unwrap();
    doc.header.product = Some("Control | Expert\nV15".into());
    doc.header.comment = Some("First line\nSecond line\n\nFourth line".into());
    doc.hardware.modules.push(HardwareModule {
        rack: "0|A".into(),
        slot: "1\n2".into(),
        part_number: "BME|P58`1".into(),
        family: Some("M580|CPU".into()),
        version: Some("3.20|a".into()),
        role: None,
        details: Default::default(),
    });
    doc.hardware.networks.push(CommNetwork {
        kind: "eth|net".into(),
        name: "Plant|Net".into(),
        ip_address: Some("10.0.0.1|gw".into()),
        subnet_mask: Some("255.255.255.0".into()),
        gateway: Some("10.0.0.254".into()),
        properties: Default::default(),
    });
    doc.ddts.push(DdtDef {
        name: "T_Pipe|Type".into(),
        fields: vec![Variable {
            name: "Field|1".into(),
            type_name: "BOOL|X".into(),
            comment: Some("Line1\nLine2|Pipe".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    doc.variables.push(Variable {
        name: "Pipe|Var`Tick".into(),
        type_name: "STRING[16]|RAW".into(),
        topological_address: Some("%MW10|0".into()),
        initial_value: Some("'a|b`c'".into()),
        comment: Some("c1\nc2|c3".into()),
        ..Default::default()
    });
    doc.sections.push(SectionDef {
        name: "Sec|Fence".into(),
        kind: "section".into(),
        task: Some("MAST".into()),
        language: "ST".into(),
        comment: Some("has | pipe\nand newline".into()),
        body: SectionBody {
            text: Some("(* example fence: ``` inside ST *)\nV1 := TRUE;".into()),
            ..Default::default()
        },
        ..Default::default()
    });
    doc.screens.push(ScreenDef {
        name: "HMI|Main".into(),
        family: Some("Ops|1".into()),
        width: Some(800),
        height: Some(600),
        objects: vec![ScreenObject {
            index: 0,
            kind: "button".into(),
            links: vec![ScreenVarLink {
                role: "varPilot".into(),
                name: "Pipe|Var`Tick".into(),
                type_name: "BOOL".into(),
                description: None,
            }],
            ..Default::default()
        }],
        ..Default::default()
    });

    let md = generate_markdown(
        &doc,
        DocOptions {
            include_code: true,
            include_xrefs: true,
            include_validation: true,
        },
    );

    // Multi-line header comment: every line prefixed with `>`
    assert!(md.contains("> First line\n> Second line\n>\n> Fourth line\n"));

    // Dynamic backtick fence (>3 backticks when ST contains ```)
    assert!(
        md.contains("````iecst\n(* example fence: ``` inside ST *)\nV1 := TRUE;\n````"),
        "expected 4-backtick code fence in markdown:\n{md}"
    );

    // Table rows must escape `|` in names, types, addresses, values, and screen vars
    assert!(md.contains(r"Control \| Expert V15"));
    assert!(md.contains(r"``BME\|P58`1``"));
    assert!(md.contains(r"``Pipe\|Var`Tick``"));
    assert!(md.contains(r"`%MW10\|0`"));
    assert!(md.contains(r"``'a\|b`c'``"));
    assert!(md.contains(r"`HMI\|Main`"));
    assert!(md.contains(r"Ops\|1"));

    // Verify no table row has an unexpected number of unescaped `|` separators.
    let mut expected_cols: Option<usize> = None;
    for line in md.lines() {
        if line.starts_with('|') && line.ends_with('|') {
            let unescaped_pipes = count_unescaped_pipes(line);
            if let Some(cols) = expected_cols {
                assert_eq!(
                    unescaped_pipes, cols,
                    "broken markdown table row (expected {cols} pipes, got {unescaped_pipes}): {line}"
                );
            } else {
                expected_cols = Some(unescaped_pipes);
            }
        } else {
            expected_cols = None;
        }
    }
}

fn count_unescaped_pipes(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            count += 1;
        }
        i += 1;
    }
    count
}

// =============================================================================================
// 3. XSD Prolog Normalization & Lightweight Root Tag Extraction
// =============================================================================================

#[test]
fn xsd_normalize_utf8_prolog_handles_all_non_utf8_encodings() {
    let cases = [
        (
            r#"<?xml version="1.0" encoding="windows-1252" standalone="yes"?><FEFExchangeFile/>"#,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><FEFExchangeFile/>"#,
        ),
        (
            r#"<?xml version="1.0" encoding="ISO-8859-1"?><FEFExchangeFile/>"#,
            r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#,
        ),
        (
            "<?xml version='1.0' encoding = 'UTF-16LE'?><FEFExchangeFile/>",
            "<?xml version='1.0' encoding = 'UTF-8'?><FEFExchangeFile/>",
        ),
        (
            "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-16BE\"?><FEFExchangeFile/>",
            r#"<?xml version="1.0" encoding="UTF-8"?><FEFExchangeFile/>"#,
        ),
    ];

    for (input, expected) in cases {
        let out = normalize_prolog_to_utf8(input);
        assert_eq!(out.as_ref(), expected, "failed normalizing: {input}");
    }

    // Already UTF-8 should stay borrowed (zero-copy).
    let utf8 = r#"<?xml version="1.0" encoding="utf-8"?><FEFExchangeFile/>"#;
    assert!(matches!(normalize_prolog_to_utf8(utf8), Cow::Borrowed(_)));

    // Processing instruction `<?xml-stylesheet ...?>` must not be confused with `<?xml ...?>`.
    let stylesheet = r#"<?xml-stylesheet type="text/xsl" encoding="latin1"?><FEFExchangeFile/>"#;
    assert_eq!(normalize_prolog_to_utf8(stylesheet).as_ref(), stylesheet);
}

#[test]
fn xsd_extract_root_tag_scans_prefix_accurately() {
    assert_eq!(
        extract_root_tag(
            "\u{feff}<?xml version=\"1.0\"?>\n<!-- <FakeRoot/> -->\n<FEFExchangeFile attr=\"1\"/>"
        )
        .unwrap(),
        "FEFExchangeFile"
    );
    assert_eq!(
        extract_root_tag(
            "<!DOCTYPE FEF [ <!ELEMENT foo (#PCDATA)> <!-- <Fake/> --> ]>\n<VariablesExchangeFile>"
        )
        .unwrap(),
        "VariablesExchangeFile"
    );
    assert_eq!(
        extract_root_tag("<?pi hello?>\n<se:DDTExchangeFile\n  xmlns:se=\"urn:se\"/>").unwrap(),
        "DDTExchangeFile"
    );

    for bad in [
        "",
        "   ",
        "<!-- unclosed",
        "<?xml unclosed",
        "</Closing>",
        "not xml",
        "<123/>",
    ] {
        let err = extract_root_tag(bad).expect_err(&format!("expected error for `{bad}`"));
        assert_eq!(err.code, "invalid_xef");
    }
}

#[test]
fn xsd_validates_windows1252_zef_with_restricted_resolver_when_installed() {
    let profile = Profile::select("15.1").unwrap();
    let schema_dir = profile.resolved_install_dir().join("SrcXmlSchema");
    if !schema_dir.is_dir() {
        return;
    }

    // Build a Windows-1252 encoded XEF inside a .ZEF archive (containing 0x80 '€' in comment).
    let mut win1252_xml = Vec::new();
    win1252_xml.extend_from_slice(
        br#"<?xml version="1.0" encoding="windows-1252" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-10-18-12:00:00" content="Project source file"/>
  <contentHeader name="Win1252Demo" version="1.0.0" dateTime="date_and_time#2026-10-18-12:00:00">
    <comment>Budget 50 "#,
    );
    win1252_xml.push(0x80); // Windows-1252 Euro sign
    win1252_xml.extend_from_slice(
        br#"</comment>
  </contentHeader>
  <dataBlock>
    <variables name="Run_Flag" typeName="BOOL"/>
  </dataBlock>
  <logicConf>
    <resource resName="M580" resIdent="BMEP582040">
      <taskDesc task="MAST" taskType="cyclic" valueType="50" maxExecTime="250">
        <sectionDesc name="Main"/>
      </taskDesc>
    </resource>
  </logicConf>
  <program>
    <identProgram name="Main" type="section" task="MAST"/>
    <STSource>Run_Flag := TRUE;</STSource>
  </program>
</FEFExchangeFile>
"#,
    );

    let dir = TempDirGuard::new("xsd_zef_win1252");
    let zef_path = dir.join("win1252_demo.zef");
    {
        let file = std::fs::File::create(&zef_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("unitpro.xef", opts).unwrap();
        zip.write_all(&win1252_xml).unwrap();
        zip.finish().unwrap();
    }

    let report = validate_against_xsd(&zef_path, &schema_dir).unwrap();
    assert_eq!(report.root_tag, "FEFExchangeFile");
    assert_eq!(report.schema, "FefExchangeFile.xsd");
    assert!(
        report.valid,
        "expected Windows-1252 ZEF to pass XSD validation after prolog normalization: {:?}",
        report.issues
    );
    assert_eq!(report.errors, 0);
}

// =============================================================================================
// 4. SVG & PNG Render Safety, Canvas Bounds, Win32 Colors, Overflow Safety & Issue Cap
// =============================================================================================

#[test]
fn render_png_and_svg_enforce_canvas_bounds_without_oom() {
    // Direct SVG -> PNG rejection for 32768x32768 (4 GiB RGBA), side > 8192, and pixels > 24M.
    for (w, h) in [(32768u32, 32768u32), (8193, 100), (100, 8193), (6000, 5000)] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><rect width="{w}" height="{h}" fill="#ffffff"/></svg>"##
        );
        let err = svg_to_png_bytes(&svg)
            .expect_err(&format!("oversized {w}x{h} canvas must be rejected"));
        assert_eq!(
            err.code, "render_error",
            "unexpected error for {w}x{h}: {err}"
        );
        assert!(validate_canvas_bounds(w, h).is_err());
    }
    assert_eq!(
        validate_canvas_bounds(0, 100).unwrap_err().code,
        "render_error"
    );
    assert!(validate_canvas_bounds(800, 600).is_ok());

    // ScreenDef with 32768x32768: try_render_screen_svg rejects cleanly with render_error.
    let huge_screen = ScreenDef {
        name: "HugeScreen".into(),
        width: Some(32768),
        height: Some(32768),
        ..Default::default()
    };
    let err = try_render_screen_svg(&huge_screen).unwrap_err();
    assert_eq!(err.code, "render_error");

    // Infallible render_screen_svg clamps to safe bounds and flags canvas_clamped.
    let clamped = render_screen_svg(&huge_screen);
    assert!(clamped.width <= MAX_CANVAS_SIDE);
    assert!(clamped.height <= MAX_CANVAS_SIDE);
    assert!(u64::from(clamped.width) * u64::from(clamped.height) <= MAX_CANVAS_PIXELS);
    assert!(
        clamped
            .layout_issues
            .iter()
            .any(|i| i.kind == "canvas_clamped"),
        "expected canvas_clamped issue: {:?}",
        clamped.layout_issues
    );
}

#[test]
fn win32_system_color_constants_map_to_light_ui_hex() {
    // COLOR_BTNFACE / COLOR_3DFACE (0x8000000F) as unsigned and signed 32-bit integer
    assert_eq!(color_from_win32_bgr(0x8000_000F), "#f0f0f0");
    assert_eq!(color_from_win32_bgr(-2_147_483_633), "#f0f0f0");
    // COLOR_WINDOW (0x80000005)
    assert_eq!(color_from_win32_bgr(0x8000_0005), "#ffffff");
    // Unknown system color falls back to readable light grey, never near-black
    assert_eq!(color_from_win32_bgr(0x8000_00FE), "#f0f0f0");
    // Regular BGR COLORREF (0x00BBGGRR): blue=0x11, green=0x22, red=0x33 -> #332211
    assert_eq!(color_from_win32_bgr(0x0011_2233), "#332211");

    // Verify render_screen_svg applies mapped COLOR_BTNFACE background instead of #0f0000.
    let screen = ScreenDef {
        name: "WinSysBg".into(),
        width: Some(320),
        height: Some(240),
        bk_color: Some(0x8000_000F),
        ..Default::default()
    };
    let rendered = render_screen_svg(&screen);
    let svg = rendered.svg.as_deref().unwrap();
    assert!(svg.contains(r##"fill="#f0f0f0""##), "svg was:\n{svg}");
    assert!(!svg.contains("#0f0000"));
}

#[test]
fn render_handles_i32_extreme_coords_and_escapes_data_kind_and_widgets() {
    let screen = ScreenDef {
        name: "EdgeScreen".into(),
        width: Some(800),
        height: Some(600),
        objects: vec![
            // Extreme i32 values that previously overflowed in `x + rw` / `ax2 - bx1`
            ScreenObject {
                index: 0,
                kind: "button\" onclick=\"alert(1)".into(),
                x: Some(i32::MAX - 2),
                y: Some(i32::MAX - 2),
                width: Some(i32::MAX),
                height: Some(i32::MAX),
                texts: vec!["MaxCoord".into()],
                ..Default::default()
            },
            ScreenObject {
                index: 1,
                kind: "button".into(),
                x: Some(i32::MIN + 2),
                y: Some(i32::MIN + 2),
                width: Some(100),
                height: Some(50),
                texts: vec!["MinCoord".into()],
                ..Default::default()
            },
            // Line divider & rounded_rectangle overlapping a button must NOT trigger overlap issues
            ScreenObject {
                index: 2,
                kind: "line".into(),
                x: Some(10),
                y: Some(50),
                width: Some(200),
                height: Some(0),
                ..Default::default()
            },
            ScreenObject {
                index: 3,
                kind: "rounded_rectangle".into(),
                x: Some(10),
                y: Some(40),
                width: Some(200),
                height: Some(100),
                ..Default::default()
            },
            ScreenObject {
                index: 4,
                kind: "button".into(),
                x: Some(20),
                y: Some(45),
                width: Some(80),
                height: Some(30),
                texts: vec!["OK".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let rendered = render_screen_svg(&screen);
    let svg = rendered.svg.as_deref().unwrap();

    // Escaped data-kind attribute
    assert!(
        svg.contains(r#"data-kind="button&quot; onclick=&quot;alert(1)""#),
        "data-kind was not XML-attribute-escaped:\n{svg}"
    );
    // Line rendered as <line>, rounded_rectangle rendered with larger rx
    assert!(svg.contains("<line x1=\"10\" y1=\"50\" x2=\"210\" y2=\"50\""));
    assert!(svg.contains("rx=\"10\" ry=\"10\""));

    // No overlap issues should be reported for line or rounded_rectangle dividers
    let overlaps: Vec<_> = rendered
        .layout_issues
        .iter()
        .filter(|i| i.kind == "overlap")
        .collect();
    assert!(
        overlaps.is_empty(),
        "line and rounded_rectangle should be excluded from overlap checks: {overlaps:?}"
    );

    // Out-of-bounds issues should be reported for extreme coords without panicking
    let oob_count = rendered
        .layout_issues
        .iter()
        .filter(|i| i.kind == "out_of_bounds")
        .count();
    assert_eq!(oob_count, 2);
}

#[test]
fn render_caps_layout_issues_with_truncation_note() {
    // 30 stacked buttons generate 30 * 29 / 2 = 435 overlap pairs (> MAX_LAYOUT_ISSUES = 200).
    let objects: Vec<ScreenObject> = (0..30)
        .map(|i| ScreenObject {
            index: i,
            kind: "button".into(),
            x: Some(20),
            y: Some(20),
            width: Some(100),
            height: Some(40),
            texts: vec![format!("Btn{i}")],
            ..Default::default()
        })
        .collect();

    let screen = ScreenDef {
        name: "Stacked".into(),
        width: Some(400),
        height: Some(300),
        objects,
        ..Default::default()
    };

    let rendered = render_screen_svg(&screen);
    assert_eq!(rendered.layout_issues.len(), MAX_LAYOUT_ISSUES);
    let last = rendered.layout_issues.last().unwrap();
    assert_eq!(last.kind, "truncated");
    assert!(last.message.contains("200"));
}
