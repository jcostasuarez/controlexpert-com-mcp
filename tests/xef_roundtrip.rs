//! Regression tests for XML/XEF/ZEF edit integrity, encoding, repack safety, rename accuracy and CSV import.

use controlexpert_com_mcp::xef::xml::normalize_prolog_to_utf8;
use controlexpert_com_mcp::xef::{
    edit::{
        BatchStep, DdtEditOp, DdtFieldInput, ScreenEditOp, SectionEditOp, VariableEditOp,
        apply_ddt_ops, apply_screen_ops, apply_section_ops, apply_variable_ops,
        export_variables_csv, parse_variables_csv, run_batch, write_exchange_atomic,
    },
    parse::{
        decode_screen_object_desc, decode_xml_bytes, load_xml_from_path_with_limit, parse_file,
        parse_xml,
    },
};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

/// Temp directory removed on drop (also when an assertion fails).
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let n = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ce-mcp-rt-{label}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn batch_in_place(path: &Path, steps: &[BatchStep]) -> controlexpert_com_mcp::error::Result<()> {
    run_batch(path, steps, None, false, false, false, false, &[], "").map(|_| ())
}

fn root_children(xml: &str) -> Vec<String> {
    let doc = roxmltree::Document::parse(xml).unwrap();
    doc.root_element()
        .children()
        .filter(|c| c.is_element())
        .map(|c| c.tag_name().name().to_owned())
        .collect()
}

const BASE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-10-18-12:00:00" content="Project source file"/>
	<contentHeader name="Demo" version="1.0.0" dateTime="date_and_time#2026-10-18-12:00:00"/>
	<logicConf>
		<resource resName="M580" resIdent="BMEP582040">
			<taskDesc task="MAST" taskType="cyclic" valueType="50" maxExecTime="250"/>
		</resource>
	</logicConf>
	<animationTable name="AT_1"/>
	<IOScreen version="V1.0"/>
	<settings/>
</FEFExchangeFile>
<!-- </FEFExchangeFile> -->
"#;

// ---------------------------------------------------------------------------------------------
// 1. Canonical element ordering on insertion
// ---------------------------------------------------------------------------------------------

#[test]
fn insertions_follow_schema_order_and_expand_self_closing_task_desc() {
    let (xml, _) = apply_variable_ops(
        BASE,
        &[VariableEditOp::Add {
            name: "Flag".into(),
            type_name: "BOOL".into(),
            address: None,
            comment: None,
            initial_value: None,
            is_constant: false,
            attributes: BTreeMap::new(),
        }],
    )
    .unwrap();
    let (xml, _) = apply_ddt_ops(
        &xml,
        &[DdtEditOp::Add {
            name: "T_New".into(),
            comment: None,
            array_def: None,
            fields: vec![DdtFieldInput {
                name: "A".into(),
                type_name: "INT".into(),
                comment: None,
            }],
        }],
    )
    .unwrap();
    let (xml, _) = apply_section_ops(
        &xml,
        &[SectionEditOp::Add {
            name: "Main1".into(),
            task: "MAST".into(),
            language: "ST".into(),
            comment: None,
            source: "Flag := TRUE;".into(),
        }],
    )
    .unwrap();

    assert_eq!(
        root_children(&xml),
        [
            "fileHeader",
            "contentHeader",
            "logicConf",
            "dataBlock",
            "DDTSource",
            "program",
            "animationTable",
            "IOScreen",
            "settings"
        ]
    );
    // The comment after the root element must not receive the insertion.
    assert!(xml.trim_end().ends_with("<!-- </FEFExchangeFile> -->"));

    // Self-closing <taskDesc/> was expanded (attributes preserved) and the section scheduled.
    assert!(xml.contains("maxExecTime=\"250\""));
    let doc = parse_xml(&xml).unwrap();
    assert_eq!(doc.tasks.len(), 1);
    assert_eq!(doc.tasks[0].period_ms, Some(50));
    assert!(doc.tasks[0].sections.iter().any(|s| s.name == "Main1"));
    assert_eq!(doc.ddts.len(), 1);
    assert_eq!(doc.variables.len(), 1);
}

#[test]
fn second_insertions_go_after_last_sibling_of_same_tag() {
    let (xml, _) = apply_ddt_ops(
        BASE,
        &[
            DdtEditOp::Add {
                name: "T_One".into(),
                comment: None,
                array_def: Some("ARRAY[0..3] OF INT".into()),
                fields: vec![],
            },
            DdtEditOp::Add {
                name: "T_Two".into(),
                comment: None,
                array_def: Some("ARRAY[0..3] OF INT".into()),
                fields: vec![],
            },
        ],
    )
    .unwrap();
    let kids = root_children(&xml);
    let first = kids.iter().position(|k| k == "DDTSource").unwrap();
    assert_eq!(kids[first + 1], "DDTSource");
    assert_eq!(kids[first + 2], "animationTable");
    let doc = parse_xml(&xml).unwrap();
    assert_eq!(doc.ddts[0].name, "T_One");
    assert_eq!(doc.ddts[1].name, "T_Two");
}

