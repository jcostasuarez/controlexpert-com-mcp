use super::Profile;

/// Default installation directory fallback when automatic registry/filesystem discovery
/// does not locate a Control Expert 15.1 installation.
pub const DEFAULT_INSTALL_DIR: &str =
    r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1";

pub fn profile() -> Profile {
    Profile {
        version: "15.1",
        major: 15,
        minor: 1,
        broker_progid: "PSBroker.PServerBroker.1",
        install_dir: DEFAULT_INSTALL_DIR,
        catalog_json: include_str!(concat!(
            env!("OUT_DIR"),
            "/control_expert_api_catalog.min.json"
        )),
    }
}
