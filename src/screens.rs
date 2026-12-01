//! Operator screens have no COM API: they only travel as `<IOScreen>` inside
//! XFM files. Importing over an existing functional module never replaces its
//! screens (it adds renamed copies), so a replacement deletes the module first.
//! `IFctModule.Delete` removes everything attached to the module, which is why
//! the import only accepts modules whose export holds nothing but screens.
use crate::{
    com_scope::ComScope,
    error::{Error, Result},
    server::Server,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const FCT_MODULES: &str = "UnityProServer.IProject.FctModules:get";
const ITEM: &str = "UnityProServer.IFctModules.Item:method";
const IMPORT: &str = "UnityProServer.IFctModules.ImportWithStrategy:method";
const EXPORT: &str = "UnityProServer.IFctModule.Export:method";
const DELETE: &str = "UnityProServer.IFctModule.Delete:method";
const HAS_CHILDREN: &str = "UnityProServer.IFctModule.HasChildren:get";
const PROG: &str = "UnityProServer.IFctModule.ProgFctModule:get";
const SECTIONS: &str = "UnityProServer.IProgFctModule.GetListOfSectionsAttached:method";
const OBJECTS: &str = "UnityProServer.IProgFctModule.GetListOfObjectsAttached:method";
const SAVE: &str = "UnityProServer.IProject.Save:method";
/// Creation and modification dates and the module identity change on every
/// import; they are not part of what the caller edits.
const VOLATILE: [&str; 4] = ["FMId", "location", "creationDate", "modificationDate"];

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreensExport {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// project.$object to use instead of IApplication.Project.
    pub project: Option<String>,
    /// Name of a top-level functional module.
    pub module: String,
    /// Absolute path of the .XFM file to write.
    pub file_path: String,
    /// Also return every object with its raw description and variables.
    #[serde(default)]
    pub include_objects: bool,
    /// Allow overwriting an existing destination `.XFM` file (default: false).
    #[serde(default)]
    pub overwrite: bool,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreensImport {
    /// application.$object returned by ce_session_start.
    pub handle: String,
    /// project.$object with write access to use instead of IApplication.Project(lWriteAccessToken=1). Pass it when this client already holds a write-access IProject: Control Expert reserves write access to a single reference.
    pub project: Option<String>,
    /// Name of the top-level functional module to replace; it must hold only operator screens.
    pub module: String,
    /// Absolute path of the edited .XFM, usually written by ce_screens_export.
    pub file_path: String,
    /// Absolute .XFM path for the export of the current module taken before deleting it. Defaults to the temp folder.
    pub backup_path: Option<String>,
    /// Run every check and write the backup without deleting or importing.
    #[serde(default)]
    pub dry_run: bool,
    /// Call IProject.Save after a verified import.
    #[serde(default)]
    pub save: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub name: String,
    pub fm_id: String,
    /// None for modules directly under the project root.
    pub parent: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// varAnim or varPilot.
    pub role: String,
    pub attrs: BTreeMap<String, String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    pub object_id: String,
    pub description: String,
    pub links: Vec<Link>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub family: Option<String>,
    pub attrs: BTreeMap<String, String>,
    pub comment: Option<String>,
    pub objects: Vec<Object>,
}
impl Screen {
    pub fn name(&self) -> &str {
        self.attrs.get("name").map_or("", String::as_str)
    }
    fn normalized(&self) -> Self {
        let mut s = self.clone();
        s.attrs.retain(|k, _| !VOLATILE.contains(&k.as_str()));
        s
    }
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Xfm {
    pub modules: Vec<Module>,
    pub screens: Vec<Screen>,
    /// (name, FMId) of each family.
    pub families: Vec<(String, Option<String>)>,
    pub messages: Vec<BTreeMap<String, String>>,
    /// Paths of elements that are not operator screens or module descriptions.
    pub foreign: Vec<String>,
}

fn attrs(node: roxmltree::Node) -> BTreeMap<String, String> {
    node.attributes()
        .map(|a| (a.name().to_owned(), a.value().to_owned()))
        .collect()
}
fn elements<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    node.children().filter(|c| c.is_element())
}

/// Decodes raw `.XFM` bytes tolerating UTF-8 (with or without BOM), UTF-16
/// LE/BE (with or without BOM), and Windows-1252 / ISO-8859-1.
pub(crate) fn decode_xfm_bytes(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok(match std::str::from_utf8(rest) {
            Ok(text) => text.to_owned(),
            Err(_) => decode_windows_1252(rest),
        });
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        if bytes[0] == b'<' && bytes[1] == 0 {
            return decode_utf16(bytes, true);
        }
        if bytes[0] == 0 && bytes[1] == b'<' {
            return decode_utf16(bytes, false);
        }
    }
    Ok(match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => decode_windows_1252(bytes),
    })
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::new(
            "invalid_xfm",
            "UTF-16 XFM file has an odd byte length",
        ));
    }
    let (chunks, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = chunks
        .iter()
        .map(|&pair| {
            if little_endian {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        })
        .collect();
    String::from_utf16(&units).map_err(|e| {
        Error::new(
            "invalid_xfm",
            format!("Invalid UTF-16 sequence in XFM: {e}"),
        )
    })
}

fn decode_windows_1252(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| windows_1252_char(b)).collect()
}

