use controlexpert_com_mcp::xef::{
    parse::parse_xml,
    query::lint_project_st,
    st_lint::{
        TokenKind, extract_il_uses, extract_st_uses, is_builtin_func, is_builtin_type,
        is_ioddt_type, is_valid_iec_identifier, lint_st, tokenize_st,
    },
    validate::{
        ValidateOptions, ValidationDiagnostic, ValidationReport, diff_validations, validate_project,
    },
    xref::{build_cross_references, unused_audit},
};
use std::collections::HashSet;

fn upper_set(names: &[&str]) -> HashSet<String> {
    names.iter().map(|s| s.to_ascii_uppercase()).collect()
}

#[test]
fn iec_keywords_split_allows_real_control_expert_pin_and_var_names() {
    let real_names = [
        "IN", "Q", "PT", "PV", "CV", "CD", "CU", "CLK", "EN", "ENO", "Q1", "QU", "QD", "R1", "S1",
        "ON", "D", "L", "N", "P", "R", "S", "TON", "TOF", "TP", "CTU", "CTD", "CTUD", "LD", "ST",
        "CAL", "JMP", "RET", "MOVE", "SHL", "SHR",
    ];
    for name in real_names {
        assert!(
            is_valid_iec_identifier(name),
            "expected `{name}` to be accepted as a valid IEC identifier"
        );
    }

    let strict_keywords = [
        "IF", "THEN", "ELSE", "ELSIF", "END_IF", "FOR", "WHILE", "REPEAT", "CASE", "AND", "OR",
        "XOR", "NOT", "MOD", "TRUE", "FALSE", "INT", "REAL", "BOOL", "EBOOL", "STRING", "ARRAY",
        "OF", "STRUCT", "VAR", "END_VAR", "RETURN", "EXIT",
    ];
    for kw in strict_keywords {
        assert!(
            !is_valid_iec_identifier(kw),
            "expected strict ST keyword `{kw}` to be rejected"
        );
    }

    // Live ST code using real Control Expert variable names must be tracked by extract_st_uses.
    let code = "Q := IN AND ON;\nCV := PV + 1;\nD := L + N + P + R + S;\n";
    let uses = extract_st_uses(code);
    let roots: HashSet<&str> = uses.iter().map(|u| u.root.as_str()).collect();
    for expected in ["Q", "IN", "ON", "CV", "PV", "D", "L", "N", "P", "R", "S"] {
        assert!(
            roots.contains(expected),
            "expected `{expected}` to be tracked in ST uses: {uses:?}"
        );
    }
    assert!(uses.iter().any(|u| u.root == "Q" && u.is_write));
    assert!(uses.iter().any(|u| u.root == "IN" && !u.is_write));
    assert!(uses.iter().any(|u| u.root == "D" && u.is_write));

    // Full XEF check: variables named IN, Q, PV, ON, S, R must validate cleanly and not be unused.
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <dataBlock>
    <variables name="IN" typeName="BOOL"/>
    <variables name="Q" typeName="BOOL"/>
    <variables name="PV" typeName="INT"/>
    <variables name="ON" typeName="BOOL"/>
    <variables name="S" typeName="INT"/>
    <variables name="R" typeName="INT"/>
  </dataBlock>
  <logicConf>
    <resource resName="M580">
      <taskDesc task="MAST" taskType="cyclic">
        <sectionDesc name="Main"/>
      </taskDesc>
    </resource>
  </logicConf>
  <program>
    <identProgram name="Main" type="section" task="MAST"/>
    <STSource>Q := IN AND ON; S := PV + R;</STSource>
  </program>
</FEFExchangeFile>"#;
    let doc = parse_xml(xml).unwrap();
    let val = validate_project(&doc, ValidateOptions::full());
    assert!(val.ok, "unexpected diagnostics: {:?}", val.diagnostics);
    let xref = build_cross_references(&doc);
    assert!(
        xref.unused.is_empty(),
        "live variables named IN/Q/PV/ON/S/R must not be flagged unused: {:?}",
        xref.unused
    );
    assert_eq!(xref.broken_count, 0);
}

