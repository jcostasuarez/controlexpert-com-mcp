#![allow(clippy::print_stdout)]
//! Standalone CLI commands: `--doctor`, `--bench <path>`, and `check <path>`.

use crate::{
    catalog::Catalog,
    config::Config,
    policy::ExecutionPolicy,
    versions::{Installation, Profile, ProfileMatch},
    xef::{
        XefCache, overview,
        validate::{ValidateOptions, to_sarif, validate_project},
        xref::{build_cross_references, unused_audit},
    },
};
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const REQUIRED_ENV_VARS: &[&str] = &[
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
];

#[derive(Serialize)]
struct DiscoveredInstallationReport {
    #[serde(flatten)]
    installation: Installation,
    support_status: &'static str,
}

#[derive(Serialize)]
struct DoctorReport {
    version: String,
    ce_profile: String,
    profile_match: ProfileMatch,
    supported_versions: &'static [&'static str],
    healthy: bool,
    offline_ready: bool,
    com_ready: bool,
    installation: InstallCheck,
    discovered_installations: Vec<DiscoveredInstallationReport>,
    schemas: SchemaCheck,
    environment: EnvCheck,
    integrity_log: IntegrityLogCheck,
    catalog: CatalogCheck,
    execution_policy: serde_json::Value,
    temp_dir: TempCheck,
}

#[derive(Serialize)]
struct InstallCheck {
    status: &'static str,
    install_dir: String,
    install_dir_exists: bool,
    pserver_dll_exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pserver_version: Option<String>,
    compatible: bool,
}

#[derive(Serialize)]
struct SchemaCheck {
    status: &'static str,
    dir: String,
    xsd_count: usize,
}

#[derive(Serialize)]
struct EnvCheck {
    status: &'static str,
    present: Vec<String>,
    missing: Vec<String>,
}

#[derive(Serialize)]
struct IntegrityLogCheck {
    status: &'static str,
    path: String,
    exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_bytes: Option<u64>,
}

#[derive(Serialize)]
struct CatalogCheck {
    status: &'static str,
    libraries: usize,
    interfaces: usize,
    operations: usize,
    dispatch_invocable: usize,
}

#[derive(Serialize)]
struct TempCheck {
    status: &'static str,
    path: String,
    backup_files: usize,
}

fn round2(ms: f64) -> f64 {
    (ms * 100.0).round() / 100.0
}

pub fn run_doctor(cfg: &Config) -> ExitCode {
    let (profile, profile_match) = match Profile::resolve(&cfg.ce_version) {
        Ok(resolved) => resolved,
        Err(e) => {
            eprintln!("--doctor: {e}");
            return ExitCode::from(2);
        }
    };
    run_doctor_with_profile(cfg, profile, profile_match)
}

