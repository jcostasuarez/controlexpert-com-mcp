use controlexpert_com_mcp::xef::query::{XefCrossRefParams, XefSectionsParams, XefVariablesParams};
use controlexpert_com_mcp::{
    catalog::{Catalog, SearchOptions},
    config::{Config, ToolProfile},
    error::ErrorCode,
    policy::ExecutionPolicy,
    prompts, resources,
    server::{RMCP_SDK_VERSION, Server},
    suggest::suggest_similar,
    tools::{
        DEFAULT_MAX_RESPONSE_BYTES, INLINE_TEXT_JSON_THRESHOLD, MIN_MAX_RESPONSE_BYTES,
        enforce_response_budget, parse_max_response_bytes,
    },
    versions::Profile,
    xef::{parse::parse_xml, query},
};
use rmcp::{
    ServerHandler,
    model::{GetPromptRequestParams, JsonObject},
};
use serde_json::{Map, Value, json};
use std::{collections::HashSet, path::Path};

fn load_catalog() -> Catalog {
    Catalog::load(Profile::select("15.1").unwrap()).unwrap()
}

fn assert_uniform_pagination(val: &Value, expected_total: usize, offset: usize, limit: usize) {
    let returned = val["returned"]
        .as_u64()
        .expect("missing numeric `returned`") as usize;
    assert_eq!(val["total"].as_u64(), Some(expected_total as u64));
    assert_eq!(val["offset"].as_u64(), Some(offset as u64));
    assert_eq!(val["limit"].as_u64(), Some(limit as u64));
    let expected_truncated = offset + returned < expected_total;
    assert_eq!(val["truncated"].as_bool(), Some(expected_truncated));
    if expected_truncated {
        assert_eq!(
            val["next_offset"].as_u64(),
            Some((offset + returned) as u64)
        );
    } else {
        assert!(val["next_offset"].is_null());
    }
}

/// Extracts concrete `ce_<word>` tool identifiers from text, skipping wildcard globs like `ce_xef_*`.
fn extract_ce_tool_mentions(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"ce_"
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            let mut end = i + 3;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            // Skip glob patterns like `ce_xef_*` or `ce_project_*`
            if end < bytes.len() && bytes[end] == b'*' {
                i = end + 1;
                continue;
            }
            let token = &text[start..end];
            // Skip environment variables (`CE_MCP_*` is uppercase, so already excluded)
            if token.len() > 3 {
                found.push(token.to_owned());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    found
}

fn sample_rich_xef() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-10-18-12:00:00" content="Project source file"/>
  <contentHeader name="ErgonomicsDemo" version="1.0.0"/>
  <DDTSource DDTName="T_Motor" version="0.01">
    <structure><variables name="Run" typeName="BOOL"/></structure>
  </DDTSource>
  <DDTSource DDTName="T_Valve" version="0.01">
    <structure><variables name="Open" typeName="BOOL"/></structure>
  </DDTSource>
  <DDTSource DDTName="T_Tank" version="0.01">
    <structure><variables name="Level" typeName="REAL"/></structure>
  </DDTSource>
  <FBSource nameOfFBType="FB_Motor" version="0.01">
    <inputParameters><variables name="Cmd" typeName="BOOL"/></inputParameters>
    <outputParameters><variables name="Out" typeName="BOOL"/></outputParameters>
    <FBProgram name="Main"><STSource>Out := Cmd;</STSource></FBProgram>
  </FBSource>
  <FBSource nameOfFBType="FB_Valve" version="0.01">
    <inputParameters><variables name="Cmd" typeName="BOOL"/></inputParameters>
    <outputParameters><variables name="Out" typeName="BOOL"/></outputParameters>
    <FBProgram name="Main"><STSource>Out := Cmd;</STSource></FBProgram>
  </FBSource>
  <FBSource nameOfFBType="FB_Pump" version="0.01">
    <inputParameters><variables name="Cmd" typeName="BOOL"/></inputParameters>
    <outputParameters><variables name="Out" typeName="BOOL"/></outputParameters>
    <FBProgram name="Main"><STSource>Out := Cmd;</STSource></FBProgram>
  </FBSource>
  <dataBlock>
    <variables name="VarA" typeName="BOOL" topologicalAddress="%M1"/>
    <variables name="VarB" typeName="BOOL" topologicalAddress="%M2"/>
    <variables name="VarC" typeName="INT" topologicalAddress="%MW10"/>
    <variables name="Unused1" typeName="BOOL"/>
    <variables name="Unused2" typeName="BOOL"/>
    <variables name="Unused3" typeName="BOOL"/>
  </dataBlock>
  <logicConf>
    <resource resName="M580" resIdent="BMEP582040">
      <taskDesc task="MAST" taskType="cyclic" valueType="50" maxExecTime="250">
        <sectionDesc name="Sec1"/>
        <sectionDesc name="Sec2"/>
        <sectionDesc name="Sec3"/>
      </taskDesc>
    </resource>
  </logicConf>
  <program>
    <identProgram name="Sec1" type="section" task="MAST"/>
    <STSource>VarA := Missing1;
VarB := Missing2;</STSource>
  </program>
  <program>
    <identProgram name="Sec2" type="section" task="MAST"/>
    <STSource>VarB := VarA;
VarC := Missing3;</STSource>
  </program>
  <program>
    <identProgram name="Sec3" type="section" task="MAST"/>
    <STSource>VarA := TRUE;</STSource>
  </program>
  <IOScreen version="V1.0">
    <screen name="Screen1" screenX="320" screenY="200">
      <object objectID="9" description="10 10 100 40 0|S1|"><varPilot name="VarA" typeName="BOOL"/></object>
    </screen>
    <screen name="Screen2" screenX="320" screenY="200">
      <object objectID="9" description="10 10 100 40 0|S2|"><varPilot name="VarB" typeName="BOOL"/></object>
    </screen>
    <screen name="Screen3" screenX="320" screenY="200">
      <object objectID="9" description="10 10 100 40 0|S3|"><varPilot name="VarC" typeName="INT"/></object>
    </screen>
  </IOScreen>
</FEFExchangeFile>"#
        .to_owned()
}