#[test]
fn array_of_struct_and_multidim_indexing_tracks_writes_and_never_emits_dot_fields() {
    let code = "\
Arr[i].Field := 1;
Matrix[i][j] := 2;
Grid[i, j].Sub[k].Val := x;
Nested[Other[k].Idx].Field := 3;
OutVal := GetStruct().Field;
Timers[i](IN := x, Q => OutVal);
";
    let uses = extract_st_uses(code);

    assert!(
        uses.iter().any(|u| u.root == "Arr" && u.is_write),
        "Arr[i].Field := 1 must mark Arr as write: {uses:?}"
    );
    assert!(
        uses.iter().any(|u| u.root == "Matrix" && u.is_write),
        "Matrix[i][j] := 2 must mark Matrix as write: {uses:?}"
    );
    assert!(
        uses.iter().any(|u| u.root == "Grid" && u.is_write),
        "Grid[i, j].Sub[k].Val := x must mark Grid as write: {uses:?}"
    );
    assert!(
        uses.iter().any(|u| u.root == "Nested" && u.is_write),
        "Nested[Other[k].Idx].Field := 3 must mark Nested as write: {uses:?}"
    );
    assert!(
        uses.iter().any(|u| u.root == "Timers" && u.is_call),
        "Timers[i](...) must mark Timers as call: {uses:?}"
    );

    // Index variables must be captured as reads.
    for idx_var in ["i", "j", "k", "Other", "x"] {
        assert!(
            uses.iter().any(|u| u.root == idx_var && !u.is_write),
            "expected `{idx_var}` to be recorded as read: {uses:?}"
        );
    }

    // Member field names after `.` must NEVER appear as standalone root variables.
    for forbidden_root in ["Field", "Sub", "Val", "Idx", "IN", "Q"] {
        assert!(
            !uses.iter().any(|u| u.root == forbidden_root),
            "field/formal `{forbidden_root}` must never be emitted as a top-level root: {uses:?}"
        );
    }

    // Lint check: no false CE2005 for fields, and CE2004 catches writes through indexed constants.
    let declared = upper_set(&[
        "Arr",
        "Matrix",
        "Grid",
        "Nested",
        "Other",
        "OutVal",
        "GetStruct",
        "Timers",
        "i",
        "j",
        "k",
        "x",
    ]);
    let consts = upper_set(&["Arr"]);
    let lint = lint_st(code, Some(&declared), Some(&consts));
    assert!(
        !lint.diagnostics.iter().any(|d| d.code == "CE2005"),
        "expected no CE2005 errors/warnings, got: {:?}",
        lint.diagnostics
    );
    assert!(
        lint.diagnostics
            .iter()
            .any(|d| d.code == "CE2004" && d.message.contains("Arr")),
        "expected CE2004 for write to constant Arr[i].Field, got: {:?}",
        lint.diagnostics
    );
}

#[test]
fn st_tokenizer_handles_addresses_typed_literals_output_assign_dot_keywords_and_utf8() {
    // 1. `%` direct address stops before `:=`, while keeping `:X0` / `:10`
    let (toks, diags) = tokenize_st("%MW100:=5; %MW200:X0 := TRUE;");
    assert!(diags.is_empty());
    assert_eq!(
        toks.iter().map(|t| t.kind.clone()).collect::<Vec<_>>(),
        vec![
            TokenKind::Address("%MW100".into()),
            TokenKind::Assign,
            TokenKind::Number("5".into()),
            TokenKind::Semicolon,
            TokenKind::Address("%MW200:X0".into()),
            TokenKind::Assign,
            TokenKind::Ident("TRUE".into()),
            TokenKind::Semicolon,
        ]
    );

    // 2. Typed literals do not swallow trailing +/- identifiers and keep radix literals intact
    let (toks, diags) = tokenize_st(
        "a := REAL#1.5+Offset; b := T#5s-Elapsed; c := INT#16#FF; d := REAL#-1.5e-3+Delta; e := T#-2s+Shift; f := DT#2025-01-01-00:00:00;",
    );
    assert!(diags.is_empty());
    assert!(
        toks.iter()
            .any(|t| t.kind == TokenKind::Number("REAL#1.5".into()))
    );
    assert!(
        toks.iter()
            .any(|t| t.kind == TokenKind::Number("T#5s".into()))
    );
    assert!(
        toks.iter()
            .any(|t| t.kind == TokenKind::Number("INT#16#FF".into()))
    );
    assert!(
        toks.iter()
            .any(|t| t.kind == TokenKind::Number("REAL#-1.5e-3".into()))
    );
    assert!(
        toks.iter()
            .any(|t| t.kind == TokenKind::Number("T#-2s".into()))
    );
    assert!(
        toks.iter()
            .any(|t| t.kind == TokenKind::Number("DT#2025-01-01-00:00:00".into()))
    );
    let uses = extract_st_uses(
        "a := REAL#1.5+Offset; b := T#5s-Elapsed; c := INT#16#FF; d := REAL#-1.5e-3+Delta; e := T#-2s+Shift;",
    );
    for expected in ["Offset", "Elapsed", "Delta", "Shift"] {
        assert!(
            uses.iter().any(|u| u.root == expected && !u.is_write),
            "expected `{expected}` to be read after typed literal: {uses:?}"
        );
    }
    assert!(
        !uses.iter().any(|u| u.root == "FF"),
        "hex digits of INT#16#FF must not be emitted as variable FF: {uses:?}"
    );

    // 3. `=>` emits TokenKind::OutputAssign and marks RHS as write (catching CE2004)
    let (fb_toks, _) = tokenize_st("MyFB(IN := InVar, Q => ConstOut, ET => Arr[Idx].Val);");
    assert!(fb_toks.iter().any(|t| t.kind == TokenKind::OutputAssign));
    let fb_uses = extract_st_uses("MyFB(IN := InVar, Q => ConstOut, ET => Arr[Idx].Val);");
    assert!(fb_uses.iter().any(|u| u.root == "ConstOut" && u.is_write));
    assert!(fb_uses.iter().any(|u| u.root == "Arr" && u.is_write));
    assert!(fb_uses.iter().any(|u| u.root == "Idx" && !u.is_write));
    assert!(fb_uses.iter().any(|u| u.root == "InVar" && !u.is_write));
    assert!(
        !fb_uses
            .iter()
            .any(|u| u.root == "IN" || u.root == "Q" || u.root == "ET")
    );

    let declared = upper_set(&["MyFB", "InVar", "ConstOut", "Arr", "Idx"]);
    let consts = upper_set(&["ConstOut"]);
    let fb_lint = lint_st(
        "MyFB(IN := InVar, Q => ConstOut, ET => Arr[Idx].Val);",
        Some(&declared),
        Some(&consts),
    );
    assert!(
        fb_lint
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2004" && d.message.contains("ConstOut")),
        "expected CE2004 on FB output write to constant: {:?}",
        fb_lint.diagnostics
    );

    // 4. Dot-preceded block keywords do not break block balance
    let dot_kw_code = "Motor.Case := 1;\nStep.Repeat := 2;\nState.If := TRUE;\nCtrl.While := 3;\n";
    let dot_lint = lint_st(
        dot_kw_code,
        Some(&upper_set(&["Motor", "Step", "State", "Ctrl"])),
        None,
    );
    assert_eq!(
        dot_lint.errors, 0,
        "dot-preceded keywords must not emit CE2003: {:?}",
        dot_lint.diagnostics
    );

    // 5. `$` followed by `\n` in string literal increments line number accurately
    let multiline_str_code = "s := 'line1$\nline2';\nGhostVar := 1;\n";
    let str_lint = lint_st(multiline_str_code, Some(&upper_set(&["s"])), None);
    let ghost = str_lint
        .diagnostics
        .iter()
        .find(|d| d.code == "CE2005" && d.message.contains("GhostVar"))
        .expect("expected GhostVar CE2005");
    assert_eq!(
        ghost.line, 3,
        "expected line 3 after `$\\n` inside string literal, got {}",
        ghost.line
    );

    // 6. Non-ASCII UTF-8 characters advance cleanly by char::len_utf8()
    let (utf8_toks, utf8_diags) = tokenize_st("x := 1; € µ");
    assert!(utf8_diags.is_empty());
    assert!(utf8_toks.iter().any(|t| t.kind == TokenKind::Other('€')));
    assert!(utf8_toks.iter().any(|t| t.kind == TokenKind::Other('µ')));
}

