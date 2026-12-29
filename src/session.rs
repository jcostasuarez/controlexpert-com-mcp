//! What the workflows over Control Expert need: the COM runtime, the API
//! catalog, the write policy and the cache of exchange files. It knows nothing
//! about MCP, so a workflow can be written and tested without the server.

use crate::{
    catalog::Catalog,
    config::PathPolicy,
    error::{Error, Result},
    runtime::{Action, Runtime},
    xef::XefCache,
};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, sync::Arc};

const PROJECT_FILENAME_GET: &str = "UnityProServer.IProject.ProjectFileName:get";

#[derive(Clone)]
pub struct ComSession {
    pub catalog: Arc<Catalog>,
    /// `None` under `--profile offline`.
    pub runtime: Option<Runtime>,
    pub path_policy: Arc<PathPolicy>,
    pub xef_cache: XefCache,
}

impl ComSession {
    pub fn require_runtime(&self) -> Result<&Runtime> {
        self.runtime
            .as_ref()
            .ok_or_else(|| Error::offline("COM runtime is disabled under --profile offline"))
    }

    pub(crate) async fn invoke(
        &self,
        handle: String,
        api_id: &str,
        args: BTreeMap<String, Value>,
    ) -> Result<Value> {
        let runtime = self.require_runtime()?;
        let operation = self.catalog.prepare(api_id, &args)?;
        runtime
            .execute(Action::Call {
                handle,
                operation: Box::new(operation),
                arguments: args,
            })
            .await
    }

    /// Invokes a catalogued COM API through `ce_api_call`, enforcing read-only
    /// mode, write-path [`PathPolicy`] checks on all write/export/save/put path
    /// parameters, and in-place `IProject*.Save` path protection.
    pub async fn invoke_api_call(
        &self,
        handle: String,
        api_id: &str,
        args: BTreeMap<String, Value>,
    ) -> Result<Value> {
        self.path_policy
            .require_writable(&format!("ce_api_call({api_id})"))?;
        let operation = self.catalog.prepare(api_id, &args)?;
        self.path_policy.check_api_call(&operation, &args)?;

        if operation.name.eq_ignore_ascii_case("Save")
            && operation.interface.contains("IProject")
            && operation.kind == "method"
        {
            self.guard_inplace_project_save(&handle).await?;
        }

        let runtime = self.require_runtime()?;
        runtime
            .execute(Action::Call {
                handle,
                operation: Box::new(operation),
                arguments: args,
            })
            .await
    }

    /// Queries `ProjectFileName` on `project_handle` and checks it against
    /// [`PathPolicy`] before allowing an in-place `IProject.Save`.
    pub(crate) async fn guard_inplace_project_save(&self, project_handle: &str) -> Result<()> {
        let out = self
            .invoke(
                project_handle.to_owned(),
                PROJECT_FILENAME_GET,
                BTreeMap::new(),
            )
            .await?;
        if let Some(file_name) = out["return"].as_str()
            && !file_name.trim().is_empty()
        {
            self.path_policy.check_write_path(Path::new(file_name))?;
        }
        Ok(())
    }
}
