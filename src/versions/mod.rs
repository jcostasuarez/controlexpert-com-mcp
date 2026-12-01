//! Add future versions here, without changing MCP or the COM transport.
use crate::error::{Error, Result};
use schemars::JsonSchema;
use serde::Serialize;
pub mod discovery;
pub mod v15_1;

pub use discovery::{Installation, discover_installations, resolve_install_dir};

const SUPPORTED_VERSIONS: &[&str] = &["15.1"];

/// Indicates how a Control Expert version profile was matched at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMatch {
    /// Matched an explicitly requested version or a locally installed Control Expert version.
    Exact,
    /// Auto-resolution found no locally installed version matching a registered profile;
    /// fell back to the default profile so offline `.XEF`/`.ZEF` workflows remain available.
    OfflineFallback,
}

impl ProfileMatch {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::OfflineFallback => "offline_fallback",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Profile {
    pub version: &'static str,
    pub major: u32,
    pub minor: u32,
    pub broker_progid: &'static str,
    pub install_dir: &'static str,
    pub catalog_json: &'static str,
}

impl Profile {
    /// Returns the list of registered Control Expert version strings supported by this build.
    pub fn supported_versions() -> &'static [&'static str] {
        SUPPORTED_VERSIONS
    }

    /// Returns all registered Control Expert version profiles.
    pub fn all() -> Vec<Profile> {
        vec![v15_1::profile()]
    }

    /// Strictly selects a registered profile by exact version string (e.g. `"15.1"`).
    pub fn select(version: &str) -> Result<Self> {
        Self::all()
            .into_iter()
            .find(|profile| profile.version == version)
            .ok_or_else(|| {
                Error::new(
                    "unsupported_version",
                    format!(
                        "Version {version} is not supported. Available versions: {}",
                        Self::supported_versions().join(", ")
                    ),
                )
            })
    }

    /// Resolves either `"auto"` (case-insensitive) or an explicit version string.
    ///
    /// - `"auto"` inspects locally discovered installations and picks the highest installed
    ///   version matching a registered profile (`ProfileMatch::Exact`), or falls back to the
    ///   default profile (`v15_1::profile()`) with `ProfileMatch::OfflineFallback` so offline
    ///   `.XEF`/`.ZEF` workflows continue to work without a matching local install.
    /// - Any other value is resolved strictly via [`Profile::select`] with `ProfileMatch::Exact`.
    pub fn resolve(version: &str) -> Result<(Self, ProfileMatch)> {
        if version.eq_ignore_ascii_case("auto") {
            let installations = discover_installations();
            Ok(Self::resolve_auto_from(&installations, Self::all()))
        } else {
            Self::select(version).map(|profile| (profile, ProfileMatch::Exact))
        }
    }

    fn resolve_auto_from(
        installations: &[Installation],
        profiles: Vec<Profile>,
    ) -> (Self, ProfileMatch) {
        if let Some(best) = profiles
            .into_iter()
            .filter(|profile| {
                installations
                    .iter()
                    .any(|inst| profile.matches_installation(inst))
            })
            .max_by_key(|profile| (profile.major, profile.minor))
        {
            (best, ProfileMatch::Exact)
        } else {
            (v15_1::profile(), ProfileMatch::OfflineFallback)
        }
    }

    /// Returns whether a runtime or DLL version string matches this profile's `(major, minor)`.
    pub fn accepts_runtime_version(&self, value: &str) -> bool {
        let numbers: Vec<_> = value
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .take(2)
            .collect();
        numbers.len() == 2
            && numbers[0].parse::<u32>().ok() == Some(self.major)
            && numbers[1].parse::<u32>().ok() == Some(self.minor)
    }

    /// Returns whether a discovered local installation corresponds to this profile.
    pub fn matches_installation(&self, inst: &Installation) -> bool {
        inst.version == self.version
            || self.accepts_runtime_version(&inst.version)
            || inst
                .pserver_version
                .as_deref()
                .is_some_and(|v| self.accepts_runtime_version(v))
    }

    /// Resolves the installed directory for this profile via local auto-discovery,
    /// falling back to the profile's default `install_dir`.
    pub fn resolved_install_dir(&self) -> std::path::PathBuf {
        discovery::resolve_install_dir(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn synthetic_profile(version: &'static str, major: u32, minor: u32) -> Profile {
        Profile {
            version,
            major,
            minor,
            broker_progid: "PSBroker.PServerBroker.1",
            install_dir: r"C:\Program Files (x86)\Schneider Electric\Control Expert",
            catalog_json: "{}",
        }
    }

    fn fake_install(version: &str, pserver_version: Option<&str>) -> Installation {
        let dir = PathBuf::from(format!(r"D:\Schneider\Control Expert {version}"));
        Installation {
            version: version.to_owned(),
            pserver_dll: dir.join("pserver.dll"),
            install_dir: dir,
            pserver_version: pserver_version.map(str::to_owned),
            xsd_count: 50,
            source: "filesystem".to_owned(),
        }
    }

    #[test]
    fn generic_accepts_runtime_version_matches_major_and_minor() {
        let p = synthetic_profile("16.0", 16, 0);
        for valid in ["16.0", "V16.0 - 999", "16.00.1.0"] {
            assert!(p.accepts_runtime_version(valid), "{valid}");
        }
        for invalid in ["16.10", "15.1", "16", "unknown"] {
            assert!(!p.accepts_runtime_version(invalid), "{invalid}");
        }
    }

    #[test]
    fn resolve_auto_picks_highest_matching_profile_or_falls_back() {
        let profiles = vec![v15_1::profile(), synthetic_profile("16.0", 16, 0)];

        let (selected, kind) = Profile::resolve_auto_from(
            &[
                fake_install("15.1", Some("15.1.0.0")),
                fake_install("16.0", Some("16.0.1.0")),
            ],
            profiles.clone(),
        );
        assert_eq!(selected.version, "16.0");
        assert_eq!(kind, ProfileMatch::Exact);

        let (selected, kind) =
            Profile::resolve_auto_from(&[fake_install("15.1", Some("15.1.0.0"))], profiles.clone());
        assert_eq!(selected.version, "15.1");
        assert_eq!(kind, ProfileMatch::Exact);

        let (fallback, kind) =
            Profile::resolve_auto_from(&[fake_install("17.0", Some("17.0.0.0"))], profiles);
        assert_eq!(fallback.version, "15.1");
        assert_eq!(kind, ProfileMatch::OfflineFallback);

        let (empty_fallback, kind) = Profile::resolve_auto_from(&[], Profile::all());
        assert_eq!(empty_fallback.version, "15.1");
        assert_eq!(kind, ProfileMatch::OfflineFallback);
    }

    #[test]
    fn supported_versions_and_resolve_errors() {
        assert_eq!(Profile::supported_versions(), &["15.1"]);
        assert_eq!(Profile::all().len(), Profile::supported_versions().len());

        let (p, kind) = Profile::resolve("15.1").unwrap();
        assert_eq!(p.version, "15.1");
        assert_eq!((p.major, p.minor), (15, 1));
        assert_eq!(kind, ProfileMatch::Exact);

        let err = Profile::resolve("15.2").unwrap_err();
        assert_eq!(err.code, "unsupported_version");
        assert!(err.message.contains("15.1"));

        assert_eq!(
            serde_json::to_value(ProfileMatch::Exact).unwrap(),
            serde_json::json!("exact")
        );
        assert_eq!(
            serde_json::to_value(ProfileMatch::OfflineFallback).unwrap(),
            serde_json::json!("offline_fallback")
        );
    }
}
