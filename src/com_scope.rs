//! RAII-style COM handle scope that tracks every COM `$object` returned during
//! a multi-step operation and releases them in reverse acquisition order.

use crate::{
    error::{Error, Result},
    runtime::Action,
    server::Server,
};
use serde_json::{Value, json};

const PROJECT_GET: &str = "UnityProServer.IApplication.Project:get";

/// Every COM object handle obtained through this scope is released in reverse
/// order when [`ComScope::release`] is called, success or not; handles passed
/// in by the caller (such as the application handle or an explicit `project`
/// handle) remain owned by the caller.
pub(crate) struct ComScope<'a> {
    server: &'a Server,
    held: Vec<String>,
}

impl<'a> ComScope<'a> {
    pub fn new(server: &'a Server) -> Self {
        Self {
            server,
            held: Vec::new(),
        }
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
        let out = self.server.invoke(handle.to_owned(), api_id, map).await?;
        if let Some(h) = out["return"]["$object"].as_str() {
            self.held.push(h.to_owned());
        }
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
        val["$object"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::new("unexpected_result", format!("{api_id} returned no object")))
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

    pub async fn release(self) {
        for handle in self.held.into_iter().rev() {
            let _ = self
                .server
                .runtime
                .execute(Action::Release { handle })
                .await;
        }
    }
}
