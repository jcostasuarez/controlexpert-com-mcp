use super::{ComQuirks, Profile};

/// Default installation directory fallback when automatic registry/filesystem discovery
/// does not locate a Control Expert 15.1 installation.
pub const DEFAULT_INSTALL_DIR: &str =
    r"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1";

/// COM transport identifiers, enum symbols, and quirks for Control Expert 15.1.
pub const COM_QUIRKS: ComQuirks = ComQuirks {
    broker_class: "UnityProBroker.PServerBroker",
    server_class: "UnityProServer.Application",
    server_binary: "pserver.dll",
    bootstrap_classes: &[
        "UnityProBroker.PServerBroker",
        "UnityProBroker.PServerBrokerContext",
    ],
    direct_activation_blocked_classes: &["UnityProServer.Application", "PSExeLib.PSEConnector"],
    bootstrap_interfaces: &[
        "UnityProBroker.IPServerBroker",
        "UnityProBroker.IPServerBrokerContext",
        "UnityProBroker.IPSBBrokerInfo",
        "UnityProBroker.IHealthServerGen",
    ],
    broker_interface: "UnityProBroker.IPServerBroker",
    broker_app_factory_prefixes: &["NewApplication", "OpenApplication"],
    open_application_op: "UnityProBroker.IPServerBroker.OpenApplication:method",
    open_application_file_param: "StuFileName",
    new_application_op: "UnityProBroker.IPServerBroker.NewApplication:method",
    application_interface: "UnityProServer.IApplication",
    app_version_get_op: "UnityProServer.IApplication.Version:get",
    app_is_visible_get_op: "UnityProServer.IApplication.IsVisible:get",
    app_project_get_op: "UnityProServer.IApplication.Project:get",
    app_select_target_get_op: "UnityProServer.IApplication.SelectTarget:get",
    app_is_connected_get_op: "UnityProServer.IApplication.IsTargetConnected:get",
    app_simulator_address_get_op: "UnityProServer.IApplication.SimulatorConnectionAddress:get",
    simulator_address_param: "NewSimulatorAddress",
    simulator_driver_param: "NewSimulatorDriver",
    simulator_driver: "TCPIP",
    app_target_connection_close_op: "UnityProServer.IApplication.TargetConnectionClose:method",
    display_start_op: "UnityProServer.IApplication.DisplayStart:method",
    display_start_mode_param: "OptionReadWrite",
    display_start_command_line_param: "comandLine",
    hmi_read_only_enum: "psrHmiReadOnly",
    simulator_target_enum: "psrConnectToSimulator",
    target_connection_param: "target",
};

/// Static profile definition for EcoStruxure Control Expert 15.1.
pub const PROFILE: Profile = Profile {
    version: "15.1",
    major: 15,
    minor: 1,
    install_dir: DEFAULT_INSTALL_DIR,
    catalog_json: include_str!(concat!(
        env!("OUT_DIR"),
        "/control_expert_api_catalog.min.json"
    )),
    com: COM_QUIRKS,
};

pub fn profile() -> Profile {
    PROFILE.clone()
}