fn windows_1252_char(byte: u8) -> char {
    match byte {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        other => char::from(other),
    }
}

impl Xfm {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let doc = roxmltree::Document::parse(text)
            .map_err(|e| Error::new("invalid_xfm", format!("The file is not valid XML: {e}")))?;
        let root = doc.root_element();
        if root.tag_name().name() != "FMExchangeFile" {
            return Err(Error::new(
                "invalid_xfm",
                format!(
                    "Expected an FMExchangeFile (.XFM) root, found {}",
                    root.tag_name().name()
                ),
            ));
        }
        let mut xfm = Self::default();
        for child in elements(root) {
            match child.tag_name().name() {
                "fileHeader" | "contentHeader" => {}
                "logicConf" => xfm.logic_conf(child),
                "IOScreen" => xfm.io_screen(child),
                other => xfm.foreign.push(other.to_owned()),
            }
        }
        Ok(xfm)
    }
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(
                "file_error",
                format!("Could not read {}: {e}", path.display()),
            )
        })?;
        let text = decode_xfm_bytes(&bytes)?;
        Self::parse(&text)
    }
    fn logic_conf(&mut self, node: roxmltree::Node) {
        for resource in elements(node) {
            if resource.tag_name().name() != "resource" {
                self.foreign
                    .push(format!("logicConf/{}", resource.tag_name().name()));
                continue;
            }
            for fm in elements(resource) {
                self.fm_desc(fm, None, "logicConf/resource");
            }
        }
    }
    /// Collection exports wrap modules in FMId="ROOT"; module exports do not.
    fn fm_desc(&mut self, node: roxmltree::Node, parent: Option<&str>, path: &str) {
        if node.tag_name().name() != "FMDesc" {
            self.foreign
                .push(format!("{path}/{}", node.tag_name().name()));
            return;
        }
        let name = node.attribute("name").unwrap_or_default();
        let fm_id = node.attribute("FMId").unwrap_or_default();
        let parent = if fm_id == "ROOT" {
            parent
        } else {
            self.modules.push(Module {
                name: name.to_owned(),
                fm_id: fm_id.to_owned(),
                parent: parent.map(str::to_owned),
            });
            Some(name)
        };
        let path = format!("{path}/FMDesc[{name}]");
        for child in elements(node) {
            self.fm_desc(child, parent, &path);
        }
    }
    fn io_screen(&mut self, node: roxmltree::Node) {
        for child in elements(node) {
            match child.tag_name().name() {
                "screen" => {
                    let s = screen(child, None, &mut self.foreign);
                    self.screens.push(s);
                }
                "family" => {
                    let name = child.attribute("name").unwrap_or_default();
                    self.families
                        .push((name.to_owned(), child.attribute("FMId").map(str::to_owned)));
                    for s in elements(child) {
                        if s.tag_name().name() == "screen" {
                            let parsed = screen(s, Some(name), &mut self.foreign);
                            self.screens.push(parsed);
                        } else {
                            self.foreign
                                .push(format!("IOScreen/family/{}", s.tag_name().name()));
                        }
                    }
                }
                "message" => self.messages.push(attrs(child)),
                other => self.foreign.push(format!("IOScreen/{other}")),
            }
        }
    }
    fn normalized_screens(&self) -> Vec<Screen> {
        self.screens.iter().map(Screen::normalized).collect()
    }
}
/// Parses a `<screen>` element. Unknown child elements are recorded in
/// `foreign` instead of failing parse so future Control Expert schemas do not
/// break `ce_screens_export`, while `check_screens_only` still refuses to
/// overwrite content it cannot diff-verify.
fn screen(node: roxmltree::Node, family: Option<&str>, foreign: &mut Vec<String>) -> Screen {
    let mut s = Screen {
        family: family.map(str::to_owned),
        attrs: attrs(node),
        comment: None,
        objects: Vec::new(),
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => s.comment = Some(child.text().unwrap_or_default().to_owned()),
            "object" => s.objects.push(Object {
                object_id: child.attribute("objectID").unwrap_or_default().to_owned(),
                description: child
                    .attribute("description")
                    .unwrap_or_default()
                    .to_owned(),
                links: elements(child)
                    .map(|l| Link {
                        role: l.tag_name().name().to_owned(),
                        attrs: attrs(l),
                    })
                    .collect(),
            }),
            other => {
                foreign.push(format!("IOScreen/screen[{}]/{other}", s.name()));
            }
        }
    }
    s
}

