use super::*;
use crate::server::Server;

const HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FMExchangeFile>
	<fileHeader company="Schneider Automation" product="Control Expert V15.1 - 220222A" dateTime="date_and_time#2026-10-18-15:36:21" content="Fichero fuente de módulo funcional" DTDVersion="41"></fileHeader>
	<contentHeader name="Proyecto" version="0.0.000"></contentHeader>"#;
const SCREEN: &str = r#"<screen name="Pantalla" screenX="1280" screenY="1024" BKColor="-1" valScreen="0" location="HMI_SCREENS" FMId="efK" creationDate="18/10/2026 - 15:23:04" modificationDate="18/10/2026 - 15:24:35" customInfos="" isPattern="0" valPattern="0">
			<object objectID="2" description="(196,57,215,202),29"></object>
			<object objectID="15" description="(357,49,376,108),(5,1,0),(10,0,0),|Dynamic|Fixedsys|,(9,0,0,0,1,0,0)"></object>
			<object objectID="15" description="(707,92,724,106),(0,1,0),(11,0,0),|&quot;0&quot;|Arial|,(9,1,1,0,0,0,16711935)">
				<varAnim name="%M3" typeName="EBOOL" description="Anim:0,|-|-|,(1,0),(0,0)"></varAnim>
			</object>
			<object objectID="10" description="(206,70,212,70),(0,3,12632256),4">
				<varAnim name="%M3" typeName="EBOOL" description="Anim:2,|-|-|,(0,0),(0,0)"></varAnim>
				<varPilot name="%M4" typeName="EBOOL" description="Pilot"></varPilot>
			</object>
		</screen>"#;

fn module_xfm(screen: &str) -> String {
    format!(
        r#"{HEADER}
	<logicConf>
		<resource resName="Micro Basic" resIdent="BMX P34 2020 03.50">
			<FMDesc name="HMI_SCREENS" FMId="efK"></FMDesc>
		</resource>
	</logicConf>
	<IOScreen>
		{screen}
	</IOScreen>
</FMExchangeFile>"#
    )
}

