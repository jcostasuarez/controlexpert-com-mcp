//! Only plain Rust/JSON values cross this boundary. COM objects stay on the STA.
//!
//! Resilience model:
//! - Every COM operation runs on a dedicated STA worker thread. A watchdog
//!   thread enforces `CE_COM_TIMEOUT`: past the deadline it asks the backend to
//!   cancel the outgoing call (`CoCancelCall` on Windows). If the call still
//!   has not returned after a grace period, the worker is marked wedged and
//!   abandoned: its queued requests fail fast with `runtime_wedged`, the hung
//!   caller gets `com_timeout`, and a fresh worker (new handle nonce) serves
//!   new requests.
//! - A panic inside an operation is caught on the worker and reported as
//!   `internal_error`; the STA loop keeps running. A worker thread that dies
//!   anyway is respawned on the next request.
//! - `shutdown` is bounded by a deadline so the process can always exit.
use crate::{
    catalog::{Catalog, Operation},
    error::{Error, ErrorCode, Result},
    policy::ExecutionPolicy,
};
use diagnostics::{Trace, emit};
use serde_json::{Value, json};
use std::{
    any::Any,
    collections::BTreeMap,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{oneshot, watch};
mod diagnostics;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

/// Seconds a single COM operation may run before it is cancelled. `0`
/// disables the watchdog.
pub const ENV_COM_TIMEOUT: &str = "CE_COM_TIMEOUT";
/// Seconds `shutdown` waits for the COM worker before giving up.
pub const ENV_SHUTDOWN_TIMEOUT: &str = "CE_SHUTDOWN_TIMEOUT";
const DEFAULT_COM_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(10);
const SHUTDOWN_MARGIN: Duration = Duration::from_secs(5);
const DEFAULT_SHUTDOWN_WITHOUT_WATCHDOG: Duration = Duration::from_secs(30);

pub enum Action {
    Probe,
    SessionStart {
        file_path: Option<String>,
    },
    ViewerOpen {
        handle: String,
    },
    Create {
        class_id: String,
    },
    Call {
        handle: String,
        operation: Box<Operation>,
        arguments: BTreeMap<String, Value>,
    },
    Query {
        handle: String,
        interface: String,
    },
    Release {
        handle: String,
    },
    Objects,
    Reset,
}
impl Action {
    fn label(&self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::SessionStart { .. } => "session_start",
            Self::ViewerOpen { .. } => "viewer_open",
            Self::Create { .. } => "object_create",
            Self::Call { .. } => "api_call",
            Self::Query { .. } => "object_query",
            Self::Release { .. } => "object_release",
            Self::Objects => "objects",
            Self::Reset => "reset",
        }
    }
}

/// Poison-tolerant lock: a panic elsewhere must not cascade into the runtime.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn parse_seconds(raw: &str) -> Option<Duration> {
    raw.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .and_then(|s| Duration::try_from_secs_f64(s).ok())
}
fn env_seconds(name: &str) -> Option<Duration> {
    std::env::var(name).ok().as_deref().and_then(parse_seconds)
}

#[derive(Clone, Copy, Debug)]
struct Options {
    slow_call_after: Duration,
    /// None disables the watchdog.
    com_timeout: Option<Duration>,
    cancel_grace: Duration,
    shutdown_timeout: Duration,
}
impl Options {
    fn new(slow_call_after: Duration, com_timeout: Option<Duration>) -> Self {
        let cancel_grace = DEFAULT_CANCEL_GRACE;
        Self {
            slow_call_after,
            com_timeout,
            cancel_grace,
            shutdown_timeout: Self::derived_shutdown(com_timeout, cancel_grace),
        }
    }
    fn derived_shutdown(com_timeout: Option<Duration>, grace: Duration) -> Duration {
        com_timeout.map_or(DEFAULT_SHUTDOWN_WITHOUT_WATCHDOG, |t| {
            t.saturating_add(grace).saturating_add(SHUTDOWN_MARGIN)
        })
    }
    fn from_values(
        slow_call_after: Duration,
        com_timeout: Option<Duration>,
        shutdown: Option<Duration>,
    ) -> Self {
        let com_timeout = match com_timeout {
            Some(t) if t.is_zero() => None,
            Some(t) => Some(t),
            None => Some(DEFAULT_COM_TIMEOUT),
        };
        let mut options = Self::new(slow_call_after, com_timeout);
        if let Some(shutdown) = shutdown.filter(|d| !d.is_zero()) {
            options.shutdown_timeout = shutdown;
        }
        options
    }
    fn from_env(slow_call_after: Duration) -> Self {
        Self::from_values(
            slow_call_after,
            env_seconds(ENV_COM_TIMEOUT),
            env_seconds(ENV_SHUTDOWN_TIMEOUT),
        )
    }
    fn watchdog_tick(&self) -> Duration {
        let shortest = self
            .com_timeout
            .unwrap_or(Duration::MAX)
            .min(self.cancel_grace);
        (shortest / 4).clamp(Duration::from_millis(5), Duration::from_millis(250))
    }
}

