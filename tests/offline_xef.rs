use controlexpert_com_mcp::{
    config::{Config, ToolProfile},
    server::{COMPACT_TOOLS, ONLINE_ONLY_TOOLS, Server},
    versions::{Profile, discover_installations, resolve_install_dir},
    xef::{
        XefCache,
        diff::diff_projects,
        doc::{DocOptions, generate_markdown},
        edit::{
            AnimTableEditOp, BatchStep, DdtEditOp, DdtFieldInput, DfbSectionEditOp, ScreenEditOp,
            SectionEditOp, VariableEditOp, export_variables_csv, parse_variables_csv, run_batch,
        },
        model::ExchangeKind,
        overview,
        parse::{parse_file, parse_xml},
        render::render_screen_svg,
        render_png::{svg_to_png_base64, svg_to_png_bytes},
        st_lint::lint_st,
        validate::{ValidateOptions, diff_validations, to_sarif, validate_project},
        xref::{build_cross_references, rename_preview, unused_audit},
        xsd::validate_against_xsd,
    },
};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ce-mcp-test-{label}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SAMPLE_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-10-18-12:00:00" content="Project source file"/>
	<contentHeader name="PlantDemo" version="1.2.3" dateTime="date_and_time#2026-10-18-12:00:00">
		<comment>Demo water treatment plant</comment>
	</contentHeader>
	<commParameters>
		<PLCAddress address="192.168.10.50" media="TCPIP"/>
	</commParameters>
	<IOConf>
		<PLC family="Modicon M580">
			<partItem family="Micro Basic" partNumber="BMEP582040" version="03.20"/>
			<localBus name="0">
				<rack rackNumber="0">
					<module slotNumber="1" topoAddress="0.1">
						<partItem family="Discrete" partNumber="BMXDDI1602" version="02.00"/>
					</module>
					<module slotNumber="2" topoAddress="0.2">
						<partItem family="Analog" partNumber="BMXAMI0810" version="01.05"/>
					</module>
				</rack>
			</localBus>
		</PLC>
	</IOConf>
	<comm>
		<network>
			<ethNet name="ETH_PLANT" ipAddress="192.168.10.50" subnetMask="255.255.255.0" gatewayAddress="192.168.10.1"/>
		</network>
	</comm>
	<DDTSource DDTName="T_Pump" version="0.01">
		<comment>Pump status structure</comment>
		<structure>
			<variables name="Run" typeName="BOOL"/>
			<variables name="Speed" typeName="REAL"/>
		</structure>
	</DDTSource>
	<DDTSource DDTName="T_UnusedStruct" version="0.01">
		<structure>
			<variables name="Dummy" typeName="INT"/>
		</structure>
	</DDTSource>
	<FBSource nameOfFBType="FB_PumpCtrl" version="0.01">
		<comment>Pump controller</comment>
		<inputParameters>
			<variables name="StartCmd" typeName="BOOL"/>
		</inputParameters>
		<outputParameters>
			<variables name="Running" typeName="BOOL"/>
		</outputParameters>
		<FBProgram name="Main">
			<STSource>Running := StartCmd;</STSource>
		</FBProgram>
	</FBSource>
	<dataBlock>
		<variables name="Pump1_Cmd" typeName="BOOL" topologicalAddress="%M10">
			<comment>Start command for pump 1</comment>
		</variables>
		<variables name="Pump1_Status" typeName="T_Pump">
			<comment>Status of pump 1</comment>
		</variables>
		<variables name="Tank_Level" typeName="REAL" topologicalAddress="%MF100">
			<comment>Tank level in meters</comment>
			<variableInit value="50.0"/>
		</variables>
		<variables name="Max_Level" typeName="REAL">
			<attribute name="IsConstant" value="-1"/>
			<variableInit value="95.0"/>
		</variables>
		<variables name="PumpCtrl_Inst" typeName="FB_PumpCtrl"/>
		<variables name="Orphan_Flag" typeName="BOOL"/>
	</dataBlock>
	<logicConf>
		<resource resName="M580" resIdent="BMEP582040">
			<taskDesc task="MAST" taskType="cyclic" valueType="50" maxExecTime="250">
				<sectionDesc name="PumpControl" FMId="FM_1"/>
				<sectionDesc name="SafetyInterlock"/>
				<sectionDesc name="EmptySec"/>
			</taskDesc>
			<FMDesc name="Pumps" FMId="FM_1"/>
			<FMDesc name="HMI_SCREENS" FMId="FM_HMI"/>
		</resource>
	</logicConf>
	<program>
		<identProgram name="PumpControl" type="section" task="MAST" FMId="FM_1">
			<comment>Main pump ST logic</comment>
		</identProgram>
		<STSource>(* Pump 1 control *)
