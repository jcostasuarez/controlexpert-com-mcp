use crate::{
    error::{Error, ErrorCode, Result},
    policy::{ExecutionPolicy, Restriction, restriction as classify_restriction},
    suggest::format_suggestions,
    versions::Profile,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Type {
    pub kind: String,
    pub element: Option<Box<Type>>,
    pub name: Option<String>,
    pub library: Option<String>,
    pub type_kind: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Parameter {
    pub name: String,
    pub position: usize,
    #[serde(rename = "type")]
    pub type_name: String,
    pub com_type: Type,
    pub direction: String,
    pub optional: bool,
    pub is_retval: bool,
    pub default_value: Option<Value>,
}
impl Parameter {
    pub fn is_output(&self) -> bool {
        matches!(self.direction.as_str(), "out" | "inout")
    }
    pub fn is_input(&self) -> bool {
        self.direction != "out"
    }
}

#[derive(Debug, Clone)]
pub struct Operation {
    pub id: String,
    pub name: String,
    pub interface: String,
    pub category: String,
    pub kind: String,
    pub dispid: i32,
    pub invoke_kind: String,
    pub parameters: Vec<Parameter>,
    pub return_type: Type,
    pub original: Arc<Value>,
}
#[derive(Debug, Clone)]
pub struct Interface {
    pub id: String,
    pub guid: String,
    pub category: String,
    pub dispatch: bool,
    pub events: bool,
    pub original: Arc<Value>,
}

/// Precomputed lowercase search keys and invocation status for one catalog operation.
#[derive(Debug)]
struct IndexedOperation {
    id: String,
    name_lower: String,
    id_lower: String,
    category_lower: String,
    kind_lower: String,
    /// Concatenation of non-null `description` and `original_description`, lowercased.
    description_lower: String,
    invocation_reason: Option<String>,
}

/// Precomputed summary JSON and lowercase search haystack for `ce_catalog_list` items.
#[derive(Debug)]
struct IndexedSectionEntry {
    summary: Value,
    search_lower: String,
}

/// Structured filters and pagination options for [`Catalog::search_with_options`].
#[derive(Debug, Clone)]
pub struct SearchOptions<'a> {
    pub query: &'a str,
    pub interface: Option<&'a str>,
    pub category: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub invocable_only: bool,
    pub include_restricted: bool,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy)]
struct PolicySummary {
    restriction: Option<&'static str>,
    allowed: bool,
    simulator_exempt: Option<bool>,
}

impl PolicySummary {
    fn for_op(policy: ExecutionPolicy, op: &Operation) -> Self {
        match classify_restriction(op) {
            Restriction::None => Self {
                restriction: None,
                allowed: true,
                simulator_exempt: None,
            },
            Restriction::Viewer => Self {
                restriction: Some("read_only_viewer"),
                allowed: false,
                simulator_exempt: None,
            },
            Restriction::Build => Self {
                restriction: Some("build"),
                allowed: policy.allow_build,
                simulator_exempt: None,
            },
            Restriction::PlcConnection { simulator_exempt } => Self {
                restriction: Some("plc_connection"),
                allowed: policy.allow_plc_connection,
                simulator_exempt: Some(simulator_exempt),
            },
            Restriction::SimulatorEndpoint => Self {
                restriction: Some("simulator_endpoint"),
                allowed: true,
                simulator_exempt: Some(true),
            },
            Restriction::PlcWrite { simulator_exempt } => Self {
                restriction: Some("plc_write"),
                allowed: policy.allow_plc_write,
                simulator_exempt: Some(simulator_exempt),
            },
            Restriction::ProcessTermination => Self {
                restriction: Some("process_termination"),
                allowed: false,
                simulator_exempt: None,
            },
            Restriction::SecurityAdmin => Self {
                restriction: Some("security_admin"),
                allowed: policy.allow_security_admin,
                simulator_exempt: None,
            },
            Restriction::PrivateApi => Self {
                restriction: Some("private_api"),
                allowed: policy.allow_private_apis,
                simulator_exempt: None,
            },
        }
    }

    fn to_json(self) -> Value {
        match self.simulator_exempt {
            Some(sim) => json!({
                "restriction": self.restriction,
                "allowed": self.allowed,
                "simulator_exempt": sim
            }),
            None => json!({
                "restriction": self.restriction,
                "allowed": self.allowed
            }),
        }
    }
}

