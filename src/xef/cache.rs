//! Thread-safe canonical-path-keyed LRU cache for parsed Control Expert exchange files
//! with byte-budget eviction, content-fingerprint freshness checks, singleflight deduplication,
//! deletion-safe invalidation, and poisoned-mutex recovery.

use super::model::ProjectDoc;
use super::parse::parse_file;
use crate::error::{Error, ErrorCode, Result};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::SystemTime;

/// Default maximum number of cached projects.
pub const MAX_CACHE_ENTRIES: usize = 16;

/// Default maximum approximate memory footprint across all cached projects (256 MiB).
pub const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// Files up to this size are hashed in full for content-fingerprint freshness checks.
/// Larger files hash length plus 64 KiB head/middle/tail windows to avoid scanning huge files on every hit.
const FULL_HASH_THRESHOLD_BYTES: u64 = 2 * 1024 * 1024;
const SAMPLE_WINDOW_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    content_fingerprint: u128,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    modified: Option<SystemTime>,
    len: u64,
    content_fingerprint: u128,
    last_used: u64,
    approx_bytes: usize,
    doc: Arc<ProjectDoc>,
}

impl CacheEntry {
    fn matches(&self, stamp: &FileStamp) -> bool {
        self.modified == stamp.modified
            && self.len == stamp.len
            && self.content_fingerprint == stamp.content_fingerprint
    }
}

#[derive(Debug)]
struct CacheInner {
    entries: HashMap<PathBuf, CacheEntry>,
    total_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    tick: u64,
    hits: u64,
    misses: u64,
    invalidation_epoch: u64,
}

impl CacheInner {
    fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            max_entries,
            max_bytes,
            tick: 0,
            hits: 0,
            misses: 0,
            invalidation_epoch: 0,
        }
    }
}

/// Thread-safe LRU cache of parsed `.XEF`/`.ZEF`/`.XSY`/`.XFM` files.
#[derive(Debug, Clone)]
pub struct XefCache {
    inner: Arc<Mutex<CacheInner>>,
    in_flight: Arc<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>>,
}

impl Default for XefCache {
    fn default() -> Self {
        Self::new()
    }
}