#[test]
fn ranked_api_search_excludes_null_ranks_exact_first_filters_events_and_annotates_policy() {
    let cat = load_catalog();

    // 1. Searching for "null" must NOT match operations whose JSON description is `null`.
    let null_res = cat.search("null", None, 0, 100);
    assert_eq!(
        null_res["total"].as_u64().unwrap(),
        0,
        "JSON null descriptions must not match literal 'null': {null_res}"
    );
    assert_uniform_pagination(&null_res, 0, 0, 100);

    // Also verify ce_catalog_list precomputed index excludes JSON `null` literals.
    let list_null = cat.list_section("interfaces", "null", 0, 100);
    assert_eq!(
        list_null["total"].as_u64().unwrap(),
        0,
        "ce_catalog_list must not match JSON null literals: {list_null}"
    );

    // 2. Exact member name ranks ahead of prefix and substring matches.
    let build = cat.search("Build", None, 0, 20);
    let build_items = build["items"].as_array().unwrap();
    assert!(!build_items.is_empty());
    let top_id = build_items[0]["id"].as_str().unwrap();
    assert!(
        top_id.ends_with(".Build:method"),
        "expected exact member `Build` ranked first, got {top_id}"
    );
    // BuildAll (prefix) should rank ahead of InfoBuildState (substring).
    let pos_build_all = build_items
        .iter()
        .position(|i| i["id"].as_str().unwrap().ends_with(".BuildAll:method"))
        .expect("BuildAll should be in top results");
    let pos_info_build = build_items
        .iter()
        .position(|i| i["id"].as_str().unwrap().ends_with(".InfoBuildState:get"));
    if let Some(info_pos) = pos_info_build {
        assert!(
            pos_build_all < info_pos,
            "prefix BuildAll ({pos_build_all}) must rank ahead of substring InfoBuildState ({info_pos})"
        );
    }

    // Exact match for BuildAll puts BuildAll first.
    let build_all = cat.search("BuildAll", None, 0, 5);
    assert!(
        build_all["items"][0]["id"]
            .as_str()
            .unwrap()
            .ends_with(".BuildAll:method")
    );

    // 3. invocable_only defaults to true (excluding all 54 COM event ops); opting out includes them.
    let invocable_events = cat.search_with_options(
        &SearchOptions {
            query: "",
            interface: None,
            category: None,
            kind: Some("event"),
            invocable_only: true,
            include_restricted: true,
            offset: 0,
            limit: 100,
        },
        ExecutionPolicy::default(),
    );
    assert_eq!(invocable_events["total"].as_u64(), Some(0));

    let all_events = cat.search_with_options(
        &SearchOptions {
            query: "",
            interface: None,
            category: None,
            kind: Some("event"),
            invocable_only: false,
            include_restricted: true,
            offset: 0,
            limit: 100,
        },
        ExecutionPolicy::default(),
    );
    assert_eq!(all_events["total"].as_u64(), Some(54));

    // 4. Every item carries `policy: { restriction, allowed }`, and `include_restricted: false` respects live policy.
    let build_item = &build_all["items"][0];
    assert_eq!(build_item["policy"]["restriction"], "build");
    assert_eq!(build_item["policy"]["allowed"], false);

    let without_restricted = cat.search_with_options(
        &SearchOptions {
            query: "BuildAll",
            interface: Some("UnityProServer.IProject"),
            category: None,
            kind: None,
            invocable_only: true,
            include_restricted: false,
            offset: 0,
            limit: 20,
        },
        ExecutionPolicy::default(),
    );
    assert_eq!(without_restricted["total"].as_u64(), Some(0));

    let unlocked_build = ExecutionPolicy {
        allow_build: true,
        ..ExecutionPolicy::default()
    };
    let with_unlocked = cat.search_with_options(
        &SearchOptions {
            query: "BuildAll",
            interface: Some("UnityProServer.IProject"),
            category: None,
            kind: None,
            invocable_only: true,
            include_restricted: false,
            offset: 0,
            limit: 20,
        },
        unlocked_build,
    );
    assert!(with_unlocked["total"].as_u64().unwrap() >= 1);
    assert_eq!(with_unlocked["items"][0]["policy"]["restriction"], "build");
    assert_eq!(with_unlocked["items"][0]["policy"]["allowed"], true);

    // 5. Category filter works and uniform pagination fields are present.
    let security_only = cat.search_with_options(
        &SearchOptions {
            query: "",
            interface: None,
            category: Some("security"),
            kind: Some("method"),
            invocable_only: true,
            include_restricted: true,
            offset: 0,
            limit: 5,
        },
        ExecutionPolicy::default(),
    );
    let sec_total = security_only["total"].as_u64().unwrap() as usize;
    assert!(sec_total > 5);
    assert_uniform_pagination(&security_only, sec_total, 0, 5);
    for item in security_only["items"].as_array().unwrap() {
        assert_eq!(item["category"], "security");
        assert_eq!(item["kind"], "method");
        assert_eq!(item["policy"]["restriction"], "security_admin");
        assert_eq!(item["policy"]["allowed"], false);
    }

    // 6. ce_catalog_list uniform pagination.
    let libs_p1 = cat.list_section("libraries", "", 0, 10);
    assert_uniform_pagination(&libs_p1, 17, 0, 10);
    let libs_p2 = cat.list_section("libraries", "", 10, 10);
    assert_uniform_pagination(&libs_p2, 17, 10, 10);
}

