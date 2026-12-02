//! CLI configuration, tool profiles, and unified path write-protection (`PathPolicy`).

use crate::{
    catalog::Operation,
    error::{Error, ErrorCode, Result as CeResult},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const ENV_PROTECT: &str = "CE_MCP_PROTECT";
pub const ENV_ALLOW_ROOTS: &str = "CE_MCP_ALLOW_ROOTS";
pub const ENV_READ_ONLY: &str = "CE_MCP_READ_ONLY";

pub const USAGE: &str = "\
controlexpert-com-mcp: Offline-first & COM/UDE MCP server (stdio) for EcoStruxure Control Expert

Usage:
  controlexpert-com-mcp [options]
  controlexpert-com-mcp check <path.xef|.zef|.xsy|.xfm> [--format text|json|sarif] [--fail-on-warnings] [--include-unused]

Options:
  --ce-version <auto|15.1>  Control Expert profile version (default: auto)
  --profile <profile>       Exposed MCP tool profile: full (default), offline, or compact
  --offline-only            Alias for --profile offline (hides COM session tools)
  --slow-call-ms <ms>       Wait warning interval for slow COM calls (default: 10000)
  --protect <dir>           Absolute directory where writes are never allowed (repeatable; env: CE_MCP_PROTECT)
  --allow-root <dir>        Restrict all writes to inside these absolute roots (repeatable; env: CE_MCP_ALLOW_ROOTS)
  --read-only               Hide/block all mutating tools and file writes (env: CE_MCP_READ_ONLY=1)
  --doctor                  Run environment diagnostics without starting the server
  --bench <path>            Run cold vs. warm offline benchmark on a .XEF/.ZEF/.XSY file
  --json                    With --doctor or --bench, print output in JSON format
  -V, --version             Print version and exit
  -h, --help                Show this help message

Notes:
  All value options accept both `--flag value` and `--flag=value`.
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
    pub allowed_roots: Vec<PathBuf>,
    pub read_only: bool,
    pub path_policy: Arc<PathPolicy>,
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
            allowed_roots: Vec::new(),
            read_only: false,
            path_policy: Arc::new(PathPolicy::default()),
            doctor: false,
            bench: None,
            json: false,
            version: false,
        }
    }
}

