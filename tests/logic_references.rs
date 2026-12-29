//! Every place where a project names a variable outside ST text and FBD pins:
//! SFC charts, section activation conditions, element aliases and Device DDTs.
//! The project below is synthetic.

use controlexpert_com_mcp::xef::{
    edit::{SectionEditOp, VariableEditOp, apply_section_ops, apply_variable_ops},
    parse::parse_xml,
    references::{Place, Slot},
    validate::{ValidateOptions, validate_project},
    xref::{build_cross_references, rename_preview, unused_audit},
};

const PLANT: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
	<fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-1-1-0:0:0" content="Project source file" DTDVersion="41"></fileHeader>
	<contentHeader name="Demo" version="0.0.001"></contentHeader>
	<IOConf>
		<deviceDDT guidKey="00000000-0000-0000-0000-000000000001" implInstName="RACK_CARD_1"></deviceDDT>
	</IOConf>
	<logicConf>
		<resource resName="Demo" resIdent="BME P58 2040 03.20">
			<taskDesc task="MAST" taskType="cyclic" valueType="0" maxExecTime="250">
				<sectionDesc name="Filling" SectionOrder="1"></sectionDesc>
				<sectionDesc name="Outputs" activationCondition="AUTO_ON" logicCondition="standard" SectionOrder="2"></sectionDesc>
			</taskDesc>
		</resource>
	</logicConf>
	<SFCProgram>
		<identProgram name="Filling" type="section" task="MAST"></identProgram>
		<chartSource name="Filling">
			<networkSFC>
				<step stepName="S_Idle" stepType="initialStep">
					<objPosition posX="1" posY="1"></objPosition>
				</step>
				<step stepName="S_Fill" stepType="step">
					<objPosition posX="1" posY="3"></objPosition>
					<action qualifier="N">
						<actionName><variableName>VALVE_OPEN</variableName></actionName>
						<tValue></tValue>
					</action>
					<action qualifier="L">
						<actionName><sectionName>Act_Mix</sectionName></actionName>
						<tValue><tVariable>MIX_TIME</tVariable></tValue>
					</action>
					<varName>FILL_TIMES</varName>
				</step>
				<transition>
					<objPosition posX="1" posY="2"></objPosition>
					<transitionCondition invertLogic="false">
						<variableName>START_CMD</variableName>
					</transitionCondition>
					<comment>START_CMD given by the operator</comment>
				</transition>
				<transition>
					<objPosition posX="1" posY="4"></objPosition>
					<transitionCondition invertLogic="true">
						<variableName>TANK_LOW</variableName>
					</transitionCondition>
				</transition>
				<transition>
					<objPosition posX="2" posY="4"></objPosition>
					<transitionCondition><sectionName>Tr_Abort</sectionName></transitionCondition>
				</transition>
				<jumpSFC stepName="S_Idle"><objPosition posX="1" posY="5"></objPosition></jumpSFC>
			</networkSFC>
		</chartSource>
	</SFCProgram>
	<program>
		<identProgram name="Outputs" type="section" task="MAST"></identProgram>
		<STSource>PUMP := NOT TANK_LOW;</STSource>
	</program>
	<dataBlock>
		<variables name="START_CMD" typeName="BOOL"></variables>
		<variables name="TANK_LOW" typeName="BOOL"></variables>
		<variables name="VALVE_OPEN" typeName="BOOL"></variables>
		<variables name="MIX_TIME" typeName="TIME"></variables>
		<variables name="FILL_TIMES" typeName="SFCSTEP_TIMES"></variables>
		<variables name="AUTO_ON" typeName="BOOL"></variables>
		<variables name="PUMP" typeName="BOOL"></variables>
		<variables name="DOOR_SWITCH" typeName="EBOOL"></variables>
		<variables name="SPARE" typeName="BOOL"></variables>
		<variables name="RACK_CARD_1" typeName="T_U_DIS_STD_IN_16">
			<instanceElementDesc name="DIS_CH_IN">
				<instanceElementDesc name="[0]">
					<instanceElementDesc name="VALUE">
						<attribute name="Alias" value="DOOR_SWITCH"></attribute>
					</instanceElementDesc>
				</instanceElementDesc>
			</instanceElementDesc>
		</variables>
	</dataBlock>
</FEFExchangeFile>
"#;