pub fn run_doctor_with_profile(
    cfg: &Config,
    profile: Profile,
    profile_match: ProfileMatch,
) -> ExitCode {
    let catalog = match Catalog::load(profile.clone()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("--doctor: failed to load embedded catalog: {e}");
            return ExitCode::from(2);
        }
    };

    let all_profiles = Profile::all();
    let discovered_installations: Vec<DiscoveredInstallationReport> =
        crate::versions::discover_installations()
            .into_iter()
            .map(|installation| {
                let supported = all_profiles
                    .iter()
                    .any(|p| p.matches_installation(&installation));
                DiscoveredInstallationReport {
                    installation,
                    support_status: if supported {
                        "exact"
                    } else {
                        "unsupported_com_offline_ok"
                    },
                }
            })
            .collect();
    let install_path = profile.resolved_install_dir();
    let install_dir_exists = install_path.is_dir();
    let pserver_path = install_path.join("pserver.dll");
    let pserver_dll_exists = pserver_path.is_file();
    let pserver_version = read_dll_version(&pserver_path);
    let compatible = pserver_version
        .as_deref()
        .is_some_and(|v| profile.accepts_runtime_version(v));
    let install_status = if compatible {
        "ok"
    } else if install_dir_exists {
        "warn"
    } else {
        "offline_only"
    };

    let schema_dir = install_path.join("SrcXmlSchema");
    let xsd_count = std::fs::read_dir(&schema_dir)
        .ok()
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("xsd"))
                })
                .count()
        })
        .unwrap_or(0);

    let mut present = Vec::new();
    let mut missing = Vec::new();
    for &var in REQUIRED_ENV_VARS {
        if std::env::var_os(var).is_some_and(|v| !v.is_empty()) {
            present.push(var.to_owned());
        } else {
            missing.push(var.to_owned());
        }
    }

    let integrity_path =
        PathBuf::from(r"C:\ProgramData\Schneider Electric\CommonControlExpert\IntegrityCheck.err");
    let integrity_meta = std::fs::metadata(&integrity_path).ok();
    let integrity_exists = integrity_meta.is_some();
    let integrity_size = integrity_meta.map(|m| m.len());

    let dispatch_invocable = catalog
        .operations
        .values()
        .filter(|o| catalog.invocation_reason(o).is_none())
        .count();

    let temp_dir = std::env::temp_dir().join("controlexpert-com-mcp");
    let backup_files = std::fs::read_dir(&temp_dir)
        .ok()
        .map(|rd| rd.flatten().count())
        .unwrap_or(0);

    let com_ready = compatible && missing.is_empty();
    let offline_ready = true;
    let healthy = offline_ready && (com_ready || cfg.profile.is_offline_only());

    let report = DoctorReport {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        ce_profile: profile.version.to_owned(),
        profile_match,
        supported_versions: Profile::supported_versions(),
        healthy,
        offline_ready,
        com_ready,
        installation: InstallCheck {
            status: install_status,
            install_dir: install_path.display().to_string(),
            install_dir_exists,
            pserver_dll_exists,
            pserver_version: pserver_version.clone(),
            compatible,
        },
        discovered_installations,
        schemas: SchemaCheck {
            status: if xsd_count > 0 { "ok" } else { "info" },
            dir: schema_dir.display().to_string(),
            xsd_count,
        },
        environment: EnvCheck {
            status: if missing.is_empty() { "ok" } else { "warn" },
            present,
            missing: missing.clone(),
        },
        integrity_log: IntegrityLogCheck {
            status: if integrity_exists && integrity_size.unwrap_or(0) > 0 {
                "warn"
            } else {
                "ok"
            },
            path: integrity_path.display().to_string(),
            exists: integrity_exists,
            size_bytes: integrity_size,
        },
        catalog: CatalogCheck {
            status: "ok",
            libraries: catalog.document["libraries"].as_array().map_or(0, Vec::len),
            interfaces: catalog.interfaces.len(),
            operations: catalog.operations.len(),
            dispatch_invocable,
        },
        execution_policy: ExecutionPolicy::from_env().snapshot(),
        temp_dir: TempCheck {
            status: "ok",
            path: temp_dir.display().to_string(),
            backup_files,
        },
    };

    if cfg.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        println!(
            "controlexpert-com-mcp {} (profile: {}, CE {} [{}], supported: {})",
            report.version,
            cfg.profile.as_str(),
            report.ce_profile,
            report.profile_match.as_str(),
            report.supported_versions.join(", ")
        );
        println!(
            "[{}] Installation  {} (pserver.dll: {})",
            tag(report.installation.status),
            report.installation.install_dir,
            report
                .installation
                .pserver_version
                .as_deref()
                .unwrap_or("not detected")
        );
        if report.discovered_installations.is_empty() {
            println!("[INFO] Discovered    0 local Control Expert installations detected");
        } else {
            println!(
                "[OK] Discovered    {} local installation(s):",
                report.discovered_installations.len()
            );
            for entry in &report.discovered_installations {
                let inst = &entry.installation;
                println!(
                    "     - CE {} [{}] at {} (pserver: {}, {} XSDs, via {})",
                    inst.version,
                    entry.support_status,
                    inst.install_dir.display(),
                    inst.pserver_version.as_deref().unwrap_or("not detected"),
                    inst.xsd_count,
                    inst.source
                );
            }
        }
        println!(
            "[{}] SrcXmlSchema  {} XSD files in {}",
            tag(report.schemas.status),
            report.schemas.xsd_count,
            report.schemas.dir
        );
        println!(
            "[{}] Environment   {}/{} required Windows folder vars present{}",
            tag(report.environment.status),
            report.environment.present.len(),
            REQUIRED_ENV_VARS.len(),
            if missing.is_empty() {
                String::new()
            } else {
                format!(" (missing: {})", missing.join(", "))
            }
        );
        println!(
            "[{}] IntegrityLog  {} ({})",
            tag(report.integrity_log.status),
            report.integrity_log.path,
            if report.integrity_log.exists {
                format!("{} bytes", report.integrity_log.size_bytes.unwrap_or(0))
            } else {
                "absent".into()
            }
        );
        println!(
            "[OK] Catalog       {} libs, {} interfaces, {} operations ({} IDispatch)",
            report.catalog.libraries,
            report.catalog.interfaces,
            report.catalog.operations,
            report.catalog.dispatch_invocable
        );
        println!("[OK] OfflineEngine .XEF / .ZEF / .XSY / .XFM ready (no Control Expert required)");
        println!(
            "[OK] TempBackups   {} ({} file(s))",
            report.temp_dir.path, report.temp_dir.backup_files
        );
    }

    if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn tag(status: &str) -> &'static str {
    match status {
        "ok" => "OK",
        "warn" => "WARN",
        "offline_only" => "OFFLINE",
        _ => "INFO",
    }
}

