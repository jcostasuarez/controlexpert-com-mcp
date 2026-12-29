//! What `ce_xef_diff` calls the same program and what it does not. The base project was exported
//! by Control Expert 15.1 (see `fbd_pins.rs`); sections and changes are added to it as text.

use controlexpert_com_mcp::xef::{
    diff::{ProjectDiff, diff_projects},
    parse::parse_xml,
};
use std::sync::LazyLock;

const LADDER: &str = r#"<program><identProgram name="Ladder" type="section" task="MAST"/><LDSource nbColumns="11"><networkLD><typeLine><emptyLine nbRows="1"/></typeLine><typeLine><contact typeContact="openContact" contactVariableName="A"/><contact typeContact="openContact" contactVariableName="B"/><coil typeCoil="coil" coilVariableName="C"/></typeLine></networkLD></LDSource></program>"#;
const CODE: &str = r#"<program><identProgram name="Code" type="section" task="MAST"/><STSource>(* note *) LIST[1] := 'on'; IF A THEN C := B; END_IF;</STSource></program>"#;
const CHART: &str = r#"<SFCProgram><identProgram name="Chart" type="section" task="MAST"/><chartSource name="Chart"><networkSFC><step stepName="S1" stepType="initialStep"><objPosition posX="1" posY="1"/></step><transition><objPosition posX="1" posY="2"/><transitionCondition invertLogic="false"><variableName>A</variableName></transitionCondition></transition><step stepName="S2" stepType="step"><objPosition posX="1" posY="3"/></step></networkSFC></chartSource></SFCProgram>"#;

/// Two networks without a wire: `.7` writes `X` and `.8` uses it. `.9` has nothing to do with them.
fn network(name: &str, pins: [(&str, &str); 2], out: &str, x: u32, y: u32) -> String {
    let [(p1, v1), (p2, v2)] = pins;
    format!(
        r#"<FFBBlock instanceName="{name}" typeName="AND" additionnalPinNumber="0" enEnO="false" width="7" height="6"><objPosition posX="{x}" posY="{y}"/><descriptionFFB execAfter=""><inputVariable invertedPin="false" formalParameter="{p1}" effectiveParameter="{v1}"/><inputVariable invertedPin="false" formalParameter="{p2}" effectiveParameter="{v2}"/><outputVariable invertedPin="false" formalParameter="OUT" effectiveParameter="{out}"/></descriptionFFB></FFBBlock>"#
    )
}
fn writer(name: &str, y: u32) -> String {
    network(name, [("IN1", "A"), ("IN2", "B")], "X", 20, y)
}
fn reader(name: &str, y: u32) -> String {
    network(name, [("IN1", "X"), ("IN2", "B")], "C", 60, y)
}
fn stranger(y: u32) -> String {
    network(".9", [("IN1", "I1"), ("IN2", "I2")], "I3", 90, y)
}

static BASE: LazyLock<String> = LazyLock::new(|| {
    include_str!("fixtures/fbd_pins.xef")
        .replace("\r\n", "\n")
        .replace("\t<dataBlock>", &format!("{LADDER}{CODE}{CHART}\t<dataBlock>"))
        .replace(
            "<sectionDesc name=\"Pines\" SectionOrder=\"1\">",
            "<sectionDesc name=\"Code\" SectionOrder=\"2\"/><sectionDesc name=\"Pines\" SectionOrder=\"1\">",
        )
});

fn with_blocks(blocks: &[String]) -> String {
    BASE.replace(
        "</networkFBD>",
        &format!("{}</networkFBD>", blocks.concat()),
    )
}

fn compare(a: &str, b: &str) -> ProjectDiff {
    diff_projects(&parse_xml(a).unwrap(), &parse_xml(b).unwrap(), false)
}

/// Verdict after replacing the first `from` with `to`.
fn after(from: &str, to: &str) -> ProjectDiff {
    assert!(BASE.contains(from), "{from}");
    compare(&BASE, &BASE.replacen(from, to, 1))
}

fn expect(diff: ProjectDiff, verdict: &str) -> ProjectDiff {
    assert_eq!(diff.summary.verdict, verdict, "{diff:#?}");
    diff
}