impl Config {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        Self::parse_with_env(args, |name| std::env::var(name).ok())
    }

    pub fn parse_with_env(
        args: impl IntoIterator<Item = String>,
        get_env: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, String> {
        let mut cfg = Self::default();

        if let Some(raw_protect) = get_env(ENV_PROTECT) {
            for entry in split_env_paths(&raw_protect) {
                let p = validate_absolute_dir_arg(ENV_PROTECT, entry)?;
                cfg.protected_dirs.push(p);
            }
        }
        if let Some(raw_roots) = get_env(ENV_ALLOW_ROOTS) {
            for entry in split_env_paths(&raw_roots) {
                let p = validate_absolute_dir_arg(ENV_ALLOW_ROOTS, entry)?;
                cfg.allowed_roots.push(p);
            }
        }
        if get_env(ENV_READ_ONLY).as_deref().map(str::trim) == Some("1") {
            cfg.read_only = true;
        }

        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            let (flag, inline_val) = match arg.split_once('=') {
                Some((k, v)) if k.starts_with("--") => (k, Some(v.to_owned())),
                _ => (arg.as_str(), None),
            };
            let mut take_val = |name: &str, inline: Option<String>| -> Result<String, String> {
                match inline {
                    Some(v) if !v.is_empty() => Ok(v),
                    Some(_) => Err(format!("Missing value for {name}")),
                    None => it.next().ok_or_else(|| format!("Missing value for {name}")),
                }
            };
            match flag {
                "-h" | "--help" => return Ok(None),
                "-V" | "--version" => {
                    if inline_val.is_some() {
                        return Err(format!("{flag} does not take a value"));
                    }
                    cfg.version = true;
                }
                "--ce-version" => cfg.ce_version = take_val(flag, inline_val)?,
                "--slow-call-ms" => {
                    let raw = take_val(flag, inline_val)?;
                    let ms: u64 = raw
                        .parse()
                        .map_err(|_| format!("--slow-call-ms: '{raw}' is not a valid number"))?;
                    if ms == 0 {
                        return Err("--slow-call-ms must be greater than zero".into());
                    }
                    cfg.slow_call_after = Duration::from_millis(ms);
                }
                "--profile" => cfg.profile = ToolProfile::parse(&take_val(flag, inline_val)?)?,
                "--offline-only" => {
                    if inline_val.is_some() {
                        return Err("--offline-only does not take a value".into());
                    }
                    cfg.profile = ToolProfile::Offline;
                }
                "--protect" => {
                    let raw = take_val(flag, inline_val)?;
                    cfg.protected_dirs
                        .push(validate_absolute_dir_arg("--protect", &raw)?);
                }
                "--allow-root" => {
                    let raw = take_val(flag, inline_val)?;
                    cfg.allowed_roots
                        .push(validate_absolute_dir_arg("--allow-root", &raw)?);
                }
                "--read-only" => {
                    if inline_val.is_some() {
                        return Err("--read-only does not take a value".into());
                    }
                    cfg.read_only = true;
                }
                "--doctor" => {
                    if inline_val.is_some() {
                        return Err("--doctor does not take a value".into());
                    }
                    cfg.doctor = true;
                }
                "--bench" => cfg.bench = Some(PathBuf::from(take_val(flag, inline_val)?)),
                "--json" => {
                    if inline_val.is_some() {
                        return Err("--json does not take a value".into());
                    }
                    cfg.json = true;
                }
                _ => return Err(format!("Unknown argument: {arg}")),
            }
        }
        if cfg.doctor && cfg.bench.is_some() {
            return Err("--doctor and --bench are mutually exclusive".into());
        }
        if cfg.json && !cfg.doctor && cfg.bench.is_none() {
            return Err("--json is only valid with --doctor or --bench".into());
        }
        cfg.path_policy = Arc::new(PathPolicy::new(
            cfg.protected_dirs.clone(),
            cfg.allowed_roots.clone(),
            cfg.read_only,
        )?);
        Ok(Some(cfg))
    }

    /// Builds the effective [`PathPolicy`] for a server instance, merging any
    /// direct struct fields (`protected_dirs`, `allowed_roots`, `read_only`)
    /// with `path_policy`, plus automatic system protections for the resolved
    /// Control Expert installation directory and `%CommonProgramFiles%` Schneider
    /// Electric directories.
    pub fn build_effective_path_policy(&self, resolved_install_dir: &Path) -> CeResult<PathPolicy> {
        let mut protected = self.protected_dirs.clone();
        for p in self.path_policy.protected_dirs() {
            if !protected.contains(p) {
                protected.push(p.clone());
            }
        }
        let mut allowed = self.allowed_roots.clone();
        for r in self.path_policy.allowed_roots() {
            if !allowed.contains(r) {
                allowed.push(r.clone());
            }
        }
        let read_only = self.read_only || self.path_policy.is_read_only();
        let base = PathPolicy::new(protected, allowed, read_only).map_err(Error::invalid)?;
        Ok(base.with_system_protections(resolved_install_dir))
    }
}

fn split_env_paths(raw: &str) -> Vec<&str> {
    let sep = if cfg!(windows) { ';' } else { ':' };
    raw.split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn validate_absolute_dir_arg(source: &str, raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(format!("{source}: path must not be empty or contain NUL"));
    }
    let path = PathBuf::from(trimmed);
    if !is_strictly_absolute(&path) {
        return Err(format!(
            "{source}: '{trimmed}' must be an absolute directory path"
        ));
    }
    Ok(path)
}

/// Returns `true` if `path` is strictly absolute (on Windows: drive-letter root
/// like `C:\...`, UNC `\\server\share\...`, or verbatim `\\?\...`; not bare
/// `\foo` or drive-relative `C:foo`).
pub fn is_strictly_absolute(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') {
        return false;
    }
    if cfg!(windows) {
        if path.is_absolute() {
            return true;
        }
        // Handle forward-slash UNC paths like `//server/share/dir`.
        if let Some(rest) = raw.strip_prefix("//") {
            let mut parts = rest.split('/').filter(|s| !s.is_empty());
            return parts.next().is_some() && parts.next().is_some();
        }
        false
    } else {
        path.is_absolute()
    }
}

/// Platform-normalized path representation for safe component-wise prefix checks.
///
/// Handles Windows verbatim drive (`\\?\C:\...`), verbatim UNC
/// (`\\?\UNC\server\share\...`), standard UNC (`\\server\share\...`), lexical
/// `.` / `..` folding, ancestor canonicalization, and Unicode case-folding on
/// Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedPath {
    prefix: String,
    components: Vec<String>,
}