/// The file must describe exactly the named top-level module and nothing but
/// its screens: anything else would be lost or misplaced by delete + import.
pub fn check_screens_only<'a>(xfm: &'a Xfm, module: &str) -> Result<&'a Module> {
    let refuse = |message: String| Err(Error::new("not_screens_only", message));
    if !xfm.foreign.is_empty() {
        return refuse(format!(
            "The XFM holds content other than operator screens: {}",
            xfm.foreign.join(", ")
        ));
    }
    let [target] = xfm.modules.as_slice() else {
        let names: Vec<_> = xfm.modules.iter().map(|m| m.name.as_str()).collect();
        return refuse(format!(
            "The XFM must describe exactly one functional module, found {}: {}",
            names.len(),
            names.join(", ")
        ));
    };
    if !target.name.eq_ignore_ascii_case(module) || target.parent.is_some() {
        return refuse(format!(
            "The XFM describes module {} (parent {:?}), not the top-level module {module}",
            target.name, target.parent
        ));
    }
    let owner = |fm: Option<&String>| fm.is_none_or(|id| *id == target.fm_id);
    if let Some(s) = xfm.screens.iter().find(|s| !owner(s.attrs.get("FMId"))) {
        return refuse(format!(
            "Screen {} belongs to FMId {:?}, not to {} ({})",
            s.name(),
            s.attrs.get("FMId"),
            target.name,
            target.fm_id
        ));
    }
    if let Some((name, fm)) = xfm.families.iter().find(|(_, fm)| !owner(fm.as_ref())) {
        return refuse(format!(
            "Family {name} belongs to FMId {fm:?}, not to {}",
            target.fm_id
        ));
    }
    Ok(target)
}

pub fn summary(xfm: &Xfm, include_objects: bool) -> Value {
    let screens: Vec<_> = xfm
        .screens
        .iter()
        .map(|s| {
            let mut types = BTreeMap::<&str, usize>::new();
            let mut variables = BTreeMap::<(&str, &str, &str), usize>::new();
            for o in &s.objects {
                *types.entry(&o.object_id).or_default() += 1;
                for l in &o.links {
                    let get = |k| l.attrs.get(k).map_or("", String::as_str);
                    *variables
                        .entry((get("name"), get("typeName"), l.role.as_str()))
                        .or_default() += 1;
                }
            }
            let mut v = json!({"name":s.name(),"family":s.family,"attributes":s.attrs,"comment":s.comment,
                "object_count":s.objects.len(),"objects_by_type":types,
                "variables":variables.iter().map(|((name,t,role),uses)| json!({"name":name,"type":t,"role":role,"uses":uses})).collect::<Vec<_>>()});
            if include_objects {
                v["objects"] = s.objects.iter().enumerate().map(|(i, o)| json!({"index":i,"object_id":o.object_id,"description":o.description,
                    "variables":o.links.iter().map(|l| json!({"role":l.role,"attributes":l.attrs})).collect::<Vec<_>>()})).collect();
            }
            v
        })
        .collect();
    json!({"modules":xfm.modules.iter().map(|m| json!({"name":m.name,"fm_id":m.fm_id,"parent":m.parent})).collect::<Vec<_>>(),
        "screens":screens,"families":xfm.families.iter().map(|(n,fm)| json!({"name":n,"fm_id":fm})).collect::<Vec<_>>(),
        "messages":xfm.messages.len(),"foreign_content":xfm.foreign})
}