#[test]
fn a_change_of_logic_is_never_called_the_same() {
    let contacts = r#"<contact typeContact="openContact" contactVariableName="A"/><contact typeContact="openContact" contactVariableName="B"/>"#;
    for (what, from, to) in [
        (
            "series to parallel",
            contacts,
            &*format!("<shortCircuit>{contacts}</shortCircuit>"),
        ),
        ("forced order", r#"execAfter="""#, r#"execAfter="FBI_1""#),
        (
            "activation condition",
            r#"<sectionDesc name="Pines""#,
            r#"<sectionDesc activationCondition="A" name="Pines""#,
        ),
        (
            "task watchdog",
            r#"maxExecTime="250""#,
            r#"maxExecTime="500""#,
        ),
        (
            "value of an element",
            r#"<variables name="I1" typeName="INT">"#,
            r#"<variables name="I1" typeName="INT"><instanceElementDesc name="[0]"><value>5</value></instanceElementDesc>"#,
        ),
        (
            "negated input",
            r#"invertedPin="false" formalParameter="IN2""#,
            r#"invertedPin="true" formalParameter="IN2""#,
        ),
        ("lost connection", r#" effectiveParameter="T1""#, ""),
        ("lost wire", r#"pinName="IN""#, r#"pinName="PT""#),
        ("text of a string", "'on'", "'ON'"),
        (
            "statement moved out of the IF",
            "C := B; END_IF;",
            "END_IF; C := B;",
        ),
        (
            "transition variable",
            "<variableName>A<",
            "<variableName>B<",
        ),
        (
            "transition negated",
            r#"invertLogic="false""#,
            r#"invertLogic="true""#,
        ),
        (
            "chart joined in another way",
            r#"posX="1" posY="3""#,
            r#"posX="2" posY="3""#,
        ),
        (
            "something this program does not know",
            "<networkFBD>",
            "<networkFBD><jumpObject label=\"END\"/>",
        ),
    ] {
        let diff = after(from, to);
        assert_eq!(diff.summary.verdict, "different_logic", "{what}");
        assert!(!diff.summary.identical, "{what}");
        let told = diff.logic_changes.iter().any(|c| !c.details.is_empty())
            || diff
                .variables_modified
                .iter()
                .any(|v| !v.changes.is_empty());
        assert!(told, "{what} is not described: {diff:#?}");
    }
    // The order comes from SectionOrder, not from the place in the file.
    let swapped = BASE.replace(
        r#"name="Code" SectionOrder="2""#,
        r#"name="Code" SectionOrder="0""#,
    );
    let diff = expect(compare(&BASE, &swapped), "different_logic");
    assert_eq!(diff.logic_changes[0].kind, "task");
}

#[test]
fn drawing_and_comments_are_told_apart_from_logic() {
    let diff = expect(
        after(r#"posX="20" posY="5""#, r#"posX="20" posY="6""#),
        "same_logic",
    );
    assert_eq!(diff.drawing_changes, ["section Pines"]);
    assert_eq!(diff.summary.sections_modified, 0);
    let note = r#"<networkFBD><textBox width="5" height="2">New note<objPosition posX="1" posY="1"/></textBox>"#;
    let diff = expect(after("<networkFBD>", note), "same_logic");
    assert_eq!(diff.comment_changes, ["section Pines"]);
    let diff = expect(after("(* note *)", "// another note\n"), "same_logic");
    assert_eq!(diff.comment_changes, ["section Code"]);
    // Moving the whole chart, or an empty Ladder line, keeps what is joined to what.
    let moved = BASE
        .replace(
            r#"posX="1" posY="1"/></step>"#,
            r#"posX="4" posY="2"/></step>"#,
        )
        .replace(r#"posX="1" posY="2"/><tr"#, r#"posX="4" posY="3"/><tr"#)
        .replace(
            r#"posX="1" posY="3"/></step>"#,
            r#"posX="4" posY="4"/></step>"#,
        );
    expect(compare(&BASE, &moved), "same_logic");
    expect(
        after(r#"<emptyLine nbRows="1"/>"#, r#"<emptyLine nbRows="3"/>"#),
        "same_logic",
    );
}

#[test]
fn layout_of_the_code_does_not_matter() {
    let code = "LIST[1] := 'on'; IF A THEN C := B; END_IF;";
    for same in [
        "LIST[1]:='on';IF A THEN C:=B;END_IF;",
        "list [ 1 ]  :=  'on' ;\n\nIF a\nTHEN\n\tC := B ;\nEND_IF ;",
    ] {
        let diff = expect(after(code, same), "identical");
        assert!(diff.summary.identical);
    }
    // Spaces that separate words or operators do matter.
    expect(after("A THEN", "ATHEN"), "different_logic");
    expect(after("LIST[1] :=", "LIST[1] : ="), "different_logic");
}

#[test]
fn moving_a_network_past_one_that_uses_its_variable_may_change_the_order() {
    let before = with_blocks(&[writer(".7", 40), reader(".8", 50)]);
    let crossed = with_blocks(&[writer(".7", 50), reader(".8", 40)]);
    let diff = expect(compare(&before, &crossed), "order_may_change");
    let details = &diff.order_changes[0].details;
    assert!(details.iter().any(|d| d.starts_with("- X:")), "{details:?}");
    assert!(diff.logic_changes.is_empty());

    let apart = with_blocks(&[writer(".7", 42), reader(".8", 70)]);
    expect(compare(&before, &apart), "same_logic");
    let a = with_blocks(&[writer(".7", 40), stranger(50)]);
    let b = with_blocks(&[writer(".7", 50), stranger(40)]);
    expect(compare(&a, &b), "same_logic");
    // With a wire between them, the wire decides.
    let wire = r#"<linkFB><linkSource parentObjectName=".7" pinName="ENO"><objPosition posX="1" posY="1"/></linkSource><linkDestination parentObjectName=".8" pinName="EN"><objPosition posX="1" posY="1"/></linkDestination></linkFB>"#;
    let wired = |x: &str| x.replace("</networkFBD>", &format!("{wire}</networkFBD>"));
    expect(compare(&wired(&before), &wired(&crossed)), "same_logic");
}

#[test]
fn what_control_expert_rewrites_on_export_is_not_a_change() {
    let a = with_blocks(&[writer(".7", 40), reader(".8", 50)]);
    // Other block numbers, blocks and wires in another order, empty pins written out, new
    // identifiers and dates.
    let b = with_blocks(&[reader(".31", 50), writer(".30", 40)])
        .replace(
            r#"<inputVariable invertedPin="false" formalParameter="EN"></inputVariable>"#,
            "",
        )
        .replace(
            "dateTime=\"date_and_time#2026",
            "dateTime=\"date_and_time#2027",
        )
        .replace(
            r#"<sectionDesc name="Pines""#,
            r#"<sectionDesc FMId="zz9" name="Pines""#,
        );
    let diff = compare(&a, &b);
    assert!(
        diff.logic_changes.is_empty() && diff.order_changes.is_empty(),
        "{diff:#?}"
    );
    assert_eq!(diff.summary.verdict, "same_logic");
}

#[test]
fn identical_blocks_wired_to_different_places_are_not_confused() {
    let pair = |to_first: &str, to_second: &str| {
        let wire = |from: &str, to: &str| {
            format!(
                r#"<linkFB><linkSource parentObjectName="{from}" pinName="OUT"/><linkDestination parentObjectName="{to}" pinName="IN1"/></linkFB>"#
            )
        };
        with_blocks(&[
            network(".7", [("IN1", "A"), ("IN2", "A")], "", 1, 40),
            network(".8", [("IN1", "B"), ("IN2", "B")], "", 1, 50),
            network(".10", [("IN1", ""), ("IN2", "A")], "", 20, 40),
            network(".11", [("IN1", ""), ("IN2", "A")], "", 20, 50),
            network(".12", [("IN1", ""), ("IN2", "B")], "C", 40, 40),
            network(".13", [("IN1", ""), ("IN2", "B")], "I3", 40, 50),
            wire(".7", ".10"),
            wire(".8", ".11"),
            wire(".10", to_first),
            wire(".11", to_second),
        ])
    };
    let diff = expect(
        compare(&pair(".12", ".13"), &pair(".13", ".12")),
        "different_logic",
    );
    assert!(!diff.logic_changes[0].details.is_empty());
}

#[test]
fn the_other_groups_do_not_change_the_verdict_but_are_told() {
    let screen = r#"<IOScreen><screen name="Main" screenX="800" screenY="600"><object objectID="11" description="(1,2,3,4)"/></screen></IOScreen>"#;
    let table = r#"<animationTable name="Watch"><elementAnimTable><elementDescription name="A"/></elementAnimTable></animationTable>"#;
    let settings = r#"<settings><entryvalue ident="unity.x" value="0"/></settings>"#;
    let end = "</ZEFExchangeFile>";
    let a = BASE.replace(end, &format!("{table}{screen}{settings}{end}"));
    let b = a
        .replace("(1,2,3,4)", "(1,2,3,9)")
        .replace(
            r#"ident="unity.x" value="0""#,
            r#"ident="unity.x" value="1""#,
        )
        .replace(
            r#"resIdent="BME P58 2040 03.20""#,
            r#"resIdent="BME P58 4040 03.20""#,
        );
    let diff = expect(compare(&a, &b), "same_logic");
    assert_eq!(diff.screens_modified, ["Main"]);
    assert_eq!(diff.summary.configuration_changed, 2);
    assert!(diff.summary.hardware_changed);
    let text = &diff.summary.explanation;
    assert!(
        text.contains("configuration") && text.contains("screens"),
        "{text}"
    );
    let gone = compare(&a, &BASE);
    assert_eq!(gone.summary.operator_changed, 2);
}
