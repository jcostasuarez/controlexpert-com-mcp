//! Modular MCP tool routers split by domain:
//! - `catalog`: catalog discovery & server metadata
//! - `xef_read`: pure-Rust offline read/query/analysis tools
//! - `xef_edit`: pure-Rust offline edit/export tools
//! - `screens`: offline screen inspect/render + online COM screen export/import
//! - `com`: high-level COM project wrappers & low-level COM/UDE tools

pub mod catalog;
pub mod com;
pub mod screens;
pub mod xef_edit;
pub mod xef_read;

use crate::{
    config::is_strictly_absolute,
    error::{Error, ErrorCode, Result as CeResult},
    server::Server,
    xef::{ProjectDoc, XefCache},
};
use rmcp::{
    RoleServer,
    handler::server::router::tool::ToolRouter,
    model::{CallToolResult, ContentBlock, ProgressNotificationParam},
    service::RequestContext,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Semaphore;

/// Maximum number of concurrent offline CPU/disk blocking tasks.
pub(crate) const MAX_CONCURRENT_BLOCKING_JOBS: usize = 4;

/// Allowed exchange file extensions for offline batch / CSV import outputs.
pub(crate) const EXCHANGE_WRITE_EXTS: &[&str] = &[
    "xef", "zef", "xsy", "xfm", "xvm", "xdd", "xdb", "xst", "xbd", "xld", "xil", "xsc", "xtb",
];

/// Combines all modular `#[rmcp::tool_router]` routers into the full server router.
pub(crate) fn combined_tool_router() -> ToolRouter<Server> {
    Server::catalog_tool_router()
        + Server::xef_read_tool_router()
        + Server::xef_edit_tool_router()
        + Server::screens_tool_router()
        + Server::com_tool_router()
}

pub(crate) fn load_xef_from_cache(
    cache: &XefCache,
    raw_path: &str,
) -> CeResult<(Arc<ProjectDoc>, bool, PathBuf)> {
    let path = PathBuf::from(raw_path);
    if !is_strictly_absolute(&path) {
        return Err(Error::invalid(format!("path must be absolute: {raw_path}")));
    }
    let (doc, cached) = cache.load(&path)?;
    Ok((doc, cached, path))
}

pub(crate) async fn run_blocking_with_ctx<F, T>(
    sem: &Arc<Semaphore>,
    ctx: &RequestContext<RoleServer>,
    label: &'static str,
    f: F,
) -> CeResult<T>
where
    F: FnOnce(Arc<AtomicBool>) -> CeResult<T> + Send + 'static,
    T: Send + 'static,
{
    if ctx.ct.is_cancelled() {
        return Err(Error::from_code(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client",
        ));
    }
    let permit = tokio::select! {
        biased;
        _ = ctx.ct.cancelled() => {
            return Err(Error::from_code(
                ErrorCode::Cancelled,
                "Operation cancelled by MCP client",
            ));
        }
        acquired = sem.clone().acquire_owned() => {
            acquired.map_err(|_| Error::from_code(ErrorCode::InternalError, "Blocking worker semaphore closed"))?
        }
    };
    let progress_token = ctx.meta.get_progress_token();
    if let Some(token) = progress_token.clone() {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 0.0)
                    .with_total(1.0)
                    .with_message(format!("Starting {label}")),
            )
            .await;
    }
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel_flag.clone();
    let mut handle = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f(worker_cancel)
    });
    let outcome = tokio::select! {
        biased;
        _ = ctx.ct.cancelled() => {
            cancel_flag.store(true, Ordering::Release);
            handle.abort();
            return Err(Error::from_code(
                ErrorCode::Cancelled,
                "Operation cancelled by MCP client",
            ));
        }
        joined = &mut handle => match joined {
            Ok(res) => res,
            Err(e) => Err(Error::from_code(
                ErrorCode::InternalError,
                format!("{label} task failed: {e}"),
            )),
        },
    };
    if let Some(token) = progress_token {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 1.0)
                    .with_total(1.0)
                    .with_message(format!("Completed {label}")),
            )
            .await;
    }
    outcome
}

pub(crate) async fn run_async_with_ctx<Fut, T>(
    ctx: &RequestContext<RoleServer>,
    label: &'static str,
    fut: Fut,
) -> CeResult<T>
where
    Fut: std::future::Future<Output = CeResult<T>>,
{
    if ctx.ct.is_cancelled() {
        return Err(Error::from_code(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client",
        ));
    }
    let progress_token = ctx.meta.get_progress_token();
    if let Some(token) = progress_token.clone() {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 0.0)
                    .with_total(1.0)
                    .with_message(format!("Starting {label}")),
            )
            .await;
    }
    let outcome = tokio::select! {
        biased;
        _ = ctx.ct.cancelled() => {
            return Err(Error::from_code(
                ErrorCode::Cancelled,
                "Operation cancelled by MCP client",
            ));
        }
        res = fut => res,
    };
    if let Some(token) = progress_token {
        let _ = ctx
            .peer
            .notify_progress(
                ProgressNotificationParam::new(token, 1.0)
                    .with_total(1.0)
                    .with_message(format!("Completed {label}")),
            )
            .await;
    }
    outcome
}

pub(crate) fn result(r: CeResult<Value>) -> CallToolResult {
    match r {
        Ok(v) => CallToolResult::structured(v),
        Err(e) => {
            let payload = json!({"error": e});
            let mut r = CallToolResult::error(vec![ContentBlock::text(payload.to_string())]);
            r.structured_content = Some(payload);
            r
        }
    }
}

pub(crate) fn parse_limit(limit: Option<usize>, default: usize, max: usize) -> CeResult<usize> {
    let v = limit.unwrap_or(default);
    if !(1..=max).contains(&v) {
        return Err(Error::invalid(format!("limit must be between 1 and {max}")));
    }
    Ok(v)
}

pub(crate) fn check_cancelled(cancel: &AtomicBool) -> CeResult<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::from_code(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client",
        ))
    } else {
        Ok(())
    }
}