#[test]
fn self_closing_and_empty_roots_are_expanded_cleanly() {
    for root in [
        "<FEFExchangeFile/>",
        "<FEFExchangeFile />",
        "<FEFExchangeFile attr=\"x/>\"/>",
        "<FEFExchangeFile></FEFExchangeFile>",
        "<FEFExchangeFile>\n</FEFExchangeFile>",
    ] {
        let src = format!("<?xml version=\"1.0\"?>\n{root}\n");
        let (xml, _) = apply_ddt_ops(
            &src,
            &[DdtEditOp::Add {
                name: "T_Only".into(),
                comment: None,
                array_def: Some("ARRAY[0..1] OF BOOL".into()),
                fields: vec![],
            }],
        )
        .unwrap_or_else(|e| panic!("{root}: {e:?}"));
        let doc = parse_xml(&xml).unwrap_or_else(|e| panic!("{root}: {e:?}\n{xml}"));
        assert_eq!(doc.ddts.len(), 1, "{root}");
        assert_eq!(root_children(&xml), ["DDTSource"], "{root}");
        if root.contains("attr=") {
            assert!(xml.contains("attr=\"x/&gt;\"") || xml.contains("attr=\"x/>\""));
        }
    }
}

#[test]
fn crlf_documents_stay_crlf_after_insertions() {
    let crlf = BASE.replace('\n', "\r\n");
    let (xml, _) = apply_ddt_ops(
        &crlf,
        &[DdtEditOp::Add {
            name: "T_Crlf".into(),
            comment: Some("c".into()),
            array_def: None,
            fields: vec![DdtFieldInput {
                name: "A".into(),
                type_name: "INT".into(),
                comment: None,
            }],
        }],
    )
    .unwrap();
    assert!(!xml.replace("\r\n", "").contains('\n'), "bare LF found");
}

// ---------------------------------------------------------------------------------------------
// 2. instanceElementDesc / unknown attribute / unknown child preservation
// ---------------------------------------------------------------------------------------------

const VARS_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<fileHeader company="S" product="CE" dateTime="d" content="c"/>
	<contentHeader name="V" version="1" dateTime="d"/>
	<dataBlock>
		<variables name="Arr" typeName="ARRAY[0..1] OF INT" topologicalAddress="%MW10" custom="keep">
			<comment>array</comment>
			<instanceElementDesc name="[0]">
				<value>5</value>
			</instanceElementDesc>
			<instanceElementDesc name="[1]">
				<value>7</value>
			</instanceElementDesc>
		</variables>
		<variables name='Single' typeName="INT"><variableInit value="3" displayBase="hex"/><extra foo="bar"/></variables>
		<variables name="Plain" typeName="BOOL"/>
	</dataBlock>
</FEFExchangeFile>
"#;