#[derive(Debug)]
pub struct Catalog {
    pub profile: Profile,
    pub document: Value,
    pub operations: BTreeMap<String, Operation>,
    pub interfaces: BTreeMap<String, Interface>,
    aliases: HashMap<String, Type>,
    pub enums: BTreeMap<String, Value>,
    op_index: Vec<IndexedOperation>,
    section_index: BTreeMap<&'static str, Vec<IndexedSectionEntry>>,
    invocable_ops_count: usize,
}

const CATALOG_SECTIONS: &[&str] = &["libraries", "interfaces", "coclasses", "enumerations"];

fn effective_description(v: &Value) -> &Value {
    if v["description"].is_null() && !v["original_description"].is_null() {
        &v["original_description"]
    } else {
        &v["description"]
    }
}

fn collect_searchable_strings(v: &Value, out: &mut String) {
    match v {
        Value::String(s) if !s.trim().is_empty() => {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&s.to_lowercase());
        }
        Value::Array(arr) => {
            for item in arr {
                collect_searchable_strings(item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_searchable_strings(val, out);
            }
        }
        _ => {}
    }
}

impl Catalog {
    pub fn load(profile: Profile) -> Result<Self> {
        let document: Value = serde_json::from_str(profile.catalog_json)
            .map_err(|e| Error::new(ErrorCode::InvalidCatalog, e.to_string()))?;
        let mut cat = Self {
            profile,
            document,
            operations: BTreeMap::new(),
            interfaces: BTreeMap::new(),
            aliases: HashMap::new(),
            enums: BTreeMap::new(),
            op_index: Vec::new(),
            section_index: BTreeMap::new(),
            invocable_ops_count: 0,
        };
        for i in cat.document["interfaces"]
            .as_array()
            .ok_or_else(|| Error::new(ErrorCode::InvalidCatalog, "Missing interfaces"))?
        {
            let id = text(i, "id")?;
            cat.interfaces.insert(
                id.clone(),
                Interface {
                    id,
                    guid: text(i, "guid")?,
                    category: text(i, "category")?,
                    dispatch: i["com_type"] == "TKIND_DISPATCH",
                    events: i["is_event_interface"] == true,
                    original: Arc::new(i.clone()),
                },
            );
        }
        for f in cat.document["functions"]
            .as_array()
            .ok_or_else(|| Error::new(ErrorCode::InvalidCatalog, "Missing functions"))?
        {
            let id = text(f, "id")?;
            let op = Operation {
                id: id.clone(),
                name: text(f, "name")?,
                interface: text(f, "interface")?,
                category: text(f, "category")?,
                kind: text(f, "kind")?,
                dispid: f["com"]["dispid"]
                    .as_i64()
                    .ok_or_else(|| Error::new(ErrorCode::InvalidCatalog, "Invalid DISPID"))?
                    as i32,
                invoke_kind: text(&f["com"], "invoke_kind")?,
                parameters: serde_json::from_value(f["io"]["parameters"].clone())
                    .map_err(|e| Error::new(ErrorCode::InvalidCatalog, e.to_string()))?,
                return_type: serde_json::from_value(f["io"]["return"]["com_type"].clone())
                    .map_err(|e| Error::new(ErrorCode::InvalidCatalog, e.to_string()))?,
                original: Arc::new(f.clone()),
            };
            if !cat.interfaces.contains_key(&op.interface)
                || cat.operations.insert(id, op).is_some()
            {
                return Err(Error::new(
                    ErrorCode::InvalidCatalog,
                    "Missing interface or duplicate ID",
                ));
            }
        }
        for a in cat.document["aliases"].as_array().into_iter().flatten() {
            cat.aliases.insert(
                text(a, "id")?,
                serde_json::from_value(a["com_type"].clone())
                    .map_err(|e| Error::new(ErrorCode::InvalidCatalog, e.to_string()))?,
            );
        }
        for e in cat.document["enumerations"]
            .as_array()
            .into_iter()
            .flatten()
        {
            cat.enums.insert(text(e, "id")?, e.clone());
            let lib = text(&e["location"], "library")?;
            for alias in e["aliases"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                cat.enums.insert(format!("{lib}.{alias}"), e.clone());
            }
        }

        // Precompute lowercase search index and invocation availability once at load time.
        let mut op_index = Vec::with_capacity(cat.operations.len());
        let mut invocable_count = 0usize;
        for op in cat.operations.values() {
            let reason = cat.invocation_reason(op);
            if reason.is_none() {
                invocable_count += 1;
            }
            let mut description_lower = String::new();
            if let Some(s) = op.original["description"].as_str()
                && !s.trim().is_empty()
            {
                description_lower.push_str(&s.to_lowercase());
            }
            if let Some(s) = op.original["original_description"].as_str()
                && !s.trim().is_empty()
            {
                if !description_lower.is_empty() {
                    description_lower.push(' ');
                }
                description_lower.push_str(&s.to_lowercase());
            }
            op_index.push(IndexedOperation {
                id: op.id.clone(),
                name_lower: op.name.to_lowercase(),
                id_lower: op.id.to_lowercase(),
                category_lower: op.category.to_lowercase(),
                kind_lower: op.kind.to_lowercase(),
                description_lower,
                invocation_reason: reason,
            });
        }
        cat.op_index = op_index;
        cat.invocable_ops_count = invocable_count;

        for &section in CATALOG_SECTIONS {
            let entries: Vec<IndexedSectionEntry> = cat.document[section]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| {
                    let mut search_lower = String::new();
                    collect_searchable_strings(v, &mut search_lower);
                    let summary = json!({
                        "id": v["id"],
                        "name": v["name"],
                        "description": effective_description(v),
                        "category": v["category"],
                        "guid": v["guid"],
                        "clsid": v["clsid"],
                        "registration": v["registration"]
                    });
                    IndexedSectionEntry {
                        summary,
                        search_lower,
                    }
                })
                .collect();
            cat.section_index.insert(section, entries);
        }