#[test]
fn uniform_pagination_sections_tasks_dedup_and_cached_xref_reuse() {
    let doc = parse_xml(&sample_rich_xef()).unwrap();

    // ce_xef_variables pagination
    let vars_p1 = query::query_variables(
        &doc,
        &XefVariablesParams {
            path: r"C:\demo.xef".into(),
            text: None,
            type_name: None,
            address: None,
            has_address: None,
            is_constant: None,
            offset: 0,
            limit: Some(2),
        },
        2,
        false,
    );
    assert_uniform_pagination(&vars_p1, 6, 0, 2);
    assert_eq!(vars_p1["next_offset"], 2);

    // ce_xef_sections pagination: `tasks` included ONLY on offset == 0
    let secs_p1 = query::query_sections(
        &doc,
        &XefSectionsParams {
            path: r"C:\demo.xef".into(),
            task: None,
            language: None,
            text: None,
            offset: 0,
            limit: Some(2),
        },
        2,
    );
    assert_uniform_pagination(&secs_p1, 3, 0, 2);
    assert!(secs_p1.get("tasks").is_some());
    let secs_p2 = query::query_sections(
        &doc,
        &XefSectionsParams {
            path: r"C:\demo.xef".into(),
            task: None,
            language: None,
            text: None,
            offset: 2,
            limit: Some(2),
        },
        2,
    );
    assert_uniform_pagination(&secs_p2, 3, 2, 2);
    assert!(
        secs_p2.get("tasks").is_none(),
        "tasks array must not be repeated on subsequent pages: {secs_p2}"
    );

    // ce_xef_ddts pagination
    let ddts_p1 = query::query_ddts(&doc, None, 0, 2);
    assert_uniform_pagination(&ddts_p1, 3, 0, 2);
    let ddts_p2 = query::query_ddts(&doc, None, 2, 2);
    assert_uniform_pagination(&ddts_p2, 3, 2, 2);

    // ce_xef_dfbs pagination
    let dfbs_p1 = query::query_dfbs(&doc, None, false, 0, 2);
    assert_uniform_pagination(&dfbs_p1, 3, 0, 2);
    let dfbs_p2 = query::query_dfbs(&doc, None, false, 2, 2);
    assert_uniform_pagination(&dfbs_p2, 3, 2, 2);

    // ce_xef_st_lint pagination (include_clean = true covers 3 sections + 3 DFB ST sections = 6)
    let lint_p1 = query::lint_project_st(Some(&doc), None, None, true, 0, 2).unwrap();
    assert_uniform_pagination(&lint_p1, 6, 0, 2);
    let lint_p3 = query::lint_project_st(Some(&doc), None, None, true, 4, 2).unwrap();
    assert_uniform_pagination(&lint_p3, 6, 4, 2);

    // ce_xef_cross_references (default, only_unused, only_broken)
    let xref_default_p1 = query::query_cross_references(
        &doc,
        &XefCrossRefParams {
            path: r"C:\demo.xef".into(),
            variable: None,
            only_unused: false,
            only_broken: false,
            offset: 0,
            limit: Some(2),
        },
        2,
    );
    assert_uniform_pagination(&xref_default_p1, 3, 0, 2);
    assert_eq!(xref_default_p1["broken"].as_array().unwrap().len(), 2);
    assert_eq!(xref_default_p1["broken_truncated"], true);

    let xref_default_p2 = query::query_cross_references(
        &doc,
        &XefCrossRefParams {
            path: r"C:\demo.xef".into(),
            variable: None,
            only_unused: false,
            only_broken: false,
            offset: 2,
            limit: Some(2),
        },
        2,
    );
    assert_uniform_pagination(&xref_default_p2, 3, 2, 2);
    assert!(xref_default_p2.get("broken").is_none());

    let xref_unused = query::query_cross_references(
        &doc,
        &XefCrossRefParams {
            path: r"C:\demo.xef".into(),
            variable: None,
            only_unused: true,
            only_broken: false,
            offset: 0,
            limit: Some(2),
        },
        2,
    );
    assert_uniform_pagination(&xref_unused, 3, 0, 2);

    let xref_broken = query::query_cross_references(
        &doc,
        &XefCrossRefParams {
            path: r"C:\demo.xef".into(),
            variable: None,
            only_unused: false,
            only_broken: true,
            offset: 0,
            limit: Some(2),
        },
        2,
    );
    assert_uniform_pagination(&xref_broken, 3, 0, 2);

    // ce_screens_inspect pagination
    let screens_p1 = query::inspect_screens(&doc, Path::new(r"C:\demo.xef"), None, false, 0, 2);
    assert_uniform_pagination(&screens_p1, 3, 0, 2);
    let screens_p2 = query::inspect_screens(&doc, Path::new(r"C:\demo.xef"), None, false, 2, 2);
    assert_uniform_pagination(&screens_p2, 3, 2, 2);

    // lookup_variable reuses ProjectDoc::cross_references() OnceLock cache
    let before_ptr = std::sync::Arc::as_ptr(doc.cross_references());
    let looked_up = query::lookup_variable(&doc, "VarA", true);
    let after_ptr = std::sync::Arc::as_ptr(doc.cross_references());
    assert_eq!(before_ptr, after_ptr);
    assert_eq!(looked_up["found"], true);
    assert_eq!(looked_up["references"]["variable"], "VarA");
}

