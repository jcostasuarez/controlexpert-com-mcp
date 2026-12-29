//! Automatic discovery of locally installed EcoStruxure Control Expert / Unity Pro versions.

use super::Profile;
use schemars::JsonSchema;
use serde::Serialize;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Metadata describing a discovered local Control Expert / Unity Pro installation.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Installation {
    pub version: String,
    pub install_dir: PathBuf,
    pub pserver_dll: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pserver_version: Option<String>,
    pub xsd_count: usize,
    pub source: String,
}

/// Version metadata extracted from a Windows PE version resource (`GetFileVersionInfoW`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryVersion {
    /// Localized `StringFileInfo\...\ProductVersion` string (carries the commercial
    /// Control Expert release, e.g. `"15.1.0.0"`).
    pub product_version: Option<String>,
    /// Binary `VS_FIXEDFILEINFO` product version (internal Schneider build identifier,
    /// e.g. `"22.2.12.0"` — never used to infer the commercial release version).
    pub fixed_version: Option<String>,
}

impl BinaryVersion {
    /// Returns the commercial product version string when present.
    ///
    /// Never falls back to `VS_FIXEDFILEINFO` internal build numbers (e.g. `22.2.12.0`).
    pub fn commercial_version(&self) -> Option<&str> {
        self.product_version.as_deref()
    }

    /// Returns the best available version string for diagnostic reporting
    /// (`ProductVersion` first, then `VS_FIXEDFILEINFO`).
    pub fn display_version(&self) -> Option<&str> {
        self.product_version
            .as_deref()
            .or(self.fixed_version.as_deref())
    }
}

/// Reads both `StringFileInfo\ProductVersion` and `VS_FIXEDFILEINFO` from a Windows binary.
///
/// Returns `None` on non-Windows platforms or when the file has no readable version resource.
pub fn read_binary_version(path: &Path) -> Option<BinaryVersion> {
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }

    #[cfg(windows)]
    {
        win::read_binary_version(path)
    }
}

/// Reads the localized `ProductVersion` string from a Windows binary.
///
/// Unlike legacy callers, this never falls back to the internal `VS_FIXEDFILEINFO` build number.
pub fn read_product_version(path: &Path) -> Option<String> {
    read_binary_version(path).and_then(|v| v.product_version)
}

/// Discovers local Control Expert / Unity Pro installations from the Windows Registry
/// and standard `Program Files` directories, deduplicated by canonical lowercase path.
///
/// Returns an empty vector on non-Windows platforms.
pub fn discover_installations() -> Vec<Installation> {
    #[cfg(not(windows))]
    {
        Vec::new()
    }

    #[cfg(windows)]
    {
        discover_installations_windows()
    }
}

/// Resolves the best matching local installation directory for `profile`, falling back
/// to `PathBuf::from(profile.install_dir)` when no matching installation is discovered.
pub fn resolve_install_dir(profile: &Profile) -> PathBuf {
    select_matching_install_dir(profile, &discover_installations())
}

fn select_matching_install_dir(profile: &Profile, installations: &[Installation]) -> PathBuf {
    installations
        .iter()
        .find(|inst| profile.matches_installation(inst))
        .map(|inst| inst.install_dir.clone())
        .unwrap_or_else(|| PathBuf::from(profile.install_dir))
}

/// Expands Windows-style `%VAR%` environment variable references (such as those stored in
/// `REG_EXPAND_SZ` registry values), leaving unknown or unclosed `%...` sequences intact.
pub fn expand_env_vars(input: &str) -> String {
    expand_env_vars_with(input, lookup_env_case_insensitive)
}