#[test]
fn variable_edits_preserve_instance_element_desc_and_unknown_content() {
    let (xml, _) = apply_variable_ops(
        VARS_XEF,
        &[VariableEditOp::Set {
            name: "Arr".into(),
            type_name: None,
            address: None,
            comment: Some(Some("updated <&> comment".into())),
            initial_value: None,
            is_constant: None,
        }],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();
    let arr = doc.variables.iter().find(|v| v.name == "Arr").unwrap();
    assert_eq!(arr.comment.as_deref(), Some("updated <&> comment"));
    assert_eq!(arr.element_inits.get("[0]").map(String::as_str), Some("5"));
    assert_eq!(arr.element_inits.get("[1]").map(String::as_str), Some("7"));
    assert_eq!(arr.topological_address.as_deref(), Some("%MW10"));
    assert!(xml.contains("custom=\"keep\""));

    // Rename keeps everything but the name.
    let (xml, _) = apply_variable_ops(
        &xml,
        &[VariableEditOp::Rename {
            name: "Arr".into(),
            new_name: "Arr2".into(),
            update_references: true,
        }],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();
    let arr2 = doc.variables.iter().find(|v| v.name == "Arr2").unwrap();
    assert_eq!(arr2.element_inits.len(), 2);
    assert!(xml.contains("custom=\"keep\""));

    // Clone keeps instanceElementDesc and unknown attributes too.
    let (xml, _) = apply_variable_ops(
        &xml,
        &[VariableEditOp::Clone {
            source: "Arr2".into(),
            new_name: "Arr3".into(),
            address: Some("%MW20".into()),
            comment: None,
            initial_value: None,
        }],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();
    let arr3 = doc.variables.iter().find(|v| v.name == "Arr3").unwrap();
    assert_eq!(arr3.element_inits, doc.variables[0].element_inits);
    assert_eq!(arr3.topological_address.as_deref(), Some("%MW20"));
    assert_eq!(xml.matches("custom=\"keep\"").count(), 2);
}

#[test]
fn set_patches_fields_in_place_without_dropping_other_children() {
    let (xml, _) = apply_variable_ops(
        VARS_XEF,
        &[
            VariableEditOp::Set {
                name: "Single".into(),
                type_name: Some("DINT".into()),
                address: Some(Some("%MW1".into())),
                comment: Some(Some("hello".into())),
                initial_value: Some(Some("9".into())),
                is_constant: Some(true),
            },
            VariableEditOp::Set {
                name: "Plain".into(),
                type_name: None,
                address: None,
                comment: Some(Some("c".into())),
                initial_value: Some(Some("TRUE".into())),
                is_constant: None,
            },
        ],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();
    let single = doc.variables.iter().find(|v| v.name == "Single").unwrap();
    assert_eq!(single.type_name, "DINT");
    assert_eq!(single.topological_address.as_deref(), Some("%MW1"));
    assert_eq!(single.comment.as_deref(), Some("hello"));
    assert_eq!(single.initial_value.as_deref(), Some("9"));
    assert!(single.is_constant());
    assert!(
        xml.contains("displayBase=\"hex\""),
        "variableInit attrs lost"
    );
    assert!(xml.contains("<extra foo=\"bar\"/>"), "unknown child lost");
    let plain = doc.variables.iter().find(|v| v.name == "Plain").unwrap();
    assert_eq!(plain.initial_value.as_deref(), Some("TRUE"));

    // Clearing address/comment/init/constant.
    let (xml, _) = apply_variable_ops(
        &xml,
        &[VariableEditOp::Set {
            name: "Single".into(),
            type_name: None,
            address: Some(None),
            comment: Some(None),
            initial_value: Some(None),
            is_constant: Some(false),
        }],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();
    let single = doc.variables.iter().find(|v| v.name == "Single").unwrap();
    assert_eq!(single.topological_address, None);
    assert_eq!(single.comment, None);
    assert_eq!(single.initial_value, None);
    assert!(!single.is_constant());
    assert!(xml.contains("<extra foo=\"bar\"/>"));
}

#[test]
fn scalar_init_on_structured_variable_is_rejected() {
    let err = apply_variable_ops(
        VARS_XEF,
        &[VariableEditOp::Set {
            name: "Arr".into(),
            type_name: None,
            address: None,
            comment: None,
            initial_value: Some(Some("1".into())),
            is_constant: None,
        }],
    )
    .unwrap_err();
    assert!(
        err.message.contains("instanceElementDesc"),
        "{}",
        err.message
    );
}

#[test]
fn delete_variable_leaves_no_blank_line() {
    let (xml, _) = apply_variable_ops(
        VARS_XEF,
        &[VariableEditOp::Delete {
            name: "Plain".into(),
            force: true,
        }],
    )
    .unwrap();
    assert!(!xml.contains("Plain"));
    assert!(!xml.contains("\n\n"));
    assert_eq!(parse_xml(&xml).unwrap().variables.len(), 2);
}

#[test]
fn parser_concatenates_text_around_comments_and_cdata() {
    let xml = r#"<FEFExchangeFile>
	<dataBlock>
		<variables name="V" typeName="INT"><comment>a<!-- c -->b<![CDATA[<c>]]>d</comment></variables>
	</dataBlock>
	<program>
		<identProgram name="S" type="section" task="MAST"/>
		<STSource>X := 1; <!-- note -->Y := 2;<![CDATA[ Z := 3 < 4;]]></STSource>
	</program>
</FEFExchangeFile>"#;
    let doc = parse_xml(xml).unwrap();
    assert_eq!(doc.variables[0].comment.as_deref(), Some("ab<c>d"));
    let src = doc.sections[0].body.text.as_deref().unwrap();
    assert!(src.contains("X := 1;") && src.contains("Y := 2;") && src.contains("Z := 3 < 4;"));
}

// ---------------------------------------------------------------------------------------------
// 3. ZEF safety
// ---------------------------------------------------------------------------------------------

fn build_zef(path: &Path, entries: &[(&str, &[u8], zip::CompressionMethod)]) {
    let file = std::fs::File::create(path).unwrap();
    let mut w = zip::ZipWriter::new(file);
    for (name, data, method) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            continue;
        }
        w.start_file(
            *name,
            zip::write::SimpleFileOptions::default().compression_method(*method),
        )
        .unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn zef_decompressed_size_cap_rejects_zip_bombs() {
    let dir = TempDir::new("bomb");
    let mut xml = String::from("<FEFExchangeFile>");
    xml.push_str(&" ".repeat(2 * 1024 * 1024));
    xml.push_str("</FEFExchangeFile>");
    let zef = dir.join("bomb.zef");
    build_zef(
        &zef,
        &[(
            "unitpro.xef",
            xml.as_bytes(),
            zip::CompressionMethod::Deflated,
        )],
    );
    let err = load_xml_from_path_with_limit(&zef, 64 * 1024).unwrap_err();
    assert_eq!(err.code, "file_too_large", "{err:?}");
    assert!(load_xml_from_path_with_limit(&zef, 8 * 1024 * 1024).is_ok());

    let plain = dir.join("big.xef");
    std::fs::write(&plain, xml.as_bytes()).unwrap();
    let err = load_xml_from_path_with_limit(&plain, 64 * 1024).unwrap_err();
    assert_eq!(err.code, "file_too_large", "{err:?}");
}

#[test]
fn zef_rejects_traversal_entries_and_skips_directories() {
    let dir = TempDir::new("slip");
    let stored = zip::CompressionMethod::Stored;
    let evil = dir.join("evil.zef");
    build_zef(
        &evil,
        &[
            ("unitpro.xef", BASE.as_bytes(), stored),
            ("../escape.txt", b"x", stored),
        ],
    );
    let err = parse_file(&evil).unwrap_err();
    assert!(err.message.contains("Unsafe entry path"), "{}", err.message);

    let abs = dir.join("abs.zef");
    build_zef(
        &abs,
        &[
            ("unitpro.xef", BASE.as_bytes(), stored),
            ("C:/Windows/x.dll", b"x", stored),
        ],
    );
    assert!(parse_file(&abs).is_err());

    let ok = dir.join("ok.zef");
    build_zef(
        &ok,
        &[
            ("dtm/", b"", stored),
            ("unitpro.xef", BASE.as_bytes(), stored),
            ("dtm/device.dtm", b"BINARY", stored),
        ],
    );
    let doc = parse_file(&ok).unwrap();
    assert!(doc.header.from_zef);
    assert_eq!(doc.header.zef_extra_entries, ["dtm/device.dtm"]);
}

#[test]
fn zef_repack_preserves_binary_dtm_entries_byte_for_byte() {
    let dir = TempDir::new("repack");
    let blob: Vec<u8> = (0..4096u32).map(|i| (i * 31 % 251) as u8).collect();
    let zef = dir.join("proj.zef");
    build_zef(
        &zef,
        &[
            (
                "unitpro.xef",
                VARS_XEF.as_bytes(),
                zip::CompressionMethod::Deflated,
            ),
            ("dtm/", b"", zip::CompressionMethod::Stored),
            ("dtm/a.dtm", &blob, zip::CompressionMethod::Stored),
            ("fdt/b.fdt", &blob, zip::CompressionMethod::Deflated),
        ],
    );
    batch_in_place(
        &zef,
        &[BatchStep::Variables {
            operations: vec![VariableEditOp::Set {
                name: "Plain".into(),
                type_name: None,
                address: None,
                comment: Some(Some("edited".into())),
                initial_value: None,
                is_constant: None,
            }],
        }],
    )
    .unwrap();

    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zef).unwrap()).unwrap();
    let mut seen = Vec::new();
    for i in 0..archive.len() {
        let mut e = archive.by_index(i).unwrap();
        let name = e.name().unwrap().into_owned();
        let mut data = Vec::new();
        e.read_to_end(&mut data).unwrap();
        match name.as_str() {
            "dtm/a.dtm" | "fdt/b.fdt" => assert_eq!(data, blob, "{name} corrupted"),
            "unitpro.xef" => assert!(String::from_utf8(data).unwrap().contains("edited")),
            _ => {}
        }
        seen.push(name);
    }
    for n in ["unitpro.xef", "dtm/a.dtm", "fdt/b.fdt"] {
        assert!(seen.iter().any(|s| s == n), "missing {n}: {seen:?}");
    }
    // No temporary files left behind.
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("mcp-tmp"))
    );
}

#[test]
fn zef_repack_errors_are_propagated_not_swallowed() {
    let dir = TempDir::new("err");
    let missing_source = dir.join("missing.zef");
    let dest = dir.join("out.zef");
    let err =
        write_exchange_atomic(&missing_source, &dest, BASE, true, Some("unitpro.xef")).unwrap_err();
    assert_eq!(err.code, "file_error", "{err:?}");
    assert!(!dest.exists());
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("mcp-tmp"))
    );
}

