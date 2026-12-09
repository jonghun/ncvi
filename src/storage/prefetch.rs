use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use super::{CachedStorage, SliceRequest};

struct QueueState {
    pending: VecDeque<SliceRequest>,
    shutdown: bool,
}

pub struct SlicePrefetcher {
    shared: Arc<(Mutex<QueueState>, Condvar)>,
    completed: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl SlicePrefetcher {
    pub fn spawn(storage: Arc<CachedStorage>) -> Self {
        let shared = Arc::new((
            Mutex::new(QueueState {
                pending: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let completed = Arc::new(AtomicU64::new(0));

        let shared_bg = Arc::clone(&shared);
        let completed_bg = Arc::clone(&completed);

        let worker = thread::Builder::new()
            .name("ncvi-prefetch".to_string())
            .spawn(move || {
                let (lock, cvar) = &*shared_bg;
                loop {
                    let next_req = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while guard.pending.is_empty() && !guard.shutdown {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.shutdown {
                            break;
                        }
                        guard.pending.pop_front()
                    };

                    if let Some(req) = next_req {
                        if storage.contains(&req.to_key()) {
                            continue;
                        }
                        if storage.get_slice_2d(&req).is_ok() {
                            completed_bg.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            })
            .ok();

        Self {
            shared,
            completed,
            worker,
        }
    }

    pub fn schedule_time_neighbors(
        &self,
        vars: &[String],
        t: usize,
        t_len: usize,
        z: usize,
        e: usize,
        direction: isize,
    ) {
        if vars.is_empty() || t_len <= 1 {
            return;
        }
        let offsets: &[isize] = if direction < 0 {
            &[-1, -2, 1]
        } else {
            &[1, 2, -1]
        };

        let mut batch = VecDeque::with_capacity(offsets.len() * vars.len());
        for &delta in offsets {
            let target_t = t as isize + delta;
            if target_t >= 0 && (target_t as usize) < t_len {
                for var in vars {
                    batch.push_back(SliceRequest::new(var.clone(), target_t as usize, z, e));
                }
            }
        }
        self.replace_queue(batch);
    }

    pub fn replace_queue(&self, batch: VecDeque<SliceRequest>) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            if guard.shutdown {
                return;
            }
            guard.pending = batch;
            cvar.notify_one();
        }
    }

    pub fn prefetched_count(&self) -> u64 {
        self.completed.load(Ordering::Relaxed)
    }
}

impl Drop for SlicePrefetcher {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            guard.pending.clear();
            cvar.notify_all();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
