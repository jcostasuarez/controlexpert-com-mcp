//! Add future versions here, without changing MCP or the COM transport.
use crate::error::{Error, ErrorCode, Result};
use schemars::JsonSchema;
use serde::Serialize;
use std::sync::OnceLock;
pub mod discovery;
pub mod v15_1;

pub use discovery::{Installation, discover_installations, resolve_install_dir};

/// Default Control Expert profile used for offline fallback when auto-discovery
/// finds no matching local installation.
pub const DEFAULT_PROFILE: Profile = v15_1::PROFILE;

/// Single source of truth for all Control Expert version profiles compiled into this build.
const REGISTERED_PROFILES: &[Profile] = &[v15_1::PROFILE];

static SUPPORTED_VERSIONS: OnceLock<Vec<&'static str>> = OnceLock::new();

/// Version-specific COM transport identifiers, enum symbols, and quirks.
///
/// Keeping these on [`Profile`] lets future Control Expert versions (15.2, 16.x, …)
/// adjust coclass IDs, server binary names, bootstrap interfaces, or parameter spelling
/// without editing the COM runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComQuirks {
    /// Catalog coclass ID for the headless session broker (e.g. `"UnityProBroker.PServerBroker"`).
    pub broker_class: &'static str,
    /// Catalog coclass ID for the main application server (e.g. `"UnityProServer.Application"`).
    pub server_class: &'static str,
    /// Server binary file name inside the installation directory (e.g. `"pserver.dll"`).
    pub server_binary: &'static str,
    /// Coclasses allowed to be created before an `IApplication` handle is open.
    pub bootstrap_classes: &'static [&'static str],
    /// Coclasses blocked from direct `CoCreateInstance` (must be started headless via the broker).
    pub direct_activation_blocked_classes: &'static [&'static str],
    /// Interfaces allowed to be called or queried before an `IApplication` handle is open.
    pub bootstrap_interfaces: &'static [&'static str],
    /// Broker interface used for application creation/opening.
    pub broker_interface: &'static str,
    /// Method name prefixes on `broker_interface` that launch/open an application instance.
    pub broker_app_factory_prefixes: &'static [&'static str],
    /// Catalog operation ID to open an existing `.STU` project via the broker.
    pub open_application_op: &'static str,
    /// Parameter name for the `.STU` path on `open_application_op`.
    pub open_application_file_param: &'static str,
    /// Catalog operation ID to create a new headless application via the broker.
    pub new_application_op: &'static str,
    /// Application interface ID (e.g. `"UnityProServer.IApplication"`).
    pub application_interface: &'static str,
    /// Catalog operation ID for reading the live application version string.
    pub app_version_get_op: &'static str,
    /// Catalog operation ID for reading the live application visibility state.
    pub app_is_visible_get_op: &'static str,
    /// Catalog operation ID for retrieving the current `IProject` from `IApplication`.
    pub app_project_get_op: &'static str,
    /// Catalog operation ID for reading the selected target (PLC vs simulator).
    pub app_select_target_get_op: &'static str,
    /// Catalog operation ID telling whether the application is online.
    pub app_is_connected_get_op: &'static str,
    /// Catalog operation ID for reading the address used to reach the simulator.
    pub app_simulator_address_get_op: &'static str,
    /// Parameter names of the simulator address and driver setters.
    pub simulator_address_param: &'static str,
    pub simulator_driver_param: &'static str,
    /// Driver that reaches the simulator of this computer.
    pub simulator_driver: &'static str,
    /// Catalog operation ID for closing a target connection.
    pub app_target_connection_close_op: &'static str,
    /// Catalog operation ID for starting the read-only HMI viewer.
    pub display_start_op: &'static str,
    /// Parameter name for the read/write mode on `display_start_op`.
    pub display_start_mode_param: &'static str,
    /// Parameter name for the command line on `display_start_op` (`"comandLine"` in CE 15.1).
    pub display_start_command_line_param: &'static str,
    /// Enum symbol for read-only viewer mode (`"psrHmiReadOnly"`).
    pub hmi_read_only_enum: &'static str,
    /// Enum symbol for simulator target (`"psrConnectToSimulator"`).
    pub simulator_target_enum: &'static str,
    /// Parameter name for the target enum on `TargetConnectionOpen`.
    pub target_connection_param: &'static str,
}

impl ComQuirks {
    pub fn is_bootstrap_class(&self, class_id: &str) -> bool {
        self.bootstrap_classes.contains(&class_id)
    }

    pub fn is_direct_activation_blocked(&self, class_id: &str) -> bool {
        self.direct_activation_blocked_classes.contains(&class_id)
    }

    pub fn is_bootstrap_interface(&self, interface: &str) -> bool {
        self.bootstrap_interfaces.contains(&interface)
    }

    pub fn is_broker_app_factory(&self, interface: &str, method_name: &str) -> bool {
        interface == self.broker_interface
            && self
                .broker_app_factory_prefixes
                .iter()
                .any(|prefix| method_name.starts_with(prefix))
    }
}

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
    pub install_dir: &'static str,
    pub catalog_json: &'static str,
    pub com: ComQuirks,
}

impl Profile {
    /// Returns the list of registered Control Expert version strings supported by this build,
    /// derived dynamically from [`Profile::all`].
    pub fn supported_versions() -> &'static [&'static str] {
        SUPPORTED_VERSIONS
            .get_or_init(|| Self::all().into_iter().map(|p| p.version).collect())
            .as_slice()
    }

    /// Returns all registered Control Expert version profiles.
    pub fn all() -> Vec<Profile> {
        REGISTERED_PROFILES.to_vec()
    }

    /// Strictly selects a registered profile by exact version string (e.g. `"15.1"`).
    pub fn select(version: &str) -> Result<Self> {
        Self::all()
            .into_iter()
            .find(|profile| profile.version == version)
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::UnsupportedVersion,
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
    ///   version matching a registered profile (`ProfileMatch::Exact`), or falls back to
    ///   [`DEFAULT_PROFILE`] with `ProfileMatch::OfflineFallback` so offline `.XEF`/`.ZEF`
    ///   workflows continue to work without a matching local install.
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
            (DEFAULT_PROFILE, ProfileMatch::OfflineFallback)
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
            install_dir: r"C:\Program Files (x86)\Schneider Electric\Control Expert",
            catalog_json: "{}",
            com: v15_1::COM_QUIRKS,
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
        assert_eq!(fallback.version, DEFAULT_PROFILE.version);
        assert_eq!(kind, ProfileMatch::OfflineFallback);

        let (empty_fallback, kind) = Profile::resolve_auto_from(&[], Profile::all());
        assert_eq!(empty_fallback.version, DEFAULT_PROFILE.version);
        assert_eq!(kind, ProfileMatch::OfflineFallback);
    }

    #[test]
    fn supported_versions_and_resolve_errors() {
        let supported = Profile::supported_versions();
        assert!(supported.contains(&"15.1"));
        let all_versions: Vec<&str> = Profile::all().into_iter().map(|p| p.version).collect();
        assert_eq!(supported, all_versions.as_slice());

        let (p, kind) = Profile::resolve("15.1").unwrap();
        assert_eq!(p.version, "15.1");
        assert_eq!((p.major, p.minor), (15, 1));
        assert_eq!(kind, ProfileMatch::Exact);

        let err = Profile::resolve("99.9").unwrap_err();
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