impl NormalizedPath {
    /// Normalizes `path` by resolving `.` / `..`, canonicalizing the deepest
    /// existing ancestor on disk, stripping `\\?\` / `\\?\UNC\`, and folding
    /// case on Windows.
    pub fn from_path(path: &Path) -> Self {
        let raw = path.to_string_lossy();
        let lexical = Self::parse_lexical(&raw);
        let candidate = lexical.to_os_path();

        // Walk up ancestors until we find one that exists on disk and can be
        // canonicalized, then re-attach any non-existent tail components.
        let mut tail: Vec<String> = Vec::new();
        let mut cursor = candidate.as_path();
        loop {
            if let Ok(canon) = std::fs::canonicalize(cursor) {
                let mut resolved = Self::parse_lexical(&canon.to_string_lossy());
                for seg in tail.into_iter().rev() {
                    resolved.push_component(&seg);
                }
                return resolved;
            }
            match (cursor.parent(), cursor.file_name()) {
                (Some(parent), Some(name)) if parent != cursor => {
                    tail.push(name.to_string_lossy().into_owned());
                    cursor = parent;
                }
                _ => return lexical,
            }
        }
    }

    /// Parses and lexically normalizes a path string without touching the filesystem.
    pub fn parse_lexical(raw: &str) -> Self {
        let mut prefix = String::new();
        let mut components: Vec<String> = Vec::new();

        if cfg!(windows) {
            let unified = raw.replace('/', "\\");
            let trimmed = unified.as_str();
            let rest = if let Some(unc_tail) = strip_prefix_ascii_ci(trimmed, r"\\?\UNC\") {
                let mut parts = unc_tail.split('\\').filter(|s| !s.is_empty());
                match (parts.next(), parts.next()) {
                    (Some(server), Some(share)) => {
                        prefix = format!(r"\\{}\{}", server.to_lowercase(), share.to_lowercase());
                        for seg in parts {
                            push_folded(&mut components, seg, true);
                        }
                        ""
                    }
                    _ => {
                        prefix = r"\\?\unc".to_owned();
                        unc_tail
                    }
                }
            } else if let Some(verbatim_tail) = trimmed.strip_prefix(r"\\?\") {
                verbatim_tail
            } else if let Some(device_tail) = trimmed.strip_prefix(r"\\.\") {
                device_tail
            } else if let Some(unc_tail) = trimmed.strip_prefix(r"\\") {
                let mut parts = unc_tail.split('\\').filter(|s| !s.is_empty());
                match (parts.next(), parts.next()) {
                    (Some(server), Some(share)) => {
                        prefix = format!(r"\\{}\{}", server.to_lowercase(), share.to_lowercase());
                        for seg in parts {
                            push_folded(&mut components, seg, true);
                        }
                        ""
                    }
                    _ => {
                        prefix = r"\\".to_owned();
                        unc_tail
                    }
                }
            } else {
                trimmed
            };

            if !rest.is_empty() {
                let bytes = rest.as_bytes();
                let tail = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
                {
                    let drive = (bytes[0] as char).to_ascii_lowercase();
                    prefix = format!("{drive}:\\");
                    rest[2..].trim_start_matches('\\')
                } else if rest.starts_with('\\') {
                    prefix = "\\".to_owned();
                    rest.trim_start_matches('\\')
                } else {
                    rest
                };
                for seg in tail.split('\\').filter(|s| !s.is_empty()) {
                    push_folded(&mut components, seg, true);
                }
            }
        } else {
            let rest = if let Some(tail) = raw.strip_prefix('/') {
                prefix = "/".to_owned();
                tail
            } else {
                raw
            };
            for seg in rest.split('/').filter(|s| !s.is_empty()) {
                push_folded(&mut components, seg, false);
            }
        }

        Self { prefix, components }
    }

    fn push_component(&mut self, seg: &str) {
        push_folded(&mut self.components, seg, cfg!(windows));
    }

    fn to_os_path(&self) -> PathBuf {
        let mut out = PathBuf::from(&self.prefix);
        for c in &self.components {
            out.push(c);
        }
        out
    }

    /// Returns `true` if `self` equals `dir` or is a descendant inside `dir`.
    pub fn is_within(&self, dir: &Self) -> bool {
        if self.prefix.is_empty() || dir.prefix.is_empty() {
            return false;
        }
        self.prefix == dir.prefix
            && self.components.len() >= dir.components.len()
            && self.components[..dir.components.len()] == dir.components[..]
    }