#[test]
fn builtin_conversion_and_bit_functions_suppress_false_ce2005_only_for_calls() {
    assert!(is_builtin_func("UINT_TO_LREAL"));
    assert!(is_builtin_func("DWORD_AS_REAL"));
    assert!(is_builtin_func("TO_DINT"));
    assert!(is_builtin_func("SET_BIT"));
    assert!(is_builtin_func("GET_BIT"));
    assert!(!is_builtin_func("PUMP_TO_TANK"));

    let code = "\
y := UINT_TO_LREAL(x);
r := DWORD_AS_REAL(w);
i := TO_DINT(y);
SET_BIT(w, 3);
b := GET_BIT(w, 2);
";
    let decl = upper_set(&["x", "y", "r", "w", "i", "b"]);
    let lint = lint_st(code, Some(&decl), None);
    assert_eq!(lint.errors, 0);
    assert_eq!(
        lint.warnings, 0,
        "standard conversion/bit calls must not trigger CE2005: {:?}",
        lint.diagnostics
    );

    // Non-call variable ending in `_BIT` must STILL be flagged undeclared.
    let bad_var = lint_st("Fault_Bit := TRUE;", Some(&decl), None);
    assert!(
        bad_var.diagnostics.iter().any(|d| d.code == "CE2005"
            && d.severity == "error"
            && d.message.contains("Fault_Bit")),
        "undeclared variable Fault_Bit must still trigger CE2005 error: {:?}",
        bad_var.diagnostics
    );
}

#[test]
fn validator_isolates_dfb_scope_and_respects_dfb_local_constants() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <FBSource nameOfFBType="FB_Iso" version="0.01">
    <inputParameters>
      <variables name="InVal" typeName="INT"/>
    </inputParameters>
    <outputParameters>
      <variables name="OutVal" typeName="INT"/>
    </outputParameters>
    <privateLocalVariables>
      <variables name="SharedName" typeName="INT"/>
      <variables name="LocalConst" typeName="INT">
        <attribute name="IsConstant" value="-1"/>
      </variables>
    </privateLocalVariables>
    <externalVariables>
      <variables name="GlobalExt" typeName="INT"/>
    </externalVariables>
    <FBProgram name="Main">
      <STSource>