/// Expands `%VAR%` references using a custom lookup function (deterministic for tests).
pub fn expand_env_vars_with<F>(input: &str, lookup: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find('%') {
            let name = &after_start[..end];
            if !name.is_empty()
                && let Some(val) = lookup(name)
            {
                out.push_str(&val);
                rest = &after_start[end + 1..];
                continue;
            }
            // Unknown or empty variable name: emit the leading '%' and keep scanning
            // from the next character so a literal '%' never swallows a later '%VAR%'.
            out.push('%');
            rest = after_start;
        } else {
            out.push('%');
            out.push_str(after_start);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn lookup_env_case_insensitive(name: &str) -> Option<String> {
    if let Ok(val) = std::env::var(name) {
        return Some(val);
    }
    std::env::vars()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

/// Extracts numeric components from a version string (e.g. `"16.0"` -> `[16, 0]`).
pub fn parse_version_tuple(version: &str) -> Vec<u32> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u32>().ok())
        .collect()
}

/// Compares two version strings numerically so `"16.0"` sorts after `"9.1"` and `"15.10"`
/// sorts after `"15.2"`. Non-numeric strings such as `"unknown"` sort after numeric versions.
pub fn compare_version_strings(a: &str, b: &str) -> Ordering {
    let a_nums = parse_version_tuple(a);
    let b_nums = parse_version_tuple(b);
    a_nums
        .is_empty()
        .cmp(&b_nums.is_empty())
        .then_with(|| a_nums.cmp(&b_nums))
        .then_with(|| a.cmp(b))
}

/// Sorts discovered installations by numeric version ascending, then by install directory.
pub fn sort_installations(installations: &mut [Installation]) {
    installations.sort_by(|a, b| {
        compare_version_strings(&a.version, &b.version)
            .then_with(|| a.install_dir.cmp(&b.install_dir))
    });
}

#[cfg(any(windows, test))]
fn count_xsd_files(schema_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(schema_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.path().is_file()
                && e.path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("xsd"))
        })
        .count()
}

#[cfg(any(windows, test))]
fn normalize_dir_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw
        .strip_prefix(r"\\?\")
        .unwrap_or(&raw)
        .trim_end_matches(['\\', '/']);
    if trimmed.ends_with(':') {
        PathBuf::from(format!("{trimmed}\\"))
    } else {
        PathBuf::from(trimmed)
    }
}

#[cfg(any(windows, test))]
fn canonical_path_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    normalize_dir_path(&resolved)
        .to_string_lossy()
        .to_lowercase()
}

fn extract_major_minor(text: &str) -> Option<String> {
    let numbers: Vec<&str> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .collect();
    if numbers.len() >= 2 {
        let major = numbers[0].parse::<u32>().ok()?;
        let minor = numbers[1].parse::<u32>().ok()?;
        Some(format!("{major}.{minor}"))
    } else {
        None
    }
}

/// Infers the commercial Control Expert release version from a [`BinaryVersion`] (using ONLY its
/// commercial `ProductVersion` string, never its internal `VS_FIXEDFILEINFO` build number),
/// falling back to the installation directory name and then an optional registry hint.
pub fn infer_version_from_binary(
    binary_version: Option<&BinaryVersion>,
    install_dir: &Path,
    registry_hint: Option<&str>,
) -> String {
    infer_version(
        binary_version.and_then(BinaryVersion::commercial_version),
        install_dir,
        registry_hint,
    )
}

fn infer_version(
    pserver_version: Option<&str>,
    install_dir: &Path,
    registry_hint: Option<&str>,
) -> String {
    if let Some(ver) = pserver_version.and_then(extract_major_minor) {
        return ver;
    }
    if let Some(dir_name) = install_dir.file_name().and_then(|n| n.to_str())
        && let Some(ver) = extract_major_minor(dir_name)
    {
        return ver;
    }
    if let Some(ver) = registry_hint.and_then(extract_major_minor) {
        return ver;
    }
    "unknown".to_owned()
}

#[cfg(windows)]
mod win {
    use super::{
        BinaryVersion, Installation, canonical_path_key, count_xsd_files, expand_env_vars,
        infer_version_from_binary, normalize_dir_path, sort_installations,
    };
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
        RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    const REGISTRY_ROOTS: &[&str] = &[
        r"SOFTWARE\WOW6432Node\Schneider Electric",
        r"SOFTWARE\Schneider Electric",
    ];
    const INSTALL_VALUE_NAMES: &[&str] = &["InstallDir", "Path", "InstallPath", "TargetDir"];

