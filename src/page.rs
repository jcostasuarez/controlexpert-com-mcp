//! Pagination metadata shared by every answer that lists something.

use serde_json::{Value, json};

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