SharedName := InVal;
LocalConst := 5;
OutVal := GlobalOnly + GlobalExt;
      </STSource>
    </FBProgram>
  </FBSource>
  <dataBlock>
    <variables name="GlobalOnly" typeName="INT"/>
    <variables name="GlobalExt" typeName="INT"/>
    <variables name="SharedName" typeName="INT">
      <attribute name="IsConstant" value="-1"/>
    </variables>
    <variables name="IsoInst" typeName="FB_Iso"/>
  </dataBlock>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let report = validate_project(&doc, ValidateOptions::full());

    // 1. Writing to DFB non-constant local `SharedName` must NOT inherit global constant status.
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2004" && d.message.contains("SharedName")),
        "global constant SharedName leaked into DFB local scope: {:?}",
        report.diagnostics
    );

    // 2. Writing to DFB local constant `LocalConst` MUST emit CE2004.
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2004" && d.message.contains("LocalConst")),
        "expected CE2004 for DFB local constant LocalConst: {:?}",
        report.diagnostics
    );

    // 3. Referencing undeclared global `GlobalOnly` inside DFB MUST emit CE2005.
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2005" && d.message.contains("GlobalOnly")),
        "expected CE2005 for leaked global GlobalOnly inside DFB: {:?}",
        report.diagnostics
    );

    // 4. Referencing declared external `GlobalExt` inside DFB must NOT emit CE2005.
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2005" && d.message.contains("GlobalExt")),
        "declared VAR_EXTERNAL GlobalExt must be in DFB scope: {:?}",
        report.diagnostics
    );
}

#[test]
fn validator_lints_sfc_st_parts_and_includes_sfc_steps_in_scope() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <dataBlock>
    <variables name="StartCmd" typeName="BOOL"/>
    <variables name="RunOut" typeName="BOOL"/>
    <variables name="MaxConst" typeName="INT">
      <attribute name="IsConstant" value="-1"/>
    </variables>
  </dataBlock>
  <logicConf>
    <resource resName="M580">
      <taskDesc task="MAST" taskType="cyclic">
        <sectionDesc name="MainSFC"/>
      </taskDesc>
    </resource>
  </logicConf>
  <SFCProgram>
    <identProgram name="MainSFC" type="section" task="MAST"/>
    <chartSource>
      <step stepName="Step_Init"/>
      <step stepName="Step_Run"/>
    </chartSource>
    <transitionSource name="Tr_Start">
      <STSource>Tr_Start := Step_Init.X AND StartCmd AND (Step_Init.T &gt; T#5s);</STSource>
    </transitionSource>
    <actionSource name="Act_Run">
      <STSource>
RunOut := Step_Run.X;
MaxConst := 42;
GhostSfcVar := 1;
      </STSource>
    </actionSource>
  </SFCProgram>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let report = validate_project(&doc, ValidateOptions::full());

    // Step_Init / Step_Run must be in scope (no CE2005 for them).
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("Step_Init") || d.message.contains("Step_Run")),
        "SFC step names must be in scope: {:?}",
        report.diagnostics
    );

    // ST code inside SFC action must be linted for CE2004 and CE2005.
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "CE2004" && d.location.contains("MainSFC/action[Act_Run]")),
        "expected CE2004 in SFC action ST code: {:?}",
        report.diagnostics
    );
    assert!(
        report.diagnostics.iter().any(|d| d.code == "CE2005"
            && d.location.contains("MainSFC/action[Act_Run]")
            && d.message.contains("GhostSfcVar")),
        "expected CE2005 for GhostSfcVar in SFC action ST code: {:?}",
        report.diagnostics
    );
}

#[test]
fn validator_checks_array_element_types_ioddts_ddt_fields_and_dfb_params() {
    assert!(is_ioddt_type("T_ANA_IN_BMX"));
    assert!(is_ioddt_type("T_DIS_IN_STD"));
    assert!(is_ioddt_type("T_COM_ETH"));
    assert!(is_ioddt_type("T_M_CPT_STD"));
    assert!(is_ioddt_type("T_GEN_MOD"));
    assert!(!is_ioddt_type("T_Missing"));
    assert!(!is_ioddt_type("T_Pump"));

    assert!(is_builtin_type("ARRAY[0..5] OF INT"));
    assert!(!is_builtin_type("ARRAY[0..5] OF FakeType"));
    assert!(!is_builtin_type("T_Missing"));

    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <DDTSource DDTName="T_Valid" version="0.01">
    <structure>
      <variables name="OkField" typeName="INT"/>
    </structure>
  </DDTSource>
  <DDTSource DDTName="T_BadDdt" version="0.01">
    <structure>
      <variables name="BadField" typeName="NoSuchFieldType"/>
    </structure>
  </DDTSource>
  <FBSource nameOfFBType="FB_BadParams" version="0.01">
    <inputParameters>
      <variables name="BadIn" typeName="NoSuchParamType"/>
    </inputParameters>
    <FBProgram name="Main">
      <STSource></STSource>
    </FBProgram>
  </FBSource>
  <dataBlock>
    <variables name="GoodIo" typeName="T_ANA_IN_BMX"/>
    <variables name="GoodArr" typeName="ARRAY[0..5] OF T_Valid"/>
    <variables name="BadArr" typeName="ARRAY[0..5] OF FakeType"/>
    <variables name="BadNestedArr" typeName="ARRAY[0..1] OF ARRAY[0..2] OF FakeNested"/>
    <variables name="BadUserT" typeName="T_Missing"/>
  </dataBlock>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let report = validate_project(&doc, ValidateOptions::full());
    let ce1020_locs: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.code == "CE1020")
        .map(|d| d.location.as_str())
        .collect();

    assert!(
        !ce1020_locs.contains(&"Variable:GoodIo"),
        "valid IODDT T_ANA_IN_BMX must not emit CE1020: {ce1020_locs:?}"
    );
    assert!(
        !ce1020_locs.contains(&"Variable:GoodArr"),
        "valid array of declared DDT must not emit CE1020: {ce1020_locs:?}"
    );
    assert!(
        ce1020_locs.contains(&"Variable:BadArr"),
        "ARRAY OF FakeType must emit CE1020: {ce1020_locs:?}"
    );
    assert!(
        ce1020_locs.contains(&"Variable:BadNestedArr"),
        "nested ARRAY OF FakeNested must emit CE1020: {ce1020_locs:?}"
    );
    assert!(
        ce1020_locs.contains(&"Variable:BadUserT"),
        "undeclared T_Missing must emit CE1020: {ce1020_locs:?}"
    );
    assert!(
        ce1020_locs.contains(&"DDT:T_BadDdt.BadField"),
        "DDT field with unknown type must emit CE1020: {ce1020_locs:?}"
    );
    assert!(
        ce1020_locs.contains(&"DFB:FB_BadParams.BadIn"),
        "DFB parameter with unknown type must emit CE1020: {ce1020_locs:?}"
    );
}

