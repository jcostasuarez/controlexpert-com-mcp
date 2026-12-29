use super::{Action, diagnostics::Trace};
use crate::{
    catalog::{Catalog, Operation, Type},
    error::{Error, ErrorCode, Result},
    policy::{self, ExecutionPolicy, Restriction},
};
use ::windows::{
    Win32::{
        Foundation::{
            DISP_E_EXCEPTION, DISP_E_PARAMNOTFOUND, DISP_E_TYPEMISMATCH, E_NOINTERFACE, E_POINTER,
            ERROR_SUCCESS, S_OK,
        },
        Media::{
            Audio::{CoRegisterMessageFilter, IMessageFilter, IMessageFilter_Vtbl},
            HTASK,
        },
        System::{
            Com::*,
            Ole::*,
            Registry::{
                HKEY, HKEY_CLASSES_ROOT, KEY_READ, KEY_WOW64_32KEY, REG_EXPAND_SZ, REG_SZ,
                REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
            },
            Threading::GetCurrentThreadId,
            Variant::*,
        },
        UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        },
    },
    core::{BSTR, GUID, HRESULT, IUnknown, Interface as ComInterface, PCWSTR},
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::c_void,
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    ptr,
    time::Instant,
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(test)]
mod tests;

/// One STA per worker thread. Besides `CoInitializeEx` it enables outgoing
/// call cancellation (so the watchdog can `CoCancelCall` a hung call) and
/// registers a message filter that retries calls Control Expert rejects while
/// busy. Both are undone, in reverse order, before `CoUninitialize`.
pub struct Apartment {
    thread_id: u32,
    cancellation: bool,
    filter_registered: bool,
    previous_filter: Option<IMessageFilter>,
}
impl Apartment {
    pub fn initialize() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        let thread_id = unsafe { GetCurrentThreadId() };
        let cancellation = unsafe { CoEnableCallCancellation(None) }.is_ok();
        let filter = busy_retry_filter();
        let mut previous_filter = None;
        let filter_registered =
            unsafe { CoRegisterMessageFilter(&filter, Some(&mut previous_filter)) }.is_ok();
        Ok(Self {
            thread_id,
            cancellation,
            filter_registered,
            previous_filter,
        })
    }
    /// Cancels the outgoing COM call of this apartment's thread from any thread.
    pub fn canceller(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let thread_id = self.thread_id;
        Arc::new(move || cancel_outgoing_call(thread_id))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            if self.filter_registered {
                let _ = CoRegisterMessageFilter(self.previous_filter.take().as_ref(), None);
            }
            if self.cancellation {
                let _ = CoDisableCallCancellation(None);
            }
            CoUninitialize();
        }
    }
}
fn cancel_outgoing_call(thread_id: u32) -> bool {
    unsafe {
        // The watchdog thread is not a COM thread; join the MTA for the call.
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let cancelled = CoCancelCall(thread_id, 0).is_ok();
        if initialized {
            CoUninitialize();
        }
        cancelled
    }
}

const RETRY_DELAY_MS: u32 = 250;
const RETRY_LIMIT_MS: u32 = 30_000;
/// `IMessageFilter::RetryRejectedCall` policy: a call Control Expert rejected
/// (busy building, analysing or with a blocked UI thread) never ran, so it is
/// safe to retry every 250 ms for up to 30 s. `u32::MAX` (-1) cancels.
fn retry_delay(elapsed_ms: u32, reject_type: u32) -> u32 {
    let retryable = reject_type == SERVERCALL_RETRYLATER.0 as u32
        || reject_type == SERVERCALL_REJECTED.0 as u32;
    if retryable && elapsed_ms < RETRY_LIMIT_MS {
        RETRY_DELAY_MS
    } else {
        u32::MAX
    }
}
/// The message filter is a static, immutable COM object: AddRef and Release
/// are no-ops, so it can never be freed while COM still holds it. A hand-made
/// vtable avoids depending on `windows-core`'s `implement` macro at runtime.
#[repr(C)]
struct StaticFilter {
    vtable: &'static IMessageFilter_Vtbl,
}
// SAFETY: the object has no state; COM only reads its vtable pointer.
unsafe impl Sync for StaticFilter {}
static FILTER_VTABLE: IMessageFilter_Vtbl = IMessageFilter_Vtbl {
    base__: ::windows::core::IUnknown_Vtbl {
        QueryInterface: filter_query_interface,
        AddRef: filter_add_ref,
        Release: filter_release,
    },
    HandleInComingCall: filter_handle_incoming_call,
    RetryRejectedCall: filter_retry_rejected_call,
    MessagePending: filter_message_pending,
};
static BUSY_RETRY_FILTER: StaticFilter = StaticFilter {
    vtable: &FILTER_VTABLE,
};
fn busy_retry_filter() -> IMessageFilter {
    let raw = &BUSY_RETRY_FILTER as *const StaticFilter as *mut c_void;
    // SAFETY: a valid IMessageFilter layout whose Release is a no-op.
    unsafe { IMessageFilter::from_raw(raw) }
}
unsafe extern "system" fn filter_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    interface: *mut *mut c_void,
) -> HRESULT {
    if interface.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { iid.as_ref() };
    let known = iid.is_some_and(|iid| *iid == IUnknown::IID || *iid == IMessageFilter::IID);
    unsafe {
        *interface = if known { this } else { ptr::null_mut() };
    }
    if known { S_OK } else { E_NOINTERFACE }
}
unsafe extern "system" fn filter_add_ref(_: *mut c_void) -> u32 {
    2
}
unsafe extern "system" fn filter_release(_: *mut c_void) -> u32 {
    1
}
unsafe extern "system" fn filter_handle_incoming_call(
    _: *mut c_void,
    _call_type: u32,
    _caller: HTASK,
    _tick_count: u32,
    _interface: *const INTERFACEINFO,
) -> u32 {
    SERVERCALL_ISHANDLED.0 as u32
}
unsafe extern "system" fn filter_retry_rejected_call(
    _: *mut c_void,
    _callee: HTASK,
    tick_count: u32,
    reject_type: u32,
) -> u32 {
    retry_delay(tick_count, reject_type)
}
unsafe extern "system" fn filter_message_pending(
    _: *mut c_void,
    _callee: HTASK,
    _tick_count: u32,
    _pending_type: u32,
) -> u32 {
    PENDINGMSG_WAITDEFPROCESS.0 as u32
}