#[test]
fn failed_replace_leaves_original_intact() {
    let dir = TempDir::new("replace");
    let src = dir.join("src.xef");
    std::fs::write(&src, BASE).unwrap();
    // Destination exists as a non-empty directory: the atomic replace must fail without
    // falling back to a destructive copy, and no temp file may leak.
    let dest = dir.join("dest.xef");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("keep.txt"), "keep").unwrap();
    let err = write_exchange_atomic(&src, &dest, BASE, false, None).unwrap_err();
    assert_eq!(err.code, "file_error", "{err:?}");
    assert_eq!(
        std::fs::read_to_string(dest.join("keep.txt")).unwrap(),
        "keep"
    );
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("mcp-tmp"))
    );
}

#[test]
fn atomic_replace_overwrites_existing_file() {
    let dir = TempDir::new("overwrite");
    let path = dir.join("p.xef");
    std::fs::write(&path, "<old/>").unwrap();
    write_exchange_atomic(&path, &path, BASE, false, None).unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("FEFExchangeFile")
    );
}

// ---------------------------------------------------------------------------------------------
// 4. Encodings
// ---------------------------------------------------------------------------------------------

#[test]
fn windows_1252_high_range_decodes_to_real_characters() {
    let bytes = [
        0x80u8, 0x82, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x99, 0x9C, 0x9F, 0xE9,
    ];
    // Not valid UTF-8 -> Windows-1252 fallback.
    let s = decode_xml_bytes(&bytes).unwrap();
    assert_eq!(s, "€‚‘’“”•–—™œŸé");
    assert!(s.chars().all(|c| !('\u{80}'..='\u{9f}').contains(&c)));
}