    pub fn is_empty(&self) -> bool {
        self.prefix.is_empty() && self.components.is_empty()
    }
}

fn strip_prefix_ascii_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.as_bytes().get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix.as_bytes()) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn push_folded(components: &mut Vec<String>, seg: &str, case_insensitive: bool) {
    match seg {
        "" | "." => {}
        ".." => {
            components.pop();
        }
        other => {
            if case_insensitive {
                components.push(other.to_lowercase());
            } else {
                components.push(other.to_owned());
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ProtectedEntry {
    display: PathBuf,
    normalized: NormalizedPath,
    reason: &'static str,
}

/// Unified, immutable write-protection policy shared across all offline and COM
/// tools via `Arc<PathPolicy>`.
#[derive(Debug, Clone, Default)]
pub struct PathPolicy {
    protected: Vec<ProtectedEntry>,
    protected_raw: Vec<PathBuf>,
    allowed: Vec<(PathBuf, NormalizedPath)>,
    allowed_raw: Vec<PathBuf>,
    read_only: bool,
}

impl PathPolicy {
    pub fn new(
        protected_dirs: Vec<PathBuf>,
        allowed_roots: Vec<PathBuf>,
        read_only: bool,
    ) -> Result<Self, String> {
        let mut policy = Self {
            protected: Vec::new(),
            protected_raw: Vec::new(),
            allowed: Vec::new(),
            allowed_raw: Vec::new(),
            read_only,
        };
        for dir in protected_dirs {
            if !is_strictly_absolute(&dir) {
                return Err(format!(
                    "protected directory must be absolute: {}",
                    dir.display()
                ));
            }
            policy.push_protected(dir, "protected directory");
        }
        for root in allowed_roots {
            if !is_strictly_absolute(&root) {
                return Err(format!(
                    "allowed root directory must be absolute: {}",
                    root.display()
                ));
            }
            let norm = NormalizedPath::from_path(&root);
            if !policy.allowed.iter().any(|(_, n)| n == &norm) {
                policy.allowed_raw.push(root.clone());
                policy.allowed.push((root, norm));
            }
        }
        Ok(policy)
    }

    fn push_protected(&mut self, dir: PathBuf, reason: &'static str) {
        if !is_strictly_absolute(&dir) {
            return;
        }
        let norm = NormalizedPath::from_path(&dir);
        if norm.is_empty() {
            return;
        }
        if !self.protected.iter().any(|e| e.normalized == norm) {
            self.protected_raw.push(dir.clone());
            self.protected.push(ProtectedEntry {
                display: dir,
                normalized: norm,
                reason,
            });
        }
    }

    /// Returns a copy with automatic protections for the resolved Control Expert
    /// installation directory and `%CommonProgramFiles%\Schneider Electric` /
    /// `%CommonProgramFiles(x86)%\Schneider Electric` (when present).
    pub fn with_system_protections(&self, resolved_install_dir: &Path) -> Self {
        self.with_system_protections_env(resolved_install_dir, |var| std::env::var(var).ok())
    }

    pub fn with_system_protections_env(
        &self,
        resolved_install_dir: &Path,
        get_env: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let mut out = self.clone();
        if is_strictly_absolute(resolved_install_dir) {
            out.push_protected(
                resolved_install_dir.to_path_buf(),
                "Control Expert installation directory",
            );
        }
        for var in ["CommonProgramFiles", "CommonProgramFiles(x86)"] {
            if let Some(base) = get_env(var) {
                let trimmed = base.trim();
                if !trimmed.is_empty() {
                    let se_dir = PathBuf::from(trimmed).join("Schneider Electric");
                    if is_strictly_absolute(&se_dir) {
                        out.push_protected(se_dir, "Schneider Electric shared program directory");
                    }
                }
            }
        }
        out
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn protected_dirs(&self) -> &[PathBuf] {
        &self.protected_raw
    }

    pub fn allowed_roots(&self) -> &[PathBuf] {
        &self.allowed_raw
    }

    pub fn require_writable(&self, action: &str) -> CeResult<()> {
        if self.read_only {
            return Err(Error::read_only(format!(
                "Refusing {action}: server is running in --read-only mode"
            )));
        }
        Ok(())
    }

    /// Validates a destination write path against read-only mode, absolute path
    /// requirement, extension allowlist, symlink/reparse point rejection, parent
    /// directory existence, protected directories, allow-roots, and overwrite
    /// policy.
    pub fn resolve_write(
        &self,
        raw: &str,
        allowed_exts: &[&str],
        overwrite: bool,
    ) -> CeResult<PathBuf> {
        self.require_writable("file write")?;
        if raw.trim().is_empty() || raw.contains('\0') {
            return Err(Error::invalid("destination path must not be empty"));
        }
        let path = PathBuf::from(raw);
        if !is_strictly_absolute(&path) {
            return Err(Error::invalid(format!(
                "destination path must be absolute: {raw}"
            )));
        }

        if !allowed_exts.is_empty() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            let allowed = allowed_exts
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e.trim_start_matches('.')));
            if !allowed {
                let expected: Vec<String> = allowed_exts
                    .iter()
                    .map(|e| format!(".{}", e.trim_start_matches('.')))
                    .collect();
                return Err(Error::invalid(format!(
                    "destination path `{raw}` must have one of the allowed extensions: {}",
                    expected.join(", ")
                )));
            }
        }

        // Check target metadata without following symlinks.
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if is_symlink_or_reparse(&meta) {
                return Err(Error::protected(format!(
                    "Refusing to write through a symbolic link or reparse point: {}",
                    path.display()
                )));
            }
            if meta.is_dir() {
                return Err(Error::invalid(format!(
                    "Destination path is a directory, not a file: {}",
                    path.display()
                )));
            }
            if !overwrite {
                return Err(Error::overwrite_refused(format!(
                    "Destination already exists (pass overwrite=true to replace): {}",
                    path.display()
                )));
            }
        }

        // Parent directory must exist.
        let Some(parent) = path.parent() else {
            return Err(Error::invalid(format!(
                "Destination path has no parent directory: {}",
                path.display()
            )));
        };
        if !parent.is_dir() {
            return Err(Error::invalid(format!(
                "Destination directory does not exist: {}",
                parent.display()
            )));
        }

        self.check_location(&path)?;
        Ok(path)
    }

    /// Validates a path for write safety (read-only, absolute, symlink/reparse
    /// rejection, protected dirs, allow-roots) without enforcing a fixed
    /// extension allowlist or `overwrite=false`. Used for COM API path guards
    /// and in-place `.STU` save checks.
    pub fn check_write_path(&self, target: &Path) -> CeResult<()> {
        self.require_writable("file write")?;
        if !is_strictly_absolute(target) {
            return Err(Error::invalid(format!(
                "write path must be absolute: {}",
                target.display()
            )));
        }
        if let Ok(meta) = std::fs::symlink_metadata(target)
            && is_symlink_or_reparse(&meta)
        {
            return Err(Error::protected(format!(
                "Refusing to write through a symbolic link or reparse point: {}",
                target.display()
            )));
        }
        self.check_location(target)
    }

    fn check_location(&self, target: &Path) -> CeResult<()> {
        let norm = NormalizedPath::from_path(target);
        for entry in &self.protected {
            if norm.is_within(&entry.normalized) {
                return Err(Error::protected(format!(
                    "Refusing to write inside {} ({}): {}",
                    entry.reason,
                    entry.display.display(),
                    target.display()
                )));
            }
        }
        if !self.allowed.is_empty()
            && !self
                .allowed
                .iter()
                .any(|(_, root_norm)| norm.is_within(root_norm))
        {
            let roots: Vec<String> = self
                .allowed_raw
                .iter()
                .map(|r| r.display().to_string())
                .collect();
            return Err(Error::protected(format!(
                "Refusing to write outside allowed roots [{}]: {}",
                roots.join(", "),
                target.display()
            )));
        }
        Ok(())
    }

    /// Enforces path write-protection on any `ce_api_call` operation that takes
    /// write/export/save/put file/path/dir/folder/archive arguments.
    pub fn check_api_call(
        &self,
        op: &Operation,
        arguments: &BTreeMap<String, Value>,
    ) -> CeResult<()> {
        let guarded = write_path_parameters(op);
        if guarded.is_empty() {
            return Ok(());
        }
        self.require_writable(&format!("COM write operation {}", op.id))?;
        for param_name in guarded {
            if let Some(val) = arguments.get(param_name)
                && let Some(raw_path) = val.as_str()
                && !raw_path.trim().is_empty()
            {
                self.check_write_path(Path::new(raw_path))?;
            }
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "read_only": self.read_only,
            "protected_dirs": self.protected_raw.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "allowed_roots": self.allowed_raw.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()
        })
    }
}