pub fn run_bench(cfg: &Config, path: &Path) -> ExitCode {
    if !path.is_file() {
        eprintln!("--bench: file does not exist: {}", path.display());
        return ExitCode::from(2);
    }
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let cache = XefCache::new();

    let t0 = Instant::now();
    let (doc, cold_hit) = match cache.load(path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("--bench: parse failed: {e}");
            return ExitCode::from(2);
        }
    };
    let cold_parse_ms = round2(t0.elapsed().as_secs_f64() * 1000.0);

    let t1 = Instant::now();
    let (_, warm_hit) = cache.load(path).unwrap();
    let warm_parse_ms = round2(t1.elapsed().as_secs_f64() * 1000.0);

    let t2 = Instant::now();
    let _ov = overview(&doc);
    let overview_ms = round2(t2.elapsed().as_secs_f64() * 1000.0);

    let t3 = Instant::now();
    let xref = build_cross_references(&doc);
    let xref_ms = round2(t3.elapsed().as_secs_f64() * 1000.0);

    let t4 = Instant::now();
    let val = validate_project(&doc, ValidateOptions::full());
    let validate_ms = round2(t4.elapsed().as_secs_f64() * 1000.0);

    let t5 = Instant::now();
    let unused = unused_audit(&doc);
    let unused_ms = round2(t5.elapsed().as_secs_f64() * 1000.0);

    let report = json!({
        "file": path.display().to_string(),
        "size_bytes": size_bytes,
        "kind": doc.kind,
        "counts": {
            "variables": doc.variables.len(),
            "ddts": doc.ddts.len(),
            "dfbs": doc.dfbs.len(),
            "sections": doc.sections.len(),
            "screens": doc.screens.len(),
            "cross_references": xref.references.len(),
            "unused_items": unused.total_unused_items,
            "validation_errors": val.errors,
            "validation_warnings": val.warnings
        },
        "timings_ms": {
            "cold_parse": cold_parse_ms,
            "cold_cache_hit": cold_hit,
            "warm_parse": warm_parse_ms,
            "warm_cache_hit": warm_hit,
            "overview": overview_ms,
            "cross_references": xref_ms,
            "validate": validate_ms,
            "unused_audit": unused_ms
        }
    });

    if cfg.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        println!(
            "Benchmark: {} ({} bytes, {:?})",
            path.display(),
            size_bytes,
            doc.kind
        );
        println!(
            "  Counts: {} vars, {} DDTs, {} DFBs, {} sections, {} screens",
            doc.variables.len(),
            doc.ddts.len(),
            doc.dfbs.len(),
            doc.sections.len(),
            doc.screens.len()
        );
        println!("  Cold parse:       {cold_parse_ms:.2} ms (cache_hit={cold_hit})");
        println!("  Warm parse:       {warm_parse_ms:.2} ms (cache_hit={warm_hit})");
        println!("  Overview:         {overview_ms:.2} ms");
        println!(
            "  Cross-references: {xref_ms:.2} ms ({} referenced)",
            xref.referenced_variables
        );
        println!(
            "  Static validate:  {validate_ms:.2} ms ({} err, {} warn)",
            val.errors, val.warnings
        );
        println!(
            "  Unused audit:     {unused_ms:.2} ms ({} unused items)",
            unused.total_unused_items
        );
    }

    ExitCode::SUCCESS
}