        Ok(cat)
    }

    pub fn invocable_count(&self) -> usize {
        self.invocable_ops_count
    }

    pub fn list_section(&self, section: &str, query: &str, offset: usize, limit: usize) -> Value {
        let query_lower = query.trim().to_lowercase();
        let words: Vec<&str> = query_lower.split_whitespace().collect();
        let entries = self
            .section_index
            .get(section)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let matched: Vec<&Value> = entries
            .iter()
            .filter(|e| words.is_empty() || words.iter().all(|w| e.search_lower.contains(w)))
            .map(|e| &e.summary)
            .collect();
        let total = matched.len();
        let items: Vec<Value> = matched
            .into_iter()
            .skip(offset)
            .take(limit)
            .cloned()
            .collect();
        let returned = items.len();
        let truncated = offset.saturating_add(returned) < total;
        let next_offset = truncated.then_some(offset.saturating_add(returned));
        json!({
            "total": total,
            "offset": offset,
            "limit": limit,
            "returned": returned,
            "truncated": truncated,
            "next_offset": next_offset,
            "items": items
        })
    }
    pub fn operation(&self, id: &str) -> Result<&Operation> {
        self.operations.get(id).ok_or_else(|| {
            let sug = format_suggestions(id, self.operations.keys());
            Error::new(ErrorCode::ApiNotFound, format!("Unknown API: {id}{sug}"))
        })
    }
    pub fn interface(&self, id: &str) -> Result<&Interface> {
        self.interfaces.get(id).ok_or_else(|| {
            let sug = format_suggestions(id, self.interfaces.keys());
            Error::new(
                ErrorCode::InterfaceNotFound,
                format!("Unknown interface: {id}{sug}"),
            )
        })
    }
    pub fn coclass(&self, id: &str) -> Result<&Value> {
        let classes = self.document["coclasses"].as_array();
        classes
            .into_iter()
            .flatten()
            .find(|c| c["id"] == id)
            .ok_or_else(|| {
                let sug = format_suggestions(
                    id,
                    classes
                        .into_iter()
                        .flatten()
                        .filter_map(|c| c["id"].as_str()),
                );
                Error::new(
                    ErrorCode::ClassNotFound,
                    format!("Uncatalogued coclass: {id}{sug}"),
                )
            })
    }
    pub fn resolve_type(&self, t: &Type) -> Result<Type> {
        let mut result = t.clone();
        for _ in 0..32 {
            if result.kind == "VT_USERDEFINED" && result.type_kind.as_deref() == Some("TKIND_ALIAS")
            {
                let id = format!(
                    "{}.{}",
                    result.library.as_deref().unwrap_or(""),
                    result.name.as_deref().unwrap_or("")
                );
                result =
                    self.aliases.get(&id).cloned().ok_or_else(|| {
                        Error::unsupported(format!("Alias without definition: {id}"))
                    })?;
            } else {
                return Ok(result);
            }
        }
        Err(Error::unsupported("Cyclic alias"))
    }
    pub fn symbolic_enum(&self, t: &Type, name: &str) -> Result<Value> {
        let id = format!(
            "{}.{}",
            t.library.as_deref().unwrap_or(""),
            t.name.as_deref().unwrap_or("")
        );
        let e = self
            .enums
            .get(&id)
            .ok_or_else(|| Error::invalid(format!("{id} is not a known enumeration")))?;
        let vals = e["values"].as_array();
        vals.into_iter()
            .flatten()
            .find(|v| v["name"] == name)
            .map(|v| v["value"].clone())
            .ok_or_else(|| {
                let sug = format_suggestions(
                    name,
                    vals.into_iter()
                        .flatten()
                        .filter_map(|v| v["name"].as_str()),
                );
                Error::invalid(format!("Unknown value {name} for {id}{sug}"))
            })
    }
    pub fn invocation_reason(&self, op: &Operation) -> Option<String> {
        if op.kind == "event" {
            return Some(
                "This is a callback; this version does not implement COM event subscriptions."
                    .into(),
            );
        }
        if !self.interfaces[&op.interface].dispatch {
            return Some("Vtable interface without IDispatch; requires a typed adapter.".into());
        }
        for p in &op.parameters {
            if !self.supports_type(&p.com_type, 0) {
                return Some(format!(
                    "Type {} of parameter {} requires an additional adapter.",
                    p.type_name, p.name
                ));
            }
        }
        None
    }
    fn supports_type(&self, t: &Type, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        let Ok(t) = self.resolve_type(t) else {
            return false;
        };
        match t.kind.as_str() {
            "VT_PTR" => t
                .element
                .as_deref()
                .is_some_and(|e| self.supports_type(e, depth + 1)),
            "VT_USERDEFINED" => matches!(
                t.type_kind.as_deref(),
                Some("TKIND_ENUM" | "TKIND_DISPATCH")
            ),
            "VT_VARIANT" | "VT_BSTR" | "VT_BOOL" | "VT_I1" | "VT_UI1" | "VT_I2" | "VT_UI2"
            | "VT_I4" | "VT_UI4" | "VT_INT" | "VT_UINT" | "VT_I8" | "VT_UI8" | "VT_R4"
            | "VT_R8" | "VT_UNKNOWN" | "VT_DISPATCH" => true,
            _ => false,
        }
    }
    pub fn prepare(&self, id: &str, arguments: &BTreeMap<String, Value>) -> Result<Operation> {
        let op = self.operation(id)?;
        if let Some(reason) = self.invocation_reason(op) {
            return Err(Error::unsupported(reason));
        }
        for name in arguments.keys() {
            let p = op
                .parameters
                .iter()
                .find(|p| p.name == *name)
                .ok_or_else(|| {
                    let sug = format_suggestions(
                        name,
                        op.parameters
                            .iter()
                            .filter(|p| p.is_input())
                            .map(|p| p.name.as_str()),
                    );
                    Error::invalid(format!("Unknown parameter: {name}{sug}"))
                })?;
            if !p.is_input() {
                return Err(Error::invalid(format!(
                    "{name} is an output and is assigned automatically"
                )));
            }
        }
        for p in &op.parameters {
            if p.is_input()
                && !p.optional
                && p.default_value.is_none()
                && !arguments.contains_key(&p.name)
            {
                return Err(Error::invalid(format!(
                    "Missing required parameter: {}",
                    p.name
                )));
            }
        }
        Ok(op.clone())
    }
    pub fn search(
        &self,
        query: &str,
        interface: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Value {
        self.search_with_options(
            &SearchOptions {
                query,
                interface,
                category: None,
                kind: None,
                invocable_only: true,
                include_restricted: true,
                offset,
                limit,
            },
            ExecutionPolicy::default(),
        )
    }

    pub fn search_with_options(&self, opts: &SearchOptions<'_>, policy: ExecutionPolicy) -> Value {
        let query_lower = opts.query.trim().to_lowercase();
        let words: Vec<&str> = query_lower.split_whitespace().collect();
        let cat_filter = opts
            .category
            .map(|c| c.trim().to_lowercase())
            .filter(|c| !c.is_empty());
        let kind_filter = opts
            .kind
            .map(|k| k.trim().to_lowercase())
            .filter(|k| !k.is_empty());

        type SearchRank<'a> = (u8, usize, u8, u8, usize, &'a str);
        struct RankedHit<'a> {
            rank: SearchRank<'a>,
            entry: &'a IndexedOperation,
            op: &'a Operation,
            policy: PolicySummary,
        }

        let mut ranked: Vec<RankedHit<'_>> = Vec::new();

        for entry in &self.op_index {
            let op = &self.operations[&entry.id];
            if let Some(iface) = opts.interface
                && !op.interface.eq_ignore_ascii_case(iface)
            {
                continue;
            }
            if let Some(cat) = &cat_filter
                && entry.category_lower != *cat
            {
                continue;
            }
            if let Some(kind) = &kind_filter
                && entry.kind_lower != *kind
            {
                continue;
            }
            if opts.invocable_only && entry.invocation_reason.is_some() {
                continue;
            }
            let op_policy = PolicySummary::for_op(policy, op);
            if !opts.include_restricted && !op_policy.allowed {
                continue;
            }

            let rank = if words.is_empty() {
                (0u8, 0usize, 0u8, 0u8, 0usize, entry.id.as_str())
            } else {
                let mut word_tier_sum = 0usize;
                let mut matched_all = true;
                for &w in &words {
                    let wt = if entry.name_lower == w {
                        0
                    } else if entry.name_lower.starts_with(w) {
                        1
                    } else if entry.name_lower.contains(w) {
                        2
                    } else if entry.id_lower.contains(w) {
                        3
                    } else if entry.description_lower.contains(w) {
                        4
                    } else {
                        matched_all = false;
                        break;
                    };
                    word_tier_sum += wt;
                }
                if !matched_all {
                    continue;
                }
                let primary_tier: u8 = if entry.name_lower == query_lower {
                    0
                } else if entry.name_lower.starts_with(&query_lower) {
                    1
                } else if words.iter().all(|w| entry.name_lower.contains(w)) {
                    2
                } else if words.iter().all(|w| entry.id_lower.contains(w)) {
                    3
                } else {
                    4
                };
                (
                    primary_tier,
                    word_tier_sum,
                    u8::from(entry.invocation_reason.is_some()),
                    u8::from(!op_policy.allowed),
                    entry.name_lower.len(),
                    entry.id.as_str(),
                )
            };

            ranked.push(RankedHit {
                rank,
                entry,
                op,
                policy: op_policy,
            });
        }

        if !words.is_empty() {
            ranked.sort_by(|a, b| a.rank.cmp(&b.rank));
        }

        let total = ranked.len();
        let items: Vec<Value> = ranked
            .into_iter()
            .skip(opts.offset)
            .take(opts.limit)
            .map(|hit| {
                json!({
                    "id": hit.op.id,
                    "description": effective_description(&hit.op.original),
                    "signature": hit.op.original["signature"],
                    "kind": hit.op.kind,
                    "category": hit.op.category,
                    "invocable": hit.entry.invocation_reason.is_none(),
                    "limitation": hit.entry.invocation_reason,
                    "policy": hit.policy.to_json()
                })
            })
            .collect();
        let returned = items.len();
        let truncated = opts.offset.saturating_add(returned) < total;
        let next_offset = truncated.then_some(opts.offset.saturating_add(returned));
        json!({
            "total": total,
            "offset": opts.offset,
            "limit": opts.limit,
            "returned": returned,
            "truncated": truncated,
            "next_offset": next_offset,
            "items": items
        })
    }
}
fn text(v: &Value, key: &str) -> Result<String> {
    v[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::new(ErrorCode::InvalidCatalog, format!("Missing field {key}")))
}
