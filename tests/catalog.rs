use controlexpert_com_mcp::{
    catalog::Catalog,
    versions::{
        DEFAULT_PROFILE, Profile, ProfileMatch, discover_installations,
        discovery::{
            BinaryVersion, Installation, compare_version_strings, expand_env_vars_with,
            infer_version_from_binary, sort_installations,
        },
        v15_1,
    },
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn catalog() -> Catalog {
    Catalog::load(Profile::select("15.1").unwrap()).unwrap()
}

#[test]
fn catalog_is_complete_and_interfaces_exist() {
    let profiles = Profile::all();
    assert!(!profiles.is_empty());
    for profile in profiles {
        let c = Catalog::load(profile.clone()).unwrap();
        assert!(!c.operations.is_empty(), "profile {}", profile.version);
        assert!(!c.interfaces.is_empty(), "profile {}", profile.version);
        for op in c.operations.values() {
            assert!(
                c.interfaces.contains_key(&op.interface),
                "profile {} op {} missing interface {}",
                profile.version,
                op.id,
                op.interface
            );
        }

        // Verify every COM quirk configured on the profile resolves in its embedded catalog.
        let com = profile.com;
        assert!(
            c.coclass(com.broker_class).is_ok(),
            "missing broker_class {}",
            com.broker_class
        );
        assert!(
            c.coclass(com.server_class).is_ok(),
            "missing server_class {}",
            com.server_class
        );
        for class_id in com.bootstrap_classes {
            assert!(
                c.coclass(class_id).is_ok(),
                "missing bootstrap_class {class_id}"
            );
        }
        for class_id in com.direct_activation_blocked_classes {
            assert!(
                c.coclass(class_id).is_ok(),
                "missing blocked class {class_id}"
            );
        }
        for iface in com.bootstrap_interfaces {
            assert!(
                c.interface(iface).is_ok(),
                "missing bootstrap_interface {iface}"
            );
        }
        assert!(c.interface(com.broker_interface).is_ok());
        assert!(c.interface(com.application_interface).is_ok());
        for op_id in [
            com.open_application_op,
            com.new_application_op,
            com.app_version_get_op,
            com.app_is_visible_get_op,
            com.app_project_get_op,
            com.app_select_target_get_op,
            com.app_is_connected_get_op,
            com.app_simulator_address_get_op,
            com.app_target_connection_close_op,
            com.display_start_op,
        ] {
            assert!(c.operation(op_id).is_ok(), "missing op {op_id}");
        }

        if profile.version == "15.1" {
            assert_eq!(c.operations.len(), 1277);
            assert_eq!(c.interfaces.len(), 120);
            assert_eq!(
                c.operations
                    .values()
                    .filter(|op| op.kind == "event")
                    .count(),
                54
            );
        }
    }
}

#[test]
fn validate_named_arguments_and_optional_defaults() {
    let c = catalog();
    let id = "UnityProServer.IVariables.Add:method";
    assert_eq!(
        c.prepare(id, &BTreeMap::new()).unwrap_err().code,
        "invalid_arguments"
    );
    let valid = BTreeMap::from([
        ("sVarName".into(), json!("MotorRun")),
        ("sTypeName".into(), json!("BOOL")),
    ]);
    assert!(c.prepare(id, &valid).is_ok());
    let mut invalid = valid;
    invalid.insert("typo".into(), json!(42));
    assert!(c.prepare(id, &invalid).is_err());
    assert!(
        c.prepare(
            "UnityProServer.IProject.Export:method",
            &BTreeMap::from([("FileNameToExport".into(), json!("C:\\temp\\out.xef"))])
        )
        .is_ok()
    );
    assert!(
        c.prepare(
            "UnityProServer.IProject.GetVersion:method",
            &BTreeMap::new()
        )
        .is_ok()
    );
    assert!(
        c.prepare(
            "UnityProServer.IProject.GetVersion:method",
            &BTreeMap::from([("plBuildVersion".into(), json!(2))])
        )
        .is_err()
    );
}

#[test]
fn enum_aliases_and_event_collections() {
    let c = catalog();
    let op = c.operation("UnityProServer.ISections.Add:method").unwrap();
    let language = &op.parameters[1].com_type;
    assert!(c.symbolic_enum(language, "not_a_language").is_err()); // Unknown names are never guessed.
    let enum_info = &c.enums["UnityProServer.epsrLanguage"];
    for value in enum_info["values"].as_array().unwrap() {
        assert_eq!(
            c.symbolic_enum(language, value["name"].as_str().unwrap())
                .unwrap(),
            value["value"]
        );
    }
    assert!(
        c.prepare("UnityProServer.IIOEvents.Add:method", &BTreeMap::new())
            .is_err()
    );
    assert!(!c.interfaces["UnityProServer.IIOEvents"].events);
    assert!(
        c.prepare(
            "UnityProServer.DIApplicationEvents.AfterSave:method",
            &BTreeMap::from([("VarSignature".into(), json!(0))])
        )
        .is_err()
    );
}

#[test]
fn version_is_exact_not_a_prefix() {
    let p = Profile::select("15.1").unwrap();
    for valid in ["15.1", "V15.1 - 22044", "15.01.0.0"] {
        assert!(p.accepts_runtime_version(valid), "{valid}");
    }
    for invalid in ["15.10", "15.2", "16.1", "unknown version"] {
        assert!(!p.accepts_runtime_version(invalid), "{invalid}");
    }
    assert!(Profile::select("99.9").is_err());
}

#[test]
fn generic_accepts_runtime_version_on_synthetic_profile() {
    let p = Profile {
        version: "16.0",
        major: 16,
        minor: 0,
        install_dir: r"C:\Program Files (x86)\Schneider Electric\Control Expert 16.0",
        catalog_json: "{}",
        com: v15_1::COM_QUIRKS,
    };
    for valid in ["16.0", "V16.0 - 999", "16.00.1.0"] {
        assert!(p.accepts_runtime_version(valid), "{valid}");
    }
    for invalid in ["16.10", "15.1"] {
        assert!(!p.accepts_runtime_version(invalid), "{invalid}");
    }
}

#[test]
fn supported_versions_and_profile_resolve_contract() {
    let supported = Profile::supported_versions();
    assert!(supported.contains(&"15.1"));
    assert!(supported.contains(&DEFAULT_PROFILE.version));
    let all_versions: Vec<&str> = Profile::all().into_iter().map(|p| p.version).collect();
    assert_eq!(supported, all_versions.as_slice());

    let (auto_profile, auto_match) = Profile::resolve("auto").unwrap();
    assert!(supported.contains(&auto_profile.version));
    let has_matching_install = discover_installations()
        .iter()
        .any(|inst| auto_profile.matches_installation(inst));
    if has_matching_install {
        assert_eq!(auto_match, ProfileMatch::Exact);
    } else {
        assert_eq!(auto_match, ProfileMatch::OfflineFallback);
    }

    let (upper_auto, _) = Profile::resolve("AUTO").unwrap();
    assert_eq!(upper_auto.version, auto_profile.version);

    for profile in Profile::all() {
        let (exact, exact_match) = Profile::resolve(profile.version).unwrap();
        assert_eq!(exact.version, profile.version);
        assert_eq!((exact.major, exact.minor), (profile.major, profile.minor));
        assert_eq!(exact_match, ProfileMatch::Exact);
    }

    let err = Profile::resolve("99.9").unwrap_err();
    assert_eq!(err.code, "unsupported_version");
    assert!(err.message.contains("15.1"));
}

#[test]
#[cfg_attr(not(windows), ignore = "uses Windows paths")]
fn discovery_version_sorting_env_expansion_and_fixed_build_non_fallback() {
    // 1. Numeric version sorting: "16.0" must sort after "9.1" and "15.10" after "15.2".
    assert!(compare_version_strings("9.1", "16.0").is_lt());
    assert!(compare_version_strings("15.2", "15.10").is_lt());
    assert!(compare_version_strings("16.0", "unknown").is_lt());

    let mk = |ver: &str| Installation {
        version: ver.to_owned(),
        install_dir: PathBuf::from(format!(r"C:\CE\{ver}")),
        pserver_dll: PathBuf::from(format!(r"C:\CE\{ver}\pserver.dll")),
        pserver_version: None,
        xsd_count: 0,
        source: "filesystem".to_owned(),
    };
    let mut installs = vec![
        mk("16.0"),
        mk("unknown"),
        mk("9.1"),
        mk("15.10"),
        mk("15.2"),
        mk("15.1"),
    ];
    sort_installations(&mut installs);
    let ordered: Vec<&str> = installs.iter().map(|i| i.version.as_str()).collect();
    assert_eq!(
        ordered,
        vec!["9.1", "15.1", "15.2", "15.10", "16.0", "unknown"]
    );

    // 2. REG_EXPAND_SZ environment variable expansion helper.
    let env_lookup = |name: &str| match name.to_ascii_lowercase().as_str() {
        "programfiles(x86)" => Some(r"C:\Program Files (x86)".to_owned()),
        "programfiles" => Some(r"C:\Program Files".to_owned()),
        _ => None,
    };
    assert_eq!(
        expand_env_vars_with(
            r"%ProgramFiles(x86)%\Schneider Electric\Control Expert 16.0",
            env_lookup
        ),
        r"C:\Program Files (x86)\Schneider Electric\Control Expert 16.0"
    );
    assert_eq!(
        expand_env_vars_with(r"%ProgramFiles%\Schneider Electric\CE", env_lookup),
        r"C:\Program Files\Schneider Electric\CE"
    );
    assert_eq!(
        expand_env_vars_with(r"%UNSET_VAR%\Schneider", env_lookup),
        r"%UNSET_VAR%\Schneider"
    );

    // 3. Never infer commercial CE version from internal VS_FIXEDFILEINFO build number 22.2.12.0.
    let internal_fixed_only = BinaryVersion {
        product_version: None,
        fixed_version: Some("22.2.12.0".to_owned()),
    };
    assert_eq!(internal_fixed_only.commercial_version(), None);
    assert_eq!(
        infer_version_from_binary(
            Some(&internal_fixed_only),
            Path::new(r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1"),
            None,
        ),
        "15.1"
    );
    assert_eq!(
        infer_version_from_binary(
            Some(&internal_fixed_only),
            Path::new(r"D:\CustomInstall\CE"),
            Some("V15.2"),
        ),
        "15.2"
    );
    assert_eq!(
        infer_version_from_binary(
            Some(&internal_fixed_only),
            Path::new(r"D:\CustomInstall\CE"),
            None,
        ),
        "unknown"
    );
}

#[test]
fn search_paginates_without_losing_contract_identity() {
    let c = catalog();
    let first = c.search("Build", None, 0, 1);
    let next = c.search("Build", None, 1, 1);
    assert!(first["total"].as_u64().unwrap() > 1);
    assert_ne!(first["items"][0]["id"], next["items"][0]["id"]);
    assert_eq!(
        c.search("", Some("UnityProServer.IVariables"), 0, 100)["total"],
        16
    );
}

#[test]
fn reported_sdk_version_is_the_one_in_the_manifest() {
    let manifest = include_str!("../Cargo.toml");
    let version = controlexpert_com_mcp::server::RMCP_SDK_VERSION
        .strip_prefix("RMCP ")
        .unwrap();
    assert!(manifest.contains(&format!("rmcp = {{ version = \"={version}\"")));
}
