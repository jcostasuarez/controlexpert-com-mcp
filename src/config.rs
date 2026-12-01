//! CLI configuration, tool profiles, and path write-protection.

use std::path::{Path, PathBuf};
use std::time::Duration;

pub const USAGE: &str = "\
controlexpert-com-mcp: Offline-first & COM/UDE MCP server (stdio) for EcoStruxure Control Expert

Usage:
  controlexpert-com-mcp [options]
  controlexpert-com-mcp check <path.xef|.zef|.xsy|.xfm> [--format text|json|sarif] [--fail-on-warnings]

Options:
  --ce-version <auto|15.1>  Control Expert profile version (default: auto)
  --profile <profile>       Exposed MCP tool profile: full (default), offline, or compact
  --offline-only            Alias for --profile offline (hides COM session tools)
  --slow-call-ms <ms>       Wait warning interval for slow COM calls (default: 10000)
  --protect <dir>           Directory where offline writes are never allowed (repeatable)
  --doctor                  Run environment diagnostics without starting the server
  --bench <path>            Run cold vs. warm offline benchmark on a .XEF/.ZEF/.XSY file
  --json                    With --doctor or --bench, print output in JSON format
  -V, --version             Print version and exit
  -h, --help                Show this help message

Notes:
  As an MCP server, stdout carries only JSON-RPC and diagnostics go to stderr.
  With --doctor, --bench, or `check`, output is written to stdout.";

/// Profile of tools exposed by the MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolProfile {
    /// All tools: catalog, offline XEF/ZEF/XFM engine, high-level COM project ops, and low-level COM/UDE.
    #[default]
    Full,
    /// Catalog and pure-Rust offline XEF/ZEF/XFM/XSY tools (no Control Expert COM session required).
    Offline,
    /// Compact set of essential tools for low schema token consumption.
    Compact,
}

impl ToolProfile {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "offline" => Ok(Self::Offline),
            "compact" => Ok(Self::Compact),
            other => Err(format!(
                "--profile: unknown value '{other}' (use full, offline, or compact)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Offline => "offline",
            Self::Compact => "compact",
        }
    }

    pub fn is_offline_only(self) -> bool {
        matches!(self, Self::Offline)
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub ce_version: String,
    pub slow_call_after: Duration,
    pub profile: ToolProfile,
    pub protected_dirs: Vec<PathBuf>,
    pub doctor: bool,
    pub bench: Option<PathBuf>,
    pub json: bool,
    pub version: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ce_version: "auto".to_owned(),
            slow_call_after: Duration::from_secs(10),
            profile: ToolProfile::Full,
            protected_dirs: Vec::new(),
            doctor: false,
            bench: None,
            json: false,
            version: false,
        }
    }
}

impl Config {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut cfg = Self::default();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            let mut val = |name: &str| it.next().ok_or_else(|| format!("Missing value for {name}"));
            match arg.as_str() {
                "-h" | "--help" => return Ok(None),
                "-V" | "--version" => cfg.version = true,
                "--ce-version" => cfg.ce_version = val(&arg)?,
                "--slow-call-ms" => {
                    let raw = val(&arg)?;
                    let ms: u64 = raw
                        .parse()
                        .map_err(|_| format!("--slow-call-ms: '{raw}' is not a valid number"))?;
                    if ms == 0 {
                        return Err("--slow-call-ms must be greater than zero".into());
                    }
                    cfg.slow_call_after = Duration::from_millis(ms);
                }
                "--profile" => cfg.profile = ToolProfile::parse(&val(&arg)?)?,
                "--offline-only" => cfg.profile = ToolProfile::Offline,
                "--protect" => cfg.protected_dirs.push(PathBuf::from(val(&arg)?)),
                "--doctor" => cfg.doctor = true,
                "--bench" => cfg.bench = Some(PathBuf::from(val(&arg)?)),
                "--json" => cfg.json = true,
                other => return Err(format!("Unknown argument: {other}")),
            }
        }
        if cfg.doctor && cfg.bench.is_some() {
            return Err("--doctor and --bench are mutually exclusive".into());
        }
        if cfg.json && !cfg.doctor && cfg.bench.is_none() {
            return Err("--json is only valid with --doctor or --bench".into());
        }
        Ok(Some(cfg))
    }
}