#[test]
fn utf16_decoding_and_malformed_input() {
    let text = "<a>é€😀</a>";
    let mut le = vec![0xFF, 0xFE];
    le.extend(text.encode_utf16().flat_map(|u| u.to_le_bytes()));
    assert_eq!(decode_xml_bytes(&le).unwrap(), text);
    let mut be = vec![0xFE, 0xFF];
    be.extend(text.encode_utf16().flat_map(|u| u.to_be_bytes()));
    assert_eq!(decode_xml_bytes(&be).unwrap(), text);
    // BOM-less UTF-16LE starting with '<'.
    let nobom: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    assert_eq!(decode_xml_bytes(&nobom).unwrap(), text);

    let mut odd = le.clone();
    odd.push(0x41);
    assert!(decode_xml_bytes(&odd).is_err());
    let lone_surrogate = [0xFF, 0xFE, 0x3C, 0x00, 0x00, 0xD8, 0x3E, 0x00];
    assert!(decode_xml_bytes(&lone_surrogate).is_err());
    assert_eq!(decode_xml_bytes(b"\xEF\xBB\xBF<a/>").unwrap(), "<a/>");
}

#[test]
fn prolog_encoding_is_rewritten_to_utf8() {
    let v = normalize_prolog_to_utf8("<?xml version=\"1.0\" encoding=\"windows-1252\"?><a/>");
    assert_eq!(v, "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a/>");
    let v = normalize_prolog_to_utf8(
        "\u{feff}<?xml version='1.0' encoding = 'UTF-16' standalone='yes'?>\n<a/>",
    );
    assert_eq!(
        v,
        "<?xml version='1.0' encoding = 'UTF-8' standalone='yes'?>\n<a/>"
    );
    let same = "<?xml version=\"1.0\" encoding=\"utf-8\"?><a/>";
    assert_eq!(normalize_prolog_to_utf8(same), same);
    let none = "<?xml version=\"1.0\"?><a encoding=\"x\"/>";
    assert_eq!(normalize_prolog_to_utf8(none), none);
    assert_eq!(
        normalize_prolog_to_utf8("<a encoding=\"x\"/>"),
        "<a encoding=\"x\"/>"
    );
}

fn comment_edit_step(var: &str) -> Vec<BatchStep> {
    vec![BatchStep::Variables {
        operations: vec![VariableEditOp::Set {
            name: var.into(),
            type_name: None,
            address: None,
            comment: Some(Some("saved".into())),
            initial_value: None,
            is_constant: None,
        }],
    }]
}

#[test]
fn windows_1252_file_round_trips_as_utf8_with_matching_prolog() {
    let dir = TempDir::new("w1252");
    let xml = "<?xml version=\"1.0\" encoding=\"windows-1252\"?>\n<FEFExchangeFile>\n<dataBlock>\n\
<variables name=\"Price\" typeName=\"INT\"><comment>Cost in \u{80} \u{93}quoted\u{94} caf\u{e9}</comment></variables>\n\
<variables name=\"Other\" typeName=\"INT\"/>\n</dataBlock>\n</FEFExchangeFile>\n";
    // Encode to real Windows-1252 bytes.
    let mut bytes = Vec::new();
    for c in xml.chars() {
        bytes.push(match c {
            '\u{80}' => 0x80,
            '\u{93}' => 0x93,
            '\u{94}' => 0x94,
            c => c as u32 as u8,
        });
    }
    let path = dir.join("legacy.xef");
    std::fs::write(&path, &bytes).unwrap();
    let doc = parse_file(&path).unwrap();
    assert_eq!(
        doc.variables[0].comment.as_deref(),
        Some("Cost in € “quoted” café")
    );

    batch_in_place(&path, &comment_edit_step("Other")).unwrap();
    let out = std::fs::read(&path).unwrap();
    let text = String::from_utf8(out).expect("output must be valid UTF-8");
    assert!(text.contains("encoding=\"UTF-8\""), "{text}");
    assert!(!text.to_ascii_lowercase().contains("windows-1252"));
    let doc = parse_file(&path).unwrap();
    assert_eq!(
        doc.variables[0].comment.as_deref(),
        Some("Cost in € “quoted” café")
    );
    assert_eq!(doc.variables[1].comment.as_deref(), Some("saved"));
}

#[test]
fn utf16_file_is_saved_as_utf8_with_matching_prolog() {
    let dir = TempDir::new("u16");
    let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<FEFExchangeFile>\n<dataBlock>\n\
<variables name=\"A\" typeName=\"INT\"><comment>Größe €</comment></variables>\n</dataBlock>\n</FEFExchangeFile>\n";
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let path = dir.join("u16.xef");
    std::fs::write(&path, &bytes).unwrap();

    batch_in_place(&path, &comment_edit_step("A")).unwrap();
    let out = std::fs::read(&path).unwrap();
    assert_ne!(
        &out[..2],
        &[0xFF, 0xFE],
        "BOM must not survive a UTF-8 write"
    );
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("encoding=\"UTF-8\""), "{text}");
    assert_eq!(
        parse_file(&path).unwrap().variables[0].comment.as_deref(),
        Some("saved")
    );
}

