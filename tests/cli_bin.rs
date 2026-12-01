use controlexpert_com_mcp::versions::Profile;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_controlexpert-com-mcp");

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ce-mcp-cli-bin-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn write_file(&self, name: &str, contents: &str) -> PathBuf {
        let file = self.path.join(name);
        fs::write(&file, contents).expect("write temp file");
        file
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("failed to spawn controlexpert-com-mcp binary")
}

const CLEAN_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-12-01-00:00:00" content="Project source file" DTDVersion="41"/>
  <contentHeader name="CliCleanProject" version="1.0.0"/>
  <logicConf>
    <resource resName="BMXP342020" resIdent="BMX P34 2020">
      <taskDesc task="MAST" taskType="cyclic" valueType="0" maxExecTime="250">
        <sectionDesc name="Main"/>
      </taskDesc>
    </resource>
  </logicConf>
  <dataBlock>
    <variables name="StartBtn" typeName="BOOL"/>
    <variables name="MotorRun" typeName="BOOL"/>
  </dataBlock>
  <program>
    <identProgram name="Main" type="section" task="MAST"/>
    <STSource>IF StartBtn THEN
  MotorRun := TRUE;
ELSE
  MotorRun := FALSE;
END_IF;
</STSource>
  </program>
</FEFExchangeFile>
"#;

const INVALID_XEF: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-12-01-00:00:00" content="Project source file" DTDVersion="41"/>
  <contentHeader name="CliBrokenProject" version="1.0.0"/>
  <logicConf>
    <resource resName="BMXP342020" resIdent="BMX P34 2020">
      <taskDesc task="MAST" taskType="cyclic" valueType="0" maxExecTime="250">
        <sectionDesc name="Main"/>
      </taskDesc>
    </resource>
  </logicConf>
  <dataBlock>
    <variables name="WordA" typeName="DINT" topologicalAddress="%MD10"/>
    <variables name="WordOverlap" typeName="INT" topologicalAddress="%MW11"/>
  </dataBlock>
  <program>
    <identProgram name="Main" type="section" task="MAST"/>
    <STSource>UndeclaredVar := 42;
</STSource>
  </program>
</FEFExchangeFile>
"#;

#[test]
fn help_flag_exits_zero_and_prints_usage() {
    for flag in ["--help", "-h"] {
        let out = run_cli(&[flag]);
        assert_eq!(out.status.code(), Some(0), "flag={flag}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("Usage:"), "stdout={stdout}");
        assert!(stdout.contains("controlexpert-com-mcp"), "stdout={stdout}");
        assert!(out.stderr.is_empty(), "stderr={:?}", out.stderr);
    }
}

#[test]
fn version_flag_exits_zero_and_prints_package_version() {
    for flag in ["--version", "-V"] {
        let out = run_cli(&[flag]);
        assert_eq!(out.status.code(), Some(0), "flag={flag}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(env!("CARGO_PKG_VERSION")),
            "expected crate version in stdout={stdout}"
        );
        assert!(stdout.contains("controlexpert-com-mcp"), "stdout={stdout}");
    }
}

#[test]
fn doctor_json_exits_cleanly_and_emits_valid_json() {
    let offline_out = run_cli(&["--profile", "offline", "--doctor", "--json"]);
    assert_eq!(
        offline_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&offline_out.stderr)
    );
    let offline_report: Value =
        serde_json::from_slice(&offline_out.stdout).expect("valid --doctor --json output");
    assert_eq!(offline_report["offline_ready"], true);
    assert_eq!(offline_report["healthy"], true);
    assert_eq!(offline_report["catalog"]["operations"], 1277);
    assert!(
        offline_report["supported_versions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|s| s == "15.1"))
    );

    let full_out = run_cli(&["--doctor", "--json"]);
    let full_report: Value =
        serde_json::from_slice(&full_out.stdout).expect("valid default --doctor --json output");
    assert_eq!(full_report["offline_ready"], true);
    let expected_code = if full_report["healthy"] == true { 0 } else { 1 };
    assert_eq!(full_out.status.code(), Some(expected_code));
}

#[test]
fn check_clean_xef_exits_zero() {
    let dir = TempTestDir::new("clean");
    let xef = dir.write_file("clean.xef", CLEAN_XEF);
    let xef_str = xef.to_str().expect("utf-8 temp path");

    let text_out = run_cli(&["check", xef_str]);
    assert_eq!(
        text_out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&text_out.stdout),
        String::from_utf8_lossy(&text_out.stderr)
    );
    assert!(String::from_utf8_lossy(&text_out.stdout).contains("[PASS]"));

    let json_out = run_cli(&["check", xef_str, "--format", "json"]);
    assert_eq!(json_out.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&json_out.stdout).expect("valid check JSON");
    assert_eq!(report["ok"], true);
    assert_eq!(report["errors"], 0);

    let sarif_out = run_cli(&["check", xef_str, "--format", "sarif"]);
    assert_eq!(sarif_out.status.code(), Some(0));
    let sarif: Value = serde_json::from_slice(&sarif_out.stdout).expect("valid SARIF JSON");
    assert_eq!(sarif["version"], "2.1.0");
}

#[test]
fn check_invalid_xef_exits_one() {
    let dir = TempTestDir::new("invalid");
    let xef = dir.write_file("invalid.xef", INVALID_XEF);
    let xef_str = xef.to_str().expect("utf-8 temp path");

    let out = run_cli(&["check", xef_str, "--format", "json"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("valid check JSON on failure");
    assert_eq!(report["ok"], false);
    assert!(report["errors"].as_u64().unwrap_or(0) >= 2);
}

#[test]
fn check_missing_file_exits_two() {
    let dir = TempTestDir::new("missing");
    let missing = dir.path().join("does_not_exist.xef");
    let missing_str = missing.to_str().expect("utf-8 temp path");

    let out = run_cli(&["check", missing_str]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!out.stderr.is_empty());

    let no_arg = run_cli(&["check"]);
    assert_eq!(no_arg.status.code(), Some(2));
}

#[test]
fn unknown_cli_flag_exits_nonzero() {
    let out = run_cli(&["--unknown-flag-xyz"]);
    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("Unknown argument"), "stderr={stderr}");

    let bad_check_flag = run_cli(&["check", "--unknown-check-flag"]);
    assert!(!bad_check_flag.status.success());
    assert_eq!(bad_check_flag.status.code(), Some(2));

    let bad_ver = run_cli(&["--ce-version", "99.9", "--version"]);
    assert!(!bad_ver.status.success());
    assert_eq!(bad_ver.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad_ver.stderr).contains("unsupported_version"));
}

#[test]
fn minified_catalog_is_identical_to_source_and_compacted() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let raw = fs::read_to_string(manifest_dir.join("control_expert_api_catalog.json"))
        .expect("read source catalog");
    let embedded = Profile::select("15.1").expect("15.1 profile").catalog_json;

    assert!(
        raw.len() > embedded.len() + 1_000_000,
        "expected >1 MB whitespace savings: raw={} embedded={}",
        raw.len(),
        embedded.len()
    );

    let source_json: Value = serde_json::from_str(&raw).expect("parse raw catalog");
    let embedded_json: Value = serde_json::from_str(embedded).expect("parse minified catalog");
    assert_eq!(embedded_json, source_json);
}