/// HRESULTs meaning the Control Expert server process is gone or restarted.
const DISCONNECTED_HRESULTS: [u32; 5] = [
    0x800706BA, // RPC_S_SERVER_UNAVAILABLE (HRESULT_FROM_WIN32)
    0x80010108, // RPC_E_DISCONNECTED
    0x80010007, // RPC_E_SERVER_DIED
    0x80010012, // RPC_E_SERVER_DIED_DNE
    0x800401FD, // CO_E_OBJNOTCONNECTED
];
fn disconnected_hresult(hresult: &str) -> bool {
    DISCONNECTED_HRESULTS
        .iter()
        .any(|code| format!("0x{code:08X}") == hresult)
}
/// `DISP_E_EXCEPTION` only says "see EXCEPINFO": the real error is `scode`,
/// or, when that is zero, the application-defined `wCode`.
fn exception_hresult(scode: i32, wcode: u16) -> Option<HRESULT> {
    if scode != 0 {
        Some(HRESULT(scode))
    } else if wcode != 0 {
        // MAKE_HRESULT(SEVERITY_ERROR, FACILITY_ITF, wCode).
        Some(HRESULT((0x8004_0000u32 | u32::from(wcode)) as i32))
    } else {
        None
    }
}
pub fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
fn simulator_endpoint_blocked(op: &Operation) -> Error {
    policy::blocked(
        op,
        "simulator_not_on_this_computer",
        policy::ENV_PLC_CONNECTION,
        "Blocked: without the PLC connection unlock the simulator must be on this computer (127.0.0.1 or localhost, any port, over TCPIP).",
    )
}
/// Adds to a policy error why the live check behind it could not be completed.
fn with_verification(mut error: Error, cause: Option<Error>) -> Error {
    if let Some(cause) = cause
        && let Some(details) = error.details.as_mut().and_then(Value::as_object_mut)
    {
        details.insert("verification_error".into(), json!(cause));
    }
    error
}
struct Object {
    value: IUnknown,
    interface: Option<String>,
    serial: u64,
    /// COM identity of the application this object was obtained from. Control
    /// Expert can hand out a different proxy per request for the same project,
    /// so comparing project identities alone misses the owner.
    owner: Option<usize>,
}
pub struct State {
    catalog: Arc<Catalog>,
    objects: HashMap<String, Object>,
    next_id: u64,
    nonce: String,
    policy: ExecutionPolicy,
    /// COM identities of applications that this server connected to a
    /// controller other than the simulator, until TargetConnectionClose.
    plc_connections: HashSet<usize>,
    /// Discovered installations (JSON) and the resolved install directory.
    /// Computed once and refreshed only by an explicit probe: discovery walks
    /// the registry and file system, which must not happen on every CoCreate.
    installation: Option<(Value, PathBuf)>,
    /// Set once the installed pserver.dll matched the profile.
    version_verified: bool,
}
impl State {
    #[cfg(test)]
    pub fn new(catalog: Arc<Catalog>) -> Self {
        Self::with_policy(catalog, ExecutionPolicy::default())
    }
    pub fn with_policy(catalog: Arc<Catalog>, policy: ExecutionPolicy) -> Self {
        Self {
            policy,
            catalog,
            objects: HashMap::new(),
            plc_connections: HashSet::new(),
            installation: None,
            version_verified: false,
            next_id: 0,
            nonce: format!(
                "{:x}-{:x}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
        }
    }
    fn com(&self) -> crate::versions::ComQuirks {
        self.catalog.profile.com
    }
    fn object(&self, handle: &str) -> Result<&Object> {
        self.objects.get(handle).ok_or_else(|| {
            Error::new(
                ErrorCode::InvalidHandle,
                "Unknown or released object; handles are only valid in this MCP process",
            )
        })
    }
    fn store(&mut self, value: IUnknown, interface: Option<String>) -> Result<Value> {
        if self.objects.len() >= 10_000 {
            return Err(Error::new(
                ErrorCode::ObjectLimit,
                "Object limit reached; release handles",
            ));
        }
        if interface.as_deref() == Some(self.com().application_interface) {
            self.validate_application(&value)?;
        }
        self.next_id += 1;
        let handle = format!("ce:{}:{}", self.nonce, self.next_id);
        self.objects.insert(
            handle.clone(),
            Object {
                value,
                interface: interface.clone(),
                serial: self.next_id,
                owner: None,
            },
        );
        Ok(json!({"$object":handle,"interface":interface}))
    }
    pub fn checkpoint(&self) -> u64 {
        self.next_id
    }
    pub fn application_ready(&self) -> bool {
        let app_interface = self.com().application_interface;
        self.objects
            .values()
            .any(|object| object.interface.as_deref() == Some(app_interface))
    }
    fn require_application(&self) -> Result<()> {
        if self.application_ready() {
            return Ok(());
        }
        let mut error = Error::new(
            ErrorCode::ApplicationNotReady,
            "First open Control Expert with ce_session_start and keep the IApplication handle. An external window or process does not enable this MCP session.",
        );
        error.details = Some(json!({
            "application_ready": false,
            "required_tool": "ce_session_start",
            "note": format!(
                "An IApplication reference held by this client and validated against Control Expert {} is required. It works with or without a visible UI.",
                self.catalog.profile.version
            )
        }));
        Err(error)
    }
    pub fn handles_since(&self, checkpoint: u64) -> Vec<String> {
        self.objects
            .iter()
            .filter(|(_, o)| o.serial > checkpoint)
            .map(|(h, _)| h.clone())
            .collect()
    }
    pub fn release_handles(&mut self, handles: &[String]) -> usize {
        let mut ordered: Vec<_> = handles
            .iter()
            .filter_map(|h| self.objects.get(h).map(|o| (o.serial, h.clone())))
            .collect();
        ordered.sort_unstable_by_key(|item| std::cmp::Reverse(item.0));
        let count = ordered.len();
        let app_interface = self.com().application_interface;
        let mut released_apps = Vec::new();
        for (_, handle) in ordered {
            if let Some(object) = self.objects.remove(&handle)
                && object.interface.as_deref() == Some(app_interface)
                && let Ok(identity) = object.value.cast::<IUnknown>()
            {
                released_apps.push(identity.as_raw() as usize);
            }
        }
        self.forget_plc_connections(&released_apps);
        count
    }
    /// A PLC connection flag lives as long as some handle still reaches that
    /// application; afterwards a reused COM address must not inherit it.
    fn forget_plc_connections(&mut self, released_apps: &[usize]) {
        if released_apps.is_empty() {
            return;
        }
        let remaining: HashSet<usize> = self
            .objects
            .values()
            .filter_map(|o| o.value.cast::<IUnknown>().ok())
            .map(|identity| identity.as_raw() as usize)
            .collect();
        for identity in released_apps {
            if !remaining.contains(identity) {
                self.plc_connections.remove(identity);
                for object in self.objects.values_mut() {
                    if object.owner == Some(*identity) {
                        object.owner = None;
                    }
                }
            }
        }
    }
    pub fn run(&mut self, action: Action, trace: &Trace) -> Result<Value> {
        match self.dispatch(action, trace) {
            Err(error) if error.hresult.as_deref().is_some_and(disconnected_hresult) => {
                Err(self.disconnected(error))
            }
            other => other,
        }
    }
    /// Control Expert crashed, was closed or restarted: every proxy is dead.
    /// Purge them so `application_ready` closes the gate, and say how to recover.
    fn disconnected(&mut self, cause: Error) -> Error {
        let released = self.release_handles(&self.handles_since(0));
        self.plc_connections.clear();
        let mut error = Error::new(
            ErrorCode::ControlExpertDisconnected,
            format!(
                "Control Expert is no longer reachable ({}): the COM server crashed, was closed or restarted. All {released} COM handles of this session were released.",
                cause.message
            ),
        )
        .with_hint(
            "Start a new session with ce_session_start; previous handles are invalid. Unsaved changes of the lost session cannot be recovered through COM.",
        );
        error.hresult = cause.hresult.clone();
        error.details = Some(json!({
            "original_code": cause.code,
            "original_details": cause.details,
            "released_objects": released,
            "application_ready": false,
            "required_tool": "ce_session_start",
        }));
        error
    }
    fn dispatch(&mut self, action: Action, trace: &Trace) -> Result<Value> {
        match action {
            Action::Probe => {
                self.version_verified = false;
                self.probe(true)
            }
            Action::SessionStart { file_path } => self
                .session_start(file_path, trace)
                .map_err(Error::with_activation_guidance),
            Action::ViewerOpen { handle } => self.viewer_open(&handle),
            Action::Create { class_id } => {
                if !self.com().is_bootstrap_class(&class_id) {
                    self.require_application()?;
                }
                self.create(&class_id)
            }
            Action::Call {
                handle,
                operation,
                arguments,
            } => {
                if !self.com().is_bootstrap_interface(&operation.interface) {
                    self.require_application()?;
                }
                self.call(&handle, &operation, &arguments)
            }
            Action::Query { handle, interface } => {
                if !self.com().is_bootstrap_interface(&interface) {
                    self.require_application()?;
                }
                let i = self.catalog.interface(&interface)?;
                self.policy
                    .check_category("interface", &interface, &i.category)?;
                if !i.dispatch || i.events {
                    return Err(Error::unsupported(
                        "QueryInterface only returns business IDispatch interfaces in this version",
                    ));
                }
                let value = query_dispatch(&self.object(&handle)?.value, &i.guid)?;
                self.store(value.cast()?, Some(interface))
            }
            Action::Release { handle } => {
                if !self.objects.contains_key(&handle) {
                    return Err(Error::new(
                        ErrorCode::InvalidHandle,
                        "Object already released or unknown",
                    ));
                }
                self.release_handles(std::slice::from_ref(&handle));
                Ok(json!({"released":handle}))
            }
            Action::Objects => Ok(
                json!({"application_ready":self.application_ready(),"objects":self.objects.iter().map(|(h,o)|json!({"$object":h,"interface":o.interface})).collect::<Vec<_>>()}),
            ),
            Action::Reset => {
                let n = self.release_handles(&self.handles_since(0));
                self.plc_connections.clear();
                Ok(
                    json!({"released_objects":n,"note":"COM references were released; no project was saved or closed."}),
                )
            }
        }
    }
    fn session_start(&mut self, file_path: Option<String>, trace: &Trace) -> Result<Value> {
        let com = self.com();
        let started = Instant::now();
        let broker = trace.run_phase("broker_activation", || self.create(com.broker_class))?;
        let broker_ms = started.elapsed().as_millis();
        let handle = broker["$object"]
            .as_str()
            .ok_or_else(|| Error::new(ErrorCode::InvalidResult, "Broker without handle"))?
            .to_owned();
        let (id, arguments, phase) = match file_path {
            Some(path) => (
                com.open_application_op,
                BTreeMap::from([(com.open_application_file_param.into(), json!(path))]),
                "application_open",
            ),
            None => (
                com.new_application_op,
                BTreeMap::new(),
                "application_create",
            ),
        };
        let operation = self.catalog.prepare(id, &arguments)?;
        let opening = Instant::now();
        let app = trace.run_phase(phase, || self.call(&handle, &operation, &arguments))?;
        let opening_ms = opening.elapsed().as_millis();
        if app["return"]["$object"].as_str().is_none() {
            return Err(Error::new(
                ErrorCode::InvalidResult,
                "The open finished without an application reference",
            ));
        }
        Ok(
            json!({"version":self.catalog.profile.version,"headless":true,"broker":broker,"application":app["return"],
            "timings_ms":{"broker_activation":broker_ms,"application_open_or_create":opening_ms,"total":started.elapsed().as_millis()}}),
        )
    }
    fn installation(&mut self, refresh: bool) -> (Value, PathBuf) {
        if refresh || self.installation.is_none() {
            let discovered = crate::versions::discover_installations();
            let profile = &self.catalog.profile;
            let dir = discovered
                .iter()
                .find(|installation| profile.matches_installation(installation))
                .map(|installation| installation.install_dir.clone())
                .unwrap_or_else(|| PathBuf::from(profile.install_dir));
            self.installation = Some((json!(discovered), dir));
        }
        self.installation.clone().unwrap_or_default()
    }
    fn probe(&mut self, refresh: bool) -> Result<Value> {
        let com = self.com();
        let (discovered, install_dir) = self.installation(refresh);
        let server_clsid = self
            .catalog
            .coclass(com.server_class)
            .ok()
            .and_then(|c| c["clsid"].as_str())
            .map(str::to_owned);
        let broker_clsid = self
            .catalog
            .coclass(com.broker_class)
            .ok()
            .and_then(|c| c["clsid"].as_str())
            .map(str::to_owned);
        let server_reg = server_clsid.as_deref().and_then(resolve_clsid_binary);
        let broker_reg = broker_clsid.as_deref().and_then(resolve_clsid_binary);

        let (primary_path, binary_source) = if let Some((path, kind)) = &server_reg {
            (
                path.clone(),
                format!(
                    "HKCR\\CLSID\\{}\\{kind}",
                    server_clsid.as_deref().unwrap_or("")
                ),
            )
        } else if let Some((path, kind)) = &broker_reg {
            (
                path.clone(),
                format!(
                    "HKCR\\CLSID\\{}\\{kind}",
                    broker_clsid.as_deref().unwrap_or("")
                ),
            )
        } else {
            (
                install_dir.join(com.server_binary),
                "discovered_install_dir".to_owned(),
            )
        };

        let primary_ver = read_binary_version_required(&primary_path)?;
        let installed_version = primary_ver
            .display_version()
            .unwrap_or("unknown")
            .to_owned();
        let mut compatible = primary_ver
            .commercial_version()
            .is_some_and(|v| self.catalog.profile.accepts_runtime_version(v));
        let mut warnings = Vec::new();
        if primary_ver.commercial_version().is_none() {
            warnings.push(format!(
                "{} lacks a localized ProductVersion string (only fixed version {installed_version}); refusing to infer compatibility from internal build number.",
                primary_path.display()
            ));
        }
        if binary_source == "discovered_install_dir" {
            warnings.push(format!(
                "Neither {} nor {} was found in HKCR\\CLSID; fell back to {}.",
                com.server_class,
                com.broker_class,
                primary_path.display()
            ));
        }

        let broker_info = if let Some((broker_path, broker_kind)) = &broker_reg {
            let broker_ver = crate::versions::discovery::read_binary_version(broker_path);
            let broker_display = broker_ver
                .as_ref()
                .and_then(|v| v.display_version())
                .map(str::to_owned);
            let broker_compatible = broker_ver
                .as_ref()
                .and_then(|v| v.commercial_version())
                .is_some_and(|v| self.catalog.profile.accepts_runtime_version(v));
            if *broker_path != primary_path && !broker_compatible {
                compatible = false;
                warnings.push(format!(
                    "Registered broker {} ({broker_kind}) reported version {:?}, incompatible with profile {}.",
                    broker_path.display(),
                    broker_display,
                    self.catalog.profile.version
                ));
            }
            json!({
                "path": broker_path,
                "source": format!("HKCR\\CLSID\\{}\\{broker_kind}", broker_clsid.as_deref().unwrap_or("")),
                "version": broker_display,
                "compatible": broker_compatible,
            })
        } else {
            Value::Null
        };

        let (typelib_checks, typelib_warnings) = self.verify_catalog_typelibs();
        warnings.extend(typelib_warnings);
        let typelibs_verified =
            !typelib_checks.is_empty() && typelib_checks.iter().all(|c| c["matches"] == true);

        Ok(json!({
            "platform": "windows",
            "profile": self.catalog.profile.version,
            "installed_version": installed_version,
            "compatible": compatible,
            "server_binary": primary_path,
            "binary_source": binary_source,
            "broker_binary": broker_info,
            "typelibs_verified": typelibs_verified,
            "typelib_checks": typelib_checks,
            "warnings": warnings,
            "discovered_installations": discovered,
            "open_objects": self.objects.len(),
            "com_apartment": "STA",
            "application_activation_tested": false,
            "compatibility_scope": "Verifies the registered COM server/broker binary version (HKCR\\CLSID) and registered TypeLibs (LoadRegTypeLib); does not verify that the Control Expert COM server can start."
        }))
    }
    fn verify_catalog_typelibs(&self) -> (Vec<Value>, Vec<String>) {
        let com = self.com();
        let mut targets: Vec<(String, String, String)> = Vec::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for class_id in [com.broker_class, com.server_class] {
            let Ok(class) = self.catalog.coclass(class_id) else {
                continue;
            };
            let loc = &class["location"];
            let (Some(guid), Some(ver)) = (
                loc["library_guid"].as_str(),
                loc["library_version"].as_str(),
            ) else {
                continue;
            };
            let library = loc["library"].as_str().unwrap_or(class_id).to_owned();
            if seen.insert((guid.to_ascii_lowercase(), ver.to_owned())) {
                targets.push((library, guid.to_owned(), ver.to_owned()));
            }
        }
        let mut checks = Vec::with_capacity(targets.len());
        let mut warnings = Vec::new();
        for (library, guid_str, ver_str) in targets {
            let (check, warning) = verify_registered_typelib(&library, &guid_str, &ver_str);
            checks.push(check);
            if let Some(w) = warning {
                warnings.push(w);
            }
        }
        (checks, warnings)
    }
    fn ensure_version(&mut self) -> Result<()> {
        if self.version_verified {
            return Ok(());
        }
        let p = self.probe(false)?;
        if p["compatible"] != true {
            let mut err = Error::new(
                ErrorCode::VersionMismatch,
                format!(
                    "Profile {} is incompatible with {} ({})",
                    self.catalog.profile.version, p["installed_version"], p["binary_source"]
                ),
            );
            err.details = Some(json!({
                "profile": self.catalog.profile.version,
                "installed_version": p["installed_version"],
                "server_binary": p["server_binary"],
                "binary_source": p["binary_source"],
                "broker_binary": p["broker_binary"],
                "warnings": p["warnings"],
            }));
            return Err(err);
        }
        self.version_verified = true;
        Ok(())
    }
    fn create(&mut self, class_id: &str) -> Result<Value> {
        if self.com().is_direct_activation_blocked(class_id) {
            return Err(Error::new(
                ErrorCode::OperationBlocked,
                "Start Control Expert through ce_session_start or the broker methods; activating the application directly does not guarantee a headless start.",
            ));
        }
        let (guid, interface) = {
            let class = self.catalog.coclass(class_id)?;
            self.policy.check_category(
                "coclass",
                class_id,
                class["category"].as_str().unwrap_or(""),
            )?;
            let guid = parse_guid(class["clsid"].as_str().unwrap_or(""))?;
            let lib = class_id.rsplit_once('.').map_or(class_id, |(lib, _)| lib);
            let interface = class["interfaces"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|i| {
                    i["flags"]
                        .as_str()
                        .is_some_and(|s| s.contains("FDEFAULT") && !s.contains("FSOURCE"))
                })
                .and_then(|i| i["name"].as_str())
                .map(|n| format!("{lib}.{n}"));
            (guid, interface)
        };
        self.ensure_version()?;
        let object: IUnknown =
            unsafe { CoCreateInstance(&guid, None, CLSCTX_LOCAL_SERVER | CLSCTX_INPROC_SERVER)? };
        self.store(object, interface)
    }
    fn dispatch_for(&self, handle: &str, interface: &str) -> Result<IDispatch> {
        let i = self.catalog.interface(interface)?;
        if !i.dispatch {
            return Err(Error::unsupported(
                "This interface has no IDispatch contract",
            ));
        }
        query_dispatch(&self.object(handle)?.value, &i.guid)
    }
    fn call(
        &mut self,
        handle: &str,
        op: &Operation,
        arguments: &BTreeMap<String, Value>,
    ) -> Result<Value> {
        let com = self.com();
        self.policy.check_static(op)?;
        if policy::is_ui_entry(op) {
            if op.id != com.display_start_op {
                return Err(policy::viewer_blocked(op));
            }
            let mode = first_parameter(op)?;
            let read_only = self
                .catalog
                .symbolic_enum(&mode.com_type, com.hmi_read_only_enum)?;
            let requested = match arguments.get(com.display_start_mode_param) {
                Some(Value::String(name)) => self.catalog.symbolic_enum(&mode.com_type, name).ok(),
                value => value.cloned(),
            };
            if requested.as_ref() != Some(&read_only)
                || arguments
                    .get(com.display_start_command_line_param)
                    .and_then(Value::as_str)
                    != Some("")
            {
                return Err(policy::viewer_blocked(op));
            }
            if !self.known_application(&self.object(handle)?.value)? {
                return Err(Error::new(
                    ErrorCode::ApplicationNotReady,
                    "The viewer requires an application of this client started headless.",
                ));
            }
        }
        let dispatch = self.dispatch_for(handle, &op.interface)?;
        // Boxed storage remains stable while wrappers are reversed for Invoke.
        let mut slots: Vec<Option<Box<VARIANT>>> = Vec::with_capacity(op.parameters.len());
        let mut args = Vec::with_capacity(op.parameters.len());
        for p in &op.parameters {
            let pointer = self.catalog.resolve_type(&p.com_type)?;
            let pointee = pointer
                .element
                .as_deref()
                .map(|t| self.catalog.resolve_type(t))
                .transpose()?;
            let input_reference = pointer.kind == "VT_PTR"
                && pointee.as_ref().is_some_and(|t| {
                    !(t.kind == "VT_USERDEFINED"
                        && matches!(
                            t.type_kind.as_deref(),
                            Some("TKIND_DISPATCH" | "TKIND_INTERFACE")
                        ))
                });
            if p.optional
                && p.is_input()
                && !arguments.contains_key(&p.name)
                && p.default_value.is_none()
            {
                slots.push(None);
                args.push(missing());
            } else if p.is_output() || input_reference {
                let t = self.indirect_type(&p.com_type)?;
                let initial = if p.is_input() {
                    self.input(
                        arguments
                            .get(&p.name)
                            .or(p.default_value.as_ref())
                            .ok_or_else(|| Error::invalid(format!("Missing {}", p.name)))?,
                        &t,
                    )?
                } else {
                    empty_typed(&t)?
                };
                let mut slot = Box::new(initial);
                let wrapper = by_ref(&mut slot, &t)?;
                slots.push(Some(slot));
                args.push(wrapper);
            } else {
                let arg = if let Some(value) = arguments.get(&p.name).or(p.default_value.as_ref()) {
                    self.input(value, &p.com_type)?
                } else {
                    missing()
                };
                slots.push(None);
                args.push(arg);
            }
        }
        args.reverse();
        let flags = match op.invoke_kind.as_str() {
            "INVOKE_FUNC" => DISPATCH_METHOD,
            "INVOKE_PROPERTYGET" => DISPATCH_PROPERTYGET,
            "INVOKE_PROPERTYPUT" => DISPATCH_PROPERTYPUT,
            "INVOKE_PROPERTYPUTREF" => DISPATCH_PROPERTYPUTREF,
            _ => return Err(Error::unsupported("Unrecognized invocation kind")),
        };
        let mut named = DISPID_PROPERTYPUT;
        let put = matches!(
            op.invoke_kind.as_str(),
            "INVOKE_PROPERTYPUT" | "INVOKE_PROPERTYPUTREF"
        );
        let params = DISPPARAMS {
            rgvarg: if args.is_empty() {
                ptr::null_mut()
            } else {
                args.as_mut_ptr()
            },
            rgdispidNamedArgs: if put { &mut named } else { ptr::null_mut() },
            cArgs: args.len() as u32,
            cNamedArgs: u32::from(put),
        };
        let mut result = VARIANT::default();
        let mut ex = EXCEPINFO::default();
        let mut arg_error = u32::MAX;
        // Immediately before Invoke, so the verified target is current.
        let connection_to_plc = self.check_live_policy(handle, op, arguments)?;
        let invocation = unsafe {
            dispatch.Invoke(
                op.dispid,
                &GUID::zeroed(),
                0,
                flags,
                &params,
                Some(&mut result),
                Some(&mut ex),
                Some(&mut arg_error),
            )
        };
        if let Some(fill) = ex.pfnDeferredFillIn
            && invocation.is_err()
        {
            let _ = unsafe { fill(&mut ex) };
        }
        let source = unsafe { ManuallyDrop::take(&mut ex.bstrSource) }.to_string();
        let description = unsafe { ManuallyDrop::take(&mut ex.bstrDescription) }.to_string();
        let help = unsafe { ManuallyDrop::take(&mut ex.bstrHelpFile) }.to_string();
        if let Err(e) = invocation {
            let dispatch_hresult = e.code();
            let mut error = Error::from(e);
            let exception = dispatch_hresult == DISP_E_EXCEPTION;
            // Promote the real error so classification and traces see it.
            if let Some(code) = exception_hresult(ex.scode, ex.wCode).filter(|_| exception) {
                error.hresult = Some(format!("0x{:08X}", code.0 as u32));
                error.message = ::windows::core::Error::from_hresult(code).message();
            }
            if !description.is_empty() {
                error.message = description;
            }
            let mut details = json!({"api_id":op.id,"source":source,"exception_scode":format!("0x{:08X}",ex.scode as u32),"help_file":help});
            if exception {
                details["dispatch_hresult"] = json!(format!("0x{:08X}", dispatch_hresult.0 as u32));
                if ex.wCode != 0 {
                    details["exception_wcode"] = json!(ex.wCode);
                }
            }
            // puArgErr is only defined for these two failures.
            if dispatch_hresult == DISP_E_TYPEMISMATCH || dispatch_hresult == DISP_E_PARAMNOTFOUND {
                details["argument"] = json!(
                    (arg_error as usize)
                        .checked_add(1)
                        .and_then(|n| op.parameters.len().checked_sub(n))
                        .and_then(|i| op.parameters.get(i))
                        .map(|p| &p.name)
                );
            }
            error.details = Some(details);
            if com.is_broker_app_factory(&op.interface, &op.name) {
                error = error.with_activation_guidance();
            }
            return Err(error);
        }
        if let Some(to_plc) = connection_to_plc {
            let identity = self.identity(handle)?;
            if to_plc {
                self.plc_connections.insert(identity);
            } else {
                self.plc_connections.remove(&identity);
            }
        } else if op.id == com.app_target_connection_close_op {
            let identity = self.identity(handle)?;
            self.plc_connections.remove(&identity);
        }
        // If serialization fails, discard handles that could not be returned
        // to the client. This does not roll back the COM operation itself.
        let checkpoint = self.next_id;
        let mut serialized: Result<Value> = (|| {
            let value = self.output(&result, Some(&op.return_type), 0)?;
            let mut outputs = serde_json::Map::new();
            for (p, slot) in op.parameters.iter().zip(slots.iter()) {
                if let Some(slot) = slot {
                    outputs.insert(
                        p.name.clone(),
                        self.output(slot, Some(&self.indirect_type(&p.com_type)?), 0)?,
                    );
                }
            }
            if com.is_broker_app_factory(&op.interface, &op.name) {
                for handle in self.handles_since(checkpoint) {
                    let object = self.object(&handle)?;
                    if object.interface.as_deref() == Some(com.application_interface) {
                        self.require_headless(&object.value)?;
                    }
                }
            }
            self.inherit_owner(handle, &self.handles_since(checkpoint))?;
            Ok(json!({"api_id":op.id,"return":value,"outputs":outputs}))
        })();
        if let Err(error) = &mut serialized {
            self.release_handles(&self.handles_since(checkpoint));
            let mut details = error.details.take().unwrap_or_else(|| json!({}));
            details["api_id"] = json!(op.id);
            details["com_operation_completed"] = json!(true);
            details["note"] = json!(
                "The COM operation finished, but its result could not be validated or serialized. Do not retry automatically."
            );
            error.details = Some(details);
        }
        serialized
    }
    fn viewer_open(&mut self, handle: &str) -> Result<Value> {
        let com = self.com();
        self.require_application()?;
        if self.object(handle)?.interface.as_deref() != Some(com.application_interface) {
            return Err(Error::invalid(
                "handle must be the IApplication reference returned by the session",
            ));
        }
        let id = com.display_start_op;
        let operation = self.catalog.operation(id)?.clone();
        let read_only = self.catalog.symbolic_enum(
            &first_parameter(&operation)?.com_type,
            com.hmi_read_only_enum,
        )?;
        let arguments = BTreeMap::from([
            (com.display_start_mode_param.into(), read_only),
            (com.display_start_command_line_param.into(), json!("")),
        ]);
        self.call(handle, &self.catalog.prepare(id, &arguments)?, &arguments)?;
        Ok(json!({
            "application": {"$object": handle},
            "viewer_mode": "read_only",
            "same_session": true,
            "note": format!("View of the agent session. Editing through COM remains available under the policy; the UI was opened with {}.", com.hmi_read_only_enum)
        }))
    }
    /// Remembers which application the objects returned by a call belong to.
    fn inherit_owner(&mut self, source: &str, new_handles: &[String]) -> Result<()> {
        let source_object = self.object(source)?;
        let owner = if source_object.interface.as_deref() == Some(self.com().application_interface)
        {
            Some(self.identity(source)?)
        } else {
            source_object.owner
        };
        for handle in new_handles {
            if let Some(object) = self.objects.get_mut(handle) {
                object.owner = owner;
            }
        }
        Ok(())
    }
    /// Handle of the application that owns a project. A simulator selected in
    /// another application must never authorize it.
    fn owning_application(&mut self, project_handle: &str) -> Result<Option<String>> {
        let com = self.com();
        let apps: Vec<String> = self
            .objects
            .iter()
            .filter(|(_, object)| object.interface.as_deref() == Some(com.application_interface))
            .map(|(handle, _)| handle.clone())
            .collect();
        if let Some(owner) = self.object(project_handle)?.owner {
            return Ok(apps
                .into_iter()
                .find(|app| self.identity(app).is_ok_and(|id| id == owner)));
        }
        // Unknown origin: compare with each application's CURRENT project.
        let project: IUnknown = self.object(project_handle)?.value.cast()?;
        let project_op = self
            .catalog
            .prepare(com.app_project_get_op, &BTreeMap::new())?;
        for app in apps {
            let checkpoint = self.checkpoint();
            let same_project: Result<bool> = (|| {
                let result = self.call(&app, &project_op, &BTreeMap::new())?;
                let Some(handle) = result["return"]["$object"].as_str() else {
                    return Ok(false);
                };
                let current: IUnknown = self.object(handle)?.value.cast()?;
                Ok(current.as_raw() == project.as_raw())
            })();
            self.release_handles(&self.handles_since(checkpoint));
            // An inaccessible or closed application cannot authorize this call.
            if matches!(same_project, Ok(true)) {
                return Ok(Some(app));
            }
        }
        Ok(None)
    }
    fn project_uses_simulator(&mut self, project_handle: &str) -> Result<bool> {
        match self.owning_application(project_handle)? {
            Some(app) => self.application_targets_simulator(&app),
            None => Ok(false),
        }
    }
    /// True when a build cannot reach a controller: the owning application is
    /// offline or connected to the simulator of this computer.
    fn build_stays_off_plc(&mut self, project_handle: &str) -> Result<bool> {
        let Some(app) = self.owning_application(project_handle)? else {
            return Ok(false);
        };
        let connected_op = self
            .catalog
            .prepare(self.com().app_is_connected_get_op, &BTreeMap::new())?;
        let connected = self.call(&app, &connected_op, &BTreeMap::new())?;
        if connected["return"] == json!(0) {
            return Ok(true);
        }
        self.application_targets_simulator(&app)
    }
    fn simulator_is_local(&mut self, app: &str) -> Result<bool> {
        let address_op = self
            .catalog
            .prepare(self.com().app_simulator_address_get_op, &BTreeMap::new())?;
        let address = self.call(app, &address_op, &BTreeMap::new())?;
        Ok(address["return"]
            .as_str()
            .is_some_and(policy::is_loopback_address))
    }
    fn application_targets_simulator(&mut self, app: &str) -> Result<bool> {
        let com = self.com();
        // A connection this server opened to a PLC stays authoritative even if
        // SelectTarget is switched back to the simulator without reconnecting.
        if self.plc_connections.contains(&self.identity(app)?) {
            return Ok(false);
        }
        let target_op = self
            .catalog
            .prepare(com.app_select_target_get_op, &BTreeMap::new())?;
        let simulator = self
            .catalog
            .symbolic_enum(&target_op.return_type, com.simulator_target_enum)?;
        let result = self.call(app, &target_op, &BTreeMap::new())?;
        if result["return"] != simulator {
            return Ok(false);
        }
        self.simulator_is_local(app)
    }
    /// Checks that need the call arguments or the live application state.
    /// Returns, for TargetConnectionOpen, whether the target is a PLC.
    fn check_live_policy(
        &mut self,
        handle: &str,
        op: &Operation,
        arguments: &BTreeMap<String, Value>,
    ) -> Result<Option<bool>> {
        let com = self.com();
        match policy::restriction(op) {
            Restriction::PlcConnection {
                simulator_exempt: true,
            } => {
                let parameter = op
                    .parameters
                    .iter()
                    .find(|p| p.name == com.target_connection_param)
                    .ok_or_else(|| {
                        Error::new(ErrorCode::InvalidCatalog, "Missing target parameter")
                    })?;
                let simulator = self
                    .catalog
                    .symbolic_enum(&parameter.com_type, com.simulator_target_enum)?;
                let requested = match arguments.get(&parameter.name) {
                    Some(Value::String(name)) => {
                        self.catalog.symbolic_enum(&parameter.com_type, name).ok()
                    }
                    value => value.cloned(),
                };
                let to_plc = requested.as_ref() != Some(&simulator);
                if to_plc && !self.policy.allow_plc_connection {
                    return Err(policy::blocked(
                        op,
                        "plc_connection_disabled",
                        policy::ENV_PLC_CONNECTION,
                        &format!(
                            "Connecting to a PLC is blocked. A connection with {}={} needs no unlock.",
                            com.target_connection_param, com.simulator_target_enum
                        ),
                    ));
                }
                if !to_plc
                    && !self.policy.allow_plc_connection
                    && !self.simulator_is_local(handle)?
                {
                    return Err(simulator_endpoint_blocked(op));
                }
                Ok(Some(to_plc))
            }
            Restriction::SimulatorEndpoint if !self.policy.allow_plc_connection => {
                let text = |name: &str| arguments.get(name).and_then(Value::as_str);
                let allowed = text(com.simulator_address_param)
                    .is_some_and(policy::is_loopback_address)
                    || text(com.simulator_driver_param)
                        .is_some_and(|d| d.trim().eq_ignore_ascii_case(com.simulator_driver));
                if allowed {
                    Ok(None)
                } else {
                    Err(simulator_endpoint_blocked(op))
                }
            }
            Restriction::Build if !self.policy.allow_plc_write => {
                match self.build_stays_off_plc(handle) {
                    Ok(true) => Ok(None),
                    verification => Err(with_verification(
                        policy::blocked(
                            op,
                            "online_build_disabled",
                            policy::ENV_PLC_WRITE,
                            "Blocked: the application is connected to a PLC, or it could not be verified that it is not. An online build changes the running PLC.",
                        ),
                        verification.err(),
                    )),
                }
            }
            Restriction::PlcWrite {
                simulator_exempt: true,
            } if !self.policy.allow_plc_write => {
                let verification = if op.interface == com.application_interface {
                    self.application_targets_simulator(handle)
                } else {
                    self.project_uses_simulator(handle)
                };
                match verification {
                    Ok(true) => Ok(None),
                    verification => Err(with_verification(
                        policy::blocked(
                            op,
                            "plc_write_disabled_or_target_unverified",
                            policy::ENV_PLC_WRITE,
                            "Blocked: the simulator target of the owning application could not be verified. Writing to a PLC requires an explicit unlock.",
                        ),
                        verification.err(),
                    )),
                }
            }
            _ => Ok(None),
        }
    }
    fn identity(&self, handle: &str) -> Result<usize> {
        let identity: IUnknown = self.object(handle)?.value.cast()?;
        Ok(identity.as_raw() as usize)
    }
    fn indirect_type(&self, t: &Type) -> Result<Type> {
        let t = self.catalog.resolve_type(t)?;
        // [out] T* -> T; [out] IInterface** -> IInterface* (encoded DISPATCH).
        match t.element {
            Some(e) => self.catalog.resolve_type(&e),
            None => Ok(t),
        }
    }
    fn input(&self, value: &Value, expected: &Type) -> Result<VARIANT> {
        let resolved = self.catalog.resolve_type(expected)?;
        if resolved.kind == "VT_PTR" {
            return self.input(
                value,
                resolved
                    .element
                    .as_deref()
                    .ok_or_else(|| Error::unsupported("Untyped pointer"))?,
            );
        }
        if resolved.kind == "VT_USERDEFINED"
            && matches!(resolved.type_kind.as_deref(), Some("TKIND_ENUM"))
        {
            let number = if let Some(name) = value.as_str() {
                self.catalog.symbolic_enum(expected, name)?
            } else {
                value.clone()
            };
            return number
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .map(VARIANT::from)
                .ok_or_else(|| Error::invalid("Enumeration outside the LONG range"));
        }
        if let Some(name) = value.get("$object").and_then(Value::as_str) {
            if !matches!(
                resolved.kind.as_str(),
                "VT_USERDEFINED" | "VT_DISPATCH" | "VT_UNKNOWN" | "VT_VARIANT"
            ) {
                return Err(Error::invalid(
                    "Handle received where a scalar was expected",
                ));
            }
            let obj = &self.object(name)?.value;
            if resolved.kind == "VT_UNKNOWN" {
                return Ok(obj.clone().into());
            }
            let dispatch = if resolved.kind == "VT_USERDEFINED" {
                let id = format!(
                    "{}.{}",
                    resolved.library.as_deref().unwrap_or(""),
                    resolved.name.as_deref().unwrap_or("")
                );
                self.dispatch_for(name, &id)?
            } else {
                obj.cast()?
            };
            return Ok(dispatch_variant(dispatch));
        }
        if let Some(typed) = value.get("$variant").and_then(Value::as_str) {
            if resolved.kind != "VT_VARIANT" && resolved.kind != "VT_SAFEARRAY" {
                return Err(Error::invalid(
                    "$variant is only accepted for VARIANT/SAFEARRAY",
                ));
            }
            return self.explicit_variant(typed, value.get("value").unwrap_or(&Value::Null));
        }
        match resolved.kind.as_str() {
            "VT_VARIANT" => self.dynamic_input(value),
            "VT_BSTR" => value
                .as_str()
                .map(VARIANT::from)
                .ok_or_else(|| Error::invalid("Expected a BSTR string")),
            "VT_BOOL" => value
                .as_bool()
                .map(VARIANT::from)
                .ok_or_else(|| Error::invalid("Expected a boolean")),
            "VT_I4" | "VT_INT" => {
                signed(value, i32::MIN as i64, i32::MAX as i64).map(|v| VARIANT::from(v as i32))
            }
            "VT_I2" => {
                signed(value, i16::MIN as i64, i16::MAX as i64).map(|v| VARIANT::from(v as i16))
            }
            "VT_I1" => {
                signed(value, i8::MIN as i64, i8::MAX as i64).map(|v| VARIANT::from(v as i8))
            }
            "VT_UI4" | "VT_UINT" => {
                unsigned(value, u32::MAX as u64).map(|v| VARIANT::from(v as u32))
            }
            "VT_UI2" => unsigned(value, u16::MAX as u64).map(|v| VARIANT::from(v as u16)),
            "VT_UI1" => unsigned(value, u8::MAX as u64).map(|v| VARIANT::from(v as u8)),
            "VT_I8" => signed(value, i64::MIN, i64::MAX).map(VARIANT::from),
            "VT_UI8" => unsigned(value, u64::MAX).map(VARIANT::from),
            "VT_R4" => number(value).and_then(|v| {
                if v.abs() <= f32::MAX as f64 {
                    Ok(VARIANT::from(v as f32))
                } else {
                    Err(Error::invalid("FLOAT out of range"))
                }
            }),
            "VT_R8" => number(value).map(VARIANT::from),
            "VT_DISPATCH" | "VT_UNKNOWN" | "VT_USERDEFINED"
                if value.is_null() || value.as_i64() == Some(0) =>
            {
                empty_typed(&resolved)
            }
            "VT_SAFEARRAY" => Err(Error::unsupported(
                "Use {$variant: 'array', value: [...]} or {$variant: 'bytes', value: [...]} for input arrays",
            )),
            _ => Err(Error::unsupported(format!(
                "Unsupported input type: {}",
                resolved.kind
            ))),
        }
    }
    fn dynamic_input(&self, v: &Value) -> Result<VARIANT> {
        match v {
            Value::Null => Ok(null()),
            Value::Bool(b) => Ok((*b).into()),
            Value::String(s) => Ok(s.as_str().into()),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Ok(if let Ok(i) = i32::try_from(i) {
                        i.into()
                    } else {
                        i.into()
                    })
                } else if let Some(i) = n.as_u64() {
                    Ok(i.into())
                } else {
                    Ok(number(v)?.into())
                }
            }
            Value::Array(_) => self.explicit_variant("array", v),
            _ => Err(Error::invalid(
                "JSON object not convertible to VARIANT; use $object or $variant",
            )),
        }
    }
    fn explicit_variant(&self, kind: &str, v: &Value) -> Result<VARIANT> {
        match kind {
            "empty" => Ok(VARIANT::default()),
            "null" => Ok(null()),
            "missing" => Ok(missing()),
            "i2" => signed(v, i16::MIN as i64, i16::MAX as i64).map(|v| VARIANT::from(v as i16)),
            "i4" => signed(v, i32::MIN as i64, i32::MAX as i64).map(|v| VARIANT::from(v as i32)),
            "ui4" => unsigned(v, u32::MAX as u64).map(|v| VARIANT::from(v as u32)),
            "i8" => signed(v, i64::MIN, i64::MAX).map(VARIANT::from),
            "r8" => number(v).map(VARIANT::from),
            "bytes" | "array" => {
                let items = v
                    .as_array()
                    .ok_or_else(|| Error::invalid("Expected an array"))?;
                if items.len() > 1_000_000 {
                    return Err(Error::invalid("Array too large"));
                }
                let vt = if kind == "bytes" { VT_UI1 } else { VT_VARIANT };
                let psa = unsafe { SafeArrayCreateVector(vt, 0, items.len() as u32) };
                if psa.is_null() {
                    return Err(Error::new(
                        ErrorCode::AllocationFailed,
                        "SafeArrayCreateVector",
                    ));
                }
                let mut result = VARIANT::default();
                unsafe {
                    (*result.Anonymous.Anonymous).vt = VARENUM(VT_ARRAY.0 | vt.0);
                    (*result.Anonymous.Anonymous).Anonymous.parray = psa;
                }
                for (i, item) in items.iter().enumerate() {
                    let index = i as i32;
                    if kind == "bytes" {
                        let byte = unsigned(item, 255)? as u8;
                        unsafe {
                            SafeArrayPutElement(psa, &index, (&byte as *const u8).cast())?;
                        }
                    } else {
                        let value =
                            if item.get("$object").is_some() || item.get("$variant").is_some() {
                                self.input(item, &variant_type())?
                            } else {
                                self.dynamic_input(item)?
                            };
                        unsafe {
                            SafeArrayPutElement(psa, &index, (&value as *const VARIANT).cast())?;
                        }
                    }
                }
                Ok(result)
            }
            _ => Err(Error::unsupported(format!("Unknown $variant: {kind}"))),
        }
    }
    fn output(&mut self, v: &VARIANT, expected: Option<&Type>, depth: usize) -> Result<Value> {
        if depth > 16 {
            return Err(Error::new(
                ErrorCode::ResultTooDeep,
                "COM result exceeds depth 16",
            ));
        }
        if v.vt().0 & VT_BYREF.0 != 0 {
            let mut copied = VARIANT::default();
            unsafe {
                VariantCopyInd(&mut copied, v)?;
            }
            return self.output(&copied, expected, depth + 1);
        }
        if v.vt().0 & VT_ARRAY.0 != 0 {
            return self.array_output(v, depth);
        }
        unsafe {
            let d = &(*v.Anonymous.Anonymous).Anonymous;
            match v.vt() {
                VT_EMPTY | VT_NULL => Ok(Value::Null),
                VT_BSTR => Ok(json!(d.bstrVal.to_string())),
                VT_BOOL => Ok(json!(d.boolVal.0 != 0)),
                VT_I1 => Ok(json!(d.cVal)),
                VT_UI1 => Ok(json!(d.bVal)),
                VT_I2 => Ok(json!(d.iVal)),
                VT_UI2 => Ok(json!(d.uiVal)),
                VT_I4 | VT_INT => Ok(json!(d.lVal)),
                VT_UI4 | VT_UINT => Ok(json!(d.ulVal)),
                VT_I8 => Ok(json!(d.llVal)),
                VT_UI8 => Ok(json!(d.ullVal)),
                VT_R4 => finite(d.fltVal as f64),
                VT_R8 => finite(d.dblVal),
                VT_DATE => Ok(json!({"$variant":"date","value":d.date})),
                VT_ERROR => {
                    Ok(json!({"$variant":"error","hresult":format!("0x{:08X}",d.scode as u32)}))
                }
                VT_DISPATCH => {
                    if let Some(obj) = &*d.pdispVal {
                        self.store_result(obj.cast()?, expected)
                    } else {
                        Ok(Value::Null)
                    }
                }
                VT_UNKNOWN => {
                    if let Some(obj) = &*d.punkVal {
                        self.store_result(obj.clone(), expected)
                    } else {
                        Ok(Value::Null)
                    }
                }
                other => Err(Error::unsupported(format!(
                    "Result VARTYPE {} is not serializable",
                    other.0
                ))),
            }
        }
    }
    fn store_result(&mut self, obj: IUnknown, expected: Option<&Type>) -> Result<Value> {
        let mut t = expected;
        while let Some(e) = t.and_then(|t| t.element.as_deref()) {
            t = Some(e);
        }
        let interface = t
            .filter(|t| t.kind == "VT_USERDEFINED")
            .and_then(|t| Some(format!("{}.{}", t.library.as_ref()?, t.name.as_ref()?)));
        self.store(obj, interface)
    }
    fn validate_application(&self, obj: &IUnknown) -> Result<()> {
        let version = self.application_property(obj, self.com().app_version_get_op)?;
        let version = BSTR::try_from(&version)?.to_string();
        if !self.catalog.profile.accepts_runtime_version(&version) {
            return Err(Error::new(
                ErrorCode::VersionMismatch,
                format!(
                    "The session returned Control Expert {version}; {} is required",
                    self.catalog.profile.version
                ),
            ));
        }
        // An already managed application can have its read-only viewer open.
        // A new application must be demonstrably headless before acceptance.
        if !self.known_application(obj)? {
            self.require_headless(obj)?;
        }
        Ok(())
    }
    fn known_application(&self, obj: &IUnknown) -> Result<bool> {
        let app_interface = self.com().application_interface;
        let identity: IUnknown = obj.cast()?;
        for object in self
            .objects
            .values()
            .filter(|o| o.interface.as_deref() == Some(app_interface))
        {
            let known: IUnknown = object.value.cast()?;
            if known.as_raw() == identity.as_raw() {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn require_headless(&self, obj: &IUnknown) -> Result<()> {
        let visible = self.application_property(obj, self.com().app_is_visible_get_op)?;
        if visible.vt() != VT_I4 || i32::try_from(&visible)? != 0 {
            return Err(Error::new(
                ErrorCode::HeadlessRequired,
                "Control Expert returned a visible application or could not confirm IsVisible=0. That session is not adopted; start a headless application and use ce_viewer_open to observe it read-only.",
            ));
        }
        Ok(())
    }
    fn application_property(&self, obj: &IUnknown, id: &str) -> Result<VARIANT> {
        let app = query_dispatch(
            obj,
            &self
                .catalog
                .interface(self.com().application_interface)?
                .guid,
        )?;
        let op = self.catalog.operation(id)?;
        let mut version = VARIANT::default();
        unsafe {
            app.Invoke(
                op.dispid,
                &GUID::zeroed(),
                0,
                DISPATCH_PROPERTYGET,
                &DISPPARAMS::default(),
                Some(&mut version),
                None,
                None,
            )?;
        }
        Ok(version)
    }
    fn array_output(&mut self, v: &VARIANT, depth: usize) -> Result<Value> {
        let psa = unsafe { (*v.Anonymous.Anonymous).Anonymous.parray };
        if psa.is_null() {
            return Ok(json!([]));
        }
        let dims = unsafe { SafeArrayGetDim(psa) };
        if dims == 0 || dims > 4 {
            return Err(Error::unsupported(
                "SAFEARRAY with 1 to 4 dimensions are supported",
            ));
        }
        let mut bounds = Vec::new();
        let mut total = 1usize;
        for i in 1..=dims {
            let low = unsafe { SafeArrayGetLBound(psa, i)? };
            let high = unsafe { SafeArrayGetUBound(psa, i)? };
            total = total.saturating_mul((i64::from(high) - i64::from(low) + 1).max(0) as usize);
            bounds.push((low, high));
        }
        if total > 1_000_000 {
            return Err(Error::new(
                ErrorCode::ResultTooLarge,
                "SAFEARRAY exceeds 1,000,000 elements",
            ));
        }
        let vt = unsafe { SafeArrayGetVartype(psa) }.unwrap_or(VARENUM(v.vt().0 & 0x0fff));
        if !matches!(
            vt,
            VT_VARIANT
                | VT_BSTR
                | VT_BOOL
                | VT_I1
                | VT_UI1
                | VT_I2
                | VT_UI2
                | VT_I4
                | VT_UI4
                | VT_I8
                | VT_UI8
                | VT_INT
                | VT_UINT
                | VT_R4
                | VT_R8
                | VT_DATE
                | VT_ERROR
                | VT_UNKNOWN
                | VT_DISPATCH
        ) {
            return Err(Error::unsupported(format!(
                "SAFEARRAY with VARTYPE {} is not supported",
                vt.0
            )));
        }
        let mut indices = vec![0; dims as usize];
        let values = self.array_dimension(psa, vt, &bounds, &mut indices, 0, depth + 1)?;
        // Preserve nonzero lower bounds and multidimensional layout explicitly.
        if dims == 1 && bounds[0].0 == 0 {
            Ok(values)
        } else {
            Ok(
                json!({"$array":values,"bounds":bounds.iter().map(|(l,h)|json!({"lower":l,"upper":h})).collect::<Vec<_>>()}),
            )
        }
    }
    fn array_dimension(
        &mut self,
        psa: *mut SAFEARRAY,
        vt: VARENUM,
        bounds: &[(i32, i32)],
        indices: &mut [i32],
        dim: usize,
        depth: usize,
    ) -> Result<Value> {
        let mut values = Vec::new();
        for i in bounds[dim].0..=bounds[dim].1 {
            indices[dim] = i;
            if dim + 1 < bounds.len() {
                values.push(self.array_dimension(psa, vt, bounds, indices, dim + 1, depth)?);
            } else {
                let mut value = VARIANT::default();
                unsafe {
                    if vt == VT_VARIANT {
                        SafeArrayGetElement(
                            psa,
                            indices.as_ptr(),
                            (&mut value as *mut VARIANT).cast(),
                        )?;
                    } else {
                        (*value.Anonymous.Anonymous).vt = vt;
                        SafeArrayGetElement(
                            psa,
                            indices.as_ptr(),
                            (&mut (*value.Anonymous.Anonymous).Anonymous as *mut VARIANT_0_0_0)
                                .cast(),
                        )?;
                    }
                }
                values.push(self.output(&value, None, depth + 1)?);
            }
        }
        Ok(Value::Array(values))
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.release_handles(&self.handles_since(0));
    }
}

fn parse_guid(value: &str) -> Result<GUID> {
    GUID::try_from(value.trim_matches(['{', '}'])).map_err(|_| Error::invalid("Invalid GUID"))
}
fn first_parameter(op: &Operation) -> Result<&crate::catalog::Parameter> {
    op.parameters.first().ok_or_else(|| {
        Error::new(
            ErrorCode::InvalidCatalog,
            format!("{} has no parameters in the catalog", op.id),
        )
    })
}
fn query_dispatch(obj: &IUnknown, iid: &str) -> Result<IDispatch> {
    let guid = parse_guid(iid)?;
    let mut raw = ptr::null_mut();
    unsafe {
        obj.query(&guid, &mut raw).ok()?;
    }
    if raw.is_null() {
        return Err(Error::new(
            ErrorCode::NullInterface,
            "QueryInterface returned a null pointer",
        ));
    }
    // Called only for catalogued dual/dispatch interfaces: IDispatch is the
    // base vtable of the returned interface. Do not QueryInterface back to the
    // object's default IDispatch, which may hide the secondary members.
    Ok(unsafe { IDispatch::from_raw(raw) })
}
fn dispatch_variant(obj: IDispatch) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        (*v.Anonymous.Anonymous).vt = VT_DISPATCH;
        (*v.Anonymous.Anonymous).Anonymous.pdispVal = ManuallyDrop::new(Some(obj));
    }
    v
}
fn null() -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        (*v.Anonymous.Anonymous).vt = VT_NULL;
    }
    v
}
fn missing() -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        (*v.Anonymous.Anonymous).vt = VT_ERROR;
        (*v.Anonymous.Anonymous).Anonymous.scode = DISP_E_PARAMNOTFOUND.0;
    }
    v
}
fn variant_type() -> Type {
    Type {
        kind: "VT_VARIANT".into(),
        element: None,
        name: None,
        library: None,
        type_kind: None,
    }
}
fn signed(v: &Value, min: i64, max: i64) -> Result<i64> {
    v.as_i64()
        .filter(|n| *n >= min && *n <= max)
        .ok_or_else(|| Error::invalid(format!("Expected an integer between {min} and {max}")))
}
fn unsigned(v: &Value, max: u64) -> Result<u64> {
    v.as_u64()
        .filter(|n| *n <= max)
        .ok_or_else(|| Error::invalid(format!("Expected an integer between 0 and {max}")))
}
fn number(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| Error::invalid("Expected a finite number"))
}
fn finite(v: f64) -> Result<Value> {
    if v.is_finite() {
        Ok(json!(v))
    } else {
        Err(Error::unsupported("COM returned NaN or infinity"))
    }
}
fn empty_typed(t: &Type) -> Result<VARIANT> {
    let mut v = VARIANT::default();
    let vt = match t.kind.as_str() {
        "VT_PTR" | "VT_DISPATCH" => VT_DISPATCH,
        "VT_UNKNOWN" => VT_UNKNOWN,
        "VT_USERDEFINED" if t.type_kind.as_deref() == Some("TKIND_ENUM") => VT_I4,
        "VT_USERDEFINED" if t.type_kind.as_deref() == Some("TKIND_DISPATCH") => VT_DISPATCH,
        "VT_VARIANT" => return Ok(v),
        "VT_BSTR" => VT_BSTR,
        "VT_I2" => VT_I2,
        "VT_I4" | "VT_INT" => VT_I4,
        "VT_UI4" | "VT_UINT" => VT_UI4,
        "VT_BOOL" => VT_BOOL,
        "VT_R8" => VT_R8,
        "VT_R4" => VT_R4,
        _ => {
            return Err(Error::unsupported(format!(
                "Unsupported output type: {}",
                t.kind
            )));
        }
    };
    unsafe {
        (*v.Anonymous.Anonymous).vt = vt;
    }
    Ok(v)
}
fn by_ref(slot: &mut VARIANT, t: &Type) -> Result<VARIANT> {
    let mut v = VARIANT::default();
    unsafe {
        let d = &mut (*slot.Anonymous.Anonymous);
        if t.kind == "VT_VARIANT" {
            (*v.Anonymous.Anonymous).vt = VARENUM(VT_BYREF.0 | VT_VARIANT.0);
            (*v.Anonymous.Anonymous).Anonymous.pvarVal = slot;
        } else {
            (*v.Anonymous.Anonymous).vt = VARENUM(VT_BYREF.0 | d.vt.0);
            (*v.Anonymous.Anonymous).Anonymous.byref =
                (&mut d.Anonymous as *mut VARIANT_0_0_0).cast();
        }
    }
    Ok(v)
}
fn read_binary_version_required(path: &Path) -> Result<crate::versions::discovery::BinaryVersion> {
    crate::versions::discovery::read_binary_version(path).ok_or_else(|| {
        Error::new(
            ErrorCode::InstallationNotFound,
            format!("Could not read the version of {}", path.display()),
        )
    })
}