/// Checks whether writing to `target` is forbidden because it lies inside a protected
/// directory or the Control Expert installation directory.
pub fn check_write_allowed(
    target: &Path,
    protected_dirs: &[PathBuf],
    install_dir: &str,
) -> Result<(), String> {
    let norm = normalize_for_compare(target);
    let install_norm = normalize_for_compare(Path::new(install_dir));
    if !install_norm.is_empty() && path_starts_with(&norm, &install_norm) {
        return Err(format!(
            "Refusing to write inside the Control Expert installation directory: {}",
            target.display()
        ));
    }
    for dir in protected_dirs {
        let dir_norm = normalize_for_compare(dir);
        if !dir_norm.is_empty() && path_starts_with(&norm, &dir_norm) {
            return Err(format!(
                "Refusing to write inside protected directory {}: {}",
                dir.display(),
                target.display()
            ));
        }
    }
    Ok(())
}

fn normalize_for_compare(path: &Path) -> String {
    let resolved = path
        .canonicalize()
        .or_else(|_| {
            path.parent()
                .and_then(|p| p.canonicalize().ok())
                .map(|parent| match path.file_name() {
                    Some(name) => parent.join(name),
                    None => parent,
                })
                .ok_or_else(|| std::io::Error::other("not resolvable"))
        })
        .unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_ascii_lowercase()
}

fn path_starts_with(path: &str, dir: &str) -> bool {
    path == dir || (path.starts_with(dir) && path.as_bytes().get(dir.len()).copied() == Some(b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Config>, String> {
        Config::parse(s.split_whitespace().map(String::from))
    }

    #[test]
    fn parses_profiles_and_modes() {
        let default_cfg = parse("").unwrap().unwrap();
        assert_eq!(default_cfg.profile, ToolProfile::Full);
        assert_eq!(default_cfg.ce_version, "auto");
        assert_eq!(
            parse("--ce-version 15.1").unwrap().unwrap().ce_version,
            "15.1"
        );
        assert_eq!(
            parse("--profile offline").unwrap().unwrap().profile,
            ToolProfile::Offline
        );
        assert_eq!(
            parse("--offline-only").unwrap().unwrap().profile,
            ToolProfile::Offline
        );
        assert_eq!(
            parse("--profile COMPACT").unwrap().unwrap().profile,
            ToolProfile::Compact
        );
        assert!(parse("--profile bogus").is_err());

        let c = parse("--doctor --json").unwrap().unwrap();
        assert!(c.doctor && c.json);
        let c = parse("--bench C:\\work\\p.xef --json").unwrap().unwrap();
        assert_eq!(c.bench, Some(PathBuf::from(r"C:\work\p.xef")));
        assert!(parse("--doctor --bench p.xef").is_err());
        assert!(parse("--json").is_err());
        assert!(parse("-V").unwrap().unwrap().version);
        assert!(parse("--help").unwrap().is_none());
    }

    #[test]
    fn enforces_write_protection() {
        let protected = vec![PathBuf::from(r"C:\Protected\Plant")];
        assert!(
            check_write_allowed(
                Path::new(r"C:\Protected\Plant\sub\proj.xef"),
                &protected,
                r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1"
            )
            .is_err()
        );
        assert!(
            check_write_allowed(
                Path::new(r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1\foo.xef"),
                &protected,
                r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1"
            )
            .is_err()
        );
        assert!(
            check_write_allowed(
                Path::new(r"C:\Work\proj.xef"),
                &protected,
                r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1"
            )
            .is_ok()
        );
    }
}
