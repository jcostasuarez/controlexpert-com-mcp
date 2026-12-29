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

/// Environment variable overriding the global MCP tool response byte budget.
pub const ENV_MAX_RESPONSE_BYTES: &str = "CE_MCP_MAX_RESPONSE_BYTES";

/// Default global MCP tool response byte budget (~60 KiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 60 * 1024;

/// Minimum allowed value for `CE_MCP_MAX_RESPONSE_BYTES`.
pub const MIN_MAX_RESPONSE_BYTES: usize = 512;

/// Above this serialized JSON size, `content[0]` carries a concise human/LLM summary
/// pointing to `structuredContent` instead of duplicating the full JSON payload.
pub const INLINE_TEXT_JSON_THRESHOLD: usize = 4 * 1024;

/// Shared uniform pagination metadata across list-returning MCP tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct PageMeta {
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    pub returned: usize,
    pub truncated: bool,
    pub next_offset: Option<usize>,
}

impl PageMeta {
    pub fn new(total: usize, offset: usize, limit: usize, returned: usize) -> Self {
        let truncated = offset.saturating_add(returned) < total;
        let next_offset = truncated.then_some(offset.saturating_add(returned));
        Self {
            total,
            offset,
            limit,
            returned,
            truncated,
            next_offset,
        }
    }

    pub fn insert_into(self, map: &mut serde_json::Map<String, Value>) {
        map.insert("total".into(), json!(self.total));
        map.insert("offset".into(), json!(self.offset));
        map.insert("limit".into(), json!(self.limit));
        map.insert("returned".into(), json!(self.returned));
        map.insert("truncated".into(), json!(self.truncated));
        map.insert("next_offset".into(), json!(self.next_offset));
    }
}

pub fn parse_max_response_bytes(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.trim().parse::<usize>().ok())
        .map(|n| n.max(MIN_MAX_RESPONSE_BYTES))
        .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES)
}

pub fn max_response_bytes_from_env() -> usize {
    let raw = std::env::var(ENV_MAX_RESPONSE_BYTES).ok();
    parse_max_response_bytes(raw.as_deref())
}

/// Allowed exchange file extensions for offline batch / CSV import outputs.
pub(crate) const EXCHANGE_WRITE_EXTS: &[&str] = &[
    "xef", "zef", "xsy", "xfm", "xvm", "xdd", "xdb", "xst", "xbd", "xld", "xil", "xsf", "xsc",
    "xtb",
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

const TEXT_FIELD_KEYS: &[&str] = &["markdown", "csv", "svg", "text", "source"];

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut i = max_bytes;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn json_len(value: &Value) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |s| s.len())
}

/// Longest non-empty list in the tree, skipping the paths in `done`.
fn longest_list(value: &Value, path: &str, done: &[String], best: &mut Option<(usize, String)>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let key = k.replace('~', "~0").replace('/', "~1");
                longest_list(v, &format!("{path}/{key}"), done, best);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            if !done.iter().any(|d| d == path) {
                let size = json_len(value);
                if best.as_ref().is_none_or(|(b, _)| size > *b) {
                    *best = Some((size, path.to_owned()));
                }
            }
            for (i, v) in items.iter().enumerate() {
                longest_list(v, &format!("{path}/{i}"), done, best);
            }
        }
        _ => {}
    }
}

/// Cuts lists, the longest first, until the payload fits. Everything that is
/// not a list (counters, flags, names) stays, and `truncated_lists` tells how
/// many items each shortened list kept and had.
fn shrink_lists(root: &mut Value, budget: usize) {
    // Room for the entry each cut adds to `truncated_lists`.
    const NOTE: usize = 160;
    const MAX_CUTS: usize = 32;
    let mut done: Vec<String> = Vec::new();
    while done.len() < MAX_CUTS {
        let current = json_len(root);
        if current <= budget {
            return;
        }
        let mut best = None;
        longest_list(root, "", &done, &mut best);
        let Some((size, path)) = best else { return };
        let Some(Value::Array(items)) = root.pointer_mut(&path) else {
            return;
        };
        let total = items.len();
        // What may remain of this list once the rest of the payload is counted.
        let room = budget.saturating_sub(current - size + NOTE + path.len());
        let mut used = 2;
        let mut keep = 0;
        for item in items.iter() {
            used += json_len(item) + 1;
            if used > room {
                break;
            }
            keep += 1;
        }
        // An item that is too long because of its own lists is kept, and those
        // are cut in the next rounds.
        let mut inner = None;
        if keep == 0 {
            longest_list(&items[0], "", &[], &mut inner);
            keep = usize::from(inner.is_some());
        }
        items.truncate(keep);
        note_cut(root, &path, keep, total);
        done.push(path);
    }
}