#[test]
fn global_response_byte_budget_truncates_cleanly_and_avoids_double_payload_bloat() {
    // Env parser sanity checks
    assert_eq!(parse_max_response_bytes(None), DEFAULT_MAX_RESPONSE_BYTES);
    assert_eq!(
        parse_max_response_bytes(Some("not-a-num")),
        DEFAULT_MAX_RESPONSE_BYTES
    );
    assert_eq!(parse_max_response_bytes(Some("10")), MIN_MAX_RESPONSE_BYTES);
    assert_eq!(parse_max_response_bytes(Some("8192")), 8192);

    let srv = Server::from_config(&Config {
        profile: ToolProfile::Offline,
        ..Config::default()
    })
    .unwrap();

    // 1. Small payload (<= 4 KiB): text block preserves exact JSON and matches structuredContent.
    let small = json!({ "ok": true, "count": 3 });
    let small_res = srv.result(Ok(small.clone()));
    assert_eq!(small_res.structured_content.as_ref(), Some(&small));
    let small_txt = small_res.content[0].as_text().unwrap().text.as_str();
    assert_eq!(serde_json::from_str::<Value>(small_txt).unwrap(), small);

    // 2. Large payload (> 4 KiB, <= 60 KiB): structuredContent stays intact, content[0].text is a compact summary.
    let items: Vec<Value> = (0..100)
        .map(|i| json!({ "name": format!("Pump_{i:03}_Command"), "comment": "A".repeat(80) }))
        .collect();
    let large = json!({
        "total": 100,
        "offset": 0,
        "limit": 100,
        "returned": 100,
        "truncated": false,
        "next_offset": null,
        "variables": items
    });
    let large_len = serde_json::to_string(&large).unwrap().len();
    assert!(large_len > INLINE_TEXT_JSON_THRESHOLD && large_len < DEFAULT_MAX_RESPONSE_BYTES);
    let large_res = srv.result(Ok(large.clone()));
    assert_eq!(large_res.structured_content.as_ref(), Some(&large));
    let summary_txt = large_res.content[0].as_text().unwrap().text.as_str();
    assert!(
        summary_txt.len() < 400,
        "large payload text summary should avoid double-payload bloat, got {} bytes: {summary_txt}",
        summary_txt.len()
    );
    assert!(summary_txt.contains("structuredContent"));

    // 3. Oversized list payload (> max_response_bytes): shrinks array, updates returned/next_offset, adds hint.
    let tight_srv = srv.clone().with_max_response_bytes(2048);
    let capped_res = tight_srv.result(Ok(large.clone()));
    let capped = capped_res.structured_content.as_ref().unwrap();
    let capped_bytes = serde_json::to_string(capped).unwrap().len();
    assert!(
        capped_bytes <= 2048,
        "capped response must fit within 2048 bytes, got {capped_bytes}"
    );
    assert_eq!(capped["truncated"], true);
    assert_eq!(capped["byte_length"].as_u64(), Some(large_len as u64));
    assert_eq!(capped["max_response_bytes"], 2048);
    let hint = capped["truncation_hint"].as_str().unwrap();
    assert!(hint.contains("offset") && hint.contains("limit") && hint.contains("save_to"));
    let kept = capped["variables"].as_array().unwrap().len();
    assert!(kept > 0 && kept < 100);
    assert_eq!(capped["returned"].as_u64(), Some(kept as u64));
    assert_eq!(capped["next_offset"].as_u64(), Some(kept as u64));

    // 4. Oversized UTF-8 text payload (`markdown`): truncates cleanly on char boundaries.
    let utf8_md = "日本語 Control Expert — ".repeat(500);
    let md_payload = json!({
        "source": r"C:\demo.xef",
        "bytes": utf8_md.len(),
        "lines": 1,
        "markdown": utf8_md
    });
    let (bounded_md, bounded_md_str) = enforce_response_budget(md_payload, 2048);
    assert!(bounded_md_str.len() <= 2048);
    assert_eq!(bounded_md["truncated"], true);
    assert!(
        bounded_md["markdown"]
            .as_str()
            .unwrap()
            .ends_with("... [truncated]")
    );
    assert!(
        bounded_md["truncation_hint"]
            .as_str()
            .unwrap()
            .contains("save_to")
    );

    // 5. Image + large SVG payload avoids double-payload JSON text while keeping image block intact.
    let svg_payload = json!({
        "screen": "MainScreen",
        "svg": format!("<svg>{}</svg>", "<rect x='0' y='0' width='10' height='10'/>".repeat(200))
    });
    let img_res = srv.result_with_image(Ok((svg_payload.clone(), Some("AAAA".into()))));
    assert_eq!(img_res.content.len(), 2);
    assert!(img_res.content[0].as_text().unwrap().text.len() < 400);
    assert_eq!(
        img_res.content[1].as_image().unwrap().mime_type,
        "image/png"
    );
    assert_eq!(img_res.structured_content.as_ref(), Some(&svg_payload));
}