/// A caller can disappear while its result is still in the oneshot. Undisclosed
/// handles must then return to the STA; never release COM on the async thread.
struct Delivery {
    result: Option<Result<Value>>,
    handles: Vec<String>,
    cleanup: mpsc::Sender<Vec<String>>,
}
impl Delivery {
    fn accept(mut self) -> Result<Value> {
        self.handles.clear();
        self.result
            .take()
            .unwrap_or_else(|| Err(Error::new(ErrorCode::InternalError, "Result already taken")))
    }
}
impl Drop for Delivery {
    fn drop(&mut self) {
        if !self.handles.is_empty() {
            let _ = self.cleanup.send(std::mem::take(&mut self.handles));
        }
    }
}
struct Request {
    action: Action,
    trace: Arc<Trace>,
    reply: oneshot::Sender<Delivery>,
}

/// Cancels the COM call currently running on the worker; callable from any
/// thread. Returns whether a cancellation request was delivered.
type Canceller = Arc<dyn Fn() -> bool + Send + Sync>;
type Factory = Arc<dyn Fn() -> Result<Box<dyn Backend>> + Send + Sync>;

struct Active {
    trace: Arc<Trace>,
    started: Instant,
    cancel_requested: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkerState {
    Running,
    Stopped,
    Panicked,
}
/// State shared between one STA worker thread and the async side.
struct WorkerShared {
    generation: u64,
    /// Queued requests are answered with an error instead of being executed.
    closing: AtomicBool,
    queued: AtomicUsize,
    application_ready: AtomicBool,
    active: Mutex<Option<Active>>,
    canceller: Mutex<Option<Canceller>>,
    /// Some(operation id) once the watchdog abandoned this worker.
    abandoned: watch::Sender<Option<u64>>,
    state: watch::Sender<WorkerState>,
}
impl WorkerShared {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            closing: AtomicBool::new(false),
            queued: AtomicUsize::new(0),
            application_ready: AtomicBool::new(false),
            active: Mutex::new(None),
            canceller: Mutex::new(None),
            abandoned: watch::Sender::new(None),
            state: watch::Sender::new(WorkerState::Running),
        }
    }
    fn running(&self) -> bool {
        *self.state.borrow() == WorkerState::Running
    }
}
struct Current {
    shared: Arc<WorkerShared>,
    /// None once shutdown started or the worker was abandoned.
    tx: Option<mpsc::SyncSender<Request>>,
    cleanup: mpsc::Sender<Vec<String>>,
}
struct Inner {
    current: Mutex<Current>,
    factory: Factory,
    options: Options,
    closing: AtomicBool,
    /// Set when shutdown starts: no new exclusive workflow may begin.
    draining: AtomicBool,
    next_id: AtomicU64,
    generations: AtomicU64,
    wedged_workers: AtomicU64,
    last_wedge: Mutex<Option<Value>>,
    /// Ordinary operations share it; an exclusive workflow holds it alone.
    exclusive: tokio::sync::RwLock<()>,
    /// Held for the whole exclusive workflow; shutdown waits for it.
    workflow: tokio::sync::Mutex<()>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        // Fallback for library callers. The executable awaits shutdown() too,
        // keeping the process alive until the STA has released COM references.
        self.closing.store(true, Ordering::SeqCst);
        let current = self
            .current
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        current.shared.closing.store(true, Ordering::SeqCst);
        current.tx.take();
    }
}
#[derive(Clone)]
pub struct Runtime {
    inner: Arc<Inner>,
    policy: ExecutionPolicy,
}

tokio::task_local! {
    /// Identifies the runtime whose exclusive workflow the current task runs.
    static EXCLUSIVE_OWNER: usize;
}