fn rename(name: &str, new_name: &str) -> String {
    apply_variable_ops(
        PLANT,
        &[VariableEditOp::Rename {
            name: name.into(),
            new_name: new_name.into(),
            update_references: true,
        }],
    )
    .unwrap()
    .0
}

fn delete(name: &str) -> Result<String, String> {
    apply_variable_ops(
        PLANT,
        &[VariableEditOp::Delete {
            name: name.into(),
            force: false,
        }],
    )
    .map(|r| r.0)
    .map_err(|e| e.code.to_string())
}

fn add_section(xml: &str, name: &str, task: &str) -> Result<String, String> {
    apply_section_ops(
        xml,
        &[SectionEditOp::Add {
            name: name.into(),
            task: task.into(),
            language: "ST".into(),
            comment: None,
            source: "PUMP := FALSE;".into(),
        }],
    )
    .map(|r| r.0)
    .map_err(|e| e.message)
}

#[test]
fn sfc_chart_is_modelled() {
    let doc = parse_xml(PLANT).unwrap();
    let body = &doc
        .sections
        .iter()
        .find(|s| s.name == "Filling")
        .unwrap()
        .body;
    assert_eq!(body.sfc_steps, ["S_Idle", "S_Fill"]);
    assert_eq!(body.sfc_jumps, ["S_Idle"]);
    let transitions: Vec<_> = body
        .sfc_transitions
        .iter()
        .map(|t| (t.kind.as_str(), t.condition.as_deref().unwrap(), t.inverted))
        .collect();
    assert_eq!(
        transitions,
        [
            ("variable", "START_CMD", false),
            ("variable", "TANK_LOW", true),
            ("section", "Tr_Abort", false)
        ]
    );
    assert_eq!(body.sfc_actions.len(), 2);
    assert_eq!(body.sfc_actions[1].step, "S_Fill");
    assert_eq!(body.sfc_actions[1].time.as_deref(), Some("MIX_TIME"));
}

#[test]
fn sfc_variables_count_as_used() {
    let doc = parse_xml(PLANT).unwrap();
    let xref = build_cross_references(&doc);
    assert!(xref.broken.is_empty(), "{:?}", xref.broken);
    let find = |n: &str| xref.references.iter().find(|r| r.variable == n);
    let start = find("START_CMD").expect("used by a transition");
    assert_eq!((start.reads, start.writes), (1, 0));
    assert_eq!(start.sites[0].container, "Filling");
    // One read in the transition and one in the ST section.
    assert_eq!(find("TANK_LOW").unwrap().reads, 2);
    assert_eq!(find("VALVE_OPEN").unwrap().writes, 1);
    assert!(find("MIX_TIME").is_some() && find("FILL_TIMES").is_some());
    let unused = unused_audit(&doc).unused_variables;
    assert!(unused.contains(&"SPARE".to_owned()));
    assert!(!unused.contains(&"START_CMD".to_owned()));
}

#[test]
fn a_transition_on_an_undeclared_variable_is_reported() {
    let xml = PLANT.replace("<variableName>START_CMD<", "<variableName>START_CDM<");
    let report = validate_project(&parse_xml(&xml).unwrap(), ValidateOptions::full());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2005" && d.message.contains("START_CDM")),
        "{:?}",
        report.diagnostics
    );
}

#[test]
fn rename_reaches_every_place_that_names_the_variable() {
    for (old, new) in [
        ("START_CMD", "RUN_CMD"),
        ("TANK_LOW", "TANK_EMPTY"),
        ("VALVE_OPEN", "VALVE_ON"),
        ("MIX_TIME", "MIX_DELAY"),
        ("FILL_TIMES", "FILL_LIMITS"),
        ("AUTO_ON", "AUTO_MODE"),
        ("DOOR_SWITCH", "DOOR_CLOSED"),
        ("RACK_CARD_1", "RACK_CARD_A"),
    ] {
        let out = rename(old, new);
        // Comments are free text and keep the old name.
        let left = out.replace("<comment>START_CMD given by the operator</comment>", "");
        assert!(!left.contains(old), "`{old}` survived the rename:\n{out}");
        assert_eq!(
            left.matches(new).count(),
            PLANT
                .replace("<comment>START_CMD given by the operator</comment>", "")
                .matches(old)
                .count()
        );
    }
}