#[test]
fn validator_detects_mw_interval_overlaps_for_arrays_strings_and_ddts() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <DDTSource DDTName="T_Pump" version="0.01">
    <structure>
      <variables name="Run" typeName="BOOL"/>
      <variables name="Speed" typeName="REAL"/>
    </structure>
  </DDTSource>
  <dataBlock>
    <variables name="Arr1" typeName="ARRAY[0..9] OF INT" topologicalAddress="%MW100"/>
    <variables name="ArrHit" typeName="INT" topologicalAddress="%MW105"/>
    <variables name="ArrClean" typeName="INT" topologicalAddress="%MW110"/>
    <variables name="Str1" typeName="STRING[20]" topologicalAddress="%MW200"/>
    <variables name="StrHit" typeName="INT" topologicalAddress="%MW209"/>
    <variables name="StrClean" typeName="INT" topologicalAddress="%MW210"/>
    <variables name="Pump1" typeName="T_Pump" topologicalAddress="%MW300"/>
    <variables name="PumpHit" typeName="INT" topologicalAddress="%MW302"/>
    <variables name="PumpClean" typeName="INT" topologicalAddress="%MW303"/>
  </dataBlock>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let report = validate_project(&doc, ValidateOptions::full());
    let ce1032: Vec<&ValidationDiagnostic> = report
        .diagnostics
        .iter()
        .filter(|d| d.code == "CE1032")
        .collect();

    assert!(
        ce1032.iter().any(|d| d.location == "Memory:%MW105"),
        "expected ARRAY[0..9] OF INT overlap at %MW105: {ce1032:?}"
    );
    assert!(
        ce1032.iter().any(|d| d.location == "Memory:%MW209"),
        "expected STRING[20] overlap at %MW209: {ce1032:?}"
    );
    assert!(
        ce1032.iter().any(|d| d.location == "Memory:%MW302"),
        "expected DDT T_Pump overlap at %MW302: {ce1032:?}"
    );
    assert!(
        !ce1032.iter().any(|d| d.message.contains("ArrClean")
            || d.message.contains("StrClean")
            || d.message.contains("PumpClean")),
        "adjacent non-overlapping variables must not be flagged: {ce1032:?}"
    );
}

#[test]
fn diff_validations_ignores_line_shifts_and_tracks_multiset_counts() {
    let mk_diag = |loc: &str, msg: &str| ValidationDiagnostic {
        code: "CE2005".into(),
        severity: "error".into(),
        category: "st_lint".into(),
        location: loc.into(),
        message: msg.into(),
        hint: None,
    };
    let mk_report = |diagnostics: Vec<ValidationDiagnostic>| ValidationReport {
        ok: diagnostics.is_empty(),
        errors: diagnostics.len(),
        warnings: 0,
        infos: 0,
        diagnostics,
    };

    // Shifting a pre-existing error from line 5 to line 8 is NOT a regression.
    let before = mk_report(vec![mk_diag("Section:Main:5", "Undeclared variable `Foo`")]);
    let after = mk_report(vec![mk_diag("Section:Main:8", "Undeclared variable `Foo`")]);
    let diff = diff_validations(&before, &after);
    assert!(
        !diff.regression,
        "line shift must not cause regression: {diff:?}"
    );
    assert!(diff.added.is_empty());
    assert!(diff.resolved.is_empty());
    assert_eq!(diff.unchanged_count, 1);

    // Adding a second identical error in the same section IS a regression.
    let after_dup = mk_report(vec![
        mk_diag("Section:Main:8", "Undeclared variable `Foo`"),
        mk_diag("Section:Main:12", "Undeclared variable `Foo`"),
    ]);
    let diff_dup = diff_validations(&before, &after_dup);
    assert!(diff_dup.regression);
    assert_eq!(diff_dup.added.len(), 1);
    assert_eq!(diff_dup.unchanged_count, 1);

    // Resolving one of two identical errors reports 1 resolved and no regression.
    let diff_res = diff_validations(&after_dup, &after);
    assert!(!diff_res.regression);
    assert!(diff_res.added.is_empty());
    assert_eq!(diff_res.resolved.len(), 1);
    assert_eq!(diff_res.unchanged_count, 1);
}