/// Created and dropped on the worker. The backend need not be Send.
trait Backend {
    fn run(&mut self, action: Action, trace: &Trace) -> Result<Value>;
    fn checkpoint(&self) -> u64;
    fn handles_since(&self, checkpoint: u64) -> Vec<String>;
    fn release_handles(&mut self, handles: &[String]) -> usize;
    fn application_ready(&self) -> bool {
        false
    }
    fn pump(&self) {}
    /// Called once on the worker after creation.
    fn canceller(&self) -> Option<Canceller> {
        None
    }
}
#[cfg(windows)]
struct WindowsBackend {
    state: windows::State,
    // Struct fields drop in declaration order: objects before CoUninitialize.
    apartment: windows::Apartment,
}
#[cfg(windows)]
impl Backend for WindowsBackend {
    fn run(&mut self, action: Action, trace: &Trace) -> Result<Value> {
        self.state.run(action, trace)
    }
    fn checkpoint(&self) -> u64 {
        self.state.checkpoint()
    }
    fn handles_since(&self, checkpoint: u64) -> Vec<String> {
        self.state.handles_since(checkpoint)
    }
    fn release_handles(&mut self, handles: &[String]) -> usize {
        self.state.release_handles(handles)
    }
    fn pump(&self) {
        windows::pump_messages();
    }
    fn application_ready(&self) -> bool {
        self.state.application_ready()
    }
    fn canceller(&self) -> Option<Canceller> {
        Some(self.apartment.canceller())
    }
}
#[cfg(not(windows))]
struct UnsupportedBackend;
#[cfg(not(windows))]
impl Backend for UnsupportedBackend {
    fn run(&mut self, _: Action, _: &Trace) -> Result<Value> {
        Err(Error::new(
            ErrorCode::UnsupportedPlatform,
            "COM automation requires Windows; the catalog works on every platform.",
        ))
    }
    fn checkpoint(&self) -> u64 {
        0
    }
    fn handles_since(&self, _: u64) -> Vec<String> {
        Vec::new()
    }
    fn release_handles(&mut self, _: &[String]) -> usize {
        0
    }
}