#[test]
fn utf16_inside_zef_is_repacked_as_utf8_with_matching_prolog() {
    let dir = TempDir::new("u16zef");
    let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<FEFExchangeFile>\n<dataBlock>\n\
<variables name=\"A\" typeName=\"INT\"><comment>Größe €</comment></variables>\n</dataBlock>\n</FEFExchangeFile>\n";
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let path = dir.join("u16.zef");
    build_zef(
        &path,
        &[
            ("unitpro.xef", &bytes, zip::CompressionMethod::Deflated),
            (
                "dtm/keep.bin",
                b"\x00\x01\x02",
                zip::CompressionMethod::Stored,
            ),
        ],
    );

    batch_in_place(&path, &comment_edit_step("A")).unwrap();
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut inner = String::new();
    archive
        .by_name("unitpro.xef")
        .unwrap()
        .read_to_string(&mut inner)
        .expect("repacked ZEF xml entry must be UTF-8");
    assert!(inner.contains("encoding=\"UTF-8\""), "{inner}");
    let mut extra = Vec::new();
    archive
        .by_name("dtm/keep.bin")
        .unwrap()
        .read_to_end(&mut extra)
        .unwrap();
    assert_eq!(extra, b"\x00\x01\x02");
    assert_eq!(
        parse_file(&path).unwrap().variables[0].comment.as_deref(),
        Some("saved")
    );
}

// ---------------------------------------------------------------------------------------------
// 5. Rename accuracy
// ---------------------------------------------------------------------------------------------

const RENAME_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<fileHeader company="S" product="CE" dateTime="d" content="c"/>
	<contentHeader name="R" version="1" dateTime="d"/>
	<FBSource nameOfFBType="FB_X" version="0.01">
		<inputParameters>
			<variables name="In1" typeName="BOOL"/>
		</inputParameters>
		<privateLocalVariables>
			<variables name="Pump" typeName="INT"/>
		</privateLocalVariables>
		<FBProgram name="Main">
			<STSource>Pump := Pump + 1;</STSource>
		</FBProgram>
	</FBSource>
	<dataBlock>
		<variables name="Pump" typeName="TON"/>
		<variables name="s" typeName="T_Rec"/>
		<variables name="Other" typeName="INT"/>
	</dataBlock>
	<program>
		<identProgram name="Sec" type="section" task="MAST"/>
		<STSource foo="bar">A := Pump.Q; (* Pump stays in comments *)<!-- xml note -->
B := Pump.ET;
FB1(Pump := Pump, Other := s . Pump);
C := ARR[0..Pump];
D := 'Pump';<![CDATA[
IF Pump.Q < 5 THEN E := Pump.PT; END_IF;]]></STSource>
	</program>
	<program>
		<identProgram name="Fbd1" type="section" task="MAST"/>
		<FBDSource nbRows="10" nbColumns="10">
			<networkFBD>
				<FFBBlock instanceName="Pump" typeName="TON">
					<objPosition posX="1" posY="1"/>
					<descriptionFFB>
						<inputVariable formalParameter="IN" effectiveParameter="Pump.Q"/>
					</descriptionFFB>
				</FFBBlock>
				<linkFB>
					<linkSource parentObjectName="Pump" pinName="Q"/>
					<linkDestination parentObjectName="Other" pinName="IN"/>
				</linkFB>
			</networkFBD>
		</FBDSource>
	</program>
	<program>
		<identProgram name="Ld1" type="section" task="MAST"/>
		<LDSource nbColumns="11">
			<networkLD>
				<typeLine>
					<contact typeContact="openContact" contactVariableName='Pump.Q'/>
				</typeLine>
			</networkLD>
		</LDSource>
	</program>
</FEFExchangeFile>
"#;

#[test]
fn rename_rewrites_references_accurately() {
    let (xml, _) = apply_variable_ops(
        RENAME_XEF,
        &[VariableEditOp::Rename {
            name: "Pump".into(),
            new_name: "MainPump".into(),
            update_references: true,
        }],
    )
    .unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();

    // DFB locals are untouched.
    let fb = doc
        .descendants()
        .find(|n| n.has_tag_name("FBSource"))
        .unwrap();
    let fb_text: String = fb
        .descendants()
        .filter(|n| n.is_text())
        .map(|n| n.text().unwrap())
        .collect();
    assert!(fb_text.contains("Pump := Pump + 1;"), "{fb_text}");
    assert!(
        fb.descendants()
            .any(|n| n.attribute("name") == Some("Pump"))
    );

    // Global ST: attributes kept, text after comment/CDATA boundaries rewritten.
    let st = doc
        .descendants()
        .find(|n| n.has_tag_name("STSource") && n.attribute("foo") == Some("bar"))
        .expect("STSource attributes must be preserved");
    let st_text: String = st
        .children()
        .filter(|n| n.is_text())
        .map(|n| n.text().unwrap())
        .collect();
    assert!(st_text.contains("A := MainPump.Q;"), "{st_text}");
    assert!(
        st_text.contains("(* Pump stays in comments *)"),
        "{st_text}"
    );
    assert!(st_text.contains("B := MainPump.ET;"), "{st_text}");
    // Formal parameter and padded field access keep their names, actual parameter is renamed.
    assert!(
        st_text.contains("FB1(Pump := MainPump, Other := s . Pump);"),
        "{st_text}"
    );
    assert!(st_text.contains("ARR[0..MainPump]"), "{st_text}");
    assert!(st_text.contains("'Pump'"), "{st_text}");
    assert!(
        st_text.contains("IF MainPump.Q < 5 THEN E := MainPump.PT; END_IF;"),
        "{st_text}"
    );
    assert!(xml.contains("<!-- xml note -->"));

    // FBD instance name, pins, links and single-quoted LD attributes.
    assert!(xml.contains("instanceName=\"MainPump\""), "{xml}");
    assert!(xml.contains("effectiveParameter=\"MainPump.Q\""));
    assert!(xml.contains("<linkSource parentObjectName=\"MainPump\""));
    assert!(xml.contains("<linkDestination parentObjectName=\"Other\""));
    // Single-quoted attribute is patched in place (quote style preserved).
    assert!(xml.contains("contactVariableName='MainPump.Q'"), "{xml}");
    assert!(!xml.contains("contactVariableName='Pump.Q'"));

    let parsed = parse_xml(&xml).unwrap();
    assert!(parsed.variables.iter().any(|v| v.name == "MainPump"));
}