#[test]
fn xref_il_scanner_classifies_stores_as_writes_and_skips_jump_labels() {
    let il_code = "\
(* Motor IL logic *)
StartLabel:
    LD   StartBtn
    OR   MotorRun
    ANDN StopBtn
    ST   MotorRun
    JMPC EndLabel
    S    AlarmFlag
    R    ReadyFlag
    CAL  MyTimer(IN := MotorRun, PT := T#5s, Q => DoneFlag)
    ST   Arr[Idx].Val
EndLabel:
    RET
";
    let uses = extract_il_uses(il_code);
    assert!(
        !uses
            .iter()
            .any(|u| u.root == "StartLabel" || u.root == "EndLabel")
    );
    assert!(uses.iter().any(|u| u.root == "MotorRun" && u.is_write));
    assert!(uses.iter().any(|u| u.root == "AlarmFlag" && u.is_write));
    assert!(uses.iter().any(|u| u.root == "ReadyFlag" && u.is_write));
    assert!(uses.iter().any(|u| u.root == "DoneFlag" && u.is_write));
    assert!(uses.iter().any(|u| u.root == "Arr" && u.is_write));
    assert!(uses.iter().any(|u| u.root == "Idx" && !u.is_write));
    assert!(uses.iter().any(|u| u.root == "MyTimer" && u.is_call));
    assert!(!uses.iter().any(|u| u.root == "Val"));

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <dataBlock>
    <variables name="StartBtn" typeName="BOOL"/>
    <variables name="StopBtn" typeName="BOOL"/>
    <variables name="MotorRun" typeName="BOOL"/>
    <variables name="AlarmFlag" typeName="BOOL"/>
    <variables name="ReadyFlag" typeName="BOOL"/>
    <variables name="DoneFlag" typeName="BOOL"/>
    <variables name="MyTimer" typeName="TON"/>
    <variables name="Arr" typeName="ARRAY[0..3] OF INT"/>
    <variables name="Idx" typeName="INT"/>
  </dataBlock>
  <program>
    <identProgram name="MotorIL" type="section" task="MAST"/>
    <ILSource>{il_code}</ILSource>
  </program>
</FEFExchangeFile>"#
    );
    let doc = parse_xml(&xml).unwrap();
    let xref = build_cross_references(&doc);
    assert_eq!(
        xref.broken_count, 0,
        "IL labels/opcodes must not emit broken refs: {:?}",
        xref.broken
    );
    assert!(
        xref.unused.is_empty(),
        "all IL vars should be used: {:?}",
        xref.unused
    );

    let find_ref = |name: &str| {
        xref.references
            .iter()
            .find(|r| r.variable == name)
            .unwrap_or_else(|| panic!("missing xref for {name}"))
    };
    assert_eq!(find_ref("MotorRun").writes, 1);
    assert_eq!(find_ref("AlarmFlag").writes, 1);
    assert_eq!(find_ref("ReadyFlag").writes, 1);
    assert_eq!(find_ref("DoneFlag").writes, 1);
    assert_eq!(find_ref("Arr").writes, 1);
    assert_eq!(find_ref("Idx").reads, 1);
    assert_eq!(find_ref("StartBtn").writes, 0);
}