IF Pump1_Cmd AND (Tank_Level &lt; Max_Level) THEN
    Pump1_Status.Run := TRUE;
    Pump1_Status.Speed := REAL#75.0;
ELSE
    Pump1_Status.Run := FALSE;
    Pump1_Status.Speed := 0.0;
END_IF;
PumpCtrl_Inst(StartCmd := Pump1_Cmd);</STSource>
	</program>
	<program>
		<identProgram name="SafetyInterlock" type="section" task="MAST"/>
		<LDSource nbColumns="11">
			<networkLD>
				<typeLine>
					<contact typeContact="openContact" contactVariableName="Pump1_Cmd"/>
					<coil typeCoil="coil" coilVariableName="Pump1_Status.Run"/>
				</typeLine>
			</networkLD>
		</LDSource>
	</program>
	<program>
		<identProgram name="EmptySec" type="section" task="MAST"/>
		<STSource>   </STSource>
	</program>
	<animationTable name="AT_Pumps">
		<elementDescription name="Pump1_Cmd" typeName="BOOL"/>
		<elementDescription name="Tank_Level" typeName="REAL"/>
	</animationTable>
	<IOScreen version="V1.0">
		<screen name="MainHMI" screenX="800" screenY="600" BKColor="15790320" valScreen="1" FMId="FM_HMI">
			<object objectID="9" description="20 30 140 80 0|Start Pump|">
				<varPilot name="Pump1_Cmd" typeName="BOOL" description="toggle"/>
			</object>
			<object objectID="10" description="100 50 220 100 0|Level|">
				<varAnim name="Tank_Level" typeName="REAL" description="display"/>
			</object>
			<object objectID="15" description="750 560 840 620 0|Overflow|">
				<varAnim name="Pump1_Status" typeName="T_Pump" description="lamp"/>
			</object>
		</screen>
	</IOScreen>
</FEFExchangeFile>
"#;

#[test]
fn parses_full_xef_overview_hardware_xref_unused_and_validate() {
    let doc = parse_xml(SAMPLE_XEF).unwrap();
    assert_eq!(doc.kind, ExchangeKind::Application);
    assert_eq!(doc.header.project_name.as_deref(), Some("PlantDemo"));
    assert_eq!(doc.hardware.cpu_part_number.as_deref(), Some("BMEP582040"));
    assert_eq!(doc.hardware.modules.len(), 2);
    assert_eq!(doc.hardware.networks.len(), 1);
    assert_eq!(
        doc.hardware.networks[0].ip_address.as_deref(),
        Some("192.168.10.50")
    );
    assert_eq!(doc.variables.len(), 6);
    assert_eq!(doc.ddts.len(), 2);
    assert_eq!(doc.dfbs.len(), 1);
    assert_eq!(doc.tasks.len(), 1);
    assert_eq!(doc.sections.len(), 3);
    assert_eq!(doc.screens.len(), 1);

    let ov = overview(&doc);
    assert_eq!(ov["counts"]["variables"], 6);
    assert_eq!(ov["counts"]["operator_screens"], 1);

    let xref = build_cross_references(&doc);
    assert_eq!(xref.broken_count, 0);
    assert_eq!(xref.unused, vec!["Orphan_Flag"]);
    let pump_cmd = xref
        .references
        .iter()
        .find(|r| r.variable == "Pump1_Cmd")
        .unwrap();
    assert!(pump_cmd.total_uses >= 4); // ST (2) + LD + AnimTable + Screen

    let unused = unused_audit(&doc);
    assert_eq!(unused.unused_variables, vec!["Orphan_Flag"]);
    assert_eq!(unused.unused_ddts, vec!["T_UnusedStruct"]);
    assert!(unused.unused_dfbs.is_empty());
    assert_eq!(unused.empty_sections, vec!["EmptySec"]);

    let val = validate_project(&doc, ValidateOptions::full());
    assert!(
        val.ok,
        "expected clean validation, got: {:?}",
        val.diagnostics
    );
    assert_eq!(val.errors, 0);

    let sarif = to_sarif(&val, PathBuf::from(r"C:\proj\PlantDemo.xef").as_path());
    assert_eq!(sarif["version"], "2.1.0");
}

