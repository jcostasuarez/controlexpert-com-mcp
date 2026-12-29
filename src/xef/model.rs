//! Typed domain model for Control Expert XML exchange files (.XEF, .ZEF, .XSY, .XFM, .XDD, .XDB, etc.).

use super::xref::CrossRefReport;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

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
    /// Variables mapped onto nested elements (`element path -> alias variable`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub element_aliases: BTreeMap<String, String>,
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

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Pins of a library block (EF or EFB) used by the project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryBlock {
    pub name: String,
    pub inputs: Vec<String>,
    pub inouts: Vec<String>,
    pub outputs: Vec<String>,
    /// Its last input can be repeated (`IN1`, `IN2`, `IN3`...).
    pub extensible: bool,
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
    /// Inputs added to an extensible block (`AND` with 3 inputs has 1).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub extra_pins: u32,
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

/// One `<transition>` of an SFC chart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SfcTransition {
    /// What decides it: `variable`, `section`, `literal`, `address` or `none`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default)]
    pub inverted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// One action attached to an SFC step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SfcStepAction {
    pub step: String,
    pub qualifier: String,
    /// `variable`, `section` or `address`.
    pub kind: String,
    pub name: String,
    /// Time variable of the qualifiers that take one (`L`, `D`, `DS`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

/// Variable holding the supervision times of an SFC step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SfcStepTimes {
    pub step: String,
    pub variable: String,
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
    pub sfc_transitions: Vec<SfcTransition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sfc_actions: Vec<SfcStepAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sfc_step_times: Vec<SfcStepTimes>,
    /// Target step of each jump.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sfc_jumps: Vec<String>,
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
    /// Variables created by the modules for their Device DDT.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_ddts: Vec<String>,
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
    pub library_blocks: Vec<LibraryBlock>,
    pub tasks: Vec<TaskDef>,
    pub sections: Vec<SectionDef>,
    pub functional_modules: Vec<FmNode>,
    pub animation_tables: Vec<AnimTable>,
    pub screens: Vec<ScreenDef>,
    pub settings: BTreeMap<String, String>,
    /// What the comparison looks at, straight from the XML.
    pub parts: Vec<super::parts::Part>,
    /// Lazily computed project-wide cross-reference report shared across callers.
    pub(crate) cached_xref: OnceLock<Arc<CrossRefReport>>,
}

impl ProjectDoc {
    /// Returns the cached project-wide cross-reference report, computing it on first access.
    pub fn cross_references(&self) -> &Arc<CrossRefReport> {
        self.cached_xref
            .get_or_init(|| Arc::new(super::xref::build_cross_references(self)))
    }