fn note_cut(root: &mut Value, path: &str, keep: usize, total: usize) {
    if keep == total {
        return;
    }
    // A paginated list keeps `returned` and `next_offset` true to its content.
    if let Some((parent, _)) = path.rsplit_once('/')
        && let Some(Value::Object(owner)) = root.pointer_mut(parent)
        && owner.get("returned").and_then(Value::as_u64) == Some(total as u64)
    {
        owner.insert("returned".into(), json!(keep));
        if owner.contains_key("next_offset") {
            let offset = owner.get("offset").and_then(Value::as_u64).unwrap_or(0);
            owner.insert("next_offset".into(), json!(offset + keep as u64));
        }
    }
    let name = path.trim_start_matches('/').replace('/', ".");
    let note = json!({"returned": keep, "total": total});
    match root.get_mut("truncated_lists") {
        Some(Value::Object(notes)) => {
            notes.insert(name, note);
        }
        _ => root["truncated_lists"] = json!({ name: note }),
    }
}

/// Enforces the global response byte budget on a JSON tool payload.
///
/// If the serialized payload exceeds `max_bytes`, shortens the longest lists at any
/// depth, then long text fields, and annotates the result with `truncated: true`,
/// `truncated_lists`, `byte_length`, `max_response_bytes`, and `truncation_hint`.
/// Counters are never dropped to make room.
pub fn enforce_response_budget(value: Value, max_bytes: usize) -> (Value, String) {
    let budget = max_bytes.max(MIN_MAX_RESPONSE_BYTES);
    let raw = serde_json::to_string(&value).unwrap_or_default();
    if raw.len() <= budget {
        return (value, raw);
    }
    let orig_byte_len = raw.len();
    let hint = format!(
        "Response ({orig_byte_len} bytes) exceeded the {budget}-byte budget. Narrow the request using `offset`/`limit`, filters, `summary_only: true`, or write output to disk with `save_to`/`save_svg`/`csv_path`."
    );

    if let Value::Object(mut map) = value {
        map.insert("truncated".into(), json!(true));
        map.insert("byte_length".into(), json!(orig_byte_len));
        map.insert("max_response_bytes".into(), json!(budget));
        map.insert("truncation_hint".into(), json!(hint));

        // 1. Shorten the longest lists, wherever they are nested.
        let mut root = Value::Object(map);
        shrink_lists(&mut root, budget);
        let Value::Object(map) = root else {
            unreachable!()
        };

        let after_arrays = Value::Object(map);
        let serialized = serde_json::to_string(&after_arrays).unwrap_or_default();
        if serialized.len() <= budget {
            return (after_arrays, serialized);
        }

        // 2. Try shrinking large text fields (markdown, csv, svg, text, source).
        let Value::Object(mut map) = after_arrays else {
            unreachable!()
        };
        for &key in TEXT_FIELD_KEYS {
            let current_len = serde_json::to_string(&map).map_or(usize::MAX, |s| s.len());
            if current_len <= budget {
                break;
            }
            let Some(Value::String(orig_text)) = map.remove(key) else {
                continue;
            };
            let suffix = "\n... [truncated]";
            map.insert(key.into(), Value::String(String::new()));
            let base_len = serde_json::to_string(&map).map_or(usize::MAX, |s| s.len());
            if base_len + suffix.len() >= budget {
                map.insert(key.into(), Value::String(suffix.trim_start().to_owned()));
                continue;
            }
            // Binary search raw byte prefix length since JSON escaping can expand chars.
            let mut lo = 0usize;
            let mut hi = orig_text.len().min(budget.saturating_sub(base_len));
            let mut best = 0usize;
            while lo <= hi {
                let mid = lo + (hi - lo) / 2;
                let cut = floor_char_boundary(&orig_text, mid);
                let mut candidate = String::with_capacity(cut + suffix.len());
                candidate.push_str(&orig_text[..cut]);
                candidate.push_str(suffix);
                map.insert(key.into(), Value::String(candidate));
                let sz = serde_json::to_string(&map).map_or(usize::MAX, |s| s.len());
                if sz <= budget {
                    best = cut;
                    if mid == orig_text.len() {
                        break;
                    }
                    lo = mid + 1;
                } else if mid == 0 {
                    break;
                } else {
                    hi = mid - 1;
                }
            }
            let mut final_text = String::with_capacity(best + suffix.len());
            final_text.push_str(&orig_text[..best]);
            final_text.push_str(suffix);
            map.insert(key.into(), Value::String(final_text));
        }

        let after_text = Value::Object(map);
        let serialized = serde_json::to_string(&after_text).unwrap_or_default();
        if serialized.len() <= budget {
            return (after_text, serialized);
        }

        // 3. Fallback: keep compact scalar metadata + list of omitted heavy fields.
        let Value::Object(map) = after_text else {
            unreachable!()
        };
        let mut compact = serde_json::Map::new();
        let mut omitted = Vec::new();
        for (k, v) in map {
            match &v {
                Value::Bool(_) | Value::Number(_) | Value::Null => {
                    compact.insert(k, v);
                }
                Value::String(s) if s.len() <= 240 => {
                    compact.insert(k, v);
                }
                _ => {
                    // Counters and flags of a nested report outlive its lists.
                    if let Value::Object(nested) = &v {
                        let kept: serde_json::Map<String, Value> = nested
                            .iter()
                            .filter(|(_, v)| v.is_number() || v.is_boolean())
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        if !kept.is_empty() {
                            compact.insert(k.clone(), Value::Object(kept));
                        }
                    }
                    omitted.push(k);
                }
            }
        }
        compact.insert("truncated".into(), json!(true));
        compact.insert("byte_length".into(), json!(orig_byte_len));
        compact.insert("max_response_bytes".into(), json!(budget));
        compact.insert("truncation_hint".into(), json!(hint));
        if !omitted.is_empty() {
            compact.insert("omitted_fields".into(), json!(omitted));
        }
        let compact_val = Value::Object(compact);
        let compact_str = serde_json::to_string(&compact_val).unwrap_or_default();
        if compact_str.len() <= budget {
            return (compact_val, compact_str);
        }
    }

    let minimal = json!({
        "truncated": true,
        "byte_length": orig_byte_len,
        "max_response_bytes": budget,
        "truncation_hint": hint
    });
    let minimal_str = serde_json::to_string(&minimal).unwrap_or_default();
    (minimal, minimal_str)
}