/// Returns `true` if `param_name` looks like a filesystem path/file/directory
/// parameter (excluding `profile*` identifiers such as `profileName`).
pub fn is_path_like_param(param_name: &str) -> bool {
    let lower = param_name.to_ascii_lowercase().replace("profile", "");
    ["file", "path", "dir", "folder", "archive"]
        .iter()
        .any(|kw| lower.contains(kw))
}

/// Returns `true` if a catalog operation is classified as a file-writing /
/// exporting / saving / putting operation whose path-like input parameters must
/// be checked against [`PathPolicy`].
pub fn is_write_path_operation(op: &Operation) -> bool {
    if op.kind == "event" || op.kind == "get" {
        return false;
    }
    if op.kind == "put" || op.kind == "putref" {
        return true;
    }
    let name = op.name.to_ascii_lowercase();
    name.contains("export")
        || name.contains("save")
        || name.contains("write")
        || name.contains("put")
        || name.contains("backup")
        || name.contains("dump")
        || name.contains("setlogfilepath")
        || name.contains("outputpath")
        || name.contains("changezef")
        || name.contains("decipher")
        || name.contains("runtest")
        || name.ends_with("rw")
        || (name.contains("set")
            && (name.contains("filepath")
                || name.contains("filename")
                || name.contains("serverfile")))
}