    struct RegKey(HKEY);

    impl RegKey {
        fn open(parent: HKEY, subkey: &str) -> Option<Self> {
            let wide: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
            let mut handle = HKEY::default();
            let status = unsafe {
                RegOpenKeyExW(parent, PCWSTR(wide.as_ptr()), None, KEY_READ, &mut handle)
            };
            if status == ERROR_SUCCESS && !handle.is_invalid() {
                Some(Self(handle))
            } else {
                None
            }
        }

        fn subkeys(&self) -> Vec<String> {
            let mut names = Vec::new();
            let mut index = 0u32;
            let mut buf = vec![0u16; 256];
            loop {
                let mut len = buf.len() as u32;
                let status = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        index,
                        Some(PWSTR(buf.as_mut_ptr())),
                        &mut len,
                        None,
                        None,
                        None,
                        None,
                    )
                };
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                if status == ERROR_MORE_DATA {
                    buf.resize(buf.len() * 2, 0);
                    continue;
                }
                if status != ERROR_SUCCESS {
                    break;
                }
                names.push(String::from_utf16_lossy(&buf[..len as usize]));
                index += 1;
            }
            names
        }

        fn query_string(&self, value_name: &str) -> Option<String> {
            let wide_name: Vec<u16> = value_name.encode_utf16().chain(Some(0)).collect();
            let mut value_type = REG_VALUE_TYPE::default();
            let mut byte_len = 0u32;
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    PCWSTR(wide_name.as_ptr()),
                    None,
                    Some(&mut value_type),
                    None,
                    Some(&mut byte_len),
                )
            };
            if status != ERROR_SUCCESS || byte_len == 0 {
                return None;
            }
            if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
                return None;
            }
            let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
            let mut actual_len = (buf.len() * 2) as u32;
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    PCWSTR(wide_name.as_ptr()),
                    None,
                    Some(&mut value_type),
                    Some(buf.as_mut_ptr().cast::<u8>()),
                    Some(&mut actual_len),
                )
            };
            if status != ERROR_SUCCESS {
                return None;
            }
            let utf16_len = (actual_len as usize) / 2;
            let slice = &buf[..utf16_len.min(buf.len())];
            let trimmed = slice
                .iter()
                .position(|&c| c == 0)
                .map_or(slice, |pos| &slice[..pos]);
            let raw = String::from_utf16_lossy(trimmed);
            let expanded = if value_type == REG_EXPAND_SZ {
                expand_env_vars(&raw)
            } else {
                raw
            };
            let s = expanded.trim().to_owned();
            if s.is_empty() { None } else { Some(s) }
        }
    }

    impl Drop for RegKey {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    struct Candidate {
        install_dir: PathBuf,
        source: String,
        version_hint: Option<String>,
    }

    fn looks_like_ce_install(dir: &Path) -> bool {
        dir.is_dir() && (dir.join("pserver.dll").is_file() || dir.join("SrcXmlSchema").is_dir())
    }

    fn collect_registry_subtree(
        key: &RegKey,
        full_path: &str,
        inherited_hint: Option<&str>,
        depth_remaining: usize,
        out: &mut Vec<Candidate>,
    ) {
        let local_hint = key
            .query_string("Version")
            .or_else(|| key.query_string("LiveUpdateIndex"))
            .or_else(|| inherited_hint.map(str::to_owned));

        for value_name in INSTALL_VALUE_NAMES {
            if let Some(raw_dir) = key.query_string(value_name) {
                let dir = normalize_dir_path(Path::new(&raw_dir));
                if looks_like_ce_install(&dir) {
                    out.push(Candidate {
                        install_dir: dir,
                        source: format!("registry:HKLM\\{full_path}"),
                        version_hint: local_hint.clone().or_else(|| Some(full_path.to_owned())),
                    });
                }
            }
        }

        if depth_remaining == 0 {
            return;
        }

        for child_name in key.subkeys() {
            if let Some(child_key) = RegKey::open(key.0, &child_name) {
                let child_path = format!("{full_path}\\{child_name}");
                let hint = local_hint.as_deref().or(Some(child_name.as_str()));
                collect_registry_subtree(&child_key, &child_path, hint, depth_remaining - 1, out);
            }
        }
    }

    fn scan_registry(out: &mut Vec<Candidate>) {
        for root_path in REGISTRY_ROOTS {
            let Some(root_key) = RegKey::open(HKEY_LOCAL_MACHINE, root_path) else {
                continue;
            };
            for subkey_name in root_key.subkeys() {
                let lower = subkey_name.to_ascii_lowercase();
                if !lower.contains("control expert") && !lower.contains("unity pro") {
                    continue;
                }
                if let Some(subkey) = RegKey::open(root_key.0, &subkey_name) {
                    let full_path = format!("{root_path}\\{subkey_name}");
                    // Depth 2 covers `<Product>\<V15.1>\Install\Path` as well as direct keys.
                    collect_registry_subtree(&subkey, &full_path, Some(&subkey_name), 2, out);
                }
            }
        }
    }

    fn scan_program_files(out: &mut Vec<Candidate>) {
        let mut bases: Vec<PathBuf> = Vec::new();
        for (env_var, fallback) in [
            ("ProgramFiles(x86)", r"C:\Program Files (x86)"),
            ("ProgramFiles", r"C:\Program Files"),
        ] {
            let base = std::env::var_os(env_var)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(fallback));
            let schneider = base.join("Schneider Electric");
            if schneider.is_dir() {
                bases.push(schneider);
            }
        }

        let mut seen_bases = HashSet::new();
        for base in bases {
            if !seen_bases.insert(canonical_path_key(&base)) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&base) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !name.starts_with("control expert") && !name.starts_with("unity pro") {
                    continue;
                }
                let dir = normalize_dir_path(&path);
                if looks_like_ce_install(&dir) {
                    out.push(Candidate {
                        install_dir: dir,
                        source: "filesystem".to_owned(),
                        version_hint: None,
                    });
                }
            }
        }
    }

    pub(super) fn read_binary_version(path: &Path) -> Option<BinaryVersion> {
        if !path.is_file() {
            return None;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
            if size == 0 {
                return None;
            }
            let mut data = vec![0u64; (size as usize).div_ceil(8)];
            if GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr().cast())
                .is_err()
            {
                return None;
            }
            let mut info: *mut c_void = ptr::null_mut();
            let mut length = 0u32;
            // Schneider's fixed binary version is an internal build identifier
            // (e.g. 22.2.12.0 for CE 15.1). The localized ProductVersion string
            // carries the public commercial release (e.g. 15, 1, 0, 0).
            let mut translations = vec![(0x0409u16, 0x04b0u16), (0x0409u16, 0x04e4u16)];
            if VerQueryValueW(
                data.as_ptr().cast(),
                windows::core::w!("\\VarFileInfo\\Translation"),
                &mut info,
                &mut length,
            )
            .as_bool()
                && !info.is_null()
                && length >= 4
            {
                let values = std::slice::from_raw_parts(info.cast::<u16>(), length as usize / 2);
                translations.splice(0..0, values.as_chunks::<2>().0.iter().map(|v| (v[0], v[1])));
            }
            let mut product_version = None;
            for (language, page) in translations {
                let query: Vec<u16> =
                    format!("\\StringFileInfo\\{language:04x}{page:04x}\\ProductVersion")
                        .encode_utf16()
                        .chain(Some(0))
                        .collect();
                if VerQueryValueW(
                    data.as_ptr().cast(),
                    PCWSTR(query.as_ptr()),
                    &mut info,
                    &mut length,
                )
                .as_bool()
                    && !info.is_null()
                    && length > 0
                {
                    let raw_slice = std::slice::from_raw_parts(info.cast::<u16>(), length as usize);
                    let trimmed = raw_slice
                        .iter()
                        .position(|&c| c == 0)
                        .map_or(raw_slice, |pos| &raw_slice[..pos]);
                    let value = String::from_utf16_lossy(trimmed);
                    let numbers: Vec<_> = value
                        .split(|c: char| !c.is_ascii_digit())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if numbers.len() >= 2 {
                        product_version = Some(numbers.join("."));
                        break;
                    }
                }
            }
            let fixed_version = if VerQueryValueW(
                data.as_ptr().cast(),
                windows::core::w!("\\"),
                &mut info,
                &mut length,
            )
            .as_bool()
                && !info.is_null()
                && (length as usize) >= std::mem::size_of::<VS_FIXEDFILEINFO>()
            {
                let fixed = &*info.cast::<VS_FIXEDFILEINFO>();
                Some(format!(
                    "{}.{}.{}.{}",
                    fixed.dwProductVersionMS >> 16,
                    fixed.dwProductVersionMS & 0xFFFF,
                    fixed.dwProductVersionLS >> 16,
                    fixed.dwProductVersionLS & 0xFFFF
                ))
            } else {
                None
            };
            if product_version.is_none() && fixed_version.is_none() {
                None
            } else {
                Some(BinaryVersion {
                    product_version,
                    fixed_version,
                })
            }
        }
    }

    pub(super) fn discover() -> Vec<Installation> {
        let mut candidates = Vec::new();
        scan_registry(&mut candidates);
        scan_program_files(&mut candidates);

        let mut seen = HashSet::new();
        let mut results = Vec::new();
        for cand in candidates {
            let key = canonical_path_key(&cand.install_dir);
            if !seen.insert(key) {
                continue;
            }
            let pserver_dll = cand.install_dir.join("pserver.dll");
            let binary_version = read_binary_version(&pserver_dll);
            let pserver_version = binary_version
                .as_ref()
                .and_then(BinaryVersion::commercial_version)
                .map(str::to_owned);
            let xsd_count = count_xsd_files(&cand.install_dir.join("SrcXmlSchema"));
            let version = infer_version_from_binary(
                binary_version.as_ref(),
                &cand.install_dir,
                cand.version_hint.as_deref(),
            );
            results.push(Installation {
                version,
                install_dir: cand.install_dir,
                pserver_dll,
                pserver_version,
                xsd_count,
                source: cand.source,
            });
        }

        sort_installations(&mut results);
        results
    }
}