#[test]
fn rename_does_not_touch_a_section_with_the_same_name_as_the_variable() {
    let xml = PLANT.replace("Tr_Abort", "SPARE");
    let (out, _) = apply_variable_ops(
        &xml,
        &[VariableEditOp::Rename {
            name: "SPARE".into(),
            new_name: "SPARE_2".into(),
            update_references: true,
        }],
    )
    .unwrap();
    assert!(out.contains("<sectionName>SPARE</sectionName>"));
}

#[test]
fn preview_lists_the_same_places() {
    let doc = parse_xml(PLANT).unwrap();
    assert_eq!(
        rename_preview(&doc, "START_CMD", "RUN_CMD").affected_sites,
        1
    );
    assert_eq!(
        rename_preview(&doc, "AUTO_ON", "AUTO_MODE").affected_sites,
        1
    );
    let alias = rename_preview(&doc, "DOOR_SWITCH", "DOOR_CLOSED");
    assert_eq!(alias.sites[0].role, "alias");
    assert_eq!(alias.sites[0].container, "RACK_CARD_1.DIS_CH_IN[0].VALUE");
}

#[test]
fn delete_refuses_when_only_the_chart_an_alias_or_a_module_uses_it() {
    for name in [
        "START_CMD",
        "VALVE_OPEN",
        "MIX_TIME",
        "FILL_TIMES",
        "AUTO_ON",
        "DOOR_SWITCH",
        "RACK_CARD_1",
    ] {
        assert_eq!(delete(name).unwrap_err(), "variable_in_use", "{name}");
    }
    assert!(!delete("SPARE").unwrap().contains("SPARE"));
}

#[test]
fn adding_a_section_to_a_missing_task_is_an_error() {
    let err = add_section(PLANT, "Alarms", "FAST").unwrap_err();
    assert!(err.contains("FAST") && err.contains("MAST"), "{err}");
}