#[test]
fn screen_replace_text_rejects_pipe_delimiter() {
    let xml = r#"<FEFExchangeFile><IOScreen><screen name="S"><object objectID="9" description="1 1 2 2 0|Go|"/></screen></IOScreen></FEFExchangeFile>"#;
    let err = apply_screen_ops(
        xml,
        &[ScreenEditOp::ReplaceText {
            screen: None,
            from: "Go".into(),
            to: "A|B".into(),
        }],
    )
    .unwrap_err();
    assert!(err.message.contains('|'), "{}", err.message);
}

// ---------------------------------------------------------------------------------------------
// 6. CSV import
// ---------------------------------------------------------------------------------------------

fn empty_doc() -> controlexpert_com_mcp::xef::model::ProjectDoc {
    parse_xml(BASE).unwrap()
}

#[test]
fn csv_multiline_quoted_fields_round_trip() {
    let (xml, _) = apply_variable_ops(
        BASE,
        &[VariableEditOp::Add {
            name: "Level".into(),
            type_name: "REAL".into(),
            address: Some("%MF1".into()),
            comment: Some("line one\nline \"two\", with; punctuation".into()),
            initial_value: Some("1.5".into()),
            is_constant: true,
            attributes: BTreeMap::new(),
        }],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();
    let csv = export_variables_csv(&doc);
    let ops = parse_variables_csv(&csv, &empty_doc(), false).unwrap();
    assert_eq!(ops.len(), 1);
    let VariableEditOp::Add {
        name,
        type_name,
        address,
        comment,
        initial_value,
        is_constant,
        ..
    } = &ops[0]
    else {
        panic!("expected Add");
    };
    assert_eq!(name, "Level");
    assert_eq!(type_name, "REAL");
    assert_eq!(address.as_deref(), Some("%MF1"));
    assert_eq!(
        comment.as_deref(),
        Some("line one\nline \"two\", with; punctuation")
    );
    assert_eq!(initial_value.as_deref(), Some("1.5"));
    assert!(*is_constant);
}

#[test]
fn csv_semicolon_file_with_commas_in_cells_and_case_insensitive_constants() {
    let csv = "Name;Type;Address;InitialValue;Constant;Comment\r\n\
               A;INT;;5;True;hello, world\r\n\
               B;BOOL;;;YES;\r\n\
               C;BOOL;;;No;x\r\n";
    let ops = parse_variables_csv(csv, &empty_doc(), false).unwrap();
    assert_eq!(ops.len(), 3);
    let flags: Vec<bool> = ops
        .iter()
        .map(|o| match o {
            VariableEditOp::Add { is_constant, .. } => *is_constant,
            _ => panic!(),
        })
        .collect();
    assert_eq!(flags, [true, true, false]);
    let VariableEditOp::Add { comment, .. } = &ops[0] else {
        panic!()
    };
    assert_eq!(comment.as_deref(), Some("hello, world"));
}

#[test]
fn csv_partial_columns_preserve_existing_metadata() {
    let (xml, _) = apply_variable_ops(
        BASE,
        &[VariableEditOp::Add {
            name: "Tank".into(),
            type_name: "REAL".into(),
            address: Some("%MF100".into()),
            comment: Some("keep me".into()),
            initial_value: Some("2.0".into()),
            is_constant: true,
            attributes: BTreeMap::new(),
        }],
    )
    .unwrap();
    let doc = parse_xml(&xml).unwrap();

    // Two columns only: nothing else may be wiped.
    let ops = parse_variables_csv("Name,Type\nTank,LREAL\n", &doc, true).unwrap();
    let VariableEditOp::Set {
        address,
        comment,
        initial_value,
        is_constant,
        type_name,
        ..
    } = &ops[0]
    else {
        panic!("expected Set");
    };
    assert_eq!(type_name.as_deref(), Some("LREAL"));
    assert!(address.is_none() && comment.is_none() && initial_value.is_none());
    assert!(is_constant.is_none());
    let (out, _) = apply_variable_ops(&xml, &ops).unwrap();
    let v = &parse_xml(&out).unwrap().variables[0];
    assert_eq!(v.type_name, "LREAL");
    assert_eq!(v.topological_address.as_deref(), Some("%MF100"));
    assert_eq!(v.comment.as_deref(), Some("keep me"));
    assert_eq!(v.initial_value.as_deref(), Some("2.0"));
    assert!(v.is_constant());

    // Header-named columns: only the comment changes.
    let ops = parse_variables_csv("Name,Comment\nTank,new comment\n", &doc, true).unwrap();
    let (out, _) = apply_variable_ops(&xml, &ops).unwrap();
    let v = &parse_xml(&out).unwrap().variables[0];
    assert_eq!(v.comment.as_deref(), Some("new comment"));
    assert_eq!(v.type_name, "REAL");
    assert_eq!(v.topological_address.as_deref(), Some("%MF100"));
}

#[test]
fn csv_rejects_duplicates_and_untyped_new_variables() {
    let err = parse_variables_csv("Name,Type\nA,INT\na,BOOL\n", &empty_doc(), false).unwrap_err();
    assert!(err.message.contains("duplicate"), "{}", err.message);
    let err = parse_variables_csv("Name,Type\nA\n", &empty_doc(), false).unwrap_err();
    assert!(err.message.contains("Type"), "{}", err.message);
    let err = parse_variables_csv("Name,Type\nA,\"INT\n", &empty_doc(), false).unwrap_err();
    assert!(err.message.contains("unterminated"), "{}", err.message);
}

// ---------------------------------------------------------------------------------------------
// 7. Parser fidelity
// ---------------------------------------------------------------------------------------------

#[test]
fn dfb_external_tools_only_does_not_duplicate_parameters() {
    let both = r#"<FEFExchangeFile>
	<FBSource nameOfFBType="FB_A">
		<inputParameters><variables name="I1" typeName="BOOL"/></inputParameters>
		<outputParameters><variables name="O1" typeName="BOOL"/></outputParameters>
		<ExternalToolsOnly>
			<inputParameters><variables name="I1" typeName="BOOL"/></inputParameters>
			<outputParameters><variables name="O1" typeName="BOOL"/></outputParameters>
		</ExternalToolsOnly>
	</FBSource>
</FEFExchangeFile>"#;
    let doc = parse_xml(both).unwrap();
    assert_eq!(doc.dfbs[0].inputs.len(), 1);
    assert_eq!(doc.dfbs[0].outputs.len(), 1);

    let only_mirror = r#"<FEFExchangeFile>
	<FBSource nameOfFBType="FB_B">
		<ExternalToolsOnly>
			<inputParameters><variables name="I1" typeName="BOOL"/></inputParameters>
		</ExternalToolsOnly>
	</FBSource>
</FEFExchangeFile>"#;
    let doc = parse_xml(only_mirror).unwrap();
    assert_eq!(doc.dfbs[0].inputs.len(), 1);
}

#[test]
fn screen_object_geometry_handles_lines_reversed_corners_and_overflow() {
    let line = decode_screen_object_desc("10 20 10 80 0|x|");
    assert_eq!(
        (line.x, line.y, line.width, line.height),
        (Some(10), Some(20), Some(0), Some(60))
    );
    let horiz = decode_screen_object_desc("5 7 105 7 0");
    assert_eq!(
        (horiz.x, horiz.y, horiz.width, horiz.height),
        (Some(5), Some(7), Some(100), Some(0))
    );
    let reversed = decode_screen_object_desc("100 100 40 60");
    assert_eq!(
        (reversed.x, reversed.y, reversed.width, reversed.height),
        (Some(40), Some(60), Some(60), Some(40))
    );
    let corrupt = decode_screen_object_desc(&format!("{} 0 {} 0", i32::MIN, i32::MAX));
    assert_eq!(corrupt.x, Some(i32::MIN));
    assert_eq!(corrupt.width, Some(i32::MAX));
}

#[test]
fn io_conf_detects_cpu_families_and_comm_nested_networks_are_not_double_counted() {
    let xml = r#"<FEFExchangeFile>
	<IOConf>
		<PLC family="Modicon M340">
			<localBus name="0"><rack rackNumber="0">
				<module slotNumber="0"><partItem family="CPU" partNumber="BMXP342020" version="03.00"/></module>
			</rack></localBus>
		</PLC>
	</IOConf>
	<comm>
		<netLink name="Outer">
			<ethNet name="Inner" ipAddress="10.0.0.5"/>
		</netLink>
	</comm>
</FEFExchangeFile>"#;
    let doc = parse_xml(xml).unwrap();
    assert_eq!(doc.hardware.plc_family.as_deref(), Some("Modicon M340"));
    assert_eq!(doc.hardware.cpu_part_number.as_deref(), Some("BMXP342020"));
    assert_eq!(doc.hardware.networks.len(), 1);
    assert_eq!(
        doc.hardware.networks[0].ip_address.as_deref(),
        Some("10.0.0.5")
    );
}