fn lock_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl XefCache {
    /// Creates a cache with default entry-count (`MAX_CACHE_ENTRIES`) and byte (`MAX_CACHE_BYTES`) limits.
    pub fn new() -> Self {
        Self::with_limits(MAX_CACHE_ENTRIES, MAX_CACHE_BYTES)
    }

    /// Creates a cache with custom entry-count and total approximate byte-budget limits.
    pub fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CacheInner::with_limits(max_entries, max_bytes))),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Loads a parsed `ProjectDoc` from cache if `(canonical_path, mtime, len, fingerprint)` matches,
    /// or parses from disk using singleflight deduplication per canonical path.
    pub fn load(&self, path: &Path) -> Result<(Arc<ProjectDoc>, bool)> {
        self.load_with(path, parse_file)
    }

    /// Like [`Self::load`], using a custom parser function on cache misses.
    pub fn load_with<F>(&self, path: &Path, parser: F) -> Result<(Arc<ProjectDoc>, bool)>
    where
        F: FnOnce(&Path) -> Result<ProjectDoc>,
    {
        let canonical = normalize_path_for_cache(path);
        let stamp = compute_file_stamp(path)?;

        // Fast path: check cache without acquiring the per-key singleflight lock.
        {
            let mut guard = lock_recover(&self.inner);
            let next_tick = guard.tick.saturating_add(1);
            if let Some(entry) = guard.entries.get_mut(&canonical)
                && entry.matches(&stamp)
            {
                let doc = Arc::clone(&entry.doc);
                entry.last_used = next_tick;
                guard.tick = next_tick;
                guard.hits += 1;
                return Ok((doc, true));
            }
        }

        // Slow path: serialize concurrent misses for the same canonical path without holding
        // the global cache lock during disk I/O or XML parsing.
        let key_lock = self.acquire_flight_lock(&canonical);
        let _flight_guard = lock_recover(&key_lock);

        // Re-stat and re-check cache in case a peer thread just populated this entry.
        let stamp_before = compute_file_stamp(path)?;
        let epoch_before = {
            let mut guard = lock_recover(&self.inner);
            let next_tick = guard.tick.saturating_add(1);
            if let Some(entry) = guard.entries.get_mut(&canonical)
                && entry.matches(&stamp_before)
            {
                let doc = Arc::clone(&entry.doc);
                entry.last_used = next_tick;
                guard.tick = next_tick;
                guard.hits += 1;
                return Ok((doc, true));
            }
            guard.invalidation_epoch
        };

        let doc = Arc::new(parser(path)?);
        let stamp_after = compute_file_stamp(path).ok();
        let approx_bytes = doc.approx_memory_bytes();

        let mut guard = lock_recover(&self.inner);
        guard.tick = guard.tick.saturating_add(1);
        guard.misses += 1;
        let tick = guard.tick;

        // Guard against TOCTOU (file changed mid-parse) and concurrent invalidation.
        let unchanged =
            guard.invalidation_epoch == epoch_before && stamp_after.as_ref() == Some(&stamp_before);
        if unchanged {
            // Overwrite any stale entry for the same canonical path in-place first.
            if let Some(prev) = guard.entries.remove(&canonical) {
                guard.total_bytes = guard.total_bytes.saturating_sub(prev.approx_bytes);
            }

            if guard.max_entries > 0 && approx_bytes <= guard.max_bytes {
                while !guard.entries.is_empty()
                    && (guard.entries.len() >= guard.max_entries
                        || guard.total_bytes.saturating_add(approx_bytes) > guard.max_bytes)
                {
                    let Some(oldest_key) = guard
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.last_used)
                        .map(|(k, _)| k.clone())
                    else {
                        break;
                    };
                    if let Some(removed) = guard.entries.remove(&oldest_key) {
                        guard.total_bytes = guard.total_bytes.saturating_sub(removed.approx_bytes);
                    }
                }

                guard.total_bytes = guard.total_bytes.saturating_add(approx_bytes);
                guard.entries.insert(
                    canonical,
                    CacheEntry {
                        modified: stamp_before.modified,
                        len: stamp_before.len,
                        content_fingerprint: stamp_before.content_fingerprint,
                        last_used: tick,
                        approx_bytes,
                        doc: Arc::clone(&doc),
                    },
                );
            }
        }

        Ok((doc, false))
    }

    fn acquire_flight_lock(&self, canonical: &Path) -> Arc<Mutex<()>> {
        let mut map = lock_recover(&self.in_flight);
        if let Some(existing) = map.get(canonical).and_then(Weak::upgrade) {
            return existing;
        }
        if map.len() > 64 {
            map.retain(|_, w| w.strong_count() > 0);
        }
        let lock = Arc::new(Mutex::new(()));
        map.insert(canonical.to_path_buf(), Arc::downgrade(&lock));
        lock
    }

    /// Removes any cached entry matching `path`, even if the file or its parent directory
    /// has already been deleted from disk.
    pub fn invalidate(&self, path: &Path) {
        let normalized = normalize_path_for_cache(path);
        let raw_clean = lexical_clean(path);
        let mut guard = lock_recover(&self.inner);
        guard.invalidation_epoch = guard.invalidation_epoch.saturating_add(1);

        let keys_to_remove: Vec<PathBuf> = guard
            .entries
            .keys()
            .filter(|k| {
                **k == normalized
                    || paths_equivalent(k, &normalized)
                    || paths_equivalent(k, &raw_clean)
            })
            .cloned()
            .collect();

        for key in keys_to_remove {
            if let Some(removed) = guard.entries.remove(&key) {
                guard.total_bytes = guard.total_bytes.saturating_sub(removed.approx_bytes);
            }
        }
    }

    /// Clears all cached entries and resets the tracked byte total.
    pub fn clear(&self) {
        let mut guard = lock_recover(&self.inner);
        guard.entries.clear();
        guard.total_bytes = 0;
        guard.invalidation_epoch = guard.invalidation_epoch.saturating_add(1);
    }

    /// Returns `(entry_count, hits, misses)`.
    pub fn stats(&self) -> (usize, u64, u64) {
        let guard = lock_recover(&self.inner);
        (guard.entries.len(), guard.hits, guard.misses)
    }

    /// Returns the approximate total bytes currently held in the cache.
    pub fn cached_bytes(&self) -> usize {
        let guard = lock_recover(&self.inner);
        guard.total_bytes
    }
}

