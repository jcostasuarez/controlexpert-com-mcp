use controlexpert_com_mcp::files::write_file_checked;
use controlexpert_com_mcp::xef::query::{XefSectionsParams, XefVariablesParams};
use controlexpert_com_mcp::{
    catalog::Catalog,
    config::{
        Config, ENV_ALLOW_ROOTS, ENV_PROTECT, ENV_READ_ONLY, NormalizedPath, PathPolicy,
        ToolProfile, USAGE, is_path_like_param, write_path_parameters,
    },
    error::{Error, ErrorCode},
    project_ops::{self, ProjectExportXefParams, ProjectSaveParams},
    server::{READ_ONLY_HIDDEN_TOOLS, Server},
    versions::Profile,
    xef::{parse::parse_xml, query},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ce_sec_test_{label}_{}_{}_{}",
        std::process::id(),
        nanos,
        seq
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[cfg_attr(not(windows), ignore = "uses Windows paths")]
fn config_cli_parses_equals_form_env_vars_and_rejects_relative_dirs() {
    assert!(USAGE.contains("--include-unused"));
    assert!(USAGE.contains("--allow-root"));
    assert!(USAGE.contains("--read-only"));

    // Reject relative --protect and --allow-root via CLI or env.
    assert!(
        Config::parse_with_env(["--protect".into(), r"relative\dir".into()], |_| None).is_err()
    );
    assert!(Config::parse_with_env(["--protect=./relative".into()], |_| None).is_err());
    assert!(Config::parse_with_env(["--allow-root".into(), "work/out".into()], |_| None).is_err());
    assert!(
        Config::parse_with_env(std::iter::empty(), |k| {
            (k == ENV_PROTECT).then(|| "relative_dir".into())
        })
        .is_err()
    );
    assert!(
        Config::parse_with_env(std::iter::empty(), |k| {
            (k == ENV_ALLOW_ROOTS).then(|| "relative_root".into())
        })
        .is_err()
    );

    let cfg = Config::parse_with_env(
        [
            "--ce-version=15.1".into(),
            "--profile=offline".into(),
            "--slow-call-ms=2500".into(),
            "--protect=C:\\Plant\\Prod".into(),
            "--allow-root=C:\\Work\\Allowed".into(),
            "--read-only".into(),
        ],
        |k| match k {
            ENV_PROTECT => Some(r"C:\EnvProtectedA;C:\EnvProtectedB".into()),
            ENV_ALLOW_ROOTS => Some(r"C:\EnvRoot".into()),
            ENV_READ_ONLY => Some("1".into()),
            _ => None,
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(cfg.ce_version, "15.1");
    assert_eq!(cfg.profile, ToolProfile::Offline);
    assert_eq!(cfg.slow_call_after.as_millis(), 2500);
    assert!(cfg.read_only);
    assert!(cfg.path_policy.is_read_only());
    assert_eq!(cfg.protected_dirs.len(), 3);
    assert_eq!(cfg.allowed_roots.len(), 2);
}

#[test]
#[cfg_attr(not(windows), ignore = "uses Windows paths")]
fn path_policy_handles_unc_verbatim_dotdot_case_and_system_protections() {
    if cfg!(windows) {
        // Verbatim UNC vs standard UNC.
        let policy = PathPolicy::new(
            vec![PathBuf::from(r"\\FileSrv\PlantShare\Prod")],
            vec![],
            false,
        )
        .unwrap();
        let err = policy
            .check_write_path(Path::new(r"\\?\UNC\FILESRV\plantshare\Prod\sub\proj.xef"))
            .unwrap_err();
        assert_eq!(err.code, "protected_path");

        // Lexical `..` traversal into protected dir.
        let err = policy
            .check_write_path(Path::new(r"\\FileSrv\PlantShare\Safe\..\Prod\proj.xef"))
            .unwrap_err();
        assert_eq!(err.code, "protected_path");

        // Sibling directory with shared string prefix must NOT be falsely blocked.
        policy
            .check_write_path(Path::new(r"\\FileSrv\PlantShare\ProdBackup\proj.xef"))
            .unwrap();

        // Unicode case folding on Windows.
        let norm_dir = NormalizedPath::parse_lexical(r"C:\Étage\Planta");
        let norm_file = NormalizedPath::parse_lexical(r"\\?\C:\étage\PLANTA\a.xef");
        assert!(norm_file.is_within(&norm_dir));
    }

    // Automatic system protections: custom resolved install dir + CommonProgramFiles\Schneider Electric.
    let base = PathPolicy::new(vec![], vec![], false).unwrap();
    let with_sys =
        base.with_system_protections_env(Path::new(r"D:\CustomCE\15.1"), |var| match var {
            "CommonProgramFiles" => Some(r"C:\Program Files\Common Files".into()),
            "CommonProgramFiles(x86)" => Some(r"C:\Program Files (x86)\Common Files".into()),
            _ => None,
        });
    assert_eq!(
        with_sys
            .check_write_path(Path::new(r"D:\CustomCE\15.1\SrcXmlSchema\evil.xef"))
            .unwrap_err()
            .code,
        "protected_path"
    );
    assert_eq!(
        with_sys
            .check_write_path(Path::new(
                r"C:\Program Files\Common Files\Schneider Electric\foo.txt"
            ))
            .unwrap_err()
            .code,
        "protected_path"
    );
    assert_eq!(
        with_sys
            .check_write_path(Path::new(
                r"C:\Program Files (x86)\Common Files\Schneider Electric\bar.txt"
            ))
            .unwrap_err()
            .code,
        "protected_path"
    );
}

#[test]
fn path_policy_enforces_allow_root_extensions_overwrite_and_cancel() {
    let root = temp_dir("policy_ops");
    let allowed = root.join("allowed");
    let protected_sub = allowed.join("protected");
    let outside = root.join("outside");
    std::fs::create_dir_all(&protected_sub).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let policy =
        PathPolicy::new(vec![protected_sub.clone()], vec![allowed.clone()], false).unwrap();

    // Outside allow-root is refused.
    let outside_md = outside.join("doc.md");
    assert_eq!(
        policy
            .resolve_write(&outside_md.to_string_lossy(), &["md"], false)
            .unwrap_err()
            .code,
        "protected_path"
    );

    // Protected subdir inside allow-root is still refused.
    let prot_md = protected_sub.join("doc.md");
    assert_eq!(
        policy
            .resolve_write(&prot_md.to_string_lossy(), &["md"], false)
            .unwrap_err()
            .code,
        "protected_path"
    );

    // Disallowed extension (.bat / .ps1) is refused.
    let evil_bat = allowed.join("startup.bat");
    assert_eq!(
        policy
            .resolve_write(&evil_bat.to_string_lossy(), &["md"], false)
            .unwrap_err()
            .code,
        "invalid_arguments"
    );

    // Valid new file inside allow-root succeeds.
    let good_md = allowed.join("report.md");
    let resolved = policy
        .resolve_write(&good_md.to_string_lossy(), &["md"], false)
        .unwrap();

    // Cancelled cooperative write refuses to touch disk.
    let cancelled = AtomicBool::new(true);
    assert_eq!(
        write_file_checked(&resolved, b"# cancelled", false, Some(&cancelled))
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert!(!resolved.exists());

    // Non-cancelled write succeeds.
    let active = AtomicBool::new(false);
    write_file_checked(&resolved, b"# initial", false, Some(&active)).unwrap();
    assert_eq!(std::fs::read_to_string(&resolved).unwrap(), "# initial");

    // Existing file with overwrite=false is refused with overwrite_refused.
    let err = policy
        .resolve_write(&good_md.to_string_lossy(), &["md"], false)
        .unwrap_err();
    assert_eq!(err.code, "overwrite_refused");
    assert!(err.hint.is_some());
    assert_eq!(
        write_file_checked(&resolved, b"# clobber", false, Some(&active))
            .unwrap_err()
            .code,
        "overwrite_refused"
    );
    assert_eq!(std::fs::read_to_string(&resolved).unwrap(), "# initial");

    // Existing file with overwrite=true succeeds atomically.
    let resolved_ow = policy
        .resolve_write(&good_md.to_string_lossy(), &["md"], true)
        .unwrap();
    write_file_checked(&resolved_ow, b"# updated", true, Some(&active)).unwrap();
    assert_eq!(std::fs::read_to_string(&resolved_ow).unwrap(), "# updated");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn read_only_mode_hides_mutating_tools_and_blocks_writes() {
    let srv = Server::from_config(&Config {
        profile: ToolProfile::Full,
        read_only: true,
        ..Config::default()
    })
    .unwrap();

    let exposed: Vec<String> = srv
        .tool_router
        .list_all()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    for hidden in READ_ONLY_HIDDEN_TOOLS {
        assert!(
            !exposed.iter().any(|n| n == hidden),
            "--read-only must hide {hidden}"
        );
        assert!(
            rmcp::ServerHandler::get_tool(&srv, hidden).is_none(),
            "ServerHandler::get_tool must hide {hidden} in --read-only mode"
        );
    }
    // Inline read-only tools remain exposed.
    assert!(rmcp::ServerHandler::get_tool(&srv, "ce_xef_overview").is_some());
    assert!(rmcp::ServerHandler::get_tool(&srv, "ce_xef_doc_export").is_some());
    assert!(rmcp::ServerHandler::get_tool(&srv, "ce_xef_variables_csv").is_some());
    assert!(rmcp::ServerHandler::get_tool(&srv, "ce_screens_render").is_some());

    // Any disk write is refused with read_only_mode.
    let dir = temp_dir("ro");
    let target = dir.join("out.md");
    let err = srv
        .session
        .path_policy
        .resolve_write(&target.to_string_lossy(), &["md"], false)
        .unwrap_err();
    assert_eq!(err.code, "read_only_mode");
    assert!(err.hint.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn offline_profile_does_not_spawn_com_runtime_and_annotations_are_accurate() {
    let offline = Server::from_config(&Config {
        profile: ToolProfile::Offline,
        ..Config::default()
    })
    .unwrap();
    assert!(
        offline.session.runtime.is_none(),
        "offline profile must NOT spawn the COM STA runtime"
    );
    assert_eq!(
        offline.session.require_runtime().err().unwrap().code,
        "offline_mode"
    );

    // Verify MCP annotations across full tool set.
    let full = Server::from_config(&Config {
        profile: ToolProfile::Full,
        ..Config::default()
    })
    .unwrap();
    for destructive_writer in [
        "ce_xef_doc_export",
        "ce_screens_render",
        "ce_project_export_xef",
        "ce_screens_export",
    ] {
        let tool = rmcp::ServerHandler::get_tool(&full, destructive_writer)
            .unwrap_or_else(|| panic!("missing tool {destructive_writer}"));
        let ann = tool.annotations.expect("tool should declare annotations");
        assert_eq!(
            ann.destructive_hint,
            Some(true),
            "{destructive_writer} must declare destructive_hint=true"
        );
    }
    for local_tool in [
        "ce_info",
        "ce_catalog_list",
        "ce_api_search",
        "ce_api_describe",
        "ce_xef_overview",
        "ce_xef_variables",
        "ce_xef_validate",
        "ce_xef_doc_export",
        "ce_xef_batch",
        "ce_screens_inspect",
        "ce_screens_render",
    ] {
        let tool = rmcp::ServerHandler::get_tool(&full, local_tool)
            .unwrap_or_else(|| panic!("missing tool {local_tool}"));
        let ann = tool.annotations.expect("tool should declare annotations");
        assert_eq!(
            ann.open_world_hint,
            Some(false),
            "{local_tool} must declare open_world_hint=false"
        );
    }
}

#[tokio::test]
async fn ce_api_call_and_project_ops_enforce_path_policy_before_com() {
    let dir = temp_dir("api_guard");
    let protected = dir.join("protected");
    let allowed = dir.join("allowed");
    std::fs::create_dir_all(&protected).unwrap();
    std::fs::create_dir_all(&allowed).unwrap();

    // Using ToolProfile::Offline proves PathPolicy runs BEFORE require_runtime() / COM.
    let srv = Server::from_config(&Config {
        ce_version: "15.1".into(),
        profile: ToolProfile::Offline,
        protected_dirs: vec![protected.clone()],
        allowed_roots: vec![allowed.clone()],
        ..Config::default()
    })
    .unwrap();

    // Every write/export/save/put COM API targeting protected dir or outside allow-root
    // must fail with protected_path BEFORE COM is ever touched.
    let cases: &[(&str, &str, PathBuf)] = &[
        (
            "UnityProServer.IProject.SaveAs:method",
            "FileName",
            protected.join("a.STU"),
        ),
        (
            "UnityProServer.IProject2.SaveAs:method",
            "FileName",
            protected.join("b.STU"),
        ),
        (
            "UnityProServer.IProject.Export:method",
            "FileNameToExport",
            protected.join("c.XEF"),
        ),
        (
            "UnityProServer.IProject.SaveArchive:method",
            "bsArchiveFilename",
            protected.join("d.STA"),
        ),
        (
            "UnityProServer.IProject.PutPrivateFile:method",
            "bstrFullPathWithName",
            protected.join("e.bin"),
        ),
        (
            "UnityProServer.IProject.SaveDataFromPLC:method",
            "FileName",
            protected.join("f.dtx"),
        ),
        (
            "UnityProServer.IVariables.Export:method",
            "FileNameExport",
            dir.join("outside.xsy"),
        ),
        (
            "UnityProServer.IFctModule.Export:method",
            "FileNameToExport",
            dir.join("outside.xfm"),
        ),
    ];

    for (api_id, param, path) in cases {
        let mut args = BTreeMap::new();
        args.insert((*param).to_owned(), json!(path.to_string_lossy()));
        if *api_id == "UnityProServer.IProject.SaveDataFromPLC:method" {
            args.insert("varSaveParametersArray".to_owned(), json!([]));
        }
        let err = srv
            .session
            .invoke_api_call("h:1".into(), api_id, args)
            .await
            .unwrap_err();
        assert_eq!(
            err.code,
            "protected_path",
            "expected protected_path for {api_id} -> {}",
            path.display()
        );
    }

    // ce_project_save(save_as=...) into protected dir fails before COM.
    let err = project_ops::project_save(
        &srv.session,
        ProjectSaveParams {
            handle: "app:1".into(),
            project: None,
            save_as: Some(protected.join("out.STU").to_string_lossy().into_owned()),
            overwrite: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "protected_path");

    // ce_project_export_xef outside allow-root fails before COM.
    let err = project_ops::project_export_xef(
        &srv.session,
        ProjectExportXefParams {
            handle: "app:1".into(),
            project: None,
            file_path: dir.join("escape.xef").to_string_lossy().into_owned(),
            include_overview: false,
            overwrite: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "protected_path");

    // In --read-only mode, invoke_api_call and project_save fail with read_only_mode.
    let ro_srv = Server::from_config(&Config {
        ce_version: "15.1".into(),
        profile: ToolProfile::Offline,
        read_only: true,
        ..Config::default()
    })
    .unwrap();
    let err = ro_srv
        .session
        .invoke_api_call(
            "h:1".into(),
            "UnityProServer.IProject.Name:get",
            BTreeMap::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "read_only_mode");

    let err = project_ops::project_save(
        &ro_srv.session,
        ProjectSaveParams {
            handle: "app:1".into(),
            project: None,
            save_as: None,
            overwrite: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "read_only_mode");

    let _ = std::fs::remove_dir_all(&dir);
}

/// Reviewed non-writing catalog operations that accept a path-like input parameter
/// (opening/importing/restoring/querying an existing path rather than writing a file).
/// Format: `Interface.Member` (case-insensitive) or `*.Member`.
/// Any new catalog operation with a path-like parameter MUST either be caught by
/// `write_path_parameters` OR explicitly reviewed and listed here.
const READ_ONLY_PATH_OPS_ALLOWLIST: &[(&str, &str)] = &[
    ("*.OpenApplication", "opens an existing project/libset"),
    ("*.OpenApplicationExt", "opens an existing libset"),
    (
        "*.OpenApplicationWithProfile",
        "opens an existing project with security profile",
    ),
    (
        "*.OpenApplicationWithPServerBrokerContext",
        "opens an existing project with broker context",
    ),
    (
        "*.OpenProjectWithPServerBrokerContext",
        "opens an existing project with broker context",
    ),
    (
        "*.ChangeApplication",
        "switches subscription to an open .STU",
    ),
    ("*.OpenArchive", "opens/reads an existing .STA archive"),
    (
        "*.OpenArchiveWithLibsetVersion",
        "opens/reads an existing .STA archive",
    ),
    (
        "*.Import",
        "imports an existing file into the in-memory project",
    ),
    (
        "*.ImportWithStrategy",
        "imports an existing file into the in-memory project",
    ),
    (
        "*.ImportChild",
        "imports an existing file into the in-memory project",
    ),
    ("*.ImportProject", "imports an existing project file"),
    (
        "*.ExternalImportProjectService",
        "imports an existing project file",
    ),
    (
        "*.RestoreDataToPLC",
        "reads an existing data file to restore to PLC (gated by PlcWrite policy)",
    ),
    ("*.Request", "reads a configuration request file"),
    (
        "*.SetProjectSettingsTemplate",
        "selects a template file to read for new projects",
    ),
    (
        "*.ContinueToManageIdOfMenu",
        "menu command forwarding with existing file path",
    ),
    ("*.GetUNCPath", "pure path conversion query"),
    (
        "*.GetSignatures",
        "reads signatures from a security database",
    ),
    (
        "*.InfoSOpenInfoServerR",
        "opens security info server read-only",
    ),
    ("*.PBSOpenProfileServerR", "opens profile server read-only"),
    ("*.UBSOpenUserServerR", "opens user server read-only"),
    ("*.PBSGetVersionFile", "getter query (out pointer)"),
    (
        "*.PBSSetVersionFile",
        "integer version flag, not a filesystem path",
    ),
    ("*.PBSGetLogFilePath", "getter query (out pointer)"),
    ("*.UBSGetVersionFile", "getter query (out pointer)"),
    (
        "*.UBSSetVersionFile",
        "integer version flag, not a filesystem path",
    ),
    (
        "*.UBSGetMagicNumberSERVERFile",
        "getter query (out pointer)",
    ),
    (
        "*.InitializeServer",
        "initializes FDT catalog from schema path",
    ),
    ("*.Init", "unit test initialization input file"),
    (
        "*.GetUnlockingIDPassword",
        "reads unlocking ID from existing file (private API)",
    ),
    (
        "*.IsApplicationProtected",
        "read-only protection query on existing file (private API)",
    ),
];

fn matches_allowlist(entry: &str, interface: &str, member: &str) -> bool {
    match entry.strip_prefix("*.") {
        Some(m) => m.eq_ignore_ascii_case(member),
        None => entry.eq_ignore_ascii_case(&format!("{interface}.{member}")),
    }
}

#[test]
fn catalog_path_taking_operations_are_all_guarded_or_reviewed() {
    let mut unreviewed = Vec::new();
    let mut used = vec![false; READ_ONLY_PATH_OPS_ALLOWLIST.len()];
    let mut guarded_count = 0usize;

    for profile in Profile::all() {
        let catalog = Catalog::load(profile).unwrap();
        for op in catalog.operations.values() {
            if op.kind == "event" || op.kind == "get" {
                continue;
            }
            let path_params: Vec<&str> = op
                .parameters
                .iter()
                .filter(|p| p.is_input() && is_path_like_param(&p.name))
                .map(|p| p.name.as_str())
                .collect();
            if path_params.is_empty() {
                continue;
            }
            let guarded = write_path_parameters(op);
            if !guarded.is_empty() {
                assert_eq!(
                    guarded, path_params,
                    "write op {} must guard ALL its path-like params",
                    op.id
                );
                guarded_count += 1;
                continue;
            }
            match READ_ONLY_PATH_OPS_ALLOWLIST
                .iter()
                .position(|(pat, _)| matches_allowlist(pat, &op.interface, &op.name))
            {
                Some(i) => used[i] = true,
                None => unreviewed.push(format!("{} -> {:?}", op.id, path_params)),
            }
        }
    }

    assert!(
        guarded_count >= 35,
        "expected at least 35 write-path operations guarded, found {guarded_count}"
    );
    assert!(
        unreviewed.is_empty(),
        "path-taking catalog operations must be guarded by write_path_parameters or reviewed:\n{}",
        unreviewed.join("\n")
    );
    for (i, hit) in used.iter().enumerate() {
        assert!(
            *hit,
            "stale READ_ONLY_PATH_OPS_ALLOWLIST entry: {}",
            READ_ONLY_PATH_OPS_ALLOWLIST[i].0
        );
    }
}

#[test]
fn xef_query_and_typed_error_hints_work_without_mcp() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Test" product="Control Expert" dateTime="date_and_time#2025-1-1-0:0:0" content="Project source file" DTDVersion="41"/>
  <contentHeader name="QueryTest" version="0.0.1"/>
  <dataBlock>
    <variables name="MotorRun" typeName="BOOL" topologicalAddress="%M10">
      <comment>Main motor command</comment>
    </variables>
    <variables name="MaxTemp" typeName="INT">
      <attribute name="IsConstant" value="-1"/>
    </variables>
  </dataBlock>
  <program>
    <identProgram name="MainSec" type="section" task="MAST"/>
    <STSource>MotorRun := TRUE;</STSource>
  </program>
</FEFExchangeFile>"#;

    let doc = parse_xml(xml).unwrap();
    let vars = query::query_variables(
        &doc,
        &XefVariablesParams {
            path: r"C:\dummy.xef".into(),
            text: Some("motor".into()),
            type_name: None,
            address: None,
            has_address: Some(true),
            is_constant: None,
            offset: 0,
            limit: Some(10),
        },
        10,
        false,
    );
    assert_eq!(vars["total"], 1);
    assert_eq!(vars["variables"][0]["name"], "MotorRun");

    let secs = query::query_sections(
        &doc,
        &XefSectionsParams {
            path: r"C:\dummy.xef".into(),
            task: Some("MAST".into()),
            language: Some("ST".into()),
            text: None,
            offset: 0,
            limit: Some(10),
        },
        10,
    );
    assert_eq!(secs["total"], 1);

    let err = query::read_section(&doc, "DoesNotExist").unwrap_err();
    assert_eq!(err.code, ErrorCode::SectionNotFound);
    assert_eq!(err.hint.as_deref(), Some(ErrorCode::SectionNotFound.hint()));

    // Codes that clients rely on keep their text.
    for code in [
        "file_error",
        "section_not_found",
        "screen_not_found",
        "xsd_validation_failed",
        "com_timeout",
        "runtime_wedged",
        "control_expert_disconnected",
        "read_only_mode",
        "overwrite_refused",
    ] {
        let known = ErrorCode::ALL.iter().find(|c| c.as_str() == code);
        let e = Error::new(*known.unwrap_or_else(|| panic!("{code} is gone")), "test");
        assert!(e.hint.is_some(), "expected hint for {code}");
        let serialized: Value = serde_json::to_value(&e).unwrap();
        assert_eq!(serialized["code"], code);
    }
}

/// Every writer goes through `files`, which leaves the destination alone when it fails and never
/// leaves its temporary file behind.
#[test]
fn replacing_a_file_is_all_or_nothing() {
    let dir = std::env::temp_dir().join(format!("ce-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("señales ñ.csv");
    write_file_checked(&target, b"one", false, None).unwrap();
    write_file_checked(&target, b"two", true, None).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"two");
    // A folder in the way cannot be replaced by a file.
    let folder = dir.join("folder");
    std::fs::create_dir_all(folder.join("inside")).unwrap();
    let err = write_file_checked(&folder, b"x", true, None).unwrap_err();
    assert_eq!(err.code, ErrorCode::FileError);
    assert!(folder.join("inside").is_dir());
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().contains("ce_tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