/// Headless CI subcommand:
/// `controlexpert-com-mcp check <path.xef|.zef|.xsy|.xfm> [--format text|json|sarif] [--fail-on-warnings] [--include-unused]`
pub fn run_check_cli(args: &[String]) -> ExitCode {
    let mut path: Option<PathBuf> = None;
    let mut format = "text".to_owned();
    let mut fail_on_warnings = false;
    let mut include_unused = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                eprintln!(
                    "Usage: controlexpert-com-mcp check <path.xef|.zef|.xsy|.xfm> [--format text|json|sarif] [--fail-on-warnings] [--include-unused]"
                );
                return ExitCode::SUCCESS;
            }
            "--format" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    eprintln!("check: missing value for --format");
                    return ExitCode::from(2);
                };
                let f = v.to_ascii_lowercase();
                if !matches!(f.as_str(), "text" | "json" | "sarif") {
                    eprintln!("check: unknown format '{v}' (use text, json, or sarif)");
                    return ExitCode::from(2);
                }
                format = f;
            }
            "--fail-on-warnings" => fail_on_warnings = true,
            "--include-unused" => include_unused = true,
            other if other.starts_with('-') => {
                eprintln!("check: unknown option '{other}'");
                return ExitCode::from(2);
            }
            p => {
                if path.is_some() {
                    eprintln!("check: unexpected positional argument '{p}'");
                    return ExitCode::from(2);
                }
                path = Some(PathBuf::from(p));
            }
        }
        i += 1;
    }

    let Some(file_path) = path else {
        eprintln!("check: missing file path (.XEF/.ZEF/.XSY/.XFM)");
        return ExitCode::from(2);
    };

    let doc = match crate::xef::parse::parse_file(&file_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("check: {e}");
            return ExitCode::from(2);
        }
    };

    let report = validate_project(
        &doc,
        ValidateOptions {
            include_st_lint: true,
            include_unused,
        },
    );

    match format.as_str() {
        "text" => {
            for d in &report.diagnostics {
                println!(
                    "[{}] {} ({}) {}",
                    d.severity.to_ascii_uppercase(),
                    d.code,
                    d.location,
                    d.message
                );
            }
            println!(
                "Summary: {} error(s), {} warning(s) [{}]",
                report.errors,
                report.warnings,
                if report.ok { "PASS" } else { "FAIL" }
            );
        }
        "json" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_default()
            );
        }
        "sarif" => {
            let sarif = to_sarif(&report, &file_path);
            println!(
                "{}",
                serde_json::to_string_pretty(&sarif).unwrap_or_default()
            );
        }
        _ => unreachable!(),
    }

    if report.errors > 0 || (fail_on_warnings && report.warnings > 0) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(windows)]
fn read_dll_version(path: &Path) -> Option<String> {
    use std::ffi::c_void;
    use std::ptr;
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    use windows::core::PCWSTR;

    if !path.is_file() {
        return None;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            Some(0),
            size,
            buf.as_mut_ptr() as *mut c_void,
        )
        .ok()?;
    }
    let mut value_ptr: *mut c_void = ptr::null_mut();
    let mut value_len = 0u32;
    let mut translations = vec![(0x0409u16, 0x04b0u16), (0x0409, 0x04e4)];
    let trans_q: Vec<u16> = "\\VarFileInfo\\Translation"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    if unsafe {
        VerQueryValueW(
            buf.as_ptr() as *const c_void,
            PCWSTR(trans_q.as_ptr()),
            &mut value_ptr,
            &mut value_len,
        )
    }
    .as_bool()
        && !value_ptr.is_null()
    {
        let vals =
            unsafe { std::slice::from_raw_parts(value_ptr.cast::<u16>(), value_len as usize / 2) };
        translations.splice(0..0, vals.as_chunks::<2>().0.iter().map(|v| (v[0], v[1])));
    }
    for (lang, page) in translations {
        let q: Vec<u16> = format!("\\StringFileInfo\\{lang:04x}{page:04x}\\ProductVersion")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        if unsafe {
            VerQueryValueW(
                buf.as_ptr() as *const c_void,
                PCWSTR(q.as_ptr()),
                &mut value_ptr,
                &mut value_len,
            )
        }
        .as_bool()
            && !value_ptr.is_null()
            && value_len > 0
        {
            let value = String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(value_ptr.cast::<u16>(), value_len as usize)
            });
            let nums: Vec<_> = value
                .split(|c: char| !c.is_ascii_digit())
                .filter(|s| !s.is_empty())
                .collect();
            if nums.len() >= 2 {
                return Some(nums.join("."));
            }
        }
    }
    let sub: Vec<u16> = "\\".encode_utf16().chain(Some(0)).collect();
    let ok = unsafe {
        VerQueryValueW(
            buf.as_ptr() as *const c_void,
            PCWSTR(sub.as_ptr()),
            &mut value_ptr,
            &mut value_len,
        )
    };
    if !ok.as_bool() || value_ptr.is_null() {
        return None;
    }
    let info = unsafe { &*(value_ptr as *const VS_FIXEDFILEINFO) };
    Some(format!(
        "{}.{}.{}.{}",
        info.dwProductVersionMS >> 16,
        info.dwProductVersionMS & 0xFFFF,
        info.dwProductVersionLS >> 16,
        info.dwProductVersionLS & 0xFFFF
    ))
}

#[cfg(not(windows))]
fn read_dll_version(_path: &Path) -> Option<String> {
    None
}
