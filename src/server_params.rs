//! Parameter structs for MCP tools (catalog, COM/UDE, offline XEF/ZEF/XSY/XFM, and operator screens).

use crate::xef::edit::BatchStep;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// Words from the name, interface, or description; empty lists operations matching active filters.
    #[serde(default)]
    pub query: String,
    /// Full interface ID, for example UnityProServer.IVariables.
    #[serde(default)]
    pub interface: Option<String>,
    /// Optional catalog category filter (e.g. `project`, `ude`, `security`, `private`).
    #[serde(default)]
    pub category: Option<String>,
    /// Optional member kind filter (`method`, `get`, `put`, `putref`, or `event`).
    #[serde(default)]
    pub kind: Option<String>,
    /// Only return operations invocable over IDispatch (default: true, excluding COM event callbacks and vtable-only members).
    #[serde(default = "default_true")]
    pub invocable_only: bool,
    /// Include policy-restricted operations (default: true; every returned item includes a `policy` object).
    #[serde(default = "default_true")]
    pub include_restricted: bool,
    #[serde(default)]
    pub offset: usize,
    /// Between 1 and 100; defaults to 20.
    #[serde(default)]
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Id {
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Handle {
    pub handle: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Call {
    /// Handle received as $object; only valid in the current session.
    pub handle: String,
    /// Exact ID returned by ce_api_search, including :method, :get, :put or :putref.
    pub api_id: String,
    /// Arguments by exact catalog name. Do not include out parameters.
    /// For COM references: {"$object":"handle"}. Enums accept the symbolic name.
    /// For VARIANT: JSON scalar, array, $object or {"$variant":"bytes|array|empty|null|missing|i2|i4|ui4|i8|r8","value":...}.
    #[serde(default)]
    pub arguments: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// Catalog coclass; for example UnityProBroker.PServerBroker.
    pub class_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub handle: String,
    /// Full ID; for example PSRDtmLib.IProject3.
    pub interface: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Absolute path of a project to open. If omitted, creates an empty application.
    #[serde(alias = "path")]
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSection {
    Libraries,
    Interfaces,
    Coclasses,
    Enumerations,
}

impl CatalogSection {
    pub fn key(self) -> &'static str {
        match self {
            Self::Libraries => "libraries",
            Self::Interfaces => "interfaces",
            Self::Coclasses => "coclasses",
            Self::Enumerations => "enumerations",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogList {
    pub section: CatalogSection,
    /// Case-insensitive text filter; empty lists the whole section.
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub offset: usize,
    /// Between 1 and 100; defaults to 20.
    #[serde(default)]
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
}

// ---------- Offline .XEF / .ZEF / .XSY / .XFM parameter structs ----------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefPathParam {
    /// Absolute path to a Control Expert exchange file (.XEF, .ZEF, .XSY, .XFM, .XVM, .XDD, .XDB, .XST, .XBD, .XLD, .XTB).
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefVariablesParams {
    /// Absolute path to a .XEF, .ZEF, .XSY, or .XVM file.
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Case-insensitive substring filter on variable name, comment, or address.
    #[serde(default)]
    pub text: Option<String>,
    /// Case-insensitive filter on data type (e.g. `BOOL`, `INT`, `REAL`, or a DDT name).
    #[serde(default, alias = "data_type")]
    pub type_name: Option<String>,
    /// Case-insensitive prefix/substring filter on topological address (e.g. `%MW`, `%I0.1`).
    #[serde(default)]
    pub address: Option<String>,
    /// If true, only return variables with a topological address; if false, only unlocated variables.
    #[serde(default)]
    pub has_address: Option<bool>,
    /// Filter by constant flag (`IsConstant=-1`).
    #[serde(default)]
    pub is_constant: Option<bool>,
    /// Pagination offset (default: 0).
    #[serde(default)]
    pub offset: usize,
    /// Maximum items returned (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefVariableLookupParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Variable name (case-insensitive).
    #[serde(alias = "variable")]
    pub name: String,
    /// Include cross-reference usage sites (default: true).
    #[serde(default = "default_true")]
    pub include_references: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefFilterParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Optional case-insensitive name/comment filter.
    #[serde(default)]
    pub text: Option<String>,
    /// Include full internal ST/IL source for DFB sections (default: false).
    #[serde(default)]
    pub include_source: bool,
    /// Pagination offset (default: 0).
    #[serde(default)]
    pub offset: usize,
    /// Maximum items returned (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefSectionsParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Filter by task name (e.g. `MAST`, `FAST`, `AUX0`, `SAFE`).
    #[serde(default)]
    pub task: Option<String>,
    /// Filter by language (`ST`, `IL`, `FBD`, `LD`, `SFC`, `LL984`).
    #[serde(default)]
    pub language: Option<String>,
    /// Case-insensitive filter on section name or comment.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub offset: usize,
    /// Maximum sections returned (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefSectionReadParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Exact section name (case-insensitive).
    #[serde(alias = "section")]
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefStLintParams {
    /// Optional path to a .XEF/.ZEF/.XST file (provides project variable & constant context).
    #[serde(default, alias = "file_path", alias = "file")]
    pub path: Option<String>,
    /// Optional section name to lint (when omitted with `path`, lints every ST section and DFB ST body).
    #[serde(default)]
    pub section: Option<String>,
    /// Optional standalone ST snippet to lint (uses project variables if `path` is also provided).
    #[serde(default)]
    pub code: Option<String>,
    /// Include clean sections with 0 errors/warnings (default: false).
    #[serde(default)]
    pub include_clean: bool,
    /// Pagination offset for project lint reports (default: 0).
    #[serde(default)]
    pub offset: usize,
    /// Maximum project lint reports returned (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefCrossRefParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Optional case-insensitive filter on variable name.
    #[serde(default)]
    pub variable: Option<String>,
    /// Return only unused variables list (omits full reference sites).
    #[serde(default)]
    pub only_unused: bool,
    /// Return only broken references list.
    #[serde(default)]
    pub only_broken: bool,
    #[serde(default)]
    pub offset: usize,
    /// Maximum reference entries (1..=500, default: 100).
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefRenamePreviewParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Existing variable name.
    #[serde(alias = "name")]
    pub old_name: String,
    /// Proposed new IEC 61131-3 variable name.
    pub new_name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefValidateParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Include IEC 61131-3 Structured Text static lint checks (default: true).
    #[serde(default = "default_true")]
    pub include_st_lint: bool,
    /// Include warnings for unused variables (default: false).
    #[serde(default)]
    pub include_unused: bool,
    /// Only list diagnostics of this severity: `error`, `warning` or `info`. The counters always cover the whole file.
    #[serde(default)]
    pub severity: Option<String>,
    /// Diagnostics to skip (default: 0). Errors come first.
    #[serde(default)]
    pub offset: usize,
    /// Maximum diagnostics to list (default: 200, max: 1000).
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefXsdValidateParams {
    /// Absolute path to a Control Expert exchange file (.XEF, .ZEF, .XFM, .XSY, .XVM, .XDD, .XDB, etc.).
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Optional override for the Control Expert `SrcXmlSchema` directory containing official `.xsd` files.
    #[serde(default)]
    pub schema_dir: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefDiffParams {
    /// Baseline .XEF/.ZEF/.XSY file path.
    #[serde(alias = "before")]
    pub path_a: String,
    /// Modified .XEF/.ZEF/.XSY file path.
    #[serde(alias = "after")]
    pub path_b: String,
    /// Return only high-level counts and metadata/hardware changes (default: false).
    #[serde(default)]
    pub summary_only: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefDocExportParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Include full ST/IL source code in the Markdown (default: false).
    #[serde(default)]
    pub include_code: bool,
    /// Include variable cross-reference summary table (default: true).
    #[serde(default = "default_true")]
    pub include_xrefs: bool,
    /// Include static validation status and diagnostics table (default: true).
    #[serde(default = "default_true")]
    pub include_validation: bool,
    /// Optional absolute .md file path to write on disk (omits full Markdown from JSON response to save tokens).
    #[serde(default)]
    pub save_to: Option<String>,
    /// Allow overwriting an existing `save_to` file (default: false).
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefBatchParams {
    /// Absolute path of the source .XEF, .ZEF, or .XSY file.
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Ordered list of edit steps (`variables`, `ddts`, `sections`, `anim_tables`, `dfb_sections`, `screens`) executed atomically in memory.
    pub steps: Vec<BatchStep>,
    /// Optional destination path instead of overwriting `path`.
    #[serde(default)]
    pub save_as: Option<String>,
    /// Allow overwriting an existing `save_as` destination (default: false).
    #[serde(default)]
    pub overwrite: bool,
    /// Preview all changes and validation without writing to disk (default: false).
    #[serde(default)]
    pub dry_run: bool,
    /// Run static validator before and after to report `validation_diff` (default: true).
    #[serde(default = "default_true")]
    pub validate_after: bool,
    /// Roll back and refuse writing if `validate_after` detects new errors (default: true).
    #[serde(default = "default_true")]
    pub fail_on_validation_errors: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CsvMode {
    Export,
    Import,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XefVariablesCsvParams {
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// `export` writes/returns CSV from the file; `import` bulk-adds/updates variables from CSV.
    pub mode: CsvMode,
    /// For `export`: optional output .csv file path. For `import`: path to input .csv file.
    #[serde(default)]
    pub csv_path: Option<String>,
    /// For `import`: inline CSV text (`Name,Type,Address,InitialValue,Constant,Comment`).
    #[serde(default)]
    pub csv_text: Option<String>,
    /// For `import`: overwrite existing variables with matching names (default: false).
    #[serde(default)]
    pub replace_existing: bool,
    /// For `import`: optional destination path for the modified .XEF/.ZEF/.XSY.
    #[serde(default)]
    pub save_as: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreensInspectParams {
    /// Absolute path to a .XFM, .XEF, or .ZEF file containing `<IOScreen>`.
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Optional screen name filter (case-insensitive).
    #[serde(default)]
    pub screen: Option<String>,
    /// Include every decoded object with bounds, texts, raw description, and linked variables (default: false).
    #[serde(default)]
    pub include_objects: bool,
    /// Pagination offset for screens (default: 0).
    #[serde(default)]
    pub offset: usize,
    /// Maximum screens returned (1..=200, default: 50).
    #[serde(default)]
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreensRenderParams {
    /// Absolute path to a .XFM, .XEF, or .ZEF file containing `<IOScreen>`.
    #[serde(alias = "file_path", alias = "file")]
    pub path: String,
    /// Name of the operator screen to render (if omitted and only 1 screen exists, renders that screen).
    #[serde(default)]
    pub screen: Option<String>,
    /// Optional absolute .svg path to write on disk.
    #[serde(default)]
    pub save_svg: Option<String>,
    /// Optional absolute .png path to rasterize and write on disk.
    #[serde(default)]
    pub save_png: Option<String>,
    /// Rasterize the rendered SVG to PNG and return it inline as a multimodal MCP image block (default: false).
    #[serde(default)]
    pub include_image: bool,
    /// Include the raw SVG string in the JSON response (default: true unless `save_svg`, `save_png`, or `include_image` is set).
    #[serde(default)]
    pub include_svg: Option<bool>,
    /// Allow overwriting existing `save_svg` / `save_png` files (default: false).
    #[serde(default)]
    pub overwrite: bool,
}

fn default_true() -> bool {
    true
}
