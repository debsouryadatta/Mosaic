//! Bounded LRU thumbnail cache.
//!
//! Thumbnails live as `<key>-<version>.jpg` in one flat directory. The index is kept in
//! memory and rebuilt from the directory at startup, with file mtimes standing in for the
//! last access time, so there is no separate index file that could drift out of sync.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

/// Reads refresh a file's mtime at most this often.
const TOUCH_INTERVAL: Duration = Duration::from_secs(60);

struct Entry {
    version: String,
    size: u64,
    seq: u64,
    touched: SystemTime,
}

#[derive(Default)]
struct Index {
    entries: HashMap<String, Entry>,
    /// Access order, oldest first.
    order: BTreeMap<u64, String>,
    bytes: u64,
    next_seq: u64,
    cap: u64,
}

impl Index {
    fn insert(&mut self, key: String, version: String, size: u64, touched: SystemTime) {
        self.remove(&key);
        let seq = self.next_seq;
        self.next_seq += 1;
        self.bytes += size;
        self.order.insert(seq, key.clone());
        self.entries.insert(key, Entry { version, size, seq, touched });
    }

    fn remove(&mut self, key: &str) -> Option<Entry> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.seq);
        self.bytes -= entry.size;
        Some(entry)
    }

    fn mark_used(&mut self, key: &str) {
        let seq = self.next_seq;
        if let Some(entry) = self.entries.get_mut(key) {
            self.next_seq += 1;
            self.order.remove(&entry.seq);
            entry.seq = seq;
            self.order.insert(seq, key.to_string());
        }
    }
}

pub struct ThumbCache {
    dir: PathBuf,
    index: Mutex<Index>,
}

fn short_hash(input: &str) -> String {
    hex::encode(&Sha256::digest(input.as_bytes())[..16])
}