fn compute_file_stamp(path: &Path) -> Result<FileStamp> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        Error::new(
            ErrorCode::FileError,
            format!("Could not access {}: {e}", path.display()),
        )
    })?;
    let meta = file.metadata().map_err(|e| {
        Error::new(
            ErrorCode::FileError,
            format!("Could not read metadata for {}: {e}", path.display()),
        )
    })?;
    let len = meta.len();
    let modified = meta.modified().ok();
    let content_fingerprint = fingerprint_file(&mut file, len).map_err(|e| {
        Error::new(
            ErrorCode::FileError,
            format!("Could not fingerprint {}: {e}", path.display()),
        )
    })?;
    Ok(FileStamp {
        modified,
        len,
        content_fingerprint,
    })
}

/// Computes a fast 128-bit FNV-1a fingerprint over file contents.
fn fingerprint_file(file: &mut std::fs::File, len: u64) -> std::io::Result<u128> {
    const FNV_OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const FNV_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    fn hash_slice(mut hash: u128, data: &[u8]) -> u128 {
        for &b in data {
            hash ^= u128::from(b);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        hash
    }

    let mut hash = hash_slice(FNV_OFFSET, &len.to_le_bytes());
    let mut buf = [0u8; 16 * 1024];

    if len <= FULL_HASH_THRESHOLD_BYTES {
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash = hash_slice(hash, &buf[..n]);
        }
    } else {
        let mut read_window = |offset: u64, remaining: usize| -> std::io::Result<()> {
            file.seek(SeekFrom::Start(offset))?;
            let mut left = remaining;
            while left > 0 {
                let to_read = left.min(buf.len());
                let n = file.read(&mut buf[..to_read])?;
                if n == 0 {
                    break;
                }
                hash = hash_slice(hash, &buf[..n]);
                left -= n;
            }
            Ok(())
        };

        read_window(0, SAMPLE_WINDOW_BYTES)?;
        let mid = (len / 2).saturating_sub((SAMPLE_WINDOW_BYTES / 2) as u64);
        read_window(mid, SAMPLE_WINDOW_BYTES)?;
        let tail = len.saturating_sub(SAMPLE_WINDOW_BYTES as u64);
        read_window(tail, SAMPLE_WINDOW_BYTES)?;
    }

    Ok(hash)
}

/// Canonicalizes `path` when it exists, or resolves the deepest existing ancestor and rejoins
/// the remaining lexically-cleaned components so deleted files still resolve to their canonical key.
fn normalize_path_for_cache(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }

    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    let cleaned = lexical_clean(&abs);

    let mut tail = Vec::new();
    let mut cur = cleaned.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        } else {
            break;
        }
        if let Ok(canon_parent) = parent.canonicalize() {
            let mut rebuilt = canon_parent;
            for seg in tail.into_iter().rev() {
                rebuilt.push(seg);
            }
            return rebuilt;
        }
        cur = parent;
    }

    cleaned
}

fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn paths_equivalent(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        if a == b {
            return true;
        }
        fn norm_win(p: &Path) -> String {
            let s = p.to_string_lossy();
            let stripped = s
                .strip_prefix(r"\\?\UNC\")
                .map(|rest| format!(r"\\{rest}"))
                .or_else(|| s.strip_prefix(r"\\?\").map(str::to_owned))
                .unwrap_or_else(|| s.into_owned());
            stripped.replace('/', r"\").to_lowercase()
        }
        norm_win(a) == norm_win(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_from_poisoned_inner_and_in_flight_mutexes() {
        let cache = XefCache::new();

        // Poison `inner` mutex intentionally on a worker thread.
        let inner_clone = Arc::clone(&cache.inner);
        let _ = std::thread::spawn(move || {
            let _guard = inner_clone.lock().unwrap();
            panic!("intentional inner poison");
        })
        .join();
        assert!(cache.inner.is_poisoned());

        // Poison `in_flight` mutex intentionally on a worker thread.
        let flight_clone = Arc::clone(&cache.in_flight);
        let _ = std::thread::spawn(move || {
            let _guard = flight_clone.lock().unwrap();
            panic!("intentional in_flight poison");
        })
        .join();
        assert!(cache.in_flight.is_poisoned());

        // All cache operations must recover cleanly without panicking.
        assert_eq!(cache.stats(), (0, 0, 0));
        assert_eq!(cache.cached_bytes(), 0);
        cache.invalidate(Path::new("nonexistent.xef"));
        cache.clear();
        assert_eq!(cache.stats(), (0, 0, 0));
    }
}
