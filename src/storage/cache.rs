use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lru::LruCache;

use super::{
    DatasetMetadata, Profile1D, Slice2D, SliceKey, SliceRequest, StorageBackend, StorageError,
    TimeSeriesRequest, XSecRequest,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct CacheMetrics {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
    pub capacity: usize,
    pub derived_hits: u64,
    pub derived_entries: usize,
    pub derived_capacity: usize,
}

pub struct CachedStorage {
    inner: Box<dyn StorageBackend>,
    cache: Mutex<LruCache<SliceKey, Arc<Slice2D>>>,
    derived_cache: Mutex<LruCache<String, Arc<Slice2D>>>,
    hits: AtomicU64,
    misses: AtomicU64,
    derived_hits: AtomicU64,
}

impl CachedStorage {
    pub fn new(inner: Box<dyn StorageBackend>, capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).expect("capacity >= 1");
        let derived_cap = NonZeroUsize::new((capacity / 2).clamp(16, 64)).expect("derived_cap >= 1");
        Self {
            inner,
            cache: Mutex::new(LruCache::new(cap)),
            derived_cache: Mutex::new(LruCache::new(derived_cap)),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            derived_hits: AtomicU64::new(0),
        }
    }

    pub fn metadata(&self) -> &DatasetMetadata {
        self.inner.metadata()
    }

    pub fn backend(&self) -> &dyn StorageBackend {
        self.inner.as_ref()
    }

    pub fn source_path_at(&self, t: usize, e: usize) -> Option<std::path::PathBuf> {
        self.inner.source_path_at(t, e)
    }

    pub fn all_source_paths(&self) -> Vec<std::path::PathBuf> {
        self.inner.all_source_paths()
    }

    pub fn contains(&self, key: &SliceKey) -> bool {
        self.cache.lock().is_ok_and(|guard| guard.contains(key))
    }

    pub fn get_slice_2d(&self, req: &SliceRequest) -> Result<Arc<Slice2D>, StorageError> {
        let key = req.to_key();
        if let Ok(mut guard) = self.cache.lock()
            && let Some(cached) = guard.get(&key)
        {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Arc::clone(cached));
        }

        self.misses.fetch_add(1, Ordering::Relaxed);
        let slice = Arc::new(self.inner.read_slice_2d(req)?);
        if let Ok(mut guard) = self.cache.lock() {
            guard.put(key, Arc::clone(&slice));
        }
        Ok(slice)
    }

    pub fn read_slice_2d_streaming(
        &self,
        req: &SliceRequest,
    ) -> Result<Arc<Slice2D>, StorageError> {
        let key = req.to_key();
        if let Ok(mut guard) = self.cache.lock()
            && let Some(cached) = guard.get(&key)
        {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Arc::clone(cached));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        Ok(Arc::new(self.inner.read_slice_2d(req)?))
    }

    pub fn get_derived(&self, key: &str) -> Option<Arc<Slice2D>> {
        let mut guard = self.derived_cache.lock().ok()?;
        let hit = guard.get(key).map(Arc::clone);
        if hit.is_some() {
            self.derived_hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    pub fn put_derived(&self, key: String, slice: Arc<Slice2D>) {
        if let Ok(mut guard) = self.derived_cache.lock() {
            guard.put(key, slice);
        }
    }

    pub fn read_time_series(&self, req: &TimeSeriesRequest) -> Result<Profile1D, StorageError> {
        self.inner.read_time_series(req)
    }

    pub fn read_xsec(&self, req: &XSecRequest) -> Result<Slice2D, StorageError> {
        self.inner.read_xsec(req)
    }

    pub fn clear_cache(&self) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.derived_cache.lock() {
            guard.clear();
        }
    }

    pub fn metrics(&self) -> CacheMetrics {
        let (entries, capacity) = self
            .cache
            .lock()
            .map(|g| (g.len(), g.cap().get()))
            .unwrap_or((0, 0));
        let (derived_entries, derived_capacity) = self
            .derived_cache
            .lock()
            .map(|g| (g.len(), g.cap().get()))
            .unwrap_or((0, 0));
        CacheMetrics {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            entries,
            capacity,
            derived_hits: self.derived_hits.load(Ordering::Relaxed),
            derived_entries,
            derived_capacity,
        }
    }
}