impl Runtime {
    pub fn start(catalog: Arc<Catalog>) -> Result<Self> {
        Self::start_with_options(catalog, Duration::from_secs(10))
    }
    /// Reads `CE_COM_TIMEOUT` and `CE_SHUTDOWN_TIMEOUT` from the environment.
    pub fn start_with_options(catalog: Arc<Catalog>, slow_call_after: Duration) -> Result<Self> {
        Self::start_configured(catalog, Options::from_env(slow_call_after))
    }
    fn start_configured(catalog: Arc<Catalog>, options: Options) -> Result<Self> {
        let policy = ExecutionPolicy::from_env();
        #[cfg(windows)]
        {
            let mut runtime = Self::start_worker(
                move || {
                    let apartment = windows::Apartment::initialize()?;
                    Ok(WindowsBackend {
                        state: windows::State::with_policy(catalog.clone(), policy),
                        apartment,
                    })
                },
                options,
            )?;
            runtime.policy = policy;
            Ok(runtime)
        }
        #[cfg(not(windows))]
        {
            let _ = catalog;
            let mut runtime = Self::start_worker(|| Ok(UnsupportedBackend), options)?;
            runtime.policy = policy;
            Ok(runtime)
        }
    }
    /// The factory runs on each (re)spawned worker thread.
    fn start_worker<B: Backend + 'static>(
        factory: impl Fn() -> Result<B> + Send + Sync + 'static,
        options: Options,
    ) -> Result<Self> {
        if options.slow_call_after.is_zero() {
            return Err(Error::invalid("slow_call_after must be greater than zero"));
        }
        let factory: Factory =
            Arc::new(move || factory().map(|backend| Box::new(backend) as Box<dyn Backend>));
        let current = spawn_worker(&factory, 1, options.com_timeout)?;
        let inner = Arc::new(Inner {
            current: Mutex::new(current),
            factory,
            options,
            closing: AtomicBool::new(false),
            draining: AtomicBool::new(false),
            next_id: AtomicU64::new(0),
            generations: AtomicU64::new(1),
            wedged_workers: AtomicU64::new(0),
            last_wedge: Mutex::new(None),
            exclusive: tokio::sync::RwLock::new(()),
            workflow: tokio::sync::Mutex::new(()),
        });
        if options.com_timeout.is_some() {
            spawn_watchdog(Arc::downgrade(&inner), options.watchdog_tick())?;
        }
        Ok(Self {
            policy: ExecutionPolicy::default(),
            inner,
        })
    }
    fn submit(
        &self,
        action: Action,
    ) -> Result<(oneshot::Receiver<Delivery>, Arc<Trace>, Arc<WorkerShared>)> {
        let mut current = lock(&self.inner.current);
        if self.inner.closing.load(Ordering::SeqCst) {
            return Err(closing_error());
        }
        self.inner.ensure_worker(&mut current)?;
        let sender = current.tx.as_ref().ok_or_else(closing_error)?;
        let api_id = match &action {
            Action::Call { operation, .. } => Some(operation.id.clone()),
            _ => None,
        };
        let trace = Arc::new(Trace::new(
            self.inner.next_id.fetch_add(1, Ordering::Relaxed) + 1,
            action.label(),
            api_id,
        ));
        let (reply, rx) = oneshot::channel();
        current.shared.queued.fetch_add(1, Ordering::SeqCst);
        if let Err(error) = sender.try_send(Request {
            action,
            trace: trace.clone(),
            reply,
        }) {
            current.shared.queued.fetch_sub(1, Ordering::SeqCst);
            return Err(Error::new(
                ErrorCode::RuntimeUnavailable,
                format!("Could not queue the operation: {error}"),
            ));
        }
        Ok((rx, trace, current.shared.clone()))
    }
    pub async fn execute(&self, action: Action) -> Result<Value> {
        let _ordinary = self.ordinary_access().await;
        let (mut rx, trace, worker) = self.submit(action)?;
        let mut abandoned = worker.abandoned.subscribe();
        loop {
            tokio::select! {
                biased;
                result = &mut rx => return result.map_err(|_| Error::new(ErrorCode::RuntimeUnavailable, "The COM thread ended before answering"))?.accept(),
                _ = abandoned.wait_for(Option::is_some) => return Err(self.inner.wedged_error(&worker, &trace)),
                _ = tokio::time::sleep(self.inner.options.slow_call_after) => trace.event("operation_waiting"),
            }
        }
    }
    fn owner_key(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }
    fn in_exclusive_scope(&self) -> bool {
        let key = self.owner_key();
        EXCLUSIVE_OWNER
            .try_with(|owner| *owner == key)
            .unwrap_or(false)
    }
    async fn ordinary_access(&self) -> Option<tokio::sync::RwLockReadGuard<'_, ()>> {
        if self.in_exclusive_scope() {
            None
        } else {
            Some(self.inner.exclusive.read().await)
        }
    }
    /// Runs a multi-step COM workflow (for example delete → import → restore)
    /// without interleaving: operations from other tasks wait until it ends,
    /// and `shutdown` waits (bounded) for it before closing the runtime.
    /// Operations issued by the workflow itself, on the same task, proceed.
    pub async fn exclusive<T>(&self, workflow: impl Future<Output = Result<T>>) -> Result<T> {
        if self.in_exclusive_scope() {
            return workflow.await;
        }
        let _gate = self.inner.workflow.lock().await;
        if self.inner.draining.load(Ordering::SeqCst) || self.inner.closing.load(Ordering::SeqCst) {
            return Err(closing_error());
        }
        let _write = self.inner.exclusive.write().await;
        EXCLUSIVE_OWNER.scope(self.owner_key(), workflow).await
    }
    /// Queues handles for release on the STA without awaiting; safe to call
    /// from `Drop`. Unknown or already released handles are ignored.
    pub fn release_detached(&self, handles: Vec<String>) {
        if handles.is_empty() {
            return;
        }
        let _ = lock(&self.inner.current).cleanup.send(handles);
    }
    /// Upper bound of `shutdown` (configurable with `CE_SHUTDOWN_TIMEOUT`).
    pub fn shutdown_timeout(&self) -> Duration {
        self.inner.options.shutdown_timeout
    }
    #[cfg(test)]
    pub(crate) fn start_mock(
        handler: impl Fn(Action) -> Result<Value> + Send + Sync + 'static,
    ) -> Self {
        struct MockBackend {
            handler: Arc<dyn Fn(Action) -> Result<Value> + Send + Sync>,
            next_id: u64,
            objects: BTreeMap<String, u64>,
        }
        impl Backend for MockBackend {
            fn run(&mut self, action: Action, _trace: &Trace) -> Result<Value> {
                match action {
                    Action::Release { ref handle } => {
                        self.objects.remove(handle);
                        (self.handler)(action)
                    }
                    other => {
                        let out = (self.handler)(other)?;
                        let mut found = Vec::new();
                        collect_objects(&out, &mut found);
                        for h in found {
                            if !self.objects.contains_key(&h) {
                                self.next_id += 1;
                                self.objects.insert(h, self.next_id);
                            }
                        }
                        Ok(out)
                    }
                }
            }
            fn checkpoint(&self) -> u64 {
                self.next_id
            }
            fn handles_since(&self, checkpoint: u64) -> Vec<String> {
                self.objects
                    .iter()
                    .filter(|(_, serial)| **serial > checkpoint)
                    .map(|(h, _)| h.clone())
                    .collect()
            }
            fn release_handles(&mut self, handles: &[String]) -> usize {
                let mut count = 0;
                for h in handles {
                    if self.objects.remove(h).is_some() {
                        count += 1;
                        let _ = (self.handler)(Action::Release { handle: h.clone() });
                    }
                }
                count
            }
        }
        let handler: Arc<dyn Fn(Action) -> Result<Value> + Send + Sync> = Arc::new(handler);
        Self::start_worker(
            move || {
                Ok(MockBackend {
                    handler: handler.clone(),
                    next_id: 0,
                    objects: BTreeMap::new(),
                })
            },
            Options::new(Duration::from_millis(50), None),
        )
        .unwrap()
    }
    /// No STA roundtrip: remains available while a COM call is blocked.
    pub fn execution_policy(&self) -> Value {
        self.policy.snapshot()
    }
    pub fn operation_policy(&self, operation: &Operation) -> Value {
        self.policy.describe(operation)
    }
    pub fn status(&self) -> Value {
        let inner = &self.inner;
        let current = lock(&inner.current);
        let shared = &current.shared;
        let running = shared.running();
        let active = lock(&shared.active).as_ref().map(|active| {
            let mut snapshot = active.trace.snapshot();
            snapshot["cancel_requested"] = json!(active.cancel_requested);
            snapshot
        });
        json!({
            "accepting_requests": !inner.closing.load(Ordering::SeqCst) && running,
            "worker_running": running,
            "worker_generation": shared.generation,
            "application_ready": running && shared.application_ready.load(Ordering::SeqCst),
            "queued_operations": if running { shared.queued.load(Ordering::SeqCst) } else { 0 },
            "active_operation": active,
            "slow_call_after_ms": inner.options.slow_call_after.as_millis(),
            "com_timeout_ms": inner.options.com_timeout.map(|t| t.as_millis()),
            "cancel_grace_ms": inner.options.cancel_grace.as_millis(),
            "shutdown_timeout_ms": inner.options.shutdown_timeout.as_millis(),
            "wedged_workers": inner.wedged_workers.load(Ordering::SeqCst),
            "last_wedge": lock(&inner.last_wedge).clone(),
            "note": "application_ready means a validated and retained IApplication reference, not a continuous liveness check. A COM call that exceeds CE_COM_TIMEOUT is cancelled; if it ignores cancellation the COM thread is abandoned, all handles become invalid and a new session is required."
        })
    }
    /// Reject new work, skip queued requests, finish the active call, release
    /// references on the STA and wait for the worker, at most
    /// `shutdown_timeout`. A running exclusive workflow may finish first.
    pub async fn shutdown(&self) -> Result<()> {
        let inner = &self.inner;
        let deadline = tokio::time::Instant::now() + inner.options.shutdown_timeout;
        inner.draining.store(true, Ordering::SeqCst);
        let gate = tokio::time::timeout_at(deadline, inner.workflow.lock())
            .await
            .ok();
        if gate.is_none() {
            emit("runtime_shutdown_workflow_timeout", self.status());
        }
        let worker = {
            let mut current = lock(&inner.current);
            inner.closing.store(true, Ordering::SeqCst);
            current.shared.closing.store(true, Ordering::SeqCst);
            let first = current.tx.take().is_some();
            let worker = current.shared.clone();
            drop(current);
            if first {
                emit("runtime_shutdown_started", self.status());
            }
            worker
        };
        drop(gate);
        let mut state = worker.state.subscribe();
        let mut abandoned = worker.abandoned.subscribe();
        loop {
            tokio::select! {
                biased;
                stopped = state.wait_for(|s| *s != WorkerState::Running) => {
                    let stopped = stopped.map(|s| *s);
                    let outcome = match stopped {
                        Ok(WorkerState::Panicked) => Err(Error::new(ErrorCode::RuntimeShutdownFailed, "The COM thread panicked")),
                        _ => Ok(()),
                    };
                    emit("runtime_shutdown_finished", self.status());
                    return outcome;
                }
                _ = abandoned.wait_for(Option::is_some) => {
                    return Err(Error::new(
                        ErrorCode::RuntimeShutdownFailed,
                        "The COM thread is blocked in a call that ignored cancellation and was abandoned; Control Expert may have to be closed manually.",
                    ));
                }
                _ = tokio::time::sleep_until(deadline) => {
                    emit("runtime_shutdown_timeout", self.status());
                    return Err(Error::new(
                        ErrorCode::RuntimeShutdownTimeout,
                        format!(
                            "The COM thread did not stop within {} ms ({ENV_SHUTDOWN_TIMEOUT}); exiting without waiting for it.",
                            inner.options.shutdown_timeout.as_millis()
                        ),
                    ));
                }
                _ = tokio::time::sleep(inner.options.slow_call_after) => emit("runtime_shutdown_waiting", self.status()),
            }
        }
    }
}
/// Collects every `$object` handle in a COM result, at any depth: `return`,
/// `outputs`, arrays and nested objects.
pub(crate) fn collect_objects(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(handle)) = map.get("$object") {
                found.push(handle.clone());
            }
            for (key, nested) in map {
                if key != "$object" {
                    collect_objects(nested, found);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_objects(item, found);
            }
        }
        _ => {}
    }
}

