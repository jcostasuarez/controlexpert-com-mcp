use controlexpert_com_mcp::{catalog::Catalog, policy, policy::Restriction, versions::Profile};

const DANGEROUS_VERBS: &[&str] = &[
    "build",
    "rebuild",
    "transfer",
    "restore",
    "download",
    "connect",
    "disconnect",
    "command",
    "password",
    "kill",
    "terminate",
    "shutdown",
    "format",
    "erase",
    "reset",
    "flash",
    "firmware",
    "print",
    "write",
    "delete",
    "remove",
    "import",
    "export",
    "save",
];

/// Reviewed operations that match a dangerous verb but are intentionally
/// unrestricted. Format: `Interface.Member` (case-insensitive). Every entry
/// needs a reason; a new catalog (CE 15.2 / 16.0) adding operations that match
/// a verb fails this test until each is restricted or reviewed here.
const SAFE_ALLOWLIST: &[(&str, &str)] = &[
    // --- In-memory project editing: operates on the project held by the
    // headless session; nothing leaves the process until an explicit Save. ---
    ("*.Delete", "removes an object from the in-memory project"),
    (
        "*.DeleteChild",
        "removes a child object from the in-memory project",
    ),
    (
        "*.DeleteVariable",
        "removes a variable from the in-memory project",
    ),
    ("*.Import", "imports XML/XVM into the in-memory project"),
    ("*.ImportWithStrategy", "imports into the in-memory project"),
    (
        "*.ImportChild",
        "imports a child into the in-memory project",
    ),
    ("*.ImportProject", "loads a project file into the session"),
    (
        "*.Export",
        "writes an export file chosen by the caller; no device effect",
    ),
    ("*.ExportGivenSections", "export file only"),
    ("*.ExportGivenVariables", "export file only"),
    (
        "*.ExportGivenVariablesIntoDOM",
        "export into a DOM, no side effect",
    ),
    ("*.ExportWithFilter", "export file only"),
    ("*.ExportXVM", "export file only"),
    ("*.ExportWithDifferences", "export file only"),
    ("*.ListDeletedById", "read-only listing"),
    ("*.ListDeletedWithInfos", "read-only listing"),
    ("*.ReleaseMapOfDeleteObject", "internal bookkeeping release"),
    ("*.Save", "persists the in-memory project to its own file"),
    (
        "*.SaveAs",
        "persists the in-memory project to a caller file",
    ),
    ("*.SaveArchive", "persists an archive file"),
    (
        "LoggerLib.ILogServ.DeleteLogging",
        "clears a local log; no project or device effect",
    ),
    // --- Controller-side reads and connection bookkeeping. Uploads read the
    // PLC; they require a connection, which is gated separately. ---
    (
        "UnityProServer.IApplication.TransferAllPLCToPC",
        "upload PLC->PC; reads the controller, gated by the connection restriction",
    ),
    (
        "UnityProServer.IProject.SaveDataFromPLC",
        "upload of retained data, read only on the PLC",
    ),
    (
        "UnityProServer.IProject2.SaveDataFromPLC",
        "upload of retained data, read only on the PLC",
    ),
    (
        "UnityProServer.IApplication.TargetConnectionClose",
        "closing a connection reduces exposure",
    ),
    (
        "UnityProServer.IPServerDtm.Disconnect",
        "closing a DTM connection reduces exposure",
    ),
    (
        "UnityProServer.IPServerDtmRoot.Disconnect",
        "closing a DTM connection reduces exposure",
    ),
    (
        "UnityProServer.IApplication.SetPlcConnectionAddress",
        "configuration only; connecting is gated by TargetConnectionOpen",
    ),
    (
        "UnityProServer.IApplication.SetPlcConnectionDriver",
        "configuration only; connecting is gated by TargetConnectionOpen",
    ),
    (
        "UnityProServer.IApplication.SetSimulatorConnectionAddress",
        "simulator target configuration; required by simulator workflows",
    ),
    (
        "UnityProServer.IApplication.SetSimulatorConnectionDriver",
        "simulator target configuration; required by simulator workflows",
    ),
    (
        "UnityProServer.IPSRApplicationRef.AddExternalClientConnected",
        "HMI client registration, no device effect",
    ),
    (
        "PSExeLib.IPSEActiveConnector.AddExternalClientConnected",
        "HMI client registration, no device effect",
    ),
    (
        "PSExeLib.IPSEActiveConnector.ExternalImportProjectService",
        "loads a project file into the session",
    ),
    // --- DTM configuration: edits the in-memory DTM tree only; going online is
    // gated by Connect / UpdateDtmPlcLink. ---
    (
        "UnityProServer.IPServerDtm.ImportConfiguration",
        "imports DTM config into the in-memory project; no device I/O",
    ),
    (
        "UnityProServer.IPServerDtm.ExportConfiguration",
        "export file only",
    ),
    // --- Printing: local output to the operator's printer, no project or
    // controller effect. ---
    (
        "UnityProServer.IDocumentation.StartPrint",
        "local printer output only",
    ),
    (
        "UnityProServer.IDocumentation.SelectPrinter",
        "local printer selection",
    ),
];

fn allowlisted(entry: &str, interface: &str, member: &str) -> bool {
    match entry.strip_prefix("*.") {
        Some(name) => name.eq_ignore_ascii_case(member),
        None => entry.eq_ignore_ascii_case(&format!("{interface}.{member}")),
    }
}
fn matches_verb(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    DANGEROUS_VERBS.iter().any(|verb| lower.contains(verb))
}

#[test]
fn every_dangerous_verb_operation_is_restricted_or_reviewed() {
    let mut unreviewed = Vec::new();
    let mut allowlist_used = vec![false; SAFE_ALLOWLIST.len()];
    for profile in Profile::all() {
        let catalog = Catalog::load(profile).unwrap();
        for op in catalog.operations.values() {
            // Events are callbacks and plain getters are reads; password
            // getters are still checked below.
            let secret = op.name.to_ascii_lowercase().contains("password");
            if op.kind == "event" || (op.kind == "get" && !secret) || !matches_verb(&op.name) {
                continue;
            }
            if policy::restriction(op) != Restriction::None {
                continue;
            }
            let hit = SAFE_ALLOWLIST
                .iter()
                .position(|(entry, _)| allowlisted(entry, &op.interface, &op.name));
            match hit {
                Some(i) => allowlist_used[i] = true,
                None => unreviewed.push(format!("{} [{}]", op.id, op.kind)),
            }
        }
    }
    unreviewed.sort();
    assert!(
        unreviewed.is_empty(),
        "unrestricted dangerous-verb operations need a policy rule or a reviewed SAFE_ALLOWLIST entry:\n{}",
        unreviewed.join("\n")
    );
    for (i, used) in allowlist_used.iter().enumerate() {
        assert!(*used, "stale SAFE_ALLOWLIST entry {}", SAFE_ALLOWLIST[i].0);
    }
}
