//! Thread-safe mtime/size-keyed in-memory cache for parsed Control Expert exchange files.

use super::model::ProjectDoc;
use super::parse::parse_file;
use crate::error::{Error, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const MAX_CACHE_ENTRIES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Debug, Default)]
struct CacheInner {
    entries: HashMap<CacheKey, (u64, Arc<ProjectDoc>)>,
    tick: u64,
    hits: u64,
    misses: u64,
}

/// Thread-safe LRU cache of parsed `.XEF`/`.ZEF`/`.XSY`/`.XFM` files.
#[derive(Debug, Default, Clone)]
pub struct XefCache {
    inner: Arc<Mutex<CacheInner>>,
}

impl XefCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads a parsed `ProjectDoc` from cache if `(path, mtime, size)` matches, or parses from disk.
    pub fn load(&self, path: &Path) -> Result<(Arc<ProjectDoc>, bool)> {
        let meta = std::fs::metadata(path).map_err(|e| {
            Error::new(
                "file_error",
                format!("Could not access {}: {e}", path.display()),
            )
        })?;
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let key = CacheKey {
            path: canonical,
            modified: meta.modified().ok(),
            len: meta.len(),
        };

        {
            let mut guard = self.inner.lock().unwrap();
            let next_tick = guard.tick + 1;
            if let Some((used_at, doc)) = guard.entries.get_mut(&key) {
                let doc = doc.clone();
                *used_at = next_tick;
                guard.tick = next_tick;
                guard.hits += 1;
                return Ok((doc, true));
            }
        }

        let doc = Arc::new(parse_file(path)?);
        let mut guard = self.inner.lock().unwrap();
        guard.tick += 1;
        guard.misses += 1;
        let tick = guard.tick;
        if guard.entries.len() >= MAX_CACHE_ENTRIES
            && let Some(oldest_key) = guard
                .entries
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            guard.entries.remove(&oldest_key);
        }
        guard.entries.insert(key, (tick, doc.clone()));
        Ok((doc, false))
    }

    pub fn invalidate(&self, path: &Path) {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut guard = self.inner.lock().unwrap();
        guard.entries.retain(|k, _| k.path != canonical);
    }

    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.entries.clear();
    }

    pub fn stats(&self) -> (usize, u64, u64) {
        let guard = self.inner.lock().unwrap();
        (guard.entries.len(), guard.hits, guard.misses)
    }
}