fn closing_error() -> Error {
    Error::new(
        ErrorCode::RuntimeShuttingDown,
        "The runtime is shutting down; it accepts no new operations",
    )
}
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
const NEW_SESSION_HINT: &str = "All previous COM handles are invalid: start a new session with ce_session_start. Control Expert may still be blocked (for example by a modal dialog); close it manually if needed.";

impl Inner {
    /// Respawns the worker if its thread died or it was abandoned without a
    /// successor.
    fn ensure_worker(&self, current: &mut Current) -> Result<()> {
        if current.tx.is_some() && current.shared.running() {
            return Ok(());
        }
        let previous = current.shared.clone();
        previous.closing.store(true, Ordering::SeqCst);
        current.tx.take();
        let generation = self.generations.fetch_add(1, Ordering::SeqCst) + 1;
        *current = spawn_worker(&self.factory, generation, self.options.com_timeout)?;
        emit(
            "com_worker_respawned",
            json!({"previous_generation":previous.generation,"previous_state":format!("{:?}", *previous.state.borrow()),"worker_generation":generation}),
        );
        Ok(())
    }
    /// One watchdog pass. Returns false when the watchdog should stop.
    fn watchdog_tick(&self) -> bool {
        let Some(timeout) = self.options.com_timeout else {
            return false;
        };
        let shared = lock(&self.current).shared.clone();
        if self.closing.load(Ordering::SeqCst) && !shared.running() {
            return false;
        }
        let (trace, elapsed, send_cancel) = {
            let mut active = lock(&shared.active);
            let Some(active) = active.as_mut() else {
                return true;
            };
            let elapsed = active.started.elapsed();
            let send_cancel = elapsed >= timeout && !active.cancel_requested;
            if send_cancel {
                active.cancel_requested = true;
            }
            (active.trace.clone(), elapsed, send_cancel)
        };
        if send_cancel {
            // Never call the canceller while holding `active`: it may unblock
            // the worker, which then needs that lock.
            let canceller = lock(&shared.canceller).clone();
            let delivered = canceller
                .map(|cancel| catch_unwind(AssertUnwindSafe(|| cancel())).unwrap_or(false))
                .unwrap_or(false);
            let mut fields = trace.snapshot();
            fields["timeout_ms"] = json!(timeout.as_millis());
            fields["cancel_delivered"] = json!(delivered);
            emit("com_call_cancel_requested", fields);
        }
        if elapsed >= timeout.saturating_add(self.options.cancel_grace) {
            self.abandon(&shared, &trace);
        }
        true
    }
    /// Gives up on a worker stuck in a COM call that ignored cancellation.
    fn abandon(&self, shared: &Arc<WorkerShared>, trace: &Trace) {
        let mut current = lock(&self.current);
        if !Arc::ptr_eq(&current.shared, shared) {
            return;
        }
        shared.closing.store(true, Ordering::SeqCst);
        let wedge = json!({
            "operation": trace.snapshot(),
            "worker_generation": shared.generation,
            "abandoned_at_ms": now_ms(),
            "com_timeout_ms": self.options.com_timeout.map(|t| t.as_millis()),
            "cancel_grace_ms": self.options.cancel_grace.as_millis(),
        });
        self.wedged_workers.fetch_add(1, Ordering::SeqCst);
        *lock(&self.last_wedge) = Some(wedge.clone());
        // The old thread leaves its loop once the call returns, if ever.
        current.tx.take();
        if !self.closing.load(Ordering::SeqCst) {
            let generation = self.generations.fetch_add(1, Ordering::SeqCst) + 1;
            match spawn_worker(&self.factory, generation, self.options.com_timeout) {
                Ok(fresh) => *current = fresh,
                Err(error) => emit("com_worker_respawn_failed", json!({"error":error})),
            }
        }
        drop(current);
        shared.abandoned.send_replace(Some(trace.id));
        emit("runtime_wedged", wedge);
    }
    fn wedged_error(&self, worker: &WorkerShared, trace: &Trace) -> Error {
        let hung = *worker.abandoned.borrow() == Some(trace.id);
        let timeout = self.options.com_timeout.unwrap_or_default();
        let (code, message) = if hung {
            (
                ErrorCode::ComTimeout,
                format!(
                    "The COM call did not return within {ENV_COM_TIMEOUT}={}s and ignored cancellation for another {}s. Its COM thread was abandoned and a fresh one started.",
                    timeout.as_secs_f64(),
                    self.options.cancel_grace.as_secs_f64()
                ),
            )
        } else {
            (
                ErrorCode::RuntimeWedged,
                "This operation was queued behind a COM call that hung and never ran. The blocked COM thread was abandoned and a fresh one started.".to_owned(),
            )
        };
        let mut error = Error::new(code, message).with_hint(NEW_SESSION_HINT);
        error.details = Some(json!({
            "operation": trace.snapshot(),
            "worker_generation": worker.generation,
            "executed": hung,
            "handles_invalidated": true,
            "required_tool": "ce_session_start",
        }));
        error
    }
}

