//! `fixtures/fbd_pins.xef` was exported by Control Expert 15.1 from an empty project with one
//! section and shortened. Each expectation below was observed importing the same mistake there.

use controlexpert_com_mcp::xef::{
    parse::parse_xml,
    validate::{ValidateOptions, ValidationDiagnostic, validate_project},
};
use std::sync::LazyLock;

/// Git may check the file out with either line ending.
static PROJECT: LazyLock<String> =
    LazyLock::new(|| include_str!("fixtures/fbd_pins.xef").replace("\r\n", "\n"));

fn check(xml: &str) -> Vec<ValidationDiagnostic> {
    validate_project(&parse_xml(xml).unwrap(), ValidateOptions::full()).diagnostics
}

/// Diagnostics after replacing `from` (which must be there once) with `to`.
fn with(from: &str, to: &str) -> Vec<ValidationDiagnostic> {
    assert_eq!(PROJECT.matches(from).count(), 1, "{from}");
    check(&PROJECT.replace(from, to))
}

fn only(diags: Vec<ValidationDiagnostic>) -> (String, String, String) {
    assert_eq!(diags.len(), 1, "{diags:?}");
    let d = diags.into_iter().next().unwrap();
    (d.code, d.message, d.hint.unwrap())
}

const IN3: &str = r#"formalParameter="IN3" effectiveParameter="A""#;
const PT: &str = r#"formalParameter="PT" effectiveParameter="T1""#;

#[test]
fn a_file_written_by_control_expert_is_clean() {
    assert_eq!(check(&PROJECT).len(), 0, "{:?}", check(&PROJECT));
}

#[test]
fn an_unknown_pin_is_an_error_that_names_the_lost_connection() {
    let (code, message, hint) = only(with(PT, &PT.replace("\"PT\"", "\"PTT\"")));
    assert_eq!(code, "CE2020");
    assert!(
        message.contains("TON `FBI_1`") && message.contains("`T1`"),
        "{message}"
    );
    assert!(hint.contains("Did you mean `PT`"), "{hint}");
}

#[test]
fn pin_names_are_case_sensitive() {
    let (_, _, hint) = only(with(PT, &PT.replace("\"PT\"", "\"pt\"")));
    assert!(
        hint.contains("case-sensitive") && hint.contains("`PT`"),
        "{hint}"
    );
}

#[test]
fn an_extensible_block_only_has_the_inputs_it_declares() {
    // AND with one added input has IN1 to IN3.
    let (_, _, hint) = only(with(IN3, &IN3.replace("IN3", "IN4")));
    assert!(
        hint.contains("`IN3`") && hint.contains("additionnalPinNumber=\"2\""),
        "{hint}"
    );
    let and = r#"typeName="AND" additionnalPinNumber="1""#;
    let (_, message, _) = only(with(and, &and.replace('1', "0")));
    assert!(message.contains("`IN3`"), "{message}");
    // MUX counts from IN0.
    let mux = r#"typeName="MUX" additionnalPinNumber="1""#;
    let (_, message, _) = only(with(mux, &mux.replace('1', "0")));
    assert!(
        message.contains("MUX") && message.contains("`IN2`"),
        "{message}"
    );
    // The hidden counter is not a pin.
    let (_, message, _) = only(with(IN3, &IN3.replace("IN3", "nin")));
    assert!(message.contains("`nin`"), "{message}");
}

#[test]
fn a_pin_on_the_wrong_side_is_an_error() {
    let (_, _, hint) = only(with(PT, &PT.replace("\"PT\"", "\"Q\"")));
    assert!(hint.contains("`Q` is an output"), "{hint}");
}

#[test]
fn a_wire_to_an_unknown_pin_warns_that_the_section_is_lost() {
    let end = r#"parentObjectName="FBI_1" pinName="IN""#;
    let (code, message, _) = only(with(end, &end.replace("\"IN\"", "\"INX\"")));
    assert_eq!(code, "CE2020");
    assert!(message.contains("will not import the section"), "{message}");
    let start = r#"parentObjectName=".1" pinName="OUT""#;
    assert_eq!(only(with(start, &start.replace("OUT", "OUTX"))).0, "CE2020");
    // Control Expert resolves a wrong block name by its position.
    assert!(with(end, &end.replace("FBI_1", "FBI_9")).is_empty());
}

#[test]
fn a_block_without_definition_is_reported_as_not_checked() {
    let i = PROJECT.find("\t<EFSource nameOfEFType=\"MUX\"").unwrap();
    let end = "</EFSource>\n";
    let j = i + PROJECT[i..].find(end).unwrap() + end.len();
    let (code, message, _) = only(check(&format!("{}{}", &PROJECT[..i], &PROJECT[j..])));
    assert_eq!(code, "CE2021");
    assert!(
        message.contains("`MUX`") && message.contains("not checked"),
        "{message}"
    );
}

#[test]
fn dfb_pins_and_blocks_inside_a_dfb_are_checked() {
    let dfb = r#"<FBSource nameOfFBType="MOTOR" version="0.01">
		<inputParameters><variables name="Run" typeName="BOOL"/></inputParameters>
		<inOutParameters><variables name="Data" typeName="INT"/></inOutParameters>
		<outputParameters><variables name="On" typeName="BOOL"/></outputParameters>
		<FBProgram name="Main"><FBDSource><networkFBD>
			<FFBBlock instanceName=".1" typeName="AND" additionnalPinNumber="0"><descriptionFFB><inputVariable formalParameter="INA" effectiveParameter="Run"/></descriptionFFB></FFBBlock>
		</networkFBD></FBDSource></FBProgram>
	</FBSource>
	<program>"#;
    let call = r#"<networkFBD>
				<FFBBlock instanceName="M1" typeName="Motor"><descriptionFFB>
					<inputVariable formalParameter="Data" effectiveParameter="I1"/><outputVariable formalParameter="Data" effectiveParameter="I1"/>
					<inputVariable formalParameter="Start" effectiveParameter="A"/>
				</descriptionFFB></FFBBlock>"#;
    let xml = PROJECT
        .replacen("<program>", dfb, 1)
        .replace(
            "<networkFBD>\n\t\t\t\t<FFBBlock instanceName=\".1\"",
            &format!("{call}<FFBBlock instanceName=\".1\""),
        )
        .replace(
            "</dataBlock>",
            "<variables name=\"M1\" typeName=\"MOTOR\"/></dataBlock>",
        );
    let found: Vec<_> = check(&xml)
        .into_iter()
        .filter(|d| d.code == "CE2020")
        .map(|d| (d.location, d.message))
        .collect();
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .any(|(l, m)| l == "Section:Pines" && m.contains("`Start`")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|(l, m)| l.starts_with("DFB:MOTOR") && m.contains("`INA`")),
        "{found:?}"
    );
}