#[test]
fn xref_parses_fbd_ld_anim_screen_expressions_and_task_activation_conditions() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <dataBlock>
    <variables name="InArr" typeName="ARRAY[0..3] OF INT"/>
    <variables name="InIdx" typeName="INT"/>
    <variables name="Flag" typeName="BOOL"/>
    <variables name="OutArr" typeName="ARRAY[0..3] OF INT"/>
    <variables name="OutIdx" typeName="INT"/>
    <variables name="ContactFlag" typeName="BOOL"/>
    <variables name="CoilArr" typeName="ARRAY[0..3] OF BOOL"/>
    <variables name="CoilIdx" typeName="INT"/>
    <variables name="AnimArr" typeName="ARRAY[0..3] OF INT"/>
    <variables name="AnimIdx" typeName="INT"/>
    <variables name="PilotArr" typeName="ARRAY[0..3] OF BOOL"/>
    <variables name="PilotIdx" typeName="INT"/>
    <variables name="ScreenFlag" typeName="BOOL"/>
    <variables name="EnableSecFlag" typeName="BOOL"/>
  </dataBlock>
  <logicConf>
    <resource resName="M580">
      <taskDesc task="MAST" taskType="cyclic">
        <sectionDesc name="FbdSec" activationCondition="EnableSecFlag"/>
        <sectionDesc name="LdSec"/>
      </taskDesc>
    </resource>
  </logicConf>
  <program>
    <identProgram name="FbdSec" type="section" task="MAST"/>
    <FBDSource nbRows="24" nbColumns="36">
      <networkFBD>
        <FFBBlock instanceName=".1" typeName="ADD">
          <descriptionFFB execAfter="">
            <inputVariable invertedPin="0" formalParameter="IN1" effectiveParameter="InArr[InIdx]"/>
            <inputVariable invertedPin="0" formalParameter="IN2" effectiveParameter="INT#5"/>
            <inputVariable invertedPin="0" formalParameter="IN3" effectiveParameter="REAL#1.0"/>
            <inputVariable invertedPin="0" formalParameter="EN" effectiveParameter="NOT Flag"/>
            <outputVariable invertedPin="0" formalParameter="OUT" effectiveParameter="OutArr[OutIdx].Field"/>
          </descriptionFFB>
        </FFBBlock>
      </networkFBD>
    </FBDSource>
  </program>
  <program>
    <identProgram name="LdSec" type="section" task="MAST"/>
    <LDSource nbColumns="11">
      <networkLD>
        <typeLine>
          <contact typeContact="openContact" contactVariableName="NOT ContactFlag"/>
          <coil typeCoil="coil" coilVariableName="CoilArr[CoilIdx]"/>
        </typeLine>
      </networkLD>
    </LDSource>
  </program>
  <animationTable name="AT_Test">
    <elementDescription name="AnimArr[AnimIdx]" typeName="INT"/>
  </animationTable>
  <IOScreen version="V1.0">
    <screen name="Scr1" screenX="800" screenY="600">
      <object objectID="9" description="10 10 100 50 0|Btn|">
        <varPilot name="PilotArr[PilotIdx]" typeName="BOOL"/>
      </object>
      <object objectID="10" description="120 10 200 50 0|Lamp|">
        <varAnim name="NOT ScreenFlag" typeName="BOOL"/>
      </object>
    </screen>
  </IOScreen>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let xref = build_cross_references(&doc);
    assert_eq!(
        xref.broken_count, 0,
        "NOT, INT#5, REAL#1.0, .Field must not produce broken refs: {:?}",
        xref.broken
    );
    assert!(
        xref.unused.is_empty(),
        "all array bases, index vars, and activationCondition vars must be referenced: {:?}",
        xref.unused
    );

    let find_ref = |name: &str| {
        xref.references
            .iter()
            .find(|r| r.variable == name)
            .unwrap_or_else(|| panic!("missing xref for {name}"))
    };
    assert_eq!(find_ref("OutArr").writes, 1);
    assert_eq!(find_ref("OutIdx").reads, 1);
    assert_eq!(find_ref("OutIdx").writes, 0);
    assert_eq!(find_ref("CoilArr").writes, 1);
    assert_eq!(find_ref("CoilIdx").reads, 1);
    assert_eq!(find_ref("PilotArr").writes, 1);
    assert_eq!(find_ref("PilotIdx").writes, 0);
    assert!(
        find_ref("EnableSecFlag")
            .sites
            .iter()
            .any(|s| s.container_kind == "task" && s.container == "MAST/FbdSec")
    );
}

