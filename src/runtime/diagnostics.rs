//! Structured diagnostics for the COM runtime.
//!
//! Events are written to stderr by a dedicated logger thread. Callers (the STA
//! worker, the watchdog and tokio workers) only `try_send` into a bounded
//! channel: if the MCP client stops draining stderr and the pipe fills up, the
//! events are dropped and counted instead of blocking a COM call.
use crate::error::Result;
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Maximum number of formatted events waiting for the logger thread.
const LOG_CAPACITY: usize = 1024;

/// Bounded, non-blocking line logger backed by its own writer thread.
pub(crate) struct Logger {
    tx: Option<mpsc::SyncSender<String>>,
    dropped: Arc<AtomicU64>,
}
impl Logger {
    pub(crate) fn new(capacity: usize, mut writer: impl Write + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<String>(capacity.max(1));
        let dropped = Arc::new(AtomicU64::new(0));
        let thread_dropped = dropped.clone();
        let spawned = std::thread::Builder::new()
            .name("control-expert-log".into())
            .spawn(move || {
                for line in rx {
                    // A disconnected client's stderr must never panic the process.
                    let _ = writeln!(writer, "{line}");
                    let lost = thread_dropped.swap(0, Ordering::Relaxed);
                    if lost > 0 {
                        let _ = writeln!(
                            writer,
                            "{}",
                            json!({"event":"diagnostics_dropped","timestamp_ms":now_ms(),"details":{"dropped_events":lost,"reason":"stderr is not being drained; events were discarded instead of blocking COM"}})
                        );
                    }
                    let _ = writer.flush();
                }
            });
        Self {
            // Without a logger thread every event is dropped; nothing blocks.
            tx: spawned.ok().map(|_| tx),
            dropped,
        }
    }
    /// Never blocks: the line is discarded when the queue is full.
    pub(crate) fn log(&self, line: String) -> bool {
        let sent = self.tx.as_ref().is_some_and(|tx| tx.try_send(line).is_ok());
        if !sent {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        sent
    }
    #[cfg(test)]
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn logger() -> &'static Logger {
    static LOGGER: OnceLock<Logger> = OnceLock::new();
    LOGGER.get_or_init(|| Logger::new(LOG_CAPACITY, std::io::stderr()))
}

pub(super) fn event_line(event: &str, fields: Value) -> String {
    json!({"event":event,"timestamp_ms":now_ms(),"details":fields}).to_string()
}

pub(super) fn emit(event: &str, fields: Value) {
    logger().log(event_line(event, fields));
}

pub(crate) struct Trace {
    pub(super) id: u64,
    action: &'static str,
    api_id: Option<String>,
    queued_at: Instant,
    phase: Mutex<(&'static str, Instant)>,
}
impl Trace {
    pub(super) fn new(id: u64, action: &'static str, api_id: Option<String>) -> Self {
        let now = Instant::now();
        Self {
            id,
            action,
            api_id,
            queued_at: now,
            phase: Mutex::new(("queued", now)),
        }
    }
    fn phase(&self) -> (&'static str, Instant) {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn set_phase(&self, value: (&'static str, Instant)) {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = value;
    }
    #[cfg(test)]
    pub(super) fn current_phase(&self) -> &'static str {
        self.phase().0
    }
    pub(super) fn snapshot(&self) -> Value {
        let (phase, started) = self.phase();
        json!({"operation_id":self.id,"action":self.action,"api_id":self.api_id,"phase":phase,"elapsed_ms":self.queued_at.elapsed().as_millis(),"phase_elapsed_ms":started.elapsed().as_millis()})
    }
    pub(super) fn event(&self, event: &str) {
        emit(event, self.snapshot());
    }
    pub(super) fn finish(&self, result: &Result<Value>) {
        let mut fields = self.snapshot();
        fields["ok"] = json!(result.is_ok());
        if let Err(error) = result {
            fields["error_code"] = json!(error.code);
            fields["hresult"] = json!(error.hresult);
        }
        emit("operation_finished", fields);
    }
    /// Runs `run` as a named phase. The enclosing phase is restored when it
    /// ends (also on panic), so `status` never reports a finished inner phase.
    pub(crate) fn run_phase<T>(
        &self,
        phase: &'static str,
        run: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        struct Restore<'a> {
            trace: &'a Trace,
            outer: (&'static str, Instant),
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.trace.set_phase(self.outer);
            }
        }
        let restore = Restore {
            trace: self,
            outer: self.phase(),
        };
        self.set_phase((phase, Instant::now()));
        self.event("phase_started");
        let result = run();
        // Taken before the outer phase is restored: it describes this phase.
        let snapshot = self.snapshot();
        drop(restore);
        let mut fields = snapshot.clone();
        fields["ok"] = json!(result.is_ok());
        if let Err(error) = &result {
            fields["error_code"] = json!(error.code);
            fields["hresult"] = json!(error.hresult);
        }
        emit("phase_finished", fields);
        result.map_err(|mut error| {
            let mut details = match error.details.take() {
                Some(Value::Object(fields)) => Value::Object(fields),
                None => json!({}),
                Some(original) => json!({"original_details":original}),
            };
            // Keep the innermost failing phase when spans are nested.
            if details.get("runtime").is_none() {
                details["runtime"] = snapshot;
            }
            error.details = Some(details);
            error
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{Error, ErrorCode};
    use std::time::Duration;

    #[test]
    fn nested_error_preserves_failing_phase_and_original_details() {
        let trace = Trace::new(42, "session_start", None);
        let error = trace
            .run_phase("executing", || {
                trace.run_phase("application_open", || {
                    let mut error = Error::new(ErrorCode::ComError, "open failed");
                    error.details = Some(json!({"exception_scode":"0x12345678"}));
                    Err::<(), _>(error)
                })
            })
            .unwrap_err();
        let details = error.details.unwrap();
        assert_eq!(details["exception_scode"], "0x12345678");
        assert_eq!(details["runtime"]["phase"], "application_open");
        assert_eq!(details["runtime"]["operation_id"], 42);
        assert!(details["runtime"]["elapsed_ms"].is_u64());
    }

    #[test]
    fn finished_nested_phase_restores_the_outer_phase() {
        let trace = Trace::new(7, "session_start", None);
        trace
            .run_phase("executing", || {
                trace.run_phase("broker_activation", || Ok(()))?;
                assert_eq!(trace.current_phase(), "executing");
                assert_eq!(trace.snapshot()["phase"], "executing");
                Ok(())
            })
            .unwrap();
        assert_eq!(trace.current_phase(), "queued");
        // Also restored when the inner phase panics.
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trace.run_phase("executing", || -> Result<()> { panic!("fixture panic") })
        }));
        assert!(caught.is_err());
        assert_eq!(trace.current_phase(), "queued");
    }

    #[test]
    fn event_lines_have_no_duplicate_fields() {
        let line = event_line("phase_finished", json!({"phase":"x","phase_elapsed_ms":1}));
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["event"], "phase_finished");
        assert!(value["details"].get("duration_ms").is_none());
    }

    /// A writer that blocks forever, like a stderr pipe nobody drains.
    struct Stuck(Arc<Mutex<()>>, Arc<AtomicU64>);
    impl Write for Stuck {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.1.fetch_add(1, Ordering::SeqCst);
            let _held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn full_logger_channel_drops_events_instead_of_blocking() {
        let gate = Arc::new(Mutex::new(()));
        let held = gate.lock().unwrap();
        let writes = Arc::new(AtomicU64::new(0));
        let logger = Logger::new(4, Stuck(gate.clone(), writes.clone()));
        let started = Instant::now();
        let mut sent = 0;
        for i in 0..10_000 {
            if logger.log(format!("event {i}")) {
                sent += 1;
            }
        }
        // 10k events with a blocked writer finish immediately.
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            sent <= 4 + 1,
            "at most capacity + one in-flight line: {sent}"
        );
        assert!(logger.dropped() >= 10_000 - 5);
        drop(held);
    }
}