/// Resolves `HKCR\CLSID\{clsid}\LocalServer32` or `InprocServer32` (checking both
/// native and 32-bit WOW64 registry views) to the registered COM server binary path.
fn resolve_clsid_binary(clsid: &str) -> Option<(PathBuf, &'static str)> {
    let trimmed = clsid.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed.starts_with('{') && trimmed.ends_with('}') {
        trimmed.to_owned()
    } else {
        format!("{{{trimmed}}}")
    };
    for server_kind in ["LocalServer32", "InprocServer32"] {
        let subkey = format!("CLSID\\{normalized}\\{server_kind}");
        for flags in [KEY_READ, KEY_READ | KEY_WOW64_32KEY] {
            if let Some(raw) = query_hkcr_default_string(&subkey, flags)
                && let Some(path) = parse_com_server_path(&raw)
            {
                return Some((path, server_kind));
            }
        }
    }
    None
}

fn query_hkcr_default_string(
    subkey: &str,
    access: ::windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Option<String> {
    let wide_subkey: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let mut handle = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            PCWSTR(wide_subkey.as_ptr()),
            None,
            access,
            &mut handle,
        )
    };
    if status != ERROR_SUCCESS || handle.is_invalid() {
        return None;
    }
    struct KeyGuard(HKEY);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
    let _guard = KeyGuard(handle);

    let mut value_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            handle,
            PCWSTR::null(),
            None,
            Some(&mut value_type),
            None,
            Some(&mut byte_len),
        )
    };
    if status != ERROR_SUCCESS || byte_len == 0 {
        return None;
    }
    if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let mut actual_len = (buf.len() * 2) as u32;
    let status = unsafe {
        RegQueryValueExW(
            handle,
            PCWSTR::null(),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut actual_len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let utf16_len = (actual_len as usize) / 2;
    let slice = &buf[..utf16_len.min(buf.len())];
    let trimmed = slice
        .iter()
        .position(|&c| c == 0)
        .map_or(slice, |pos| &slice[..pos]);
    let raw = String::from_utf16_lossy(trimmed);
    let expanded = if value_type == REG_EXPAND_SZ {
        crate::versions::discovery::expand_env_vars(&raw)
    } else {
        raw
    };
    let s = expanded.trim().to_owned();
    if s.is_empty() { None } else { Some(s) }
}

/// Extracts the executable or DLL path from a `LocalServer32` or `InprocServer32` registry value,
/// handling quoted paths, unquoted paths with spaces, and trailing command-line switches.
fn parse_com_server_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let quoted = rest.split_once('"').map_or(rest, |(path, _)| path).trim();
        return (!quoted.is_empty()).then(|| PathBuf::from(quoted));
    }
    if Path::new(trimmed).is_file() {
        return Some(PathBuf::from(trimmed));
    }
    let lower = trimmed.to_ascii_lowercase();
    for ext in [".exe", ".dll", ".ocx", ".tlb"] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(ext) {
            let end = search_from + rel + ext.len();
            match trimmed.as_bytes().get(end) {
                None => return Some(PathBuf::from(trimmed)),
                Some(b) if b.is_ascii_whitespace() => {
                    return Some(PathBuf::from(trimmed[..end].trim()));
                }
                _ => search_from = end,
            }
        }
    }
    for flag in [" /", " -", "\t/", "\t-"] {
        if let Some((prefix, _)) = trimmed.split_once(flag) {
            let candidate = prefix.trim();
            if !candidate.is_empty() {
                return Some(PathBuf::from(candidate));
            }
        }
    }
    Some(PathBuf::from(trimmed))
}