#[test]
fn detects_memory_overlaps_st_errors_and_broken_refs() {
    let broken_xml = SAMPLE_XEF
        .replace(
            r#"<variables name="Orphan_Flag" typeName="BOOL"/>"#,
            r#"<variables name="Bad_Overlap" typeName="INT" topologicalAddress="%MW101"/>
		<variables name="Orphan_Flag" typeName="BOOL"/>"#,
        )
        .replace("END_IF;", "Max_Level := 10.0;\nGhost_Var := 1;\nEND_IF;");
    let doc = parse_xml(&broken_xml).unwrap();
    let val = validate_project(&doc, ValidateOptions::full());
    assert!(!val.ok);
    let codes: Vec<&str> = val.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"CE1032"),
        "expected %MW101 overlap with %MF100: {codes:?}"
    );
    assert!(
        codes.contains(&"CE2004"),
        "expected write-to-constant error: {codes:?}"
    );
    assert!(
        codes.contains(&"CE2005"),
        "expected undeclared variable Ghost_Var: {codes:?}"
    );

    // Standalone ST lint checks unclosed block and comment
    let st = lint_st("IF a THEN\n  (* unclosed", None, None);
    assert_eq!(st.errors, 2);
}

#[test]
fn atomic_batch_edit_zef_roundtrip_rollback_and_cache() {
    let dir = temp_dir("batch_zef");
    let zef_path = dir.join("PlantDemo.zef");
    {
        let file = std::fs::File::create(&zef_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("unitpro.xef", opts).unwrap();
        zip.write_all(SAMPLE_XEF.as_bytes()).unwrap();
        zip.start_file("dtm_topology.bin", opts).unwrap();
        zip.write_all(b"DTM_PRESERVE_ME").unwrap();
        zip.finish().unwrap();
    }

    // Cache cold vs warm
    let cache = XefCache::new();
    let (d1, hit1) = cache.load(&zef_path).unwrap();
    assert!(!hit1 && d1.header.from_zef);
    assert_eq!(d1.header.zef_extra_entries, vec!["dtm_topology.bin"]);
    let (_, hit2) = cache.load(&zef_path).unwrap();
    assert!(hit2);

    // Rename preview
    let prev = rename_preview(&d1, "Pump1_Cmd", "Pump1_StartReq");
    assert!(prev.exists && prev.valid_identifier && !prev.collision);
    assert!(prev.affected_sites >= 4);

    // Atomic batch on .ZEF (add DDT, add var, rename var with refs, add ST section)
    let out_zef = dir.join("PlantDemo_v2.zef");
    let steps = vec![
        BatchStep::Ddts {
            operations: vec![DdtEditOp::Add {
                name: "T_Valve".into(),
                comment: Some("Valve struct".into()),
                array_def: None,
                fields: vec![DdtFieldInput {
                    name: "Open".into(),
                    type_name: "BOOL".into(),
                    comment: None,
                }],
            }],
        },
        BatchStep::Variables {
            operations: vec![
                VariableEditOp::Add {
                    name: "Valve1".into(),
                    type_name: "T_Valve".into(),
                    address: None,
                    comment: Some("Inlet valve".into()),
                    initial_value: None,
                    is_constant: false,
                    attributes: BTreeMap::new(),
                },
                VariableEditOp::Rename {
                    name: "Pump1_Cmd".into(),
                    new_name: "Pump1_StartReq".into(),
                    update_references: true,
                },
            ],
        },
        BatchStep::Sections {
            operations: vec![SectionEditOp::Add {
                name: "ValveCtrl".into(),
                task: "MAST".into(),
                language: "ST".into(),
                comment: Some("Valve logic".into()),
                source: "Valve1.Open := Pump1_StartReq;".into(),
            }],
        },
    ];

    let outcome = run_batch(
        &zef_path,
        &steps,
        Some(&out_zef),
        false,
        false,
        true,
        true,
        &[],
        r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1",
    )
    .unwrap();
    assert!(outcome.written);
    assert_eq!(outcome.validation_ok, Some(true));
    assert!(!outcome.validation_diff.as_ref().unwrap().regression);

    // Verify ZEF roundtrip preserved dtm_topology.bin AND updated all references cleanly
    let d2 = parse_file(&out_zef).unwrap();
    assert!(d2.header.from_zef);
    assert_eq!(d2.header.zef_extra_entries, vec!["dtm_topology.bin"]);
    assert!(d2.variables.iter().any(|v| v.name == "Pump1_StartReq"));
    assert!(!d2.variables.iter().any(|v| v.name == "Pump1_Cmd"));
    assert!(d2.sections.iter().any(|s| s.name == "ValveCtrl"));
    assert!(validate_project(&d2, ValidateOptions::full()).ok);

    // Semantic diff between original and v2
    let diff = diff_projects(&d1, &d2, false);
    assert!(!diff.summary.identical);
    assert!(diff.variables_added.contains(&"Valve1".to_owned()));
    assert!(diff.variables_added.contains(&"Pump1_StartReq".to_owned()));
    assert!(diff.variables_removed.contains(&"Pump1_Cmd".to_owned()));
    assert!(diff.sections_added.contains(&"ValveCtrl".to_owned()));

    // Rollback check: introducing an undeclared variable error must abort and not write
    let bad_dest = dir.join("PlantDemo_bad.zef");
    let bad_steps = vec![BatchStep::Sections {
        operations: vec![SectionEditOp::Add {
            name: "BrokenSec".into(),
            task: "MAST".into(),
            language: "ST".into(),
            comment: None,
            source: "NonExistentVar := 42;".into(),
        }],
    }];
    let err = run_batch(
        &out_zef,
        &bad_steps,
        Some(&bad_dest),
        false,
        false,
        true,
        true,
        &[],
        r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1",
    )
    .unwrap_err();
    assert_eq!(err.code, "validation_failed");
    assert!(!bad_dest.exists());

    // CSV export + import roundtrip
    let csv = export_variables_csv(&d2);
    assert!(csv.contains("Pump1_StartReq,BOOL,%M10"));
    let import_ops = parse_variables_csv(
        "Name,Type,Address,InitialValue,Constant,Comment\nNewAlarm,BOOL,%M99,0,0,High level alarm\n",
        &d2,
        false,
    )
    .unwrap();
    assert_eq!(import_ops.len(), 1);

    // Markdown doc export
    let md = generate_markdown(&d2, DocOptions::default());
    assert!(md.contains("# PlantDemo"));
    assert!(md.contains("BMEP582040"));
    assert!(md.contains("Pump1_StartReq"));
    assert!(md.contains("PASS"));

    // Validation diff helper
    let v_before = validate_project(&d1, ValidateOptions::full());
    let v_after = validate_project(&d2, ValidateOptions::full());
    assert!(!diff_validations(&v_before, &v_after).regression);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renders_operator_screen_svg_and_detects_layout_issues() {
    let doc = parse_xml(SAMPLE_XEF).unwrap();
    let rendered = render_screen_svg(&doc.screens[0]);
    assert_eq!(rendered.screen, "MainHMI");
    assert_eq!(rendered.rendered_geometry_count, 3);
    assert!(rendered.svg.as_deref().unwrap().contains("<svg "));
    assert!(rendered.svg.as_deref().unwrap().contains("Start Pump"));
    let kinds: Vec<&str> = rendered
        .layout_issues
        .iter()
        .map(|i| i.kind.as_str())
        .collect();
    assert!(
        kinds.contains(&"overlap"),
        "expected button/display overlap: {kinds:?}"
    );
    assert!(
        kinds.contains(&"out_of_bounds"),
        "expected lamp out_of_bounds: {kinds:?}"
    );
}

#[test]
fn tool_profiles_expose_expected_tool_sets() {
    let full = Server::from_config(&Config {
        profile: ToolProfile::Full,
        ..Config::default()
    })
    .unwrap();
    let full_names: Vec<String> = full
        .tool_router
        .list_all()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    assert_eq!(full_names.len(), 43);

    let offline = Server::from_config(&Config {
        profile: ToolProfile::Offline,
        ..Config::default()
    })
    .unwrap();
    let offline_names: Vec<String> = offline
        .tool_router
        .list_all()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    assert_eq!(offline_names.len(), 27);
    assert_eq!(
        offline_names.len(),
        full_names.len() - ONLINE_ONLY_TOOLS.len()
    );
    for online in ONLINE_ONLY_TOOLS {
        assert!(
            !offline_names.iter().any(|n| n == online),
            "offline profile must hide {online}"
        );
    }
    assert!(
        rmcp::ServerHandler::get_tool(&offline, "ce_session_start").is_none(),
        "ServerHandler::get_tool must respect offline tool_router"
    );
    assert!(
        rmcp::ServerHandler::get_tool(&offline, "ce_xef_xsd_validate").is_some(),
        "ServerHandler::get_tool must expose ce_xef_xsd_validate in offline profile"
    );

    let compact = Server::from_config(&Config {
        profile: ToolProfile::Compact,
        ..Config::default()
    })
    .unwrap();
    let compact_names: Vec<String> = compact
        .tool_router
        .list_all()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    assert_eq!(compact_names.len(), 17);
    assert_eq!(compact_names.len(), COMPACT_TOOLS.len());
    for tool in COMPACT_TOOLS {
        assert!(
            compact_names.iter().any(|n| n == tool),
            "compact profile must include {tool}"
        );
    }
    assert!(
        rmcp::ServerHandler::get_tool(&compact, "ce_xef_hardware").is_none(),
        "ServerHandler::get_tool must respect compact tool_router"
    );
    assert!(
        rmcp::ServerHandler::get_tool(&compact, "ce_xef_xsd_validate").is_some(),
        "ServerHandler::get_tool must expose ce_xef_xsd_validate in compact profile"
    );

    let unsupported = Server::from_config(&Config {
        ce_version: "15.2".to_owned(),
        ..Config::default()
    });
    assert_eq!(
        unsupported.err().as_ref().map(|e| e.code.as_str()),
        Some("unsupported_version")
    );
}

#[test]
fn rasterizes_rendered_operator_screen_svg_to_png() {
    let doc = parse_xml(SAMPLE_XEF).unwrap();
    let rendered = render_screen_svg(&doc.screens[0]);
    let svg = rendered.svg.as_deref().expect("SVG output present");
    let png = svg_to_png_bytes(svg).expect("rendered screen SVG should rasterize to PNG");
    assert!(
        png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "expected PNG magic header"
    );
    assert!(png.len() > 200, "expected non-trivial PNG image");
    let b64 = svg_to_png_base64(svg).expect("base64 PNG encoding should succeed");
    assert!(!b64.is_empty());
}

#[test]
fn batch_supports_anim_tables_dfb_sections_and_screens() {
    let dir = temp_dir("batch_extended");
    let src = dir.join("PlantDemo.xef");
    let out = dir.join("PlantDemo_ext.xef");
    std::fs::write(&src, SAMPLE_XEF).unwrap();

    let steps = vec![
        BatchStep::AnimTables {
            operations: vec![
                AnimTableEditOp::Add {
                    name: "AT_Extra".into(),
                    comment: Some("Extra signals".into()),
                    elements: vec!["Tank_Level".into(), "Max_Level".into()],
                },
                AnimTableEditOp::Update {
                    name: "AT_Pumps".into(),
                    elements: vec!["Pump1_Cmd".into()],
                },
            ],
        },
        BatchStep::DfbSections {
            operations: vec![DfbSectionEditOp::Update {
                dfb: "FB_PumpCtrl".into(),
                section: "Main".into(),
                source: "Running := StartCmd AND TRUE;".into(),
            }],
        },
        BatchStep::Screens {
            operations: vec![
                ScreenEditOp::ReplaceText {
                    screen: Some("MainHMI".into()),
                    from: "Start Pump".into(),
                    to: "Enable Pump 1".into(),
                },
                ScreenEditOp::RebindVariable {
                    screen: Some("MainHMI".into()),
                    from: "Pump1_Cmd".into(),
                    to: "Orphan_Flag".into(),
                },
            ],
        },
    ];

    let outcome = run_batch(
        &src,
        &steps,
        Some(&out),
        false,
        false,
        true,
        true,
        &[],
        r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1",
    )
    .unwrap();
    assert!(outcome.written);
    assert_eq!(outcome.validation_ok, Some(true));

    let doc = parse_file(&out).unwrap();
    assert_eq!(doc.animation_tables.len(), 2);
    let extra = doc
        .animation_tables
        .iter()
        .find(|t| t.name == "AT_Extra")
        .unwrap();
    assert_eq!(extra.elements.len(), 2);
    let pumps = doc
        .animation_tables
        .iter()
        .find(|t| t.name == "AT_Pumps")
        .unwrap();
    assert_eq!(pumps.elements.len(), 1);
    assert_eq!(
        doc.dfbs[0].sections[0].source.as_deref(),
        Some("Running := StartCmd AND TRUE;")
    );
    let screen = &doc.screens[0];
    assert_eq!(screen.objects[0].texts, vec!["Enable Pump 1"]);
    assert_eq!(screen.objects[0].links[0].name, "Orphan_Flag");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discovers_installations_and_resolves_profile_install_dir() {
    let profile = Profile::select("15.1").unwrap();
    let discovered = discover_installations();
    let resolved = resolve_install_dir(&profile);
    assert!(!resolved.as_os_str().is_empty());
    assert_eq!(resolved, profile.resolved_install_dir());
    if let Some(matched) = discovered.iter().find(|i| {
        i.version == profile.version
            || profile.accepts_runtime_version(&i.version)
            || i.pserver_version
                .as_deref()
                .is_some_and(|v| profile.accepts_runtime_version(v))
    }) {
        assert_eq!(resolved, matched.install_dir);
    } else {
        assert_eq!(resolved, PathBuf::from(profile.install_dir));
    }
}

#[test]
fn validates_against_official_xsd_when_installed() {
    let profile = Profile::select("15.1").unwrap();
    let install_dir = profile.resolved_install_dir();
    let schema_dir = install_dir.join("SrcXmlSchema");
    if !schema_dir.is_dir() {
        return;
    }

    let mmf_xsy = install_dir.join("MMFStart.XSY");
    if mmf_xsy.is_file() {
        let report = validate_against_xsd(&mmf_xsy, &schema_dir).unwrap();
        assert_eq!(report.root_tag, "VariablesExchangeFile");
        assert_eq!(report.schema, "VariablesExchangeFile.xsd");
        assert!(
            report.valid,
            "expected MMFStart.XSY to pass official XSD validation: {:?}",
            report.issues
        );
        assert_eq!(report.errors, 0);
    }

    // Build an official-XSD-compliant FEFExchangeFile fixture (including animationTable & IOScreen
    // so run_batch insertions must respect FefExchangeFile.xsd <xsd:sequence> ordering).
    const XSD_VALID_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-10-18-12:00:00" content="Project source file"/>
	<contentHeader name="PlantDemo" version="1.2.3" dateTime="date_and_time#2026-10-18-12:00:00">
		<comment>Demo water treatment plant</comment>
	</contentHeader>
	<DDTSource DDTName="T_Pump" version="0.01">
		<comment>Pump status structure</comment>
		<structure>
			<variables name="Run" typeName="BOOL"/>
			<variables name="Speed" typeName="REAL"/>
		</structure>
	</DDTSource>
	<dataBlock>
		<variables name="Pump1_Cmd" typeName="BOOL" topologicalAddress="%M10">
			<comment>Start command for pump 1</comment>
		</variables>
		<variables name="Pump1_Status" typeName="T_Pump"/>
	</dataBlock>
	<logicConf>
		<resource resName="M580" resIdent="BMEP582040">
			<taskDesc task="MAST" taskType="cyclic" valueType="50" maxExecTime="250">
				<sectionDesc name="PumpControl"/>
			</taskDesc>
		</resource>
	</logicConf>
	<program>
		<identProgram name="PumpControl" type="section" task="MAST"/>
		<STSource>Pump1_Status.Run := Pump1_Cmd;</STSource>
	</program>
	<animationTable name="AT_Pumps">
		<elementDescription name="Pump1_Cmd" typeName="BOOL"/>
	</animationTable>
	<IOScreen version="V1.0">
		<screen name="MainHMI" screenX="800" screenY="600" BKColor="15790320" valScreen="1">
			<object objectID="9" description="20 30 140 80 0|Start Pump|">
				<varPilot name="Pump1_Cmd" typeName="BOOL" description="toggle"/>
			</object>
		</screen>
	</IOScreen>
</FEFExchangeFile>
"#;

    let dir = temp_dir("xsd_check");
    let sample = dir.join("PlantDemo.xef");
    std::fs::write(&sample, XSD_VALID_XEF).unwrap();
    let report = validate_against_xsd(&sample, &schema_dir).unwrap();
    assert_eq!(report.root_tag, "FEFExchangeFile");
    assert_eq!(report.schema, "FefExchangeFile.xsd");
    assert!(
        report.valid,
        "expected XSD_VALID_XEF to pass official XSD validation: {:?}",
        report.issues
    );
    assert_eq!(report.errors, 0);

    // Output of `run_batch` (new DDT / section / animation table / variable inserted into a file
    // that already has <animationTable>/<IOScreen>) must remain XSD-valid.
    let edited = dir.join("PlantDemo_edited.xef");
    let steps = vec![
        BatchStep::Variables {
            operations: vec![VariableEditOp::Add {
                name: "Added_Flag".into(),
                type_name: "BOOL".into(),
                address: None,
                comment: Some("added by batch".into()),
                initial_value: None,
                is_constant: false,
                attributes: BTreeMap::new(),
            }],
        },
        BatchStep::Ddts {
            operations: vec![DdtEditOp::Add {
                name: "T_Added".into(),
                comment: None,
                array_def: None,
                fields: vec![DdtFieldInput {
                    name: "Value".into(),
                    type_name: "INT".into(),
                    comment: None,
                }],
            }],
        },
        BatchStep::Sections {
            operations: vec![SectionEditOp::Add {
                name: "AddedSection".into(),
                task: "MAST".into(),
                language: "ST".into(),
                comment: None,
                source: "Added_Flag := TRUE;".into(),
            }],
        },
        BatchStep::AnimTables {
            operations: vec![AnimTableEditOp::Add {
                name: "AT_Added".into(),
                comment: None,
                elements: vec!["Added_Flag".into()],
            }],
        },
    ];
    run_batch(
        &sample,
        &steps,
        Some(&edited),
        false,
        false,
        false,
        false,
        &[],
        install_dir.to_str().unwrap_or_default(),
    )
    .unwrap();
    let report = validate_against_xsd(&edited, &schema_dir).unwrap();
    assert_eq!(report.root_tag, "FEFExchangeFile");
    assert_eq!(report.schema, "FefExchangeFile.xsd");
    assert!(
        report.valid,
        "run_batch output must stay XSD-valid: {:?}",
        report.issues
    );
    assert_eq!(report.errors, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parses_real_control_expert_mmfstart_xsy_when_installed() {
    let path = PathBuf::from(
        r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1\MMFStart.XSY",
    );
    if !path.is_file() {
        return;
    }
    let doc = parse_file(&path).unwrap();
    assert_eq!(doc.kind, ExchangeKind::Variables);
    assert!(doc.variables.len() > 50, "expected many MMF variables");
    let report = validate_project(&doc, ValidateOptions::full());
    assert_eq!(
        report.errors, 0,
        "MMFStart.XSY should have 0 errors: {:?}",
        report.diagnostics
    );
}
