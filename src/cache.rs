//! # Object LRU Cache
//!
//! Provides a bounded, thread-safe in-memory LRU cache for decompressed Git objects
//! (blobs, trees, commits) to avoid redundant disk reads and zlib decompression within
//! a single CLI invocation.
//!
//! ## Policies
//!
//! - **Capacity:** Enforced as [`NonZeroUsize`] at the API boundary so `capacity == 0`
//!   is rejected at compile/call time.
//! - **Mutex poisoning:** Poisoned locks are skipped safely (`get` returns `None`,
//!   `put`/`clear` are no-ops) because the immutable on-disk object database is always
//!   the source of truth.

use crate::plumbing::objects::Object;
use lru::LruCache;
use std::num::NonZeroUsize;
use std::sync::{LazyLock, Mutex};

const fn non_zero(value: usize) -> NonZeroUsize {
    match NonZeroUsize::new(value) {
        Some(n) => n,
        None => panic!("cache capacity must be non-zero"),
    }
}

const DEFAULT_OBJECT_CAPACITY: NonZeroUsize = non_zero(1000);

/// Thread-safe LRU cache for decompressed Git objects keyed by SHA-1 hash.
pub struct ObjectCache {
    cache: Mutex<LruCache<String, Object>>,
}

impl ObjectCache {
    /// Create a new object cache with the specified non-zero capacity.
    /// Capacity determines how many objects can be cached before eviction begins.
    pub fn new(capacity: NonZeroUsize) -> Self {
        let cache = LruCache::new(capacity);
        ObjectCache {
            cache: Mutex::new(cache),
        }
    }

    /// Retrieve an object from cache by its hash.
    /// Returns `None` if the object is not cached, has been evicted, or the lock is poisoned.
    pub fn get(&self, hash: &str) -> Option<Object> {
        self.cache.lock().ok()?.get(hash).cloned()
    }

    /// Store an object in the cache with LRU eviction.
    /// If the cache is at capacity, the least recently used object is evicted.
    /// Silently skipped if the lock is poisoned.
    pub fn put(&self, hash: String, object: Object) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.put(hash, object);
        }
    }

    /// Clear all cached objects (useful for testing or memory cleanup).
    /// Silently skipped if the lock is poisoned.
    #[cfg(test)]
    pub fn clear(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
    }

    /// Get current number of cached objects (for monitoring/debugging).
    /// Returns `0` if the lock is poisoned.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.cache.lock().map(|cache| cache.len()).unwrap_or(0)
    }

    /// Check if cache is empty (useful for testing).
    /// Returns `true` if the lock is poisoned.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.cache
            .lock()
            .map(|cache| cache.is_empty())
            .unwrap_or(true)
    }

    /// Get cache capacity (maximum number of objects that can be cached).
    /// Returns `0` if the lock is poisoned.
    #[cfg(test)]
    pub fn cap(&self) -> usize {
        self.cache
            .lock()
            .map(|cache| cache.cap().get())
            .unwrap_or(0)
    }
}

/// Global singleton instance of [`ObjectCache`] used across Grit operations.
pub static GLOBAL_CACHE: LazyLock<ObjectCache> =
    LazyLock::new(|| ObjectCache::new(DEFAULT_OBJECT_CAPACITY));

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plumbing::objects::ObjectType;

    #[test]
    fn object_cache_helpers() {
        let cache = ObjectCache::new(non_zero(10));
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.cap(), 10);

        let obj = Object {
            obj_type: ObjectType::Blob,
            content: b"hi".to_vec(),
        };
        cache.put("abc".to_string(), obj);
        assert!(!cache.is_empty());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("abc").unwrap().content, b"hi".to_vec());

        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn poisoned_object_cache_skips_safely() {
        let cache = ObjectCache::new(non_zero(2));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.cache.lock().unwrap();
            panic!("intentional poison");
        }));
        assert!(cache.cache.is_poisoned());

        cache.put(
            "k".into(),
            Object {
                obj_type: ObjectType::Blob,
                content: b"hi".to_vec(),
            },
        );
        assert!(cache.get("k").is_none());
        assert_eq!(cache.len(), 0);
        assert!(cache.is_empty());
        assert_eq!(cache.cap(), 0);
        cache.clear();
    }
}