fn parse_typelib_version(version: &str) -> Option<(u16, u16)> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse::<u16>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u16>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor))
}

fn verify_registered_typelib(
    library: &str,
    guid_str: &str,
    version_str: &str,
) -> (Value, Option<String>) {
    let Ok(expected_guid) = parse_guid(guid_str) else {
        let warning = format!("Catalog TypeLib {library} has invalid GUID {guid_str:?}.");
        return (
            json!({
                "library": library,
                "expected_guid": guid_str,
                "expected_version": version_str,
                "loaded": false,
                "matches": false,
                "error": "invalid_guid",
            }),
            Some(warning),
        );
    };
    let Some((major, minor)) = parse_typelib_version(version_str) else {
        let warning = format!("Catalog TypeLib {library} has invalid version {version_str:?}.");
        return (
            json!({
                "library": library,
                "expected_guid": guid_str,
                "expected_version": version_str,
                "loaded": false,
                "matches": false,
                "error": "invalid_version",
            }),
            Some(warning),
        );
    };
    match unsafe { LoadRegTypeLib(&expected_guid, major, minor, 0) } {
        Ok(typelib) => unsafe {
            match typelib.GetLibAttr() {
                Ok(attr_ptr) if !attr_ptr.is_null() => {
                    let loaded_guid = (*attr_ptr).guid;
                    let loaded_major = (*attr_ptr).wMajorVerNum;
                    let loaded_minor = (*attr_ptr).wMinorVerNum;
                    typelib.ReleaseTLibAttr(attr_ptr);
                    let loaded_version = format!("{loaded_major}.{loaded_minor}");
                    let matches = loaded_guid == expected_guid
                        && loaded_major == major
                        && loaded_minor == minor;
                    let warning = (!matches).then(|| {
                        format!(
                            "Registered TypeLib {library} loaded version {loaded_version} (expected {version_str})."
                        )
                    });
                    (
                        json!({
                            "library": library,
                            "expected_guid": guid_str,
                            "expected_version": version_str,
                            "loaded": true,
                            "loaded_version": loaded_version,
                            "matches": matches,
                        }),
                        warning,
                    )
                }
                Ok(_) => {
                    let warning = format!("Registered TypeLib {library} returned null TLIBATTR.");
                    (
                        json!({
                            "library": library,
                            "expected_guid": guid_str,
                            "expected_version": version_str,
                            "loaded": true,
                            "matches": false,
                            "error": "null_tlibattr",
                        }),
                        Some(warning),
                    )
                }
                Err(err) => {
                    let hresult = format!("0x{:08X}", err.code().0 as u32);
                    let warning = format!(
                        "Registered TypeLib {library} GetLibAttr failed ({hresult}): {}",
                        err.message()
                    );
                    (
                        json!({
                            "library": library,
                            "expected_guid": guid_str,
                            "expected_version": version_str,
                            "loaded": true,
                            "matches": false,
                            "hresult": hresult,
                            "error": err.message(),
                        }),
                        Some(warning),
                    )
                }
            }
        },
        Err(err) => {
            let hresult = format!("0x{:08X}", err.code().0 as u32);
            let warning = format!(
                "LoadRegTypeLib failed for {library} ({guid_str} v{version_str}, {hresult}): {}",
                err.message()
            );
            (
                json!({
                    "library": library,
                    "expected_guid": guid_str,
                    "expected_version": version_str,
                    "loaded": false,
                    "matches": false,
                    "hresult": hresult,
                    "error": err.message(),
                }),
                Some(warning),
            )
        }
    }
}