#[test]
fn profiles_instructions_prompts_resources_and_ce_info_are_completely_coherent() {
    let combinations = [
        (ToolProfile::Full, false),
        (ToolProfile::Full, true),
        (ToolProfile::Offline, false),
        (ToolProfile::Offline, true),
        (ToolProfile::Compact, false),
        (ToolProfile::Compact, true),
    ];

    for (profile, read_only) in combinations {
        let srv = Server::from_config(&Config {
            ce_version: "15.1".into(),
            profile,
            read_only,
            ..Config::default()
        })
        .unwrap();

        let enabled: HashSet<String> = srv.enabled_tool_names();

        // 1. Every concrete `ce_*` tool referenced in get_info().instructions must be enabled.
        let server_info = ServerHandler::get_info(&srv);
        let instructions = server_info.instructions.as_deref().unwrap_or("");
        for tool in extract_ce_tool_mentions(instructions) {
            assert!(
                enabled.contains(&tool),
                "profile={profile:?} read_only={read_only}: get_info instructions reference disabled tool `{tool}`:\n{instructions}"
            );
        }

        // 2. Every prompt listed for this profile/mode must only reference enabled tools
        //    in BOTH its description and its rendered message text.
        let listed_prompts = prompts::list_prompts_for_tools(&enabled, read_only);
        let prompt_names: Vec<String> = listed_prompts
            .prompts
            .iter()
            .map(|p| p.name.clone())
            .collect();

        if read_only {
            assert!(
                !prompt_names.iter().any(|n| n == "refactor_variable"),
                "read_only mode must omit mutating prompt `refactor_variable`"
            );
            let mut req = GetPromptRequestParams::new("refactor_variable");
            let mut m = Map::new();
            m.insert("path".into(), json!(r"C:\proj\Plant.xef"));
            m.insert("old_name".into(), json!("OldVar"));
            m.insert("new_name".into(), json!("NewVar"));
            req.arguments = Some(m);
            assert!(prompts::get_prompt_for_tools(&req, &enabled, read_only).is_err());
        } else {
            assert_eq!(prompt_names.len(), 5);
        }

        for p in &listed_prompts.prompts {
            if let Some(desc) = &p.description {
                for tool in extract_ce_tool_mentions(desc) {
                    assert!(
                        enabled.contains(&tool),
                        "profile={profile:?} read_only={read_only}: prompt `{}` description references disabled tool `{tool}`: {desc}",
                        p.name
                    );
                }
            }
            let mut args: JsonObject = Map::new();
            args.insert("path".into(), json!(r#"C:\proj\My "Plant".xef"#));
            args.insert("section".into(), json!("Main"));
            args.insert("old_name".into(), json!("OldVar"));
            args.insert("new_name".into(), json!("NewVar"));
            let mut req = GetPromptRequestParams::new(p.name.clone());
            req.arguments = Some(args);
            let rendered = prompts::get_prompt_for_tools(&req, &enabled, read_only)
                .unwrap_or_else(|e| panic!("failed to render prompt {}: {e:?}", p.name));
            let text = rendered.messages[0]
                .content
                .as_text()
                .unwrap()
                .text
                .as_str();
            for tool in extract_ce_tool_mentions(text) {
                assert!(
                    enabled.contains(&tool),
                    "profile={profile:?} read_only={read_only}: rendered prompt `{}` references disabled tool `{tool}`:\n{text}",
                    p.name
                );
            }
            // Quote escaping hygiene: embedded quotes in path must be JSON-escaped in tool arguments.
            assert!(
                text.contains(r#"My \"Plant\".xef"#),
                "prompt `{}` should JSON-escape quotes in arguments:\n{text}",
                p.name
            );
        }

        // 3. `ce_info` must match live resources, resource templates, prompts, exposed tools, and SDK const.
        let info = srv.info_payload();
        assert_eq!(info["sdk"], RMCP_SDK_VERSION);
        assert_eq!(info["exposed_tools"].as_u64(), Some(enabled.len() as u64));

        let expected_resources: Vec<String> = resources::list_resources_for_profile(profile)
            .resources
            .into_iter()
            .map(|r| r.uri.clone())
            .collect();
        let actual_resources: Vec<String> = info["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(actual_resources, expected_resources);

        let expected_templates: Vec<String> = resources::list_resource_templates()
            .resource_templates
            .into_iter()
            .map(|t| t.uri_template.clone())
            .collect();
        let actual_templates: Vec<String> = info["resource_templates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(actual_templates, expected_templates);

        let actual_prompts: Vec<String> = info["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(actual_prompts, prompt_names);

        // No disabled tool in ce_info workflow or status_tool.
        for wf in info["workflow"].as_array().unwrap() {
            for tool in extract_ce_tool_mentions(wf.as_str().unwrap()) {
                assert!(
                    enabled.contains(&tool),
                    "profile={profile:?} read_only={read_only}: ce_info.workflow references disabled tool `{tool}`: {wf}"
                );
            }
        }
        if let Some(status_tool) = info["lifecycle"]["status_tool"].as_str() {
            assert!(enabled.contains(status_tool));
        }
    }
}

#[test]
fn codes_resource_documents_all_error_codes_and_validation_lint_codes() {
    for uri in ["ce://guide/codes", "ce://guide/policy-and-errors"] {
        let res = resources::read_resource(uri).expect("codes guide should be readable");
        assert_eq!(res.contents.len(), 1);
        let text = match &res.contents[0] {
            rmcp::model::ResourceContents::TextResourceContents { text, .. } => text.as_str(),
            _ => panic!("expected text resource content"),
        };
        for &code in ErrorCode::ALL {
            assert!(
                text.contains(code.as_str()),
                "{uri} missing ErrorCode `{}`",
                code.as_str()
            );
        }
        for diag in [
            "CE1001", "CE1002", "CE1010", "CE1020", "CE1030", "CE1031", "CE1032", "CE2001",
            "CE2002", "CE2003", "CE2004", "CE2005", "CE2010", "CE2011",
        ] {
            assert!(
                text.contains(diag),
                "{uri} missing diagnostic code `{diag}`"
            );
        }
    }
}

#[test]
fn schemars_numeric_ranges_are_exposed_in_tool_input_schemas() {
    let tools = Server::tool_router().list_all();
    let check_limit_range = |tool_name: &str, expected_min: u64, expected_max: u64| {
        let tool = tools
            .iter()
            .find(|t| t.name == tool_name)
            .unwrap_or_else(|| panic!("missing tool {tool_name}"));
        let props = tool
            .input_schema
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{tool_name} schema missing properties"));
        let limit_schema = props
            .get("limit")
            .unwrap_or_else(|| panic!("{tool_name} schema missing `limit` property"));
        assert_eq!(
            limit_schema.get("minimum").and_then(Value::as_u64),
            Some(expected_min),
            "{tool_name} `limit` schema missing minimum={expected_min}: {limit_schema}"
        );
        assert_eq!(
            limit_schema.get("maximum").and_then(Value::as_u64),
            Some(expected_max),
            "{tool_name} `limit` schema missing maximum={expected_max}: {limit_schema}"
        );
    };

    check_limit_range("ce_api_search", 1, 100);
    check_limit_range("ce_catalog_list", 1, 100);
    check_limit_range("ce_xef_variables", 1, 500);
    check_limit_range("ce_xef_ddts", 1, 500);
    check_limit_range("ce_xef_dfbs", 1, 500);
    check_limit_range("ce_xef_sections", 1, 500);
    check_limit_range("ce_xef_st_lint", 1, 500);
    check_limit_range("ce_xef_cross_references", 1, 500);
    check_limit_range("ce_screens_inspect", 1, 200);
}

#[test]
fn suggest_similar_prefilter_finds_typos_across_full_catalog_without_false_misses() {
    let cat = load_catalog();
    let matches = suggest_similar(
        "UnityProServer.IProject.BuildAl:method",
        cat.operations.keys(),
        3,
    );
    assert_eq!(
        matches.first().map(String::as_str),
        Some("UnityProServer.IProject.BuildAll:method")
    );
    let empty = suggest_similar("ZzzNotEvenCloseAtAll99999", cat.operations.keys(), 3);
    assert!(empty.is_empty());
}
