use super::*;
use crate::com_scope::ComScope;
use crate::server::Server;
use std::sync::atomic::AtomicUsize;

#[derive(Default)]
struct Observed {
    runs: AtomicUsize,
    dropped: AtomicBool,
    cancels: AtomicUsize,
    releases: Mutex<Vec<(String, std::thread::ThreadId)>>,
    worker: Mutex<Option<std::thread::ThreadId>>,
}
struct FakeBackend {
    observed: Arc<Observed>,
    next_id: u64,
    objects: BTreeMap<String, u64>,
    started: Option<oneshot::Sender<()>>,
    gate: Option<mpsc::Receiver<()>>,
    canceller: Option<Canceller>,
}
impl FakeBackend {
    fn create(&mut self) -> String {
        self.next_id += 1;
        let handle = format!("fixture:{}", self.next_id);
        self.objects.insert(handle.clone(), self.next_id);
        handle
    }
}
impl Backend for FakeBackend {
    fn run(&mut self, action: Action, trace: &Trace) -> Result<Value> {
        self.observed.runs.fetch_add(1, Ordering::SeqCst);
        match action {
            Action::Objects => Ok(json!({"objects":self.objects.keys().collect::<Vec<_>>()})),
            Action::Create { class_id } => {
                let handle = self.create();
                if class_id == "blocked" {
                    trace.run_phase("fixture_open", || {
                        if let Some(started) = self.started.take() {
                            let _ = started.send(());
                        }
                        if let Some(gate) = &self.gate {
                            let _ = gate.recv();
                        }
                        Ok(())
                    })?;
                } else if class_id == "cancelled_hang" {
                    trace.run_phase("fixture_hang", || {
                        if let Some(started) = self.started.take() {
                            let _ = started.send(());
                        }
                        if let Some(gate) = &self.gate {
                            let _ = gate.recv();
                        }
                        Err(Error::new(ErrorCode::ComError, "RPC_E_CALL_CANCELED"))
                    })?;
                } else if class_id == "panic" {
                    self.create();
                    panic!("simulated backend panic");
                }
                Ok(json!({"$object":handle}))
            }
            Action::SessionStart { .. } => {
                self.create(); // Broker created, then opening partially succeeds.
                self.create();
                Err(Error::new(ErrorCode::SchemaNotFound, "Opening failed"))
            }
            Action::Reset => {
                let n = self.release_handles(&self.handles_since(0));
                Ok(json!({"released_objects":n}))
            }
            _ => unreachable!(),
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
        let mut handles = handles.to_vec();
        handles.sort_by_key(|h| std::cmp::Reverse(self.objects.get(h).copied().unwrap_or(0)));
        let mut released = 0;
        for handle in handles {
            if self.objects.remove(&handle).is_some() {
                released += 1;
                self.observed
                    .releases
                    .lock()
                    .unwrap()
                    .push((handle, std::thread::current().id()));
            }
        }
        released
    }
    fn canceller(&self) -> Option<Canceller> {
        self.canceller.clone()
    }
}
impl Drop for FakeBackend {
    fn drop(&mut self) {
        self.release_handles(&self.handles_since(0));
        self.observed.dropped.store(true, Ordering::SeqCst);
    }
}

fn fixture_with_options(
    options: Options,
    cancel_unblocks_gate: bool,
) -> (
    Runtime,
    Arc<Observed>,
    oneshot::Receiver<()>,
    mpsc::Sender<()>,
) {
    let observed = Arc::new(Observed::default());
    let worker_observed = observed.clone();
    let (started_tx, started_rx) = oneshot::channel();
    let (gate_tx, gate_rx) = mpsc::channel();
    let started_slot = Arc::new(Mutex::new(Some(started_tx)));
    let gate_slot = Arc::new(Mutex::new(Some(gate_rx)));
    let cancel_gate = gate_tx.clone();
    let cancel_observed = observed.clone();
    let runtime = Runtime::start_worker(
        move || {
            *worker_observed.worker.lock().unwrap() = Some(std::thread::current().id());
            let started = started_slot.lock().unwrap().take();
            let gate = gate_slot.lock().unwrap().take();
            let cancel_tx = cancel_gate.clone();
            let cancel_obs = cancel_observed.clone();
            let canceller: Canceller = Arc::new(move || {
                cancel_obs.cancels.fetch_add(1, Ordering::SeqCst);
                if cancel_unblocks_gate {
                    let _ = cancel_tx.send(());
                }
                true
            });
            Ok(FakeBackend {
                observed: worker_observed.clone(),
                next_id: 0,
                objects: BTreeMap::new(),
                started,
                gate,
                canceller: Some(canceller),
            })
        },
        options,
    )
    .unwrap();
    (runtime, observed, started_rx, gate_tx)
}

fn fixture() -> (
    Runtime,
    Arc<Observed>,
    oneshot::Receiver<()>,
    mpsc::Sender<()>,
) {
    fixture_with_options(Options::new(Duration::from_millis(5), None), false)
}

fn create(name: &str) -> Action {
    Action::Create {
        class_id: name.into(),
    }
}

#[tokio::test]
async fn failed_session_releases_partial_references_but_preserves_existing_handles() {
    let (runtime, observed, _, _) = fixture();
    let old = runtime.execute(create("existing")).await.unwrap()["$object"].clone();
    let error = runtime
        .execute(Action::SessionStart { file_path: None })
        .await
        .unwrap_err();
    assert_eq!(error.code, "schema_not_found");
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap()["objects"],
        json!([old])
    );
    let releases = observed.releases.lock().unwrap().clone();
    assert_eq!(
        releases.iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>(),
        vec!["fixture:3", "fixture:2"]
    );
    runtime.shutdown().await.unwrap();
    let worker = observed.worker.lock().unwrap().unwrap();
    assert!(
        observed
            .releases
            .lock()
            .unwrap()
            .iter()
            .all(|(_, id)| *id == worker)
    );
    assert!(observed.dropped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn cancelling_an_active_creation_cleans_orphaned_handles_on_the_sta() {
    let (runtime, observed, started, gate) = fixture();
    let task_runtime = runtime.clone();
    let task = tokio::spawn(async move { task_runtime.execute(create("blocked")).await });
    started.await.unwrap();
    // status must respond without waiting for the blocked backend.
    assert_eq!(
        runtime.status()["active_operation"]["phase"],
        "fixture_open"
    );
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    gate.send(()).unwrap();
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap()["objects"],
        json!([])
    );
    runtime.shutdown().await.unwrap();
    assert_eq!(observed.releases.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn dropping_a_delivered_but_unaccepted_result_does_not_leak_handles() {
    let (runtime, observed, _, _) = fixture();
    let (receiver, _, _) = runtime.submit(create("unaccepted")).unwrap();
    let delivery = receiver.await.unwrap();
    // oneshot send succeeded, but Runtime::execute never accepted the result.
    drop(delivery);
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap()["objects"],
        json!([])
    );
    runtime.shutdown().await.unwrap();
    assert_eq!(observed.releases.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn cancelled_queued_work_is_never_executed() {
    let (runtime, observed, started, gate) = fixture();
    let (blocked, _, _) = runtime.submit(create("blocked")).unwrap();
    started.await.unwrap();
    let (cancelled, _, _) = runtime.submit(create("must_not_run")).unwrap();
    drop(cancelled);
    gate.send(()).unwrap();
    blocked.await.unwrap().accept().unwrap();
    let objects = runtime.execute(Action::Objects).await.unwrap();
    assert_eq!(objects["objects"].as_array().unwrap().len(), 1);
    assert_eq!(observed.runs.load(Ordering::SeqCst), 2); // create + objects.
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_waits_for_active_call_skips_queue_and_survives_waiter_cancellation() {
    let (runtime, observed, started, gate) = fixture();
    let (blocked, _, _) = runtime.submit(create("blocked")).unwrap();
    started.await.unwrap();
    let (queued, _, _) = runtime.submit(create("must_not_run")).unwrap();
    // Poll shutdown until it has started joining, then cancel only that waiter.
    let shutdown_runtime = runtime.clone();
    let mut shutdown = Box::pin(shutdown_runtime.shutdown());
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut shutdown)
            .await
            .is_err()
    );
    drop(shutdown);
    assert!(!observed.dropped.load(Ordering::SeqCst));
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap_err().code,
        "runtime_shutting_down"
    );
    gate.send(()).unwrap();
    blocked.await.unwrap().accept().unwrap();
    assert_eq!(
        queued.await.unwrap().accept().unwrap_err().code,
        "runtime_shutting_down"
    );
    let (first, second) = tokio::join!(runtime.shutdown(), runtime.shutdown());
    first.unwrap();
    second.unwrap();
    assert_eq!(observed.runs.load(Ordering::SeqCst), 1);
    assert!(observed.dropped.load(Ordering::SeqCst));
    assert_eq!(runtime.status()["worker_running"], false);
    assert_eq!(runtime.status()["active_operation"], Value::Null);
}

#[tokio::test]
async fn worker_initialization_failure_still_allows_orderly_shutdown() {
    let runtime = Runtime::start_worker::<FakeBackend>(
        || Err(Error::new(ErrorCode::RenderError, "initialization failed")),
        Options::new(Duration::from_secs(1), None),
    )
    .unwrap();
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap_err().code,
        "render_error"
    );
    runtime.shutdown().await.unwrap();
    assert_eq!(runtime.status()["worker_running"], false);
}

#[tokio::test]
async fn panicking_backend_is_isolated_releases_partial_handles_and_keeps_sta_alive() {
    let (runtime, observed, _, _) = fixture();
    let existing = runtime.execute(create("existing")).await.unwrap()["$object"].clone();
    let err = runtime.execute(create("panic")).await.unwrap_err();
    assert_eq!(err.code, "internal_error");
    assert!(err.message.contains("simulated backend panic"));
    assert_eq!(err.details.unwrap()["panic"], true);
    // Worker survived on the same generation, preserved existing handles, and
    // released the two handles created before the panic.
    assert_eq!(runtime.status()["worker_running"], true);
    assert_eq!(runtime.status()["worker_generation"], 1);
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap()["objects"],
        json!([existing])
    );
    let released: Vec<String> = observed
        .releases
        .lock()
        .unwrap()
        .iter()
        .map(|(h, _)| h.clone())
        .collect();
    assert_eq!(released, vec!["fixture:3", "fixture:2"]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn hung_backend_triggers_cancellation_and_returns_com_timeout() {
    let options = Options {
        slow_call_after: Duration::from_millis(10),
        com_timeout: Some(Duration::from_millis(40)),
        cancel_grace: Duration::from_millis(500),
        shutdown_timeout: Duration::from_secs(2),
    };
    let (runtime, observed, started, _gate) = fixture_with_options(options, true);
    let rt = runtime.clone();
    let task = tokio::spawn(async move { rt.execute(create("cancelled_hang")).await });
    started.await.unwrap();
    let err = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("timeout test should not hang")
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code, "com_timeout");
    assert_eq!(err.details.unwrap()["cancelled"], true);
    assert!(observed.cancels.load(Ordering::SeqCst) >= 1);
    // Same worker recovered cleanly because cancellation unblocked it within grace.
    assert_eq!(runtime.status()["worker_generation"], 1);
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap()["objects"],
        json!([])
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn wedged_backend_abandons_worker_fails_queue_fast_and_respawns() {
    let options = Options {
        slow_call_after: Duration::from_millis(10),
        com_timeout: Some(Duration::from_millis(35)),
        cancel_grace: Duration::from_millis(45),
        shutdown_timeout: Duration::from_secs(2),
    };
    let (runtime, observed, started, gate) = fixture_with_options(options, false);
    let rt_hung = runtime.clone();
    let hung = tokio::spawn(async move { rt_hung.execute(create("blocked")).await });
    started.await.unwrap();
    let rt_queued = runtime.clone();
    let queued = tokio::spawn(async move { rt_queued.execute(create("queued_behind")).await });

    let hung_err = tokio::time::timeout(Duration::from_secs(2), hung)
        .await
        .expect("hung call must fail fast once wedged")
        .unwrap()
        .unwrap_err();
    assert_eq!(hung_err.code, "com_timeout");
    assert_eq!(hung_err.details.as_ref().unwrap()["executed"], true);
    assert_eq!(
        hung_err.details.as_ref().unwrap()["handles_invalidated"],
        true
    );

    let queued_err = tokio::time::timeout(Duration::from_secs(2), queued)
        .await
        .expect("queued call must fail fast once wedged")
        .unwrap()
        .unwrap_err();
    assert_eq!(queued_err.code, "runtime_wedged");
    assert_eq!(queued_err.details.as_ref().unwrap()["executed"], false);
    assert!(observed.cancels.load(Ordering::SeqCst) >= 1);

    // Fresh worker (generation 2) immediately serves new operations.
    let status = runtime.status();
    assert_eq!(status["wedged_workers"], 1);
    assert_eq!(status["worker_generation"], 2);
    assert!(status["last_wedge"].is_object());
    assert_eq!(
        runtime.execute(Action::Objects).await.unwrap()["objects"],
        json!([])
    );

    // Unblock the abandoned generation-1 worker so no test thread leaks.
    let _ = gate.send(());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_respects_bounded_deadline_when_worker_is_stuck() {
    let options = Options {
        slow_call_after: Duration::from_millis(10),
        com_timeout: None,
        cancel_grace: Duration::from_millis(20),
        shutdown_timeout: Duration::from_millis(80),
    };
    let (runtime, _observed, started, gate) = fixture_with_options(options, false);
    let rt = runtime.clone();
    let _hung = tokio::spawn(async move { rt.execute(create("blocked")).await });
    started.await.unwrap();

    let begin = Instant::now();
    let err = runtime.shutdown().await.unwrap_err();
    assert_eq!(err.code, "runtime_shutdown_timeout");
    assert!(
        begin.elapsed() < Duration::from_secs(1),
        "shutdown should return near its bounded deadline, took {:?}",
        begin.elapsed()
    );

    // Unblock the stuck worker so the test process exits cleanly.
    let _ = gate.send(());
}

#[tokio::test]
async fn exclusive_workflow_serializes_concurrent_calls_and_allows_reentrant_task_ops() {
    let (runtime, _, _, _) = fixture();
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();

    let rt_excl = runtime.clone();
    let events_excl = events.clone();
    let excl = tokio::spawn(async move {
        rt_excl
            .exclusive(async {
                events_excl.lock().unwrap().push("exclusive_start");
                let _ = entered_tx.send(());
                let _ = release_rx.await;
                // Re-entrant call on the same task must not deadlock.
                rt_excl.execute(create("inside")).await?;
                events_excl.lock().unwrap().push("exclusive_end");
                Ok(())
            })
            .await
    });

    entered_rx.await.unwrap();
    let rt_other = runtime.clone();
    let events_other = events.clone();
    let other = tokio::spawn(async move {
        let out = rt_other.execute(Action::Objects).await.unwrap();
        events_other.lock().unwrap().push("other_done");
        out
    });

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(*events.lock().unwrap(), vec!["exclusive_start"]);

    let _ = release_tx.send(());
    excl.await.unwrap().unwrap();
    let objects = other.await.unwrap();
    assert_eq!(objects["objects"].as_array().unwrap().len(), 1);
    assert_eq!(
        *events.lock().unwrap(),
        vec!["exclusive_start", "exclusive_end", "other_done"]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn com_scope_drop_releases_nested_handles_in_reverse_order() {
    let released = Arc::new(Mutex::new(Vec::<String>::new()));
    let released_mock = released.clone();
    let mock = Runtime::start_mock(move |action| match action {
        Action::Call { .. } => Ok(json!({
            "api_id": "UnityProServer.IApplication.Project:get",
            "return": {
                "$object": "h:1",
                "nested": [{"$object": "h:2"}]
            },
            "outputs": {
                "out_obj": {"$object": "h:3"},
                "out_arr": [[{"$object": "h:4"}]]
            }
        })),
        Action::Release { handle } => {
            released_mock.lock().unwrap().push(handle.clone());
            Ok(json!({"released": handle}))
        }
        Action::Objects => Ok(json!({"objects": []})),
        _ => Ok(json!({})),
    });

    let mut server = Server::new("15.1").unwrap();
    let initial = server.session.runtime.replace(mock);
    initial.unwrap().shutdown().await.unwrap();

    let expected_release_order = {
        let mut scope = ComScope::new(&server.session);
        let _ = scope
            .call_raw("app:1", "UnityProServer.IApplication.Project:get", &[])
            .await
            .unwrap();
        let held = scope.held().to_vec();
        assert_eq!(held.len(), 4);
        for handle in ["h:1", "h:2", "h:3", "h:4"] {
            assert!(
                held.contains(&handle.to_owned()),
                "missing {handle} in {held:?}"
            );
        }
        let rev: Vec<String> = held.into_iter().rev().collect();
        // Drop scope WITHOUT calling scope.release().await!
        rev
    };

    // Any subsequent STA operation drains cleanup_rx before running.
    let _ = server
        .session
        .runtime
        .as_ref()
        .unwrap()
        .execute(Action::Objects)
        .await
        .unwrap();
    assert_eq!(*released.lock().unwrap(), expected_release_order);
    server
        .session
        .runtime
        .as_ref()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}

#[test]
fn collect_objects_finds_handles_in_return_outputs_and_nested_arrays() {
    let payload = json!({
        "return": {"$object": "a", "child": {"$object": "b"}},
        "outputs": {
            "single": {"$object": "c"},
            "list": [1, "x", {"$object": "d"}, [{"$object": "e"}]]
        }
    });
    let mut found = Vec::new();
    collect_objects(&payload, &mut found);
    assert!(found.contains(&"a".to_owned()));
    assert!(found.contains(&"b".to_owned()));
    assert!(found.contains(&"c".to_owned()));
    assert!(found.contains(&"d".to_owned()));
    assert!(found.contains(&"e".to_owned()));
    assert_eq!(found.len(), 5);
}

#[test]
fn poisoned_current_mutex_does_not_panic_when_runtime_drops() {
    let (runtime, _, _, _) = fixture();
    let inner = runtime.inner.clone();
    let _ = std::thread::spawn(move || {
        let _guard = inner.current.lock().unwrap();
        panic!("poison inner.current");
    })
    .join();
    assert!(runtime.inner.current.is_poisoned());
    // Dropping Runtime / Inner must not panic.
    drop(runtime);
}