#[test]
fn an_added_section_continues_the_section_order() {
    let out = add_section(PLANT, "Alarms", "mast").unwrap();
    assert!(
        out.contains(r#"<sectionDesc name="Alarms" SectionOrder="3"/>"#),
        "{out}"
    );
    // Files whose task does not number its sections stay without numbers.
    let plain = PLANT
        .replace(r#" SectionOrder="1""#, "")
        .replace(r#" SectionOrder="2""#, "");
    let out = add_section(&plain, "Alarms", "MAST").unwrap();
    assert!(out.contains(r#"<sectionDesc name="Alarms"/>"#), "{out}");
}

#[test]
fn identifiers_longer_than_32_characters_are_rejected() {
    let longest = "A".repeat(32);
    let too_long = "A".repeat(33);
    assert!(rename("SPARE", &longest).contains(&longest));
    let err = apply_variable_ops(
        PLANT,
        &[VariableEditOp::Rename {
            name: "SPARE".into(),
            new_name: too_long.clone(),
            update_references: true,
        }],
    )
    .unwrap_err();
    assert!(err.message.contains("32"), "{}", err.message);
    let xml = PLANT.replace("\"SPARE\"", &format!("\"{too_long}\""));
    let report = validate_project(&parse_xml(&xml).unwrap(), ValidateOptions::full());
    let found = report.diagnostics.iter().find(|d| d.code == "CE1002");
    assert!(
        found.is_some_and(|d| d.message.contains("32")),
        "{report:?}"
    );
}

/// Element holding `RUN_CMD` at `place`, wrapped so that the parser reaches it.
fn sample(place: Place) -> String {
    let at = place.position();
    let tag = at.tags[0];
    let element = match (place, at.slot) {
        (Place::ElementAlias, _) => r#"<attribute name="Alias" value="RUN_CMD"/>"#.to_owned(),
        (_, Slot::Attr(attr)) => format!(r#"<{tag} name="X" stepName="X" {attr}="RUN_CMD"/>"#)
            .replace(r#"name="X" stepName="X" name="#, "name="),
        (_, Slot::Content) => format!("<{tag}>RUN_CMD</{tag}>"),
    };
    let section = |kind: &str, body: String| {
        format!(r#"<{kind}><identProgram name="Sec" type="section" task="MAST"/>{body}</{kind}>"#)
    };
    let fbd = |inside: String| {
        section(
            "program",
            format!("<FBDSource><networkFBD>{inside}</networkFBD></FBDSource>"),
        )
    };
    let ladder = |inside: String| {
        section(
            "program",
            format!("<LDSource><networkLD><typeLine>{inside}</typeLine></networkLD></LDSource>"),
        )
    };
    let chart = |inside: String| {
        section(
            "SFCProgram",
            format!("<chartSource><networkSFC>{inside}</networkSFC></chartSource>"),
        )
    };
    match place {
        Place::StCode | Place::IlCode => section("program", element),
        Place::FbdInstance | Place::FbdExecAfter => {
            fbd(element.replace("/>", r#" typeName="TON"/>"#))
        }
        Place::FbdLinkEnd => fbd(format!("<linkFB>{element}</linkFB>")),
        Place::FbdInput | Place::FbdOutput => fbd(format!(
            r#"<FFBBlock instanceName="" typeName="AND"><descriptionFFB>{element}</descriptionFFB></FFBBlock>"#
        )),
        Place::LdContact | Place::LdCoil | Place::LdEdgeMemory => ladder(element),
        Place::LdCompare => ladder(format!("<compareBlock>{element}</compareBlock>")),
        Place::LdOperate => ladder(format!("<operateBlock>{element}</operateBlock>")),
        Place::SfcTransition => chart(format!(
            "<transition><transitionCondition>{element}</transitionCondition></transition>"
        )),
        Place::SfcAction => chart(format!(
            r#"<step stepName="S"><action qualifier="N"><actionName>{element}</actionName></action></step>"#
        )),
        Place::SfcActionTime => chart(format!(
            r#"<step stepName="S"><action qualifier="L"><actionName><sectionName>A</sectionName></actionName><tValue>{element}</tValue></action></step>"#
        )),
        Place::SfcStepTimes => chart(format!(r#"<step stepName="S">{element}</step>"#)),
        Place::AnimationTable => format!(
            r#"<animationTable name="T"><elementAnimTable>{element}</elementAnimTable></animationTable>"#
        ),
        Place::ScreenDisplay | Place::ScreenCommand => format!(
            r#"<IOScreen><screen name="P"><object objectID="11" description="(1,2,3,4)">{element}</object></screen></IOScreen>"#
        ),
        Place::ActivationCondition => format!(
            r#"<logicConf><resource><taskDesc task="MAST">{element}</taskDesc></resource></logicConf>"#
        ),
        Place::ElementAlias => format!(
            r#"<dataBlock><variables name="CARD" typeName="T"><instanceElementDesc name="[0]">{element}</instanceElementDesc></variables></dataBlock>"#
        ),
        Place::ModuleDeviceDdt => format!("<IOConf>{element}</IOConf>"),
    }
}

/// Rename, delete, cross-references and preview must agree on every place.
#[test]
fn every_listed_place_is_followed_by_all_the_operations() {
    // They repeat a name that another place of the same network reports.
    let repeated = [Place::FbdExecAfter, Place::FbdLinkEnd, Place::LdEdgeMemory];
    for &place in Place::ALL {
        let xml = format!(
            r#"<FEFExchangeFile>{}<dataBlock><variables name="RUN_CMD" typeName="BOOL"/></dataBlock></FEFExchangeFile>"#,
            sample(place)
        );
        let op = |op| apply_variable_ops(&xml, &[op]);
        let (renamed, _) = op(VariableEditOp::Rename {
            name: "RUN_CMD".into(),
            new_name: "GO".into(),
            update_references: true,
        })
        .unwrap();
        assert!(!renamed.contains("RUN_CMD"), "{place:?}: {renamed}");
        let refused = op(VariableEditOp::Delete {
            name: "RUN_CMD".into(),
            force: false,
        });
        assert_eq!(refused.unwrap_err().code, "variable_in_use", "{place:?}");

        let doc = parse_xml(&xml).unwrap();
        let used = !build_cross_references(&doc).references.is_empty();
        let shown = rename_preview(&doc, "RUN_CMD", "GO").affected_sites;
        assert_eq!(
            used,
            !place.is_structural() && !repeated.contains(&place),
            "{place:?}"
        );
        assert_eq!(shown, usize::from(!repeated.contains(&place)), "{place:?}");
    }
}