#[test]
fn parses_module_export_with_screens_objects_and_variables() {
    let xfm = Xfm::parse(&module_xfm(SCREEN)).unwrap();
    assert_eq!(
        xfm.modules,
        [Module {
            name: "HMI_SCREENS".into(),
            fm_id: "efK".into(),
            parent: None
        }]
    );
    assert!(xfm.foreign.is_empty());
    let [screen] = xfm.content.screens.as_slice() else {
        panic!("one screen expected")
    };
    assert_eq!(screen.name(), "Pantalla");
    assert_eq!(screen.objects.len(), 4);
    // Entities are decoded: the caller sees the text the UI shows.
    assert!(screen.objects[2].description.contains(r#"|"0"|Arial|"#));
    assert_eq!(screen.objects[3].links[1].role, "varPilot");
    assert_eq!(
        check_screens_only(&xfm, "hmi_screens").unwrap().fm_id,
        "efK"
    );
}
#[test]
fn collection_exports_wrap_modules_in_root_and_keep_nesting() {
    let text = format!(
        r#"{HEADER}
	<logicConf><resource resName="M" resIdent="X">
		<FMDesc name="Proyecto funcional" FMId="ROOT">
			<FMDesc name="HMI_SCREENS" FMId="e8K"><FMDesc name="HMI_SCREENS" FMId="efK"></FMDesc></FMDesc>
		</FMDesc>
	</resource></logicConf>
	<IOScreen></IOScreen>
</FMExchangeFile>"#
    );
    let xfm = Xfm::parse(&text).unwrap();
    assert_eq!(xfm.modules.len(), 2);
    assert_eq!(xfm.modules[0].parent, None);
    assert_eq!(xfm.modules[1].parent.as_deref(), Some("HMI_SCREENS"));
    // Nested modules cannot be recreated by deleting and importing one module.
    assert_eq!(
        check_screens_only(&xfm, "HMI_SCREENS").unwrap_err().code,
        "not_screens_only"
    );
}
#[test]
fn refuses_files_with_other_content_or_another_module() {
    let with_program = module_xfm(SCREEN).replace(
        "<IOScreen>",
        "<program><identProgram name=\"MAIN\" type=\"section\" task=\"MAST\"></identProgram></program>\n\t<IOScreen>",
    );
    let err = check_screens_only(&Xfm::parse(&with_program).unwrap(), "HMI_SCREENS").unwrap_err();
    assert!(err.message.contains("program"), "{}", err.message);

    let xfm = Xfm::parse(&module_xfm(SCREEN)).unwrap();
    assert!(check_screens_only(&xfm, "OTHER").is_err());

    let foreign_screen = module_xfm(&SCREEN.replace("FMId=\"efK\"", "FMId=\"zzz\""));
    let err = check_screens_only(&Xfm::parse(&foreign_screen).unwrap(), "HMI_SCREENS").unwrap_err();
    assert!(err.message.contains("Pantalla"), "{}", err.message);
}
#[test]
fn rejects_non_xfm_documents_and_records_unknown_screen_children_as_foreign() {
    assert_eq!(
        Xfm::parse("<FEFExchangeFile/>").unwrap_err().code,
        "invalid_xfm"
    );
    assert_eq!(Xfm::parse("not xml").unwrap_err().code, "invalid_xfm");
    let odd =
        module_xfm(&SCREEN.replace("<object objectID=\"2\"", "<shape/><object objectID=\"2\""));
    let parsed = Xfm::parse(&odd).unwrap();
    assert_eq!(parsed.content.screens.len(), 1);
    assert_eq!(parsed.content.screens[0].objects.len(), 4);
    assert_eq!(parsed.foreign, vec!["IOScreen/screen[Pantalla]/shape"]);
    assert_eq!(
        check_screens_only(&parsed, "HMI_SCREENS").unwrap_err().code,
        "not_screens_only"
    );
    // A UTF-8 BOM written by an editor is accepted.
    assert!(Xfm::parse(&format!("\u{feff}{}", module_xfm(SCREEN))).is_ok());
}
#[test]
fn verification_ignores_regenerated_identity_but_not_edits() {
    let original = Xfm::parse(&module_xfm(SCREEN)).unwrap();
    let reimported = module_xfm(
        &SCREEN
            .replace("FMId=\"efK\"", "FMId=\"egK\"")
            .replace("15:24:35", "16:00:00"),
    );
    assert!(differences(&original, &Xfm::parse(&reimported).unwrap()).is_empty());

    for edit in [
        SCREEN.replace("|Dynamic|", "|Dinamico|"),
        SCREEN.replace("name=\"%M4\"", "name=\"%M5\""),
        SCREEN.replace("valScreen=\"0\"", "valScreen=\"1\""),
        SCREEN.replace("name=\"Pantalla\"", "name=\"Copia de Pantalla\""),
    ] {
        let edited = Xfm::parse(&module_xfm(&edit)).unwrap();
        assert!(!differences(&original, &edited).is_empty(), "{edit}");
    }
}
#[test]
fn differences_name_each_changed_screen_once() {
    let second = SCREEN.replace("name=\"Pantalla\"", "name=\"Segunda\"");
    let original = Xfm::parse(&module_xfm(&format!("{SCREEN}{second}"))).unwrap();
    let both_edited = format!("{SCREEN}{second}").replace("|Dynamic|", "|Dinamico|");
    let edited = Xfm::parse(&module_xfm(&both_edited)).unwrap();
    assert_eq!(differences(&original, &edited), ["Pantalla", "Segunda"]);
}
#[test]
fn summary_counts_objects_and_aggregates_variables() {
    let xfm = Xfm::parse(&module_xfm(SCREEN)).unwrap();
    let s = summary(&xfm, false);
    let screen = &s["screens"][0];
    assert_eq!(screen["object_count"], 4);
    assert_eq!(screen["objects_by_type"]["15"], 2);
    assert_eq!(
        screen["variables"],
        json!([
            {"name":"%M3","type":"EBOOL","role":"varAnim","uses":2},
            {"name":"%M4","type":"EBOOL","role":"varPilot","uses":1}
        ])
    );
    assert!(screen.get("objects").is_none());
    let detailed = summary(&xfm, true);
    assert_eq!(
        detailed["screens"][0]["objects"][3]["variables"][1]["role"],
        "varPilot"
    );
}
#[test]
fn paths_must_be_absolute_xfm_files() {
    assert!(xfm_path("relative.XFM", false).is_err());
    let dir = std::env::temp_dir();
    assert!(xfm_path(&dir.join("x.xef").to_string_lossy(), false).is_err());
    assert!(xfm_path(&dir.join("x.xfm").to_string_lossy(), false).is_ok());
    assert!(xfm_path(&dir.join("missing-ce-mcp.XFM").to_string_lossy(), true).is_err());
    assert!(
        xfm_path(
            &dir.join("no-such-dir").join("x.XFM").to_string_lossy(),
            false
        )
        .is_err()
    );
}
#[test]
fn attached_lists_are_empty_when_null_or_empty_arrays() {
    assert!(is_empty_list(&Value::Null));
    assert!(is_empty_list(&json!([])));
    assert!(!is_empty_list(&json!(["MAIN"])));
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ce-screens-test-{tag}-{}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn decodes_utf16_le_utf16_be_and_windows_1252_xfm_files() {
    let dir = temp_test_dir("encoding");
    let xml = module_xfm(SCREEN);

    // UTF-16 LE with BOM
    let mut utf16_le = vec![0xFFu8, 0xFE];
    for unit in xml.encode_utf16() {
        utf16_le.extend_from_slice(&unit.to_le_bytes());
    }
    let le_path = dir.join("utf16le.XFM");
    std::fs::write(&le_path, &utf16_le).unwrap();
    let parsed_le = Xfm::read(&le_path).unwrap();
    assert_eq!(parsed_le.content.screens[0].name(), "Pantalla");

    // UTF-16 LE without BOM
    let le_nobom_path = dir.join("utf16le_nobom.XFM");
    std::fs::write(&le_nobom_path, &utf16_le[2..]).unwrap();
    assert_eq!(
        Xfm::read(&le_nobom_path).unwrap().content.screens[0]
            .objects
            .len(),
        4
    );

    // UTF-16 BE with BOM
    let mut utf16_be = vec![0xFEu8, 0xFF];
    for unit in xml.encode_utf16() {
        utf16_be.extend_from_slice(&unit.to_be_bytes());
    }
    let be_path = dir.join("utf16be.XFM");
    std::fs::write(&be_path, &utf16_be).unwrap();
    assert_eq!(
        Xfm::read(&be_path).unwrap().content.screens[0].name(),
        "Pantalla"
    );

    // Windows-1252 with non-UTF-8 bytes (0xF3 = ó, 0x80 = €)
    let ascii_xml =
        module_xfm(&SCREEN.replace("|Dynamic|", "|TEMP_PRICE|")).replace("módulo", "modulo");
    let mut cp1252 = ascii_xml.into_bytes();
    let marker = b"TEMP_PRICE";
    let pos = cp1252
        .windows(marker.len())
        .position(|w| w == marker)
        .unwrap();
    // Replace "TEMP_PRICE" with "m\xF3dulo \x80  " (same length)
    cp1252[pos..pos + 10].copy_from_slice(b"m\xF3dulo \x80  ");
    let cp_path = dir.join("cp1252.XFM");
    std::fs::write(&cp_path, &cp1252).unwrap();
    let parsed_cp = Xfm::read(&cp_path).unwrap();
    assert!(
        parsed_cp.content.screens[0].objects[1]
            .description
            .contains("módulo €")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn case_insensitive_and_canonical_backup_collision_is_rejected() {
    let dir = temp_test_dir("collision");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let file_path = dir.join("EditMe.XFM");
    std::fs::write(&file_path, module_xfm(SCREEN)).unwrap();

    // Canonical path with `sub/..` points to the exact same file.
    let dotdot = sub.join("..").join("EditMe.XFM");
    assert!(paths_refer_to_same_file(&file_path, &dotdot));

    // Windows case-insensitive collision.
    if cfg!(windows) {
        let different_case = dir.join("editme.xfm");
        assert!(paths_refer_to_same_file(&file_path, &different_case));
        let mut server = Server::new("15.1").unwrap();
        let mock = crate::runtime::Runtime::start_mock(|_| {
            panic!("COM must never be invoked when backup_path collides with file_path")
        });
        let initial = server.session.runtime.replace(mock);
        initial.unwrap().shutdown().await.unwrap();

        let err = import(
            &server.session,
            ScreensImport {
                handle: "app:1".into(),
                project: None,
                module: "HMI_SCREENS".into(),
                file_path: file_path.to_string_lossy().into_owned(),
                backup_path: Some(different_case.to_string_lossy().into_owned()),
                dry_run: false,
                save: false,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_arguments");
        assert!(err.message.contains("backup_path"));
        server
            .session
            .runtime
            .as_ref()
            .unwrap()
            .shutdown()
            .await
            .unwrap();
    }

    let _ = std::fs::remove_dir_all(&dir);
}

async fn mock_server(
    handler: impl Fn(crate::runtime::Action) -> Result<Value> + Send + Sync + 'static,
) -> Server {
    let mut server = Server::new("15.1").unwrap();
    let mock = crate::runtime::Runtime::start_mock(handler);
    let initial = server.session.runtime.replace(mock);
    initial.unwrap().shutdown().await.unwrap();
    server
}

#[tokio::test]
async fn replace_deletes_partial_remnant_before_restoring_backup_and_releases_handles() {
    use crate::runtime::Action;
    use std::sync::{Arc, Mutex};

    let dir = temp_test_dir("remnant");
    let incoming_path = dir.join("incoming.XFM");
    let backup_path = dir.join("backup.XFM");
    let original_xml = module_xfm(SCREEN);
    let incoming_xml = module_xfm(&SCREEN.replace("|Dynamic|", "|Edited|"));
    std::fs::write(&incoming_path, &incoming_xml).unwrap();

    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let released = Arc::new(Mutex::new(Vec::<String>::new()));
    let log_cb = log.clone();
    let released_cb = released.clone();
    let original_for_export = original_xml.clone();
    let item_calls = Arc::new(AtomicU64::new(0));
    let item_calls_cb = item_calls.clone();

    let server = mock_server(move |action| match action {
        Action::Call {
            handle,
            operation,
            arguments,
        } => {
            log_cb
                .lock()
                .unwrap()
                .push(format!("{handle}:{}", operation.id));
            match operation.id.as_str() {
                "UnityProServer.IApplication.Project:get" => {
                    Ok(json!({"return": {"$object": "proj:1"}, "outputs": {}}))
                }
                FCT_MODULES => Ok(json!({"return": {"$object": "mods:1"}, "outputs": {}})),
                ITEM => {
                    let n = item_calls_cb.fetch_add(1, Ordering::SeqCst);
                    let obj = if n == 0 { "mod:orig" } else { "mod:partial" };
                    Ok(json!({"return": {"$object": obj}, "outputs": {}}))
                }
                EXPORT => {
                    let target = arguments["FileNameToExport"].as_str().unwrap();
                    std::fs::write(target, &original_for_export).unwrap();
                    Ok(json!({"return": null, "outputs": {}}))
                }
                HAS_CHILDREN => Ok(json!({"return": 0, "outputs": {}})),
                PROG => Ok(json!({"return": {"$object": "prog:1"}, "outputs": {}})),
                SECTIONS => Ok(json!({"return": null, "outputs": {}})),
                OBJECTS => Ok(json!({"return": [], "outputs": {}})),
                DELETE => Ok(json!({"return": null, "outputs": {}})),
                IMPORT => {
                    let file = arguments["FileNameToImport"].as_str().unwrap();
                    if file.ends_with("incoming.XFM") {
                        Err(Error::new(
                            ErrorCode::ComError,
                            "Simulated mid-import failure",
                        ))
                    } else {
                        Ok(json!({"return": null, "outputs": {}}))
                    }
                }
                other => panic!("unexpected COM call: {other}"),
            }
        }
        Action::Release { handle } => {
            released_cb.lock().unwrap().push(handle.clone());
            Ok(json!({"released": handle}))
        }
        _ => Ok(json!({})),
    })
    .await;

    let err = import(
        &server.session,
        ScreensImport {
            handle: "app:1".into(),
            project: None,
            module: "HMI_SCREENS".into(),
            file_path: incoming_path.to_string_lossy().into_owned(),
            backup_path: Some(backup_path.to_string_lossy().into_owned()),
            dry_run: false,
            save: false,
        },
    )
    .await
    .unwrap_err();

    let details = err.details.unwrap();
    assert_eq!(details["module_deleted"], true);
    assert_eq!(details["imported"], false);
    assert_eq!(details["partial_remnant_found"], true);
    assert!(details["partial_delete_error"].is_null());
    assert_eq!(details["restored_from_backup"], true);
    assert_eq!(details["backup_path"], path_arg(&backup_path));

    // Confirm exact ordering: delete original -> failed import -> lookup partial -> delete partial -> restore backup.
    let calls = log.lock().unwrap().clone();
    let delete_orig = calls
        .iter()
        .position(|c| c == &format!("mod:orig:{DELETE}"))
        .unwrap();
    let import_first = calls
        .iter()
        .position(|c| c == &format!("mods:1:{IMPORT}"))
        .unwrap();
    let delete_partial = calls
        .iter()
        .position(|c| c == &format!("mod:partial:{DELETE}"))
        .unwrap();
    let import_restore = calls
        .iter()
        .rposition(|c| c == &format!("mods:1:{IMPORT}"))
        .unwrap();
    assert!(delete_orig < import_first);
    assert!(import_first < delete_partial);
    assert!(delete_partial < import_restore);

    // Every handle acquired by ComScope was released in reverse order.
    assert_eq!(
        *released.lock().unwrap(),
        vec!["mod:partial", "prog:1", "mod:orig", "mods:1", "proj:1"]
    );

    server
        .session
        .runtime
        .as_ref()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn replace_wraps_post_import_errors_and_uses_unique_temp_verify_file() {
    use crate::runtime::Action;
    use std::sync::{Arc, Mutex};

    let dir = temp_test_dir("post_import");
    // Deliberately name the input `mod.verify.XFM` and backup `mod.XFM` to prove
    // verification never collides with `backup.with_extension("verify.XFM")`.
    let incoming_path = dir.join("mod.verify.XFM");
    let backup_path = dir.join("mod.XFM");
    let original_xml = module_xfm(SCREEN);
    let incoming_xml = module_xfm(&SCREEN.replace("|Dynamic|", "|Edited|"));
    std::fs::write(&incoming_path, &incoming_xml).unwrap();

    let verify_paths = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let verify_paths_cb = verify_paths.clone();
    let export_calls = Arc::new(AtomicU64::new(0));
    let export_calls_cb = export_calls.clone();
    let original_for_export = original_xml.clone();
    let incoming_for_verify = incoming_xml.clone();

    // Case 1: Save fails after verified import -> error preserves {module_deleted: true, imported: true, backup_path}.
    let server = mock_server(move |action| match action {
        Action::Call {
            operation,
            arguments,
            ..
        } => match operation.id.as_str() {
            "UnityProServer.IApplication.Project:get" => {
                Ok(json!({"return": {"$object": "proj:1"}, "outputs": {}}))
            }
            FCT_MODULES => Ok(json!({"return": {"$object": "mods:1"}, "outputs": {}})),
            ITEM => Ok(json!({"return": {"$object": "mod:1"}, "outputs": {}})),
            EXPORT => {
                let target = PathBuf::from(arguments["FileNameToExport"].as_str().unwrap());
                let n = export_calls_cb.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    std::fs::write(&target, &original_for_export).unwrap();
                } else {
                    verify_paths_cb.lock().unwrap().push(target.clone());
                    std::fs::write(&target, &incoming_for_verify).unwrap();
                }
                Ok(json!({"return": null, "outputs": {}}))
            }
            HAS_CHILDREN => Ok(json!({"return": 0, "outputs": {}})),
            PROG => Ok(json!({"return": {"$object": "prog:1"}, "outputs": {}})),
            SECTIONS => Ok(json!({"return": null, "outputs": {}})),
            OBJECTS => Ok(json!({"return": [], "outputs": {}})),
            DELETE | IMPORT => Ok(json!({"return": null, "outputs": {}})),
            SAVE => Err(Error::new(ErrorCode::ComError, "Disk full during Save")),
            other => panic!("unexpected COM call: {other}"),
        },
        Action::Release { handle } => Ok(json!({"released": handle})),
        _ => Ok(json!({})),
    })
    .await;

    let err = import(
        &server.session,
        ScreensImport {
            handle: "app:1".into(),
            project: None,
            module: "HMI_SCREENS".into(),
            file_path: incoming_path.to_string_lossy().into_owned(),
            backup_path: Some(backup_path.to_string_lossy().into_owned()),
            dry_run: false,
            save: true,
        },
    )
    .await
    .unwrap_err();

    let details = err.details.unwrap();
    assert_eq!(details["module_deleted"], true);
    assert_eq!(details["imported"], true);
    assert_eq!(details["stage"], "project_save");
    assert_eq!(details["backup_path"], path_arg(&backup_path));

    // Verify path was a unique temp file, did NOT overwrite/delete `mod.verify.XFM`,
    // and was cleaned up after reading.
    let used = verify_paths.lock().unwrap().clone();
    assert_eq!(used.len(), 1);
    assert!(!paths_refer_to_same_file(&used[0], &incoming_path));
    assert!(!paths_refer_to_same_file(&used[0], &backup_path));
    assert!(!used[0].exists(), "temp verify file should be cleaned up");
    assert!(
        incoming_path.is_file(),
        "input file mod.verify.XFM must never be overwritten or deleted"
    );

    server
        .session
        .runtime
        .as_ref()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
