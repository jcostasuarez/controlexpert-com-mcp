//! What a tool answers must say when something is missing from it: shortened
//! lists keep their counters, pictures tell what they do not show and the code
//! reference matches the severities the validator uses. All data is synthetic.

use controlexpert_com_mcp::{
    resources::render_codes_and_policy_guide,
    tools::enforce_response_budget,
    xef::{
        parse::parse_xml,
        query::validation_page,
        render::render_screen_svg,
        validate::{DIAGNOSTIC_CODES, ValidateOptions, validate_project},
    },
};
use serde_json::{Value, json};

const BROKEN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <logicConf><resource resName="Demo">
    <FMDesc name="Area" FMId="a1"/>
    <taskDesc task="MAST" taskType="cyclic">
      <sectionDesc name="Main"/><sectionDesc name="Ghost_Section"/>
    </taskDesc>
  </resource></logicConf>
  <DDTSource DDTName="9BAD"><structure><variables name="F" typeName="NOPE_T"/></structure></DDTSource>
  <program>
    <identProgram name="Main" type="section" task="MAST" FMId="zz"/>
    <STSource>K := 1; Missing := 2; My_Block(IN := TRUE); IF A THEN A := FALSE;</STSource>
  </program>
  <program><identProgram name="Loose" type="section" task="MAST"/><STSource>A := TRUE; (* open</STSource></program>
  <program><identProgram name="Text" type="section" task="MAST"/><STSource>S := 'open</STSource></program>
  <EFBSource nameOfEFBType="TON"><ExternalToolsOnly><inputParameters><variables name="IN" typeName="BOOL"/></inputParameters></ExternalToolsOnly></EFBSource>
  <program><identProgram name="Fbd" type="section" task="MAST"/><FBDSource><networkFBD>
    <FFBBlock instanceName="A" typeName="TON"><descriptionFFB><inputVariable formalParameter="INN"/></descriptionFFB></FFBBlock>
    <FFBBlock instanceName=".1" typeName="NOT_DEFINED"/>
  </networkFBD></FBDSource></program>
  <dataBlock>
    <variables name="A" typeName="BOOL"/><variables name="a" typeName="BOOL"/>
    <variables name="1X" typeName="BOOL"/><variables name="S" typeName="STRING"/>
    <variables name="K" typeName="INT"><attribute name="IsConstant" value="-1"/></variables>
    <variables name="W1" typeName="INT" topologicalAddress="%MW10"/>
    <variables name="W2" typeName="INT" topologicalAddress="%MW10"/>
    <variables name="D1" typeName="DINT" topologicalAddress="%MW20"/>
    <variables name="D2" typeName="INT" topologicalAddress="%MW21"/>
    <variables name="BadAddr" typeName="INT" topologicalAddress="ZZ10"/>
  </dataBlock>
  <animationTable name="T"><elementAnimTable><elementDescription name="NoSuchVar"/></elementAnimTable></animationTable>
  <IOScreen><screen name="P" screenX="800" screenY="600">
    <object objectID="15" description="(10,20,30,200),(0,1,0),|Tank level|Arial|,(9,1)"><varAnim name="NoScreenVar" typeName="BOOL"/></object>
    <object objectID="10" description="(50,40,150,40),(0,5,255),4"/>
    <object objectID="18" description="(200,300,240,420),(-1,0,0,1),|START|"/>
    <object objectID="77" description="opaque"/>
  </screen></IOScreen>
</FEFExchangeFile>"#;

fn full() -> ValidateOptions {
    ValidateOptions {
        include_st_lint: true,
        include_unused: true,
    }
}

#[test]
fn code_reference_matches_what_the_validator_reports() {
    let report = validate_project(&parse_xml(BROKEN).unwrap(), full());
    for d in &report.diagnostics {
        let known = DIAGNOSTIC_CODES.iter().find(|c| c.code == d.code);
        let known = known.unwrap_or_else(|| panic!("{} is not documented", d.code));
        assert!(
            known.severities.contains(&d.severity.as_str()),
            "{} is reported as {} and documented as {:?}",
            d.code,
            d.severity,
            known.severities
        );
    }
    let missing: Vec<&str> = DIAGNOSTIC_CODES
        .iter()
        .map(|c| c.code)
        .filter(|c| !report.diagnostics.iter().any(|d| d.code == *c))
        .collect();
    assert!(missing.is_empty(), "the sample never triggers {missing:?}");

    let guide = render_codes_and_policy_guide();
    for c in DIAGNOSTIC_CODES {
        let row = format!("| `{}` | {} | {} |", c.code, c.area, c.severities.join("/"));
        assert!(guide.contains(&row), "missing row: {row}");
    }
}

#[test]
fn a_shortened_report_keeps_its_counters() {
    let diagnostics: Vec<Value> = (0..900)
        .map(|i| json!({"code": "CE2005", "message": format!("Undeclared variable {i}")}))
        .collect();
    let payload = json!({"path": "C:\\demo.xef",
        "report": {"ok": false, "errors": 850, "warnings": 50, "diagnostics": diagnostics}});
    let (out, text) = enforce_response_budget(payload, 4096);
    assert!(text.len() <= 4096);
    assert_eq!(out["report"]["errors"], 850);
    assert_eq!(out["report"]["warnings"], 50);
    let kept = out["report"]["diagnostics"].as_array().unwrap().len();
    assert!(kept > 10, "kept {kept}");
    assert_eq!(out["truncated"], true);
    assert_eq!(
        out["truncated_lists"]["report.diagnostics"],
        json!({"returned": kept, "total": 900})
    );
}

#[test]
fn a_single_item_with_a_long_inner_list_is_not_dropped() {
    let sites: Vec<Value> = (0..500)
        .map(|i| json!({"container": format!("Sec_{i}")}))
        .collect();
    let payload = json!({"total": 1, "offset": 0, "returned": 1, "next_offset": null,
        "references": [{"variable": "RUN", "total_uses": 500, "sites": sites}]});
    let (out, text) = enforce_response_budget(payload, 4096);
    assert!(text.len() <= 4096);
    assert_eq!(out["returned"], 1);
    assert_eq!(out["references"][0]["total_uses"], 500);
    assert!(out["references"][0]["sites"].as_array().unwrap().len() > 10);
}

#[test]
fn a_shortened_page_points_to_the_next_item() {
    let items: Vec<Value> = (0..200)
        .map(|i| json!({"name": format!("Variable_{i}")}))
        .collect();
    let payload = json!({"tasks": [{"name": "MAST"}], "total": 1000, "offset": 400,
        "returned": 200, "next_offset": 600, "items": items});
    let (out, _) = enforce_response_budget(payload, 2048);
    let kept = out["items"].as_array().unwrap().len() as u64;
    assert_eq!(out["returned"], kept);
    assert_eq!(out["next_offset"], 400 + kept);
    assert_eq!(out["tasks"].as_array().unwrap().len(), 1);
}

#[test]
fn validation_pages_list_errors_first_and_filter_by_severity() {
    let report = validate_project(&parse_xml(BROKEN).unwrap(), full());
    let (errors, warnings) = (report.errors, report.warnings);
    assert!(errors > 2 && warnings > 2);
    let page = validation_page(report.clone(), None, 0, 2).unwrap();
    assert_eq!(page["report"]["errors"], errors);
    assert_eq!(page["report"]["total"], errors + warnings);
    assert_eq!(page["report"]["next_offset"], 2);
    assert_eq!(page["report"]["diagnostics"][0]["severity"], "error");
    let only = validation_page(report.clone(), Some("warning"), 0, 1000).unwrap();
    assert_eq!(only["report"]["returned"], warnings);
    assert_eq!(only["report"]["errors"], errors);
    assert!(validation_page(report, Some("fatal"), 0, 10).is_err());
}

#[test]
fn screens_written_by_control_expert_are_placed_and_gaps_are_told() {
    let doc = parse_xml(BROKEN).unwrap();
    let screen = &doc.screens[0];
    let label = &screen.objects[0];
    assert_eq!(label.kind, "text");
    assert_eq!(
        (label.x, label.y, label.width, label.height),
        (Some(20), Some(10), Some(180), Some(20))
    );
    assert_eq!(label.texts, ["Tank level"]);
    assert_eq!(screen.objects[1].kind, "line");
    assert_eq!(screen.objects[2].kind, "button");

    let drawn = render_screen_svg(screen);
    assert_eq!(
        (drawn.rendered_geometry_count, drawn.unrendered_count),
        (3, 1)
    );
    let warning = drawn.warning.unwrap();
    assert!(
        warning.contains("1 of 4") && warning.contains("77"),
        "{warning}"
    );
}