/// Returns the names of all input parameters on `op` that must be validated by
/// [`PathPolicy`] before executing a COM call.
pub fn write_path_parameters(op: &Operation) -> Vec<&str> {
    if !is_write_path_operation(op) {
        return Vec::new();
    }
    op.parameters
        .iter()
        .filter(|p| p.is_input() && is_path_like_param(&p.name))
        .map(|p| p.name.as_str())
        .collect()
}

pub(crate) fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

static WRITE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to `path` safely:
/// - Checks cooperative `cancel` flag before touching disk and before commit.
/// - When `overwrite == false`, uses atomic `OpenOptions::create_new(true)` so
///   an existing file or symlink can never be clobbered.
/// - When `overwrite == true`, rejects symlinks/reparse points, writes to a
///   sibling temporary file with `sync_all()`, and atomically replaces `path`.
pub fn write_file_checked(
    path: &Path,
    bytes: &[u8],
    overwrite: bool,
    cancel: Option<&AtomicBool>,
) -> CeResult<()> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(Error::from_code(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client before writing file",
        ));
    }

    if !overwrite {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Error::overwrite_refused(format!(
                        "Destination already exists (pass overwrite=true to replace): {}",
                        path.display()
                    ))
                } else {
                    Error::from_code(
                        ErrorCode::FileError,
                        format!("Could not create {}: {e}", path.display()),
                    )
                }
            })?;
        f.write_all(bytes).map_err(|e| {
            let _ = std::fs::remove_file(path);
            Error::from_code(
                ErrorCode::FileError,
                format!("Could not write {}: {e}", path.display()),
            )
        })?;
        let _ = f.sync_all();
        return Ok(());
    }

    if let Ok(meta) = std::fs::symlink_metadata(path)
        && is_symlink_or_reparse(&meta)
    {
        return Err(Error::protected(format!(
            "Refusing to write through a symbolic link or reparse point: {}",
            path.display()
        )));
    }

    let parent = path.parent().ok_or_else(|| {
        Error::invalid(format!(
            "Destination path has no parent directory: {}",
            path.display()
        ))
    })?;
    let pid = std::process::id();
    let seq = WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let tmp_path = parent.join(format!(".{file_name}.ce_tmp_{pid}_{seq}_{nanos}"));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::from_code(
            ErrorCode::FileError,
            format!("Could not stage temporary file for {}: {e}", path.display()),
        ));
    }

    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::from_code(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client before committing write",
        ));
    }

    if let Err(e) = replace_file_atomic(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::from_code(
            ErrorCode::FileError,
            format!("Could not commit write to {}: {e}", path.display()),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file_atomic(tmp_path: &Path, dest: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let src_w: Vec<u16> = tmp_path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let dst_w: Vec<u16> = dest
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| std::io::Error::other(e.message()))
}

#[cfg(not(windows))]
fn replace_file_atomic(tmp_path: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::rename(tmp_path, dest)
}

/// Backward-compatible write-protection check used by `src/xef/edit.rs` and
/// existing unit/integration tests. Delegates to the unified [`NormalizedPath`]
/// component matcher so UNC paths, `..` segments, and Unicode case-folding are
/// handled consistently everywhere.
pub fn check_write_allowed(
    target: &Path,
    protected_dirs: &[PathBuf],
    install_dir: &str,
) -> Result<(), String> {
    if !is_strictly_absolute(target) {
        return Err(format!(
            "Target path must be absolute: {}",
            target.display()
        ));
    }
    if let Ok(meta) = std::fs::symlink_metadata(target)
        && is_symlink_or_reparse(&meta)
    {
        return Err(format!(
            "Refusing to write through a symbolic link or reparse point: {}",
            target.display()
        ));
    }
    let norm = NormalizedPath::from_path(target);
    if !install_dir.trim().is_empty() {
        let install_norm = NormalizedPath::from_path(Path::new(install_dir));
        if !install_norm.is_empty() && norm.is_within(&install_norm) {
            return Err(format!(
                "Refusing to write inside the Control Expert installation directory: {}",
                target.display()
            ));
        }
    }
    for dir in protected_dirs {
        let dir_norm = NormalizedPath::from_path(dir);
        if !dir_norm.is_empty() && norm.is_within(&dir_norm) {
            return Err(format!(
                "Refusing to write inside protected directory {}: {}",
                dir.display(),
                target.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Config>, String> {
        Config::parse_with_env(s.split_whitespace().map(String::from), |_| None)
    }

    #[test]
    fn parses_profiles_and_modes() {
        let default_cfg = parse("").unwrap().unwrap();
        assert_eq!(default_cfg.profile, ToolProfile::Full);
        assert_eq!(default_cfg.ce_version, "auto");
        assert!(!default_cfg.read_only);
        assert_eq!(
            parse("--ce-version 15.1").unwrap().unwrap().ce_version,
            "15.1"
        );
        assert_eq!(
            parse("--ce-version=15.1").unwrap().unwrap().ce_version,
            "15.1"
        );
        assert_eq!(
            parse("--profile offline").unwrap().unwrap().profile,
            ToolProfile::Offline
        );
        assert_eq!(
            parse("--profile=compact").unwrap().unwrap().profile,
            ToolProfile::Compact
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
        assert!(parse("--read-only").unwrap().unwrap().read_only);
    }

    #[test]
    fn parses_protect_allow_root_and_env_vars() {
        assert!(parse("--protect relative\\dir").is_err());
        assert!(parse("--allow-root ./relative").is_err());
        assert!(parse("--protect=relative").is_err());

        let cfg = Config::parse_with_env(
            [
                "--protect=C:\\Plant\\Prod".to_owned(),
                "--allow-root".to_owned(),
                "C:\\Work\\Out".to_owned(),
            ],
            |k| match k {
                ENV_PROTECT => Some("C:\\EnvProt1;C:\\EnvProt2".to_owned()),
                ENV_ALLOW_ROOTS => Some("C:\\EnvRoot".to_owned()),
                ENV_READ_ONLY => Some("1".to_owned()),
                _ => None,
            },
        )
        .unwrap()
        .unwrap();
        assert!(cfg.read_only);
        assert!(cfg.path_policy.is_read_only());
        assert_eq!(cfg.protected_dirs.len(), 3);
        assert_eq!(cfg.allowed_roots.len(), 2);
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
                Path::new(r"C:\Protected\Plant2\proj.xef"),
                &protected,
                r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1"
            )
            .is_ok()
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

    #[test]
    fn normalizes_unc_verbatim_and_dotdot_paths() {
        if !cfg!(windows) {
            return;
        }
        let unc_dir = NormalizedPath::parse_lexical(r"\\FileSrv\PlantShare\Prod");
        let verbatim_unc =
            NormalizedPath::parse_lexical(r"\\?\UNC\FILESRV\plantshare\Prod\sub\..\proj.xef");
        assert!(verbatim_unc.is_within(&unc_dir));

        let unicode_dir = NormalizedPath::parse_lexical(r"C:\Étage\Planta");
        let unicode_target = NormalizedPath::parse_lexical(r"\\?\C:\étage\PLANTA\a.xef");
        assert!(unicode_target.is_within(&unicode_dir));
    }
}