#[cfg(test)]
mod probe_unit_tests {
    use super::*;

    #[test]
    fn parse_com_server_path_handles_quotes_spaces_and_switches() {
        assert_eq!(
            parse_com_server_path(
                r#"C:\PROGRA~2\COMMON~1\SCHNEI~1\COMMON~1\PSBROKER\psbroker.exe"#
            ),
            Some(PathBuf::from(
                r#"C:\PROGRA~2\COMMON~1\SCHNEI~1\COMMON~1\PSBROKER\psbroker.exe"#
            ))
        );
        assert_eq!(
            parse_com_server_path(
                r#"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1\pserver.dll"#
            ),
            Some(PathBuf::from(
                r#"C:\Program Files (x86)\Schneider Electric\Control Expert 15.1\pserver.dll"#
            ))
        );
        assert_eq!(
            parse_com_server_path(
                r#""C:\Program Files (x86)\Schneider Electric\psbroker.exe" /Automation"#
            ),
            Some(PathBuf::from(
                r#"C:\Program Files (x86)\Schneider Electric\psbroker.exe"#
            ))
        );
        assert_eq!(
            parse_com_server_path(r#"C:\Program Files\Schneider Electric\psbroker.exe /Embedding"#),
            Some(PathBuf::from(
                r#"C:\Program Files\Schneider Electric\psbroker.exe"#
            ))
        );
        assert_eq!(parse_com_server_path("   "), None);
    }

    #[test]
    fn parse_typelib_version_parses_major_minor() {
        assert_eq!(parse_typelib_version("1.0"), Some((1, 0)));
        assert_eq!(parse_typelib_version("2.15"), Some((2, 15)));
        assert_eq!(parse_typelib_version("3"), Some((3, 0)));
        assert_eq!(parse_typelib_version("1.0.0"), None);
        assert_eq!(parse_typelib_version("abc"), None);
    }
}
