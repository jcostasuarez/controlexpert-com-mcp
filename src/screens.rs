//! Operator screens have no COM API: they only travel as `<IOScreen>` inside
//! XFM files. Importing over an existing functional module never replaces its
//! screens (it adds renamed copies), so a replacement deletes the module first.
//! `IFctModule.Delete` removes everything attached to the module, which is why
//! the import only accepts modules whose export holds nothing but screens.
use crate::{
    com_scope::ComScope,
    error::{Error, ErrorCode, Result},
    session::ComSession,
    xef::{
        parse::decode_xml_bytes,
        screen::{Screen, ScreenContent, elements},
    },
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
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Xfm {
    pub modules: Vec<Module>,
    pub content: ScreenContent,
    /// Paths of elements that are not operator screens or module descriptions.
    pub foreign: Vec<String>,
}

impl Xfm {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let doc = roxmltree::Document::parse(text).map_err(|e| {
            Error::new(
                ErrorCode::InvalidXfm,
                format!("The file is not valid XML: {e}"),
            )
        })?;
        let root = doc.root_element();
        if root.tag_name().name() != "FMExchangeFile" {
            return Err(Error::new(
                ErrorCode::InvalidXfm,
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
                "IOScreen" => xfm.content.read(child),
                other => xfm.foreign.push(other.to_owned()),
            }
        }
        xfm.foreign.append(&mut xfm.content.foreign);
        Ok(xfm)
    }
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(
                ErrorCode::FileError,
                format!("Could not read {}: {e}", path.display()),
            )
        })?;
        let text =
            decode_xml_bytes(&bytes).map_err(|e| Error::new(ErrorCode::InvalidXfm, e.message))?;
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
    fn normalized_screens(&self) -> Vec<Screen> {
        self.content
            .screens
            .iter()
            .map(|s| {
                let mut s = s.clone();
                s.attrs.retain(|k, _| !VOLATILE.contains(&k.as_str()));
                s
            })
            .collect()
    }
}
/// The file must describe exactly the named top-level module and nothing but
/// its screens: anything else would be lost or misplaced by delete + import.
pub fn check_screens_only<'a>(xfm: &'a Xfm, module: &str) -> Result<&'a Module> {
    let refuse = |message: String| Err(Error::new(ErrorCode::NotScreensOnly, message));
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
    if let Some(s) = xfm
        .content
        .screens
        .iter()
        .find(|s| !owner(s.attrs.get("FMId")))
    {
        return refuse(format!(
            "Screen {} belongs to FMId {:?}, not to {} ({})",
            s.name(),
            s.attrs.get("FMId"),
            target.name,
            target.fm_id
        ));
    }
    if let Some((name, fm)) = xfm
        .content
        .families
        .iter()
        .find(|(_, fm)| !owner(fm.as_ref()))
    {
        return refuse(format!(
            "Family {name} belongs to FMId {fm:?}, not to {}",
            target.fm_id
        ));
    }
    Ok(target)
}

pub fn summary(xfm: &Xfm, include_objects: bool) -> Value {
    let screens: Vec<_> = xfm
        .content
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
        "screens":screens,"families":xfm.content.families.iter().map(|(n,fm)| json!({"name":n,"fm_id":fm})).collect::<Vec<_>>(),
        "messages":xfm.content.messages.len(),"foreign_content":xfm.foreign})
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
    if expected.content.messages != actual.content.messages {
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
            ErrorCode::FileError,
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

pub(crate) async fn export(session: &ComSession, p: ScreensExport) -> Result<Value> {
    let path = session
        .path_policy
        .resolve_write(&p.file_path, &["xfm"], p.overwrite)?;
    let mut scope = ComScope::new(session);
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

pub(crate) async fn import(session: &ComSession, p: ScreensImport) -> Result<Value> {
    session.path_policy.require_writable("ce_screens_import")?;
    let path = xfm_path(&p.file_path, true)?;
    let incoming = Xfm::read(&path)?;
    check_screens_only(&incoming, &p.module)?;
    let backup = match &p.backup_path {
        Some(b) => {
            let candidate = xfm_path(b, false)?;
            if paths_refer_to_same_file(&candidate, &path) {
                return Err(Error::invalid("backup_path must differ from file_path"));
            }
            session.path_policy.resolve_write(b, &["xfm"], false)?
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
    session
        .require_runtime()?
        .exclusive(async {
            let mut scope = ComScope::new(session);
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
            ErrorCode::NotScreensOnly,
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
        x.content
            .screens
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
                ErrorCode::RestoreSkipped,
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
                ErrorCode::FileError,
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