#[test]
fn xref_resolves_dfb_external_vars_and_unused_audit_recurses_sfc_and_dfb_sections() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FEFExchangeFile>
  <FBSource nameOfFBType="FB_UsedInSfc" version="0.01">
    <inputParameters>
      <variables name="In1" typeName="BOOL"/>
    </inputParameters>
    <FBProgram name="Main">
      <STSource></STSource>
    </FBProgram>
  </FBSource>
  <FBSource nameOfFBType="FB_UsedInDfb" version="0.01">
    <inputParameters>
      <variables name="In1" typeName="BOOL"/>
    </inputParameters>
    <FBProgram name="Main">
      <STSource></STSource>
    </FBProgram>
  </FBSource>
  <FBSource nameOfFBType="FB_TrulyUnused" version="0.01">
    <FBProgram name="Main">
      <STSource></STSource>
    </FBProgram>
  </FBSource>
  <FBSource nameOfFBType="FB_Outer" version="0.01">
    <privateLocalVariables>
      <variables name="ShadowedGlobal" typeName="BOOL"/>
    </privateLocalVariables>
    <externalVariables>
      <variables name="ExtGlobal" typeName="BOOL"/>
    </externalVariables>
    <FBProgram name="LogicST">
      <STSource>ExtGlobal := ShadowedGlobal;</STSource>
    </FBProgram>
    <FBProgram name="LogicFBD">
      <FBDSource nbRows="24" nbColumns="36">
        <networkFBD>
          <FFBBlock instanceName=".1" typeName="FB_UsedInDfb">
            <descriptionFFB execAfter="">
              <inputVariable invertedPin="0" formalParameter="In1" effectiveParameter="ShadowedGlobal"/>
            </descriptionFFB>
          </FFBBlock>
        </networkFBD>
      </FBDSource>
    </FBProgram>
  </FBSource>
  <dataBlock>
    <variables name="ExtGlobal" typeName="BOOL"/>
    <variables name="ShadowedGlobal" typeName="BOOL"/>
    <variables name="OuterInst" typeName="FB_Outer"/>
  </dataBlock>
  <SFCProgram>
    <identProgram name="MainSFC" type="section" task="MAST"/>
    <chartSource>
      <step stepName="Step0"/>
    </chartSource>
    <actionSource name="ActFbd">
      <FBDSource nbRows="24" nbColumns="36">
        <networkFBD>
          <FFBBlock instanceName=".1" typeName="FB_UsedInSfc">
            <descriptionFFB execAfter="">
              <inputVariable invertedPin="0" formalParameter="In1" effectiveParameter="ExtGlobal"/>
            </descriptionFFB>
          </FFBBlock>
        </networkFBD>
      </FBDSource>
    </actionSource>
  </SFCProgram>
  <program>
    <identProgram name="CallOuter" type="section" task="MAST"/>
    <STSource>OuterInst();</STSource>
  </program>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let xref = build_cross_references(&doc);

    // ExtGlobal is used via VAR_EXTERNAL in FB_Outer (write) and in SFC FBD (read).
    assert!(
        !xref.unused.contains(&"ExtGlobal".to_owned()),
        "global referenced via DFB VAR_EXTERNAL must not be unused: {:?}",
        xref.unused
    );
    let ext_ref = xref
        .references
        .iter()
        .find(|r| r.variable == "ExtGlobal")
        .unwrap();
    assert!(
        ext_ref.sites.iter().any(|s| s.container_kind == "dfb"
            && s.container == "FB_Outer.LogicST"
            && s.role == "write"),
        "expected DFB write site on global ExtGlobal: {:?}",
        ext_ref.sites
    );

    // ShadowedGlobal is only a private local inside FB_Outer, so the global variable IS unused.
    assert!(
        xref.unused.contains(&"ShadowedGlobal".to_owned()),
        "global shadowed only by DFB private local must remain unused: {:?}",
        xref.unused
    );

    // unused_audit must recurse into SFC parts and DFB sections when checking DFB usage.
    let audit = unused_audit(&doc);
    assert!(
        !audit.unused_dfbs.contains(&"FB_UsedInSfc".to_owned()),
        "DFB called in SFC action FBD must not be flagged unused: {:?}",
        audit.unused_dfbs
    );
    assert!(
        !audit.unused_dfbs.contains(&"FB_UsedInDfb".to_owned()),
        "DFB called inside another DFB section must not be flagged unused: {:?}",
        audit.unused_dfbs
    );
    assert!(
        audit.unused_dfbs.contains(&"FB_TrulyUnused".to_owned()),
        "truly unused DFB must be flagged unused: {:?}",
        audit.unused_dfbs
    );
}

/// `ce_xef_st_lint` and `ce_xef_validate` must give the same verdict on the same code.
#[test]
fn st_lint_and_validate_agree_on_sfc_steps_actions_and_dfbs() {
    let xml = r#"<FEFExchangeFile>
  <SFCProgram>
    <identProgram name="Chart" type="section" task="MAST"/>
    <chartSource><networkSFC><step stepName="S_Run"/></networkSFC></chartSource>
    <transitionSource name="Tr_1"><STSource>Tr_1 := S_Run.x AND NoSuchA;</STSource></transitionSource>
    <actionSource name="Act_1"><STSource>PUMP := NoSuchB;</STSource></actionSource>
  </SFCProgram>
  <program>
    <identProgram name="Out" type="section" task="MAST"/>
    <STSource>PUMP := S_Run.x;
LIMIT_K := 3;</STSource>
  </program>
  <dataBlock>
    <variables name="PUMP" typeName="BOOL"/>
    <variables name="LIMIT_K" typeName="INT"><attribute name="IsConstant" value="-1"/></variables>
  </dataBlock>
</FEFExchangeFile>"#;
    let doc = parse_xml(xml).unwrap();
    let validated: Vec<String> = validate_project(&doc, ValidateOptions::full())
        .diagnostics
        .into_iter()
        .filter(|d| d.category == "st_lint")
        .map(|d| format!("{} {}", d.location, d.message))
        .collect();
    let out = lint_project_st(Some(&doc), None, None, false, 0, 100).unwrap();
    let mut linted = Vec::new();
    for report in out["reports"].as_array().unwrap() {
        for d in report["result"]["diagnostics"].as_array().unwrap() {
            linted.push(format!(
                "Section:{}:{} {}",
                report["container"].as_str().unwrap(),
                d["line"],
                d["message"].as_str().unwrap()
            ));
        }
    }
    assert_eq!(validated, linted);
    assert_eq!(linted.len(), 3, "{linted:?}");
    assert!(!linted.iter().any(|d| d.contains("S_Run")), "{linted:?}");
    // Asking for one section includes its actions and transitions.
    let one = lint_project_st(Some(&doc), Some("chart"), None, true, 0, 100).unwrap();
    assert_eq!(one["sections_checked"], 2);
}
