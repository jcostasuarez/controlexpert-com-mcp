//! Typed domain model for Control Expert XML exchange files (.XEF, .ZEF, .XSY, .XFM, .XDD, .XDB, etc.).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Kind of Control Expert exchange file parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeKind {
    /// Full application exchange file (`FEFExchangeFile`, `.XEF` or `.ZEF`).
    Application,
    /// Functional module exchange file (`FMExchangeFile`, `.XFM`).
    FunctionalModule,
    /// Variables exchange file (`VariablesExchangeFile`, `.XSY`).
    Variables,
    /// Variable mapping file (`XVMExchangeFile`, `.XVM`).
    VariableMapping,
    /// Derived data type file (`DDTExchangeFile`, `.XDD`).
    Ddt,
    /// Derived function block file (`FBExchangeFile`, `.XDB`).
    Dfb,
    /// Single program/section exchange file (`.XST`, `.XBD`, `.XLD`, `.XIL`, `.XSC`, `.XPG`).
    Program,
    /// Animation table exchange file (`TABExchangeFile`, `.XTB`).
    AnimationTable,
    /// Operator screens exchange file (`SCRExchangeFile`, `.XCR`).
    Screens,
    /// Communications exchange file (`COMExchangeFile`, `.XCM`).
    Communications,
    /// I/O configuration exchange file (`IOExchangeFile`, `.XIO`).
    IoConf,
    /// Other XML root element.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HeaderInfo {
    pub root_tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// True if loaded from a `.ZEF` ZIP archive.
    pub from_zef: bool,
    /// Inner XML entry name when loaded from `.ZEF`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zef_xml_entry: Option<String>,
    /// Extra archive entries (DTM/FDT binaries, etc.) inside `.ZEF`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zef_extra_entries: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Variable {
    pub name: String,
    pub type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topological_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_value: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    /// Initialized nested structure/array elements (`name -> value`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub element_inits: BTreeMap<String, String>,
}

impl Variable {
    pub fn is_constant(&self) -> bool {
        self.attributes
            .get("IsConstant")
            .is_some_and(|v| v == "-1" || v.eq_ignore_ascii_case("true") || v == "1")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DdtDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Present for array DDTs (e.g. `ARRAY[0..9] OF INT`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub array_def: Option<String>,
    /// Fields for structured DDTs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Variable>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DfbSection {
    pub name: String,
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub body: SectionBody,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DfbDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub encrypted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inouts: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_vars: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private_vars: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_vars: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<DfbSection>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskSectionRef {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation_condition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logic_condition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fm_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fm_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskDef {
    pub name: String,
    pub task_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watchdog_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<TaskSectionRef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FbdPin {
    pub formal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective: Option<String>,
    #[serde(default)]
    pub inverted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FbdBlock {
    pub type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos_x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos_y: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<FbdPin>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<FbdPin>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FbdLink {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_object: Option<String>,
    pub source_pin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dest_object: Option<String>,
    pub dest_pin: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LdContactOrCoil {
    /// `contact`, `coil`, `compare`, `operate`, `control`
    pub kind: String,
    pub subkind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SfcPart {
    /// `action` or `transition`
    pub kind: String,
    pub name: String,
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub body: SectionBody,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SectionBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fbd_blocks: Vec<FbdBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fbd_links: Vec<FbdLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ld_elements: Vec<LdContactOrCoil>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sfc_steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sfc_parts: Vec<SfcPart>,
    #[serde(default)]
    pub rung_count: usize,
    #[serde(default)]
    pub encrypted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SectionDef {
    pub name: String,
    /// `section`, `SR`, `Evt`, `Timer`
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// `ST`, `IL`, `FBD`, `LD`, `SFC`, `LL984`, `CRYPTED`
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fm_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub body: SectionBody,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FmNode {
    pub name: String,
    pub fm_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AnimTableElement {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_base: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AnimTable {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fm_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<AnimTableElement>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HardwareModule {
    pub rack: String,
    pub slot: String,
    pub part_number: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub details: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommNetwork {
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subnet_mask: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HardwareInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plc_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_part_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_ident: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comm_driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comm_address: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<HardwareModule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<CommNetwork>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenVarLink {
    pub role: String,
    pub name: String,
    pub type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenObject {
    pub index: usize,
    pub object_id: String,
    pub kind: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ScreenVarLink>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fm_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bk_color: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub val_screen: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ScreenObject>,
}

/// Complete parsed representation of a Control Expert exchange file.
#[derive(Debug, Clone)]
pub struct ProjectDoc {
    pub kind: ExchangeKind,
    pub header: HeaderInfo,
    pub hardware: HardwareInfo,
    pub variables: Vec<Variable>,
    pub ddts: Vec<DdtDef>,
    pub dfbs: Vec<DfbDef>,
    pub tasks: Vec<TaskDef>,
    pub sections: Vec<SectionDef>,
    pub functional_modules: Vec<FmNode>,
    pub animation_tables: Vec<AnimTable>,
    pub screens: Vec<ScreenDef>,
    pub settings: BTreeMap<String, String>,
    /// Raw XML string (for fast in-memory edits and roundtrips).
    pub raw_xml: String,
}