fn spawn_worker(
    factory: &Factory,
    generation: u64,
    com_timeout: Option<Duration>,
) -> Result<Current> {
    let (tx, rx) = mpsc::sync_channel::<Request>(128);
    let (cleanup_tx, cleanup_rx) = mpsc::channel();
    let shared = Arc::new(WorkerShared::new(generation));
    let worker_shared = shared.clone();
    let worker_factory = factory.clone();
    let worker_cleanup = cleanup_tx.clone();
    std::thread::Builder::new()
        .name("control-expert-sta".into())
        .spawn(move || {
            worker_loop(
                worker_factory,
                rx,
                worker_cleanup,
                cleanup_rx,
                worker_shared,
                com_timeout,
            )
        })
        .map_err(|e| Error::new(ErrorCode::RuntimeStartFailed, e.to_string()))?;
    Ok(Current {
        shared,
        tx: Some(tx),
        cleanup: cleanup_tx,
    })
}
fn spawn_watchdog(inner: Weak<Inner>, tick: Duration) -> Result<()> {
    std::thread::Builder::new()
        .name("control-expert-watchdog".into())
        .spawn(move || {
            loop {
                std::thread::sleep(tick);
                let Some(inner) = inner.upgrade() else {
                    break;
                };
                if !inner.watchdog_tick() {
                    break;
                }
            }
        })
        .map(|_| ())
        .map_err(|e| Error::new(ErrorCode::RuntimeStartFailed, e.to_string()))
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_owned())
}
fn panic_error(context: &str, payload: &(dyn Any + Send)) -> Error {
    let mut error = Error::new(
        ErrorCode::InternalError,
        format!(
            "Internal error in {context}: {}. The COM thread recovered; references created by this operation were released.",
            panic_message(payload)
        ),
    );
    error.details = Some(json!({"panic":true,"context":context}));
    error
}
fn timeout_error(error: Error, timeout: Option<Duration>) -> Error {
    let seconds = timeout.unwrap_or_default().as_secs_f64();
    let mut timed_out = Error::new(
        ErrorCode::ComTimeout,
        format!(
            "The COM call exceeded {ENV_COM_TIMEOUT}={seconds}s and was cancelled: {}",
            error.message
        ),
    )
    .with_hint(
        "Control Expert may still be busy or showing a dialog. Check ce_runtime_status and the Control Expert session before retrying; do not repeat write operations blindly.",
    );
    timed_out.hresult = error.hresult.clone();
    timed_out.details = Some(json!({
        "original_code": error.code,
        "original_details": error.details,
        "timeout_ms": timeout.map(|t| t.as_millis()),
        "cancelled": true,
    }));
    timed_out
}
fn release_orphans(state: &mut dyn Backend, cleanup_rx: &mpsc::Receiver<Vec<String>>) {
    for handles in cleanup_rx.try_iter() {
        let released = state.release_handles(&handles);
        emit(
            "orphaned_references_released",
            json!({"released_objects":released}),
        );
    }
}