#[cfg(windows)]
fn discover_installations_windows() -> Vec<Installation> {
    win::discover()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Windows paths: elsewhere `\\` is not a separator.
    #[cfg(windows)]
    #[test]
    fn infer_version_prefers_pserver_then_dir_then_registry_hint() {
        let dir = Path::new(r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1");
        assert_eq!(infer_version(Some("15.1.0.0"), dir, None), "15.1");
        assert_eq!(infer_version(Some("15, 01, 0, 0"), dir, None), "15.1");
        assert_eq!(infer_version(None, dir, None), "15.1");
        assert_eq!(
            infer_version(None, Path::new(r"C:\Custom\CE"), Some("V15.3")),
            "15.3"
        );
        assert_eq!(
            infer_version(None, Path::new(r"C:\Custom\CE"), None),
            "unknown"
        );
    }

    // Windows paths: elsewhere `\\` is not a separator.
    #[cfg(windows)]
    #[test]
    fn infer_version_never_falls_back_to_internal_fixed_build_number() {
        let fixed_only = BinaryVersion {
            product_version: None,
            fixed_version: Some("22.2.12.0".to_owned()),
        };
        assert_eq!(fixed_only.commercial_version(), None);
        assert_eq!(fixed_only.display_version(), Some("22.2.12.0"));

        let dir = Path::new(r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1");
        assert_eq!(
            infer_version_from_binary(Some(&fixed_only), dir, None),
            "15.1"
        );
        assert_eq!(
            infer_version_from_binary(Some(&fixed_only), Path::new(r"C:\Custom\CE"), Some("V16.0")),
            "16.0"
        );
        assert_eq!(
            infer_version_from_binary(Some(&fixed_only), Path::new(r"C:\Custom\CE"), None),
            "unknown"
        );
    }

    #[test]
    fn expand_env_vars_handles_standard_and_edge_cases() {
        let lookup = |name: &str| match name.to_ascii_lowercase().as_str() {
            "programfiles(x86)" => Some(r"C:\Program Files (x86)".to_owned()),
            "programfiles" => Some(r"C:\Program Files".to_owned()),
            _ => None,
        };
        assert_eq!(
            expand_env_vars_with(
                r"%ProgramFiles(x86)%\Schneider Electric\Control Expert 15.1",
                lookup
            ),
            r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1"
        );
        assert_eq!(
            expand_env_vars_with(r"%PROGRAMFILES%\Schneider Electric\CE", lookup),
            r"C:\Program Files\Schneider Electric\CE"
        );
        assert_eq!(
            expand_env_vars_with(r"%UNKNOWN_VAR%\Schneider", lookup),
            r"%UNKNOWN_VAR%\Schneider"
        );
        assert_eq!(
            expand_env_vars_with(r"100% of %ProgramFiles%\CE", lookup),
            r"100% of C:\Program Files\CE"
        );
        assert_eq!(
            expand_env_vars_with(r"C:\NoVars\Here", lookup),
            r"C:\NoVars\Here"
        );
        assert_eq!(
            expand_env_vars_with(r"trailing %unclosed", lookup),
            r"trailing %unclosed"
        );
    }

    #[test]
    fn compare_version_strings_sorts_numerically() {
        let mut versions = vec!["16.0", "9.1", "unknown", "15.10", "15.2", "15.1"];
        versions.sort_by(|a, b| compare_version_strings(a, b));
        assert_eq!(
            versions,
            vec!["9.1", "15.1", "15.2", "15.10", "16.0", "unknown"]
        );
    }

    #[test]
    fn canonical_path_key_normalizes_case_prefix_and_trailing_slashes() {
        let a = canonical_path_key(Path::new(
            r"\\?\C:\Program Files (x86)\Schneider Electric\Control Expert 15.1\",
        ));
        let b = canonical_path_key(Path::new(
            r"c:\program files (x86)\schneider electric\control expert 15.1",
        ));
        assert_eq!(a, b);
    }

    #[test]
    fn select_matching_install_dir_matches_profile_or_falls_back() {
        let profile = Profile::select("15.1").unwrap();
        let fallback = select_matching_install_dir(&profile, &[]);
        assert_eq!(fallback, PathBuf::from(profile.install_dir));

        let custom = PathBuf::from(r"D:\Schneider\Control Expert 15.1");
        let installations = vec![
            Installation {
                version: "16.0".into(),
                install_dir: PathBuf::from(r"D:\Schneider\Control Expert 16.0"),
                pserver_dll: PathBuf::from(r"D:\Schneider\Control Expert 16.0\pserver.dll"),
                pserver_version: Some("16.0.0.0".into()),
                xsd_count: 50,
                source: "filesystem".into(),
            },
            Installation {
                version: "15.1".into(),
                install_dir: custom.clone(),
                pserver_dll: custom.join("pserver.dll"),
                pserver_version: Some("15.1.0.0".into()),
                xsd_count: 51,
                source: "registry:HKLM\\SOFTWARE\\WOW6432Node\\Schneider Electric\\Control Expert\\V15.1\\Install".into(),
            },
        ];
        assert_eq!(
            select_matching_install_dir(&profile, &installations),
            custom
        );
    }

    #[test]
    fn count_xsd_files_counts_only_xsd_extensions() {
        let dir = std::env::temp_dir().join(format!("ce_xsd_count_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("FefExchangeFile.xsd"), b"").unwrap();
        std::fs::write(dir.join("COMMON.XSD"), b"").unwrap();
        std::fs::write(dir.join("readme.txt"), b"").unwrap();

        assert_eq!(count_xsd_files(&dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