impl ThumbCache {
    pub fn open(dir: PathBuf, cap_bytes: u64) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let mut found = Vec::new();
        for entry in fs::read_dir(&dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tmp") {
                let _ = fs::remove_file(entry.path());
                continue;
            }
            let Some((key, version)) = name.strip_suffix(".jpg").and_then(|s| s.split_once('-')) else {
                continue;
            };
            if let Ok(meta) = entry.metadata() {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                found.push((modified, key.to_string(), version.to_string(), meta.len()));
            }
        }
        found.sort();
        let mut index = Index { cap: cap_bytes, ..Index::default() };
        for (modified, key, version, size) in found {
            // Two versions of one thumbnail can only be left behind by a crash; keep the newest.
            if let Some(old) = index.entries.get(&key) {
                let _ = fs::remove_file(dir.join(format!("{key}-{}.jpg", old.version)));
            }
            index.insert(key, version, size, modified);
        }
        let cache = Self { dir, index: Mutex::new(index) };
        cache.evict(&mut cache.lock());
        Ok(cache)
    }

    fn lock(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file_path(&self, key: &str, version: &str) -> PathBuf {
        self.dir.join(format!("{key}-{version}.jpg"))
    }

    fn evict(&self, index: &mut Index) {
        while index.bytes > index.cap {
            let Some(key) = index.order.values().next().cloned() else { break };
            if let Some(entry) = index.remove(&key) {
                let _ = fs::remove_file(self.file_path(&key, &entry.version));
            }
        }
    }

    /// Looks up a thumbnail. With `version: None` (source unreachable, e.g. the drive was
    /// unplugged) any cached version is good enough; otherwise a stale version is a miss.
    pub fn get(&self, id: &str, version: Option<&str>) -> Option<Vec<u8>> {
        let key = short_hash(id);
        let mut index = self.lock();
        let entry = index.entries.get_mut(&key)?;
        if version.is_some_and(|v| short_hash(v) != entry.version) {
            return None;
        }
        let path = self.file_path(&key, &entry.version);
        let Ok(bytes) = fs::read(&path) else {
            index.remove(&key);
            return None;
        };
        let now = SystemTime::now();
        if now.duration_since(entry.touched).is_ok_and(|age| age > TOUCH_INTERVAL) {
            entry.touched = now;
            if let Ok(file) = fs::File::options().append(true).open(&path) {
                let _ = file.set_modified(now);
            }
        }
        index.mark_used(&key);
        Some(bytes)
    }

    pub fn put(&self, id: &str, version: &str, bytes: &[u8]) -> io::Result<()> {
        let key = short_hash(id);
        let version = short_hash(version);
        let size = bytes.len() as u64;
        let mut index = self.lock();
        if let Some(old) = index.remove(&key) {
            let _ = fs::remove_file(self.file_path(&key, &old.version));
        }
        if size > index.cap {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{key}.tmp"));
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, self.file_path(&key, &version))?;
        index.insert(key, version, size, SystemTime::now());
        self.evict(&mut index);
        Ok(())
    }

    /// `(bytes, item_count)`
    pub fn stats(&self) -> (u64, u64) {
        let index = self.lock();
        (index.bytes, index.entries.len() as u64)
    }

    pub fn cap_bytes(&self) -> u64 {
        self.lock().cap
    }

    pub fn set_cap(&self, cap_bytes: u64) {
        let mut index = self.lock();
        index.cap = cap_bytes;
        self.evict(&mut index);
    }

    pub fn purge(&self) -> io::Result<()> {
        let mut index = self.lock();
        let cap = index.cap;
        let entries = std::mem::take(&mut index.entries);
        *index = Index { cap, ..Index::default() };
        let mut first_error = None;
        for (key, entry) in entries {
            match fs::remove_file(self.file_path(&key, &entry.version)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    // Still on disk, so it still counts.
                    index.insert(key, entry.version, entry.size, entry.touched);
                    first_error.get_or_insert(e);
                }
                _ => {}
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(cap: u64) -> (tempfile::TempDir, ThumbCache) {
        let dir = tempfile::tempdir().unwrap();
        let cache = ThumbCache::open(dir.path().join("thumbs"), cap).unwrap();
        (dir, cache)
    }

    #[test]
    fn evicts_least_recently_used_first() {
        let (_dir, cache) = cache(300);
        for id in ["a", "b", "c"] {
            cache.put(id, "1", &[0; 100]).unwrap();
        }
        assert!(cache.get("a", Some("1")).is_some());
        cache.put("d", "1", &[0; 100]).unwrap();

        assert!(cache.get("b", Some("1")).is_none(), "b was least recently used");
        for id in ["a", "c", "d"] {
            assert!(cache.get(id, Some("1")).is_some(), "{id} should survive");
        }
        assert_eq!(cache.stats(), (300, 3));
        assert_eq!(fs::read_dir(cache.dir()).unwrap().count(), 3);
    }

    #[test]
    fn lowering_the_cap_evicts_and_oversized_entries_are_skipped() {
        let (_dir, cache) = cache(300);
        for id in ["a", "b", "c"] {
            cache.put(id, "1", &[0; 100]).unwrap();
        }
        cache.set_cap(150);
        assert_eq!(cache.stats(), (100, 1));
        cache.put("huge", "1", &[0; 151]).unwrap();
        assert!(cache.get("huge", None).is_none());
        assert!(cache.get("c", None).is_some());
    }

    #[test]
    fn replacing_an_entry_does_not_double_count() {
        let (_dir, cache) = cache(1000);
        cache.put("a", "1", &[0; 100]).unwrap();
        cache.put("a", "2", &[0; 50]).unwrap();
        assert_eq!(cache.stats(), (50, 1));
        assert!(cache.get("a", Some("1")).is_none(), "stale version");
        assert_eq!(cache.get("a", None).unwrap().len(), 50);
    }

    #[test]
    fn survives_reopen_and_purges() {
        let (dir, cache) = cache(1000);
        cache.put("a", "1", b"hello").unwrap();
        drop(cache);
        let cache = ThumbCache::open(dir.path().join("thumbs"), 1000).unwrap();
        assert_eq!(cache.get("a", Some("1")).unwrap(), b"hello");
        cache.purge().unwrap();
        assert_eq!(cache.stats(), (0, 0));
        assert_eq!(fs::read_dir(cache.dir()).unwrap().count(), 0);
    }
}