fn worker_loop(
    factory: Factory,
    rx: mpsc::Receiver<Request>,
    cleanup_tx: mpsc::Sender<Vec<String>>,
    cleanup_rx: mpsc::Receiver<Vec<String>>,
    shared: Arc<WorkerShared>,
    com_timeout: Option<Duration>,
) {
    struct WorkerExit(Arc<WorkerShared>);
    impl Drop for WorkerExit {
        fn drop(&mut self) {
            self.0.application_ready.store(false, Ordering::SeqCst);
            *lock(&self.0.active) = None;
            lock(&self.0.canceller).take();
            let state = if std::thread::panicking() {
                WorkerState::Panicked
            } else {
                WorkerState::Stopped
            };
            self.0.state.send_replace(state);
        }
    }
    let _exit = WorkerExit(shared.clone());
    let mut backend = catch_unwind(AssertUnwindSafe(|| factory()))
        .unwrap_or_else(|panic| Err(panic_error("COM backend initialization", &*panic)));
    if let Ok(state) = &backend {
        *lock(&shared.canceller) = state.canceller();
    }
    loop {
        if let Ok(state) = &mut backend {
            release_orphans(state.as_mut(), &cleanup_rx);
            shared
                .application_ready
                .store(state.application_ready(), Ordering::SeqCst);
        }
        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(request) => {
                shared.queued.fetch_sub(1, Ordering::SeqCst);
                // A delivery may have been dropped while recv_timeout waited.
                if let Ok(state) = &mut backend {
                    release_orphans(state.as_mut(), &cleanup_rx);
                    shared
                        .application_ready
                        .store(state.application_ready(), Ordering::SeqCst);
                }
                if request.reply.is_closed() {
                    request.trace.event("operation_cancelled_before_execution");
                    continue;
                }
                *lock(&shared.active) = Some(Active {
                    trace: request.trace.clone(),
                    started: Instant::now(),
                    cancel_requested: false,
                });
                request.trace.event("operation_started");
                let mut handles = Vec::new();
                let trace = request.trace;
                let result = if shared.closing.load(Ordering::SeqCst) {
                    Err(closing_error())
                } else {
                    match &mut backend {
                        Ok(state) => {
                            let checkpoint = state.checkpoint();
                            let action = request.action;
                            let label = action.label();
                            let outcome = catch_unwind(AssertUnwindSafe(|| {
                                trace.run_phase("executing", || state.run(action, &trace))
                            }));
                            let mut result =
                                outcome.unwrap_or_else(|panic| Err(panic_error(label, &*panic)));
                            let cancelled = lock(&shared.active)
                                .as_ref()
                                .is_some_and(|active| active.cancel_requested);
                            if cancelled {
                                result = result.map_err(|error| timeout_error(error, com_timeout));
                            }
                            handles = state.handles_since(checkpoint);
                            if result.is_err() {
                                let released = state.release_handles(&handles);
                                handles.clear();
                                emit(
                                    "failed_operation_references_released",
                                    json!({"released_objects":released,"operation":trace.snapshot()}),
                                );
                            }
                            shared
                                .application_ready
                                .store(state.application_ready(), Ordering::SeqCst);
                            result
                        }
                        Err(error) => Err(error.clone()),
                    }
                };
                trace.finish(&result);
                let _ = request.reply.send(Delivery {
                    result: Some(result),
                    handles,
                    cleanup: cleanup_tx.clone(),
                });
                *lock(&shared.active) = None;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if let Ok(state) = &backend {
            state.pump();
        }
    }
    let remaining = backend
        .as_ref()
        .map(|state| state.handles_since(0).len())
        .unwrap_or(0);
    drop(backend); // Objects and then the COM apartment.
    emit(
        "com_worker_stopped",
        json!({"references_released":true,"released_objects":remaining,"worker_generation":shared.generation}),
    );
}