/// Concise human/LLM summary emitted in `content[0].text` for payloads larger than
/// [`INLINE_TEXT_JSON_THRESHOLD`], avoiding double-token serialization while keeping
/// `structuredContent` complete.
pub fn summarize_large_payload(val: &Value, byte_len: usize) -> String {
    let Some(obj) = val.as_object() else {
        return format!(
            "Structured JSON payload ({byte_len} bytes). Full data is in `structuredContent`."
        );
    };
    let truncated = obj
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let trunc_note = if truncated {
        match obj.get("next_offset").and_then(Value::as_u64) {
            Some(next) => format!(", truncated=true, next_offset={next}"),
            None => ", truncated=true".to_owned(),
        }
    } else {
        String::new()
    };

    if let (Some(returned), Some(total)) = (
        obj.get("returned").and_then(Value::as_u64),
        obj.get("total").and_then(Value::as_u64),
    ) {
        let offset = obj.get("offset").and_then(Value::as_u64).unwrap_or(0);
        return format!(
            "Structured JSON payload ({byte_len} bytes; returned {returned}/{total}, offset={offset}{trunc_note}). Full data is in `structuredContent`."
        );
    }
    if let Some(screen) = obj.get("screen").and_then(Value::as_str) {
        return format!(
            "Screen `{screen}` result ({byte_len} bytes{trunc_note}). Full structured metadata/SVG is in `structuredContent`."
        );
    }
    if obj.contains_key("markdown") {
        let lines = obj.get("lines").and_then(Value::as_u64).unwrap_or(0);
        return format!(
            "Markdown documentation payload ({byte_len} bytes, {lines} lines{trunc_note}). Full data is in `structuredContent` (pass `save_to` to write directly to disk)."
        );
    }
    let keys: Vec<&str> = obj.keys().take(8).map(String::as_str).collect();
    format!(
        "Structured JSON payload ({byte_len} bytes{trunc_note}; keys: {}). Full data is in `structuredContent`.",
        keys.join(", ")
    )
}

pub fn format_tool_result(r: CeResult<Value>, max_bytes: usize) -> CallToolResult {
    match r {
        Ok(v) => {
            let (bounded, serialized) = enforce_response_budget(v, max_bytes);
            let text_block = if serialized.len() <= INLINE_TEXT_JSON_THRESHOLD {
                serialized
            } else {
                summarize_large_payload(&bounded, serialized.len())
            };
            let mut res = CallToolResult::success(vec![ContentBlock::text(text_block)]);
            res.structured_content = Some(bounded);
            res
        }
        Err(e) => {
            let payload = json!({"error": e});
            let mut r = CallToolResult::error(vec![ContentBlock::text(payload.to_string())]);
            r.structured_content = Some(payload);
            r
        }
    }
}

pub fn format_tool_result_with_image(
    r: CeResult<(Value, Option<String>)>,
    max_bytes: usize,
) -> CallToolResult {
    match r {
        Ok((v, Some(b64))) => {
            let (bounded, serialized) = enforce_response_budget(v, max_bytes);
            let text_block = if serialized.len() <= INLINE_TEXT_JSON_THRESHOLD {
                serialized
            } else {
                summarize_large_payload(&bounded, serialized.len())
            };
            let mut res = CallToolResult::success(vec![
                ContentBlock::text(text_block),
                ContentBlock::image(b64, "image/png"),
            ]);
            res.structured_content = Some(bounded);
            res
        }
        Ok((v, None)) => format_tool_result(Ok(v), max_bytes),
        Err(e) => format_tool_result(Err(e), max_bytes),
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