/// Names of the screens whose editable content differs, each once and sorted,
/// followed by `<messages>` when the message tables differ.
pub fn differences(expected: &Xfm, actual: &Xfm) -> Vec<String> {
    let (a, b) = (expected.normalized_screens(), actual.normalized_screens());
    let changed: BTreeSet<&str> = a
        .iter()
        .filter(|s| !b.contains(s))
        .chain(b.iter().filter(|s| !a.contains(s)))
        .map(Screen::name)
        .collect();
    let mut names: Vec<String> = changed.into_iter().map(str::to_owned).collect();
    if expected.messages != actual.messages {
        names.push("<messages>".into());
    }
    names
}

fn xfm_path(raw: &str, must_exist: bool) -> Result<PathBuf> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(Error::invalid(format!("{raw} must be an absolute path")));
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xfm"))
    {
        return Err(Error::invalid(format!(
            "{raw} must have the .XFM extension"
        )));
    }
    if must_exist && !path.is_file() {
        return Err(Error::invalid(format!("{raw} does not exist")));
    }
    if !must_exist && !path.parent().is_some_and(Path::is_dir) {
        return Err(Error::invalid(format!(
            "The folder of {raw} does not exist"
        )));
    }
    Ok(path)
}

fn normalize_path_for_compare(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

fn strip_verbatim(raw: &str) -> &str {
    raw.strip_prefix(r"\\?\").unwrap_or(raw)
}

/// Compares two paths after canonicalization (and case-insensitively on
/// Windows) so `backup_path` can never silently overwrite `file_path`.
pub(crate) fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    let a_norm = normalize_path_for_compare(a);
    let b_norm = normalize_path_for_compare(b);
    if cfg!(windows) {
        let a_str = strip_verbatim(&a_norm.to_string_lossy()).to_lowercase();
        let b_str = strip_verbatim(&b_norm.to_string_lossy()).to_lowercase();
        a_str == b_str
    } else {
        a_norm == b_norm
    }
}

fn sanitize_filename(module: &str) -> String {
    module
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn temp_xfm_path(module: &str, suffix: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join("controlexpert-com-mcp");
    std::fs::create_dir_all(&dir).map_err(|e| {
        Error::new(
            "file_error",
            format!("Could not create {}: {e}", dir.display()),
        )
    })?;
    let safe = sanitize_filename(module);
    let pid = std::process::id();
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok(dir.join(format!("{safe}-{pid}-{stamp}-{seq}.{suffix}.XFM")))
}

fn default_backup(module: &str) -> Result<PathBuf> {
    temp_xfm_path(module, "backup")
}

fn unique_verify_path(module: &str) -> Result<PathBuf> {
    temp_xfm_path(module, "verify")
}

/// Removes a temporary verification file when the guard leaves scope.
struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn path_arg(path: &Path) -> Value {
    json!(path.to_string_lossy())
}

fn post_import_error(mut err: Error, stage: &str, backup: &Path) -> Error {
    err.details = Some(json!({
        "original_details": err.details,
        "stage": stage,
        "module_deleted": true,
        "imported": true,
        "backup_path": path_arg(backup),
    }));
    err
}

/// Returns `(project, top-level collection, module)`. A caller's project is
/// used as is and stays owned by the caller.
async fn resolve_module(
    scope: &mut ComScope<'_>,
    app: &str,
    project: Option<&str>,
    name: &str,
    write: bool,
) -> Result<(String, String, String)> {
    let project = scope.project(app, project, write).await?;
    let modules = scope.object(&project, FCT_MODULES, &[]).await?;
    let module = module_item(scope, &modules, name).await?;
    Ok((project, modules, module))
}
async fn module_item(scope: &mut ComScope<'_>, modules: &str, name: &str) -> Result<String> {
    scope
        .object(modules, ITEM, &[("FctModuleName", json!(name))])
        .await
        .map_err(|mut e| {
            e.message = format!(
                "Could not get the top-level functional module {name}: {}",
                e.message
            );
            e
        })
}
fn is_empty_list(v: &Value) -> bool {
    v.is_null() || v.as_array().is_some_and(Vec::is_empty)
}

pub(crate) async fn export(server: &Server, p: ScreensExport) -> Result<Value> {
    let path = server
        .path_policy
        .resolve_write(&p.file_path, &["xfm"], p.overwrite)?;
    let mut scope = ComScope::new(server);
    let exported = async {
        let (_, _, module) = resolve_module(
            &mut scope,
            &p.handle,
            p.project.as_deref(),
            &p.module,
            false,
        )
        .await?;
        scope
            .call(&module, EXPORT, &[("FileNameToExport", path_arg(&path))])
            .await
    }
    .await;
    scope.release().await;
    exported?;
    let xfm = Xfm::read(&path)?;
    let importable = check_screens_only(&xfm, &p.module).err();
    let mut out = summary(&xfm, p.include_objects);
    out["file_path"] = path_arg(&path);
    out["module"] = json!(p.module);
    out["importable"] = json!(importable.is_none());
    out["not_importable_reason"] = json!(importable.map(|e| e.message));
    out["note"] = json!(
        "Edit file_path and pass it to ce_screens_import. Object descriptions use a proprietary encoding: keep their structure; texts sit between | separators. FMId, location and dates are regenerated on import."
    );
    Ok(out)
}

pub(crate) async fn import(server: &Server, p: ScreensImport) -> Result<Value> {
    server.path_policy.require_writable("ce_screens_import")?;
    let path = xfm_path(&p.file_path, true)?;
    let incoming = Xfm::read(&path)?;
    check_screens_only(&incoming, &p.module)?;
    let backup = match &p.backup_path {
        Some(b) => {
            let candidate = xfm_path(b, false)?;
            if paths_refer_to_same_file(&candidate, &path) {
                return Err(Error::invalid("backup_path must differ from file_path"));
            }
            server.path_policy.resolve_write(b, &["xfm"], false)?
        }
        None => {
            let candidate = default_backup(&p.module)?;
            if paths_refer_to_same_file(&candidate, &path) {
                return Err(Error::invalid("backup_path must differ from file_path"));
            }
            candidate
        }
    };
    // Serialize the entire replace transaction (backup -> delete -> import /
    // partial-remnant cleanup + restore -> verify -> optional save -> release)
    // against all other COM calls and against graceful shutdown.
    server
        .require_runtime()?
        .exclusive(async {
            let mut scope = ComScope::new(server);
            let r = replace(&mut scope, &p, &path, &incoming, &backup).await;
            scope.release().await;
            r
        })
        .await
}

async fn replace(
    scope: &mut ComScope<'_>,
    p: &ScreensImport,
    path: &Path,
    incoming: &Xfm,
    backup: &Path,
) -> Result<Value> {
    let (project, modules, module) =
        resolve_module(scope, &p.handle, p.project.as_deref(), &p.module, true).await?;
    scope
        .call(&module, EXPORT, &[("FileNameToExport", path_arg(backup))])
        .await?;
    let current = Xfm::read(backup)?;
    let guard = |message: String| {
        Error::new(
            "not_screens_only",
            format!("{message}. Module {} was left untouched.", p.module),
        )
    };
    let previous = check_screens_only(&current, &p.module)
        .map_err(|e| {
            guard(format!(
                "The current module does not hold only operator screens: {}",
                e.message
            ))
        })?
        .fm_id
        .clone();
    // Secondary checks only: in 15.1 GetListOfSectionsAttached returned null
    // for a module with an attached section, which the export above catches.
    if scope.call(&module, HAS_CHILDREN, &[]).await? != json!(0) {
        return Err(guard("The module has subordinate modules".into()));
    }
    let prog = scope.object(&module, PROG, &[]).await?;
    for (api, what) in [(SECTIONS, "sections"), (OBJECTS, "objects")] {
        let attached = scope.call(&prog, api, &[]).await?;
        if !is_empty_list(&attached) {
            return Err(guard(format!("The module has attached {what}: {attached}")));
        }
    }
    let names = |x: &Xfm| {
        x.screens
            .iter()
            .map(|s| s.name().to_owned())
            .collect::<Vec<_>>()
    };
    let plan = json!({"module":p.module,"file_path":path_arg(path),"backup_path":path_arg(backup),"previous_fm_id":previous,
        "current_screens":names(&current),"incoming_screens":names(incoming)});
    if p.dry_run {
        return Ok(
            json!({"dry_run":true,"plan":plan,"note":"Checks passed and the backup was written; nothing was deleted or imported."}),
        );
    }
    scope.call(&module, DELETE, &[]).await?;
    let import_args = |file: &Path| {
        [
            ("FileNameToImport", path_arg(file)),
            ("psrImportStrategy", json!("psrImportOptionOverwrite")),
        ]
    };
    if let Err(mut e) = scope.call(&modules, IMPORT, &import_args(path)).await {
        // The module is already gone: delete any partial remnant created by the
        // failed import before restoring the backup so Control Expert does not
        // append renamed screen copies onto a half-imported module.
        let (partial_remnant_found, partial_delete_error) =
            match module_item(scope, &modules, &p.module).await {
                Ok(partial) => match scope.call(&partial, DELETE, &[]).await {
                    Ok(_) => (true, None),
                    Err(del_err) => (true, Some(del_err)),
                },
                Err(_) => (false, None),
            };
        let restore = if partial_delete_error.is_none() {
            scope.call(&modules, IMPORT, &import_args(backup)).await
        } else {
            Err(Error::new(
                "restore_skipped",
                "Skipped backup restore because a partial remnant of the failed import could not be deleted.",
            ))
        };
        e.details = Some(json!({
            "original_details": e.details,
            "module_deleted": true,
            "imported": false,
            "partial_remnant_found": partial_remnant_found,
            "partial_delete_error": partial_delete_error,
            "restored_from_backup": restore.is_ok(),
            "restore_error": restore.err(),
            "backup_path": path_arg(backup),
        }));
        return Err(e);
    }
    let imported = module_item(scope, &modules, &p.module)
        .await
        .map_err(|e| post_import_error(e, "lookup_imported_module", backup))?;
    let verify_path = unique_verify_path(&p.module)
        .map_err(|e| post_import_error(e, "prepare_verify_path", backup))?;
    if paths_refer_to_same_file(&verify_path, path)
        || paths_refer_to_same_file(&verify_path, backup)
    {
        return Err(post_import_error(
            Error::new(
                "file_error",
                "Temporary verification path collided with file_path or backup_path",
            ),
            "prepare_verify_path",
            backup,
        ));
    }
    let verify_guard = TempFileGuard(verify_path);
    scope
        .call(
            &imported,
            EXPORT,
            &[("FileNameToExport", path_arg(&verify_guard.0))],
        )
        .await
        .map_err(|e| post_import_error(e, "verify_export", backup))?;
    let after =
        Xfm::read(&verify_guard.0).map_err(|e| post_import_error(e, "verify_read", backup))?;
    drop(verify_guard);
    let differences = differences(incoming, &after);
    let verified = differences.is_empty();
    let saved = if p.save && verified {
        scope
            .call(&project, SAVE, &[])
            .await
            .map_err(|e| post_import_error(e, "project_save", backup))?;
        true
    } else {
        false
    };
    Ok(
        json!({"dry_run":false,"plan":plan,"fm_id":after.modules.first().map(|m| &m.fm_id),"screens":names(&after),
        "verified":verified,"differences":differences,"saved":saved,
        "note":if saved {"Imported, verified and saved."} else if verified {"Imported and verified in memory; not saved. Call IProject.Save or pass save=true."} else {"Imported, but the re-export differs from file_path; not saved. Review differences; backup_path holds the previous module."}}),
    )
}

#[cfg(test)]
mod tests;