    /// Estimates the in-memory footprint of this parsed document in bytes for cache budgeting.
    pub fn approx_memory_bytes(&self) -> usize {
        use std::mem::size_of;

        fn opt_str_bytes(s: &Option<String>) -> usize {
            s.as_ref().map_or(0, String::capacity)
        }

        fn var_bytes(v: &Variable) -> usize {
            size_of::<Variable>()
                + v.name.capacity()
                + v.type_name.capacity()
                + opt_str_bytes(&v.topological_address)
                + opt_str_bytes(&v.comment)
                + opt_str_bytes(&v.initial_value)
                + v.attributes
                    .iter()
                    .map(|(k, val)| k.capacity() + val.capacity() + 64)
                    .sum::<usize>()
                + v.element_inits
                    .iter()
                    .map(|(k, val)| k.capacity() + val.capacity() + 64)
                    .sum::<usize>()
                + v.element_aliases
                    .iter()
                    .map(|(k, val)| k.capacity() + val.capacity() + 64)
                    .sum::<usize>()
        }

        fn section_body_bytes(b: &SectionBody) -> usize {
            opt_str_bytes(&b.text)
                + b.fbd_blocks.capacity() * size_of::<FbdBlock>()
                + b.fbd_blocks
                    .iter()
                    .map(|blk| {
                        blk.type_name.capacity()
                            + opt_str_bytes(&blk.instance_name)
                            + (blk.inputs.capacity() + blk.outputs.capacity()) * size_of::<FbdPin>()
                    })
                    .sum::<usize>()
                + b.fbd_links.capacity() * size_of::<FbdLink>()
                + b.ld_elements.capacity() * size_of::<LdContactOrCoil>()
                + b.sfc_steps
                    .iter()
                    .chain(&b.sfc_jumps)
                    .map(|s| size_of::<String>() + s.capacity())
                    .sum::<usize>()
                + b.sfc_transitions
                    .iter()
                    .map(|t| {
                        size_of::<SfcTransition>()
                            + t.kind.capacity()
                            + opt_str_bytes(&t.condition)
                            + opt_str_bytes(&t.comment)
                    })
                    .sum::<usize>()
                + b.sfc_actions
                    .iter()
                    .map(|a| {
                        size_of::<SfcStepAction>()
                            + a.step.capacity()
                            + a.qualifier.capacity()
                            + a.kind.capacity()
                            + a.name.capacity()
                            + opt_str_bytes(&a.time)
                    })
                    .sum::<usize>()
                + b.sfc_step_times
                    .iter()
                    .map(|t| size_of::<SfcStepTimes>() + t.step.capacity() + t.variable.capacity())
                    .sum::<usize>()
                + b.sfc_parts
                    .iter()
                    .map(|p| {
                        size_of::<SfcPart>()
                            + p.kind.capacity()
                            + p.name.capacity()
                            + p.language.capacity()
                            + opt_str_bytes(&p.source)
                            + section_body_bytes(&p.body)
                    })
                    .sum::<usize>()
        }

        let mut total = size_of::<Self>();
        total += self.header.root_tag.capacity()
            + opt_str_bytes(&self.header.company)
            + opt_str_bytes(&self.header.product)
            + opt_str_bytes(&self.header.content)
            + opt_str_bytes(&self.header.file_date_time)
            + opt_str_bytes(&self.header.project_name)
            + opt_str_bytes(&self.header.project_version)
            + opt_str_bytes(&self.header.project_date_time)
            + opt_str_bytes(&self.header.comment)
            + opt_str_bytes(&self.header.zef_xml_entry)
            + self
                .header
                .zef_extra_entries
                .iter()
                .map(|s| size_of::<String>() + s.capacity())
                .sum::<usize>();

        total += self
            .parts
            .iter()
            .map(|p| {
                size_of::<super::parts::Part>()
                    + p.name.capacity()
                    + p.lines
                        .iter()
                        .chain(&p.order_lines)
                        .map(|l| size_of::<String>() + l.capacity())
                        .sum::<usize>()
            })
            .sum::<usize>();
        total += self
            .library_blocks
            .iter()
            .map(|b| {
                size_of::<LibraryBlock>()
                    + b.name.capacity()
                    + b.inputs
                        .iter()
                        .chain(&b.inouts)
                        .chain(&b.outputs)
                        .map(|p| size_of::<String>() + p.capacity())
                        .sum::<usize>()
            })
            .sum::<usize>();
        total += self
            .hardware
            .device_ddts
            .iter()
            .map(|s| size_of::<String>() + s.capacity())
            .sum::<usize>();
        total += opt_str_bytes(&self.hardware.plc_family)
            + opt_str_bytes(&self.hardware.cpu_part_number)
            + opt_str_bytes(&self.hardware.cpu_version)
            + opt_str_bytes(&self.hardware.resource_name)
            + opt_str_bytes(&self.hardware.resource_ident)
            + opt_str_bytes(&self.hardware.comm_driver)
            + opt_str_bytes(&self.hardware.comm_address)
            + self.hardware.modules.capacity() * size_of::<HardwareModule>()
            + self.hardware.networks.capacity() * size_of::<CommNetwork>();

        total += self.variables.iter().map(var_bytes).sum::<usize>();
        total += self
            .ddts
            .iter()
            .map(|d| {
                size_of::<DdtDef>()
                    + d.name.capacity()
                    + opt_str_bytes(&d.version)
                    + opt_str_bytes(&d.date_time)
                    + opt_str_bytes(&d.comment)
                    + opt_str_bytes(&d.array_def)
                    + d.fields.iter().map(var_bytes).sum::<usize>()
            })
            .sum::<usize>();

        total += self
            .dfbs
            .iter()
            .map(|d| {
                size_of::<DfbDef>()
                    + d.name.capacity()
                    + opt_str_bytes(&d.version)
                    + opt_str_bytes(&d.date_time)
                    + opt_str_bytes(&d.comment)
                    + d.inputs.iter().map(var_bytes).sum::<usize>()
                    + d.inouts.iter().map(var_bytes).sum::<usize>()
                    + d.outputs.iter().map(var_bytes).sum::<usize>()
                    + d.public_vars.iter().map(var_bytes).sum::<usize>()
                    + d.private_vars.iter().map(var_bytes).sum::<usize>()
                    + d.external_vars.iter().map(var_bytes).sum::<usize>()
                    + d.sections
                        .iter()
                        .map(|s| {
                            size_of::<DfbSection>()
                                + s.name.capacity()
                                + s.language.capacity()
                                + opt_str_bytes(&s.comment)
                                + opt_str_bytes(&s.source)
                                + section_body_bytes(&s.body)
                        })
                        .sum::<usize>()
            })
            .sum::<usize>();

        total += self
            .tasks
            .iter()
            .map(|t| {
                size_of::<TaskDef>()
                    + t.name.capacity()
                    + t.task_type.capacity()
                    + opt_str_bytes(&t.comment)
                    + t.sections.capacity() * size_of::<TaskSectionRef>()
            })
            .sum::<usize>();

        total += self
            .sections
            .iter()
            .map(|s| {
                size_of::<SectionDef>()
                    + s.name.capacity()
                    + s.kind.capacity()
                    + opt_str_bytes(&s.task)
                    + s.language.capacity()
                    + opt_str_bytes(&s.fm_id)
                    + opt_str_bytes(&s.protection)
                    + opt_str_bytes(&s.comment)
                    + section_body_bytes(&s.body)
            })
            .sum::<usize>();

        total += self.functional_modules.capacity() * size_of::<FmNode>();
        total += self
            .animation_tables
            .iter()
            .map(|a| {
                size_of::<AnimTable>()
                    + a.name.capacity()
                    + opt_str_bytes(&a.fm_id)
                    + opt_str_bytes(&a.comment)
                    + a.elements.capacity() * size_of::<AnimTableElement>()
            })
            .sum::<usize>();

        total += self
            .screens
            .iter()
            .map(|s| {
                size_of::<ScreenDef>()
                    + s.name.capacity()
                    + opt_str_bytes(&s.family)
                    + opt_str_bytes(&s.fm_id)
                    + opt_str_bytes(&s.comment)
                    + s.objects
                        .iter()
                        .map(|o| {
                            size_of::<ScreenObject>()
                                + o.object_id.capacity()
                                + o.kind.capacity()
                                + o.description.capacity()
                                + o.texts
                                    .iter()
                                    .map(|t| size_of::<String>() + t.capacity())
                                    .sum::<usize>()
                                + o.links.capacity() * size_of::<ScreenVarLink>()
                        })
                        .sum::<usize>()
            })
            .sum::<usize>();

        total += self
            .settings
            .iter()
            .map(|(k, v)| k.capacity() + v.capacity() + 64)
            .sum::<usize>();

        total
    }
}
