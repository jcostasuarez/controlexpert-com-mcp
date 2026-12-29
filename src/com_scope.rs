//! RAII-style COM handle scope that tracks every COM `$object` returned during
//! a multi-step operation and releases them in reverse acquisition order.

use crate::{
    error::{Error, ErrorCode, Result},
    runtime::{Action, collect_objects},
    session::ComSession,
};
use serde_json::{Value, json};

const PROJECT_GET: &str = "UnityProServer.IApplication.Project:get";

/// Every COM object handle obtained through this scope is released in reverse
/// order when [`ComScope::release`] is called, success or not; handles passed
/// in by the caller (such as the application handle or an explicit `project`
/// handle) remain owned by the caller.
///
/// If the scope is dropped without `release` (the future was cancelled, timed
/// out or panicked), the remaining handles are queued for release on the STA,
/// so a write-access `IProject` never outlives the operation that took it.
pub(crate) struct ComScope<'a> {
    session: &'a ComSession,
    held: Vec<String>,
}

impl<'a> ComScope<'a> {
    pub fn new(session: &'a ComSession) -> Self {
        Self {
            session,
            held: Vec::new(),
        }
    }

    /// Handles acquired so far, oldest first.
    #[cfg(test)]
    pub(crate) fn held(&self) -> &[String] {
        &self.held
    }

    fn track(&mut self, out: &Value) {
        let mut found = Vec::new();
        collect_objects(out, &mut found);
        for handle in found {
            if !self.held.contains(&handle) {
                self.held.push(handle);
            }
        }
    }

    /// Opens a headless Control Expert session of its own; releasing the scope closes it.
    pub async fn start(&mut self) -> Result<String> {
        let runtime = self.session.require_runtime()?;
        let out = runtime
            .execute(Action::SessionStart { file_path: None })
            .await?;
        // The application goes before the broker that created it.
        self.track(&out["broker"]);
        self.track(&out["application"]);
        out["application"]["$object"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::InvalidResult,
                    "The session started without an application",
                )
            })
    }

    pub async fn call_raw(
        &mut self,
        handle: &str,
        api_id: &str,
        args: &[(&str, Value)],
    ) -> Result<Value> {
        let map = args
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        let out = self.session.invoke(handle.to_owned(), api_id, map).await?;
        self.track(&out);
        Ok(out)
    }

    pub async fn call(
        &mut self,
        handle: &str,
        api_id: &str,
        args: &[(&str, Value)],
    ) -> Result<Value> {
        let mut out = self.call_raw(handle, api_id, args).await?;
        Ok(out["return"].take())
    }

    pub async fn object(
        &mut self,
        handle: &str,
        api_id: &str,
        args: &[(&str, Value)],
    ) -> Result<String> {
        let val = self.call(handle, api_id, args).await?;
        val["$object"].as_str().map(str::to_owned).ok_or_else(|| {
            Error::new(
                ErrorCode::UnexpectedResult,
                format!("{api_id} returned no object"),
            )
        })
    }

    /// Resolves the `IProject` handle: uses a caller-supplied `project` handle
    /// as-is (leaving ownership with the caller) or acquires one via
    /// `IApplication.Project` (passing `lWriteAccessToken=1` when `write` is
    /// true) and tracks it for release.
    pub async fn project(
        &mut self,
        app: &str,
        project: Option<&str>,
        write: bool,
    ) -> Result<String> {
        match project {
            Some(p) => Ok(p.to_owned()),
            None => {
                let args: &[(&str, Value)] = if write {
                    &[("lWriteAccessToken", json!(1))]
                } else {
                    &[]
                };
                self.object(app, PROJECT_GET, args).await.map_err(|mut e| {
                    if write {
                        e.message = format!(
                            "{} If this client already holds a write-access IProject, pass it as project.",
                            e.message
                        );
                    }
                    e
                })
            }
        }
    }

    /// Releases the held handles newest first. A handle leaves `held` only
    /// after its release finished, so cancelling this future hands the rest
    /// (including the one in flight) to `Drop`.
    pub async fn release(mut self) {
        while let Some(handle) = self.held.last().cloned() {
            if let Some(rt) = &self.session.runtime {
                let _ = rt.execute(Action::Release { handle }).await;
            }
            self.held.pop();
        }
    }
}

impl Drop for ComScope<'_> {
    fn drop(&mut self) {
        if !self.held.is_empty() {
            let mut handles = std::mem::take(&mut self.held);
            handles.reverse();
            if let Some(rt) = &self.session.runtime {
                rt.release_detached(handles);
            }
        }
    }
}
