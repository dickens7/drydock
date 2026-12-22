use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use drydock_transport::CancelFlag;
use tokio::sync::{Mutex, Notify, OwnedMutexGuard};

/// Bounded concurrent download pool with dynamically adjustable limit (`1..=4`).
/// Dropping a [`DownloadPermit`] always frees its slot, even on cancellation or error.
#[derive(Clone)]
pub struct DownloadPool {
    inner: Arc<PoolInner>,
}

struct PoolInner {
    running: AtomicUsize,
    limit: AtomicUsize,
    notify: Notify,
}

pub struct DownloadPermit {
    inner: Arc<PoolInner>,
}

impl Drop for DownloadPermit {
    fn drop(&mut self) {
        self.inner.running.fetch_sub(1, Ordering::SeqCst);
        self.inner.notify.notify_one();
    }
}

impl DownloadPool {
    pub fn new(limit: usize) -> Self {
        Self {
            inner: Arc::new(PoolInner {
                running: AtomicUsize::new(0),
                limit: AtomicUsize::new(limit.clamp(1, 4)),
                notify: Notify::new(),
            }),
        }
    }

    pub fn set_limit(&self, limit: usize) {
        self.inner.limit.store(limit.clamp(1, 4), Ordering::SeqCst);
        self.inner.notify.notify_waiters();
    }

    pub async fn acquire(&self) -> DownloadPermit {
        loop {
            let current = self.inner.running.load(Ordering::SeqCst);
            let max = self.inner.limit.load(Ordering::SeqCst);
            if current < max
                && self
                    .inner
                    .running
                    .compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                return DownloadPermit {
                    inner: Arc::clone(&self.inner),
                };
            }
            self.inner.notify.notified().await;
        }
    }

    /// Acquires a download slot or returns `None` immediately if `cancel` is triggered.
    pub async fn acquire_cancellable(&self, cancel: &CancelFlag) -> Option<DownloadPermit> {
        if cancel.is_cancelled() {
            return None;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            permit = self.acquire() => {
                if cancel.is_cancelled() {
                    drop(permit);
                    None
                } else {
                    Some(permit)
                }
            }
        }
    }
}

/// Serializes all system-level installers (NSIS / MSI / VS Build Tools) so Windows
/// Installer's global mutex never collides across concurrent install requests.
#[derive(Clone, Default)]
pub struct InstallQueue {
    lock: Arc<Mutex<()>>,
}

pub struct InstallTurn {
    _guard: OwnedMutexGuard<()>,
}

impl InstallQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn acquire(&self) -> InstallTurn {
        let guard = Arc::clone(&self.lock).lock_owned().await;
        InstallTurn { _guard: guard }
    }

    pub async fn acquire_cancellable(&self, cancel: &CancelFlag) -> Option<InstallTurn> {
        if cancel.is_cancelled() {
            return None;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            turn = self.acquire() => {
                if cancel.is_cancelled() {
                    drop(turn);
                    None
                } else {
                    Some(turn)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn download_pool_enforces_concurrency_limit_and_releases_on_drop() {
        let pool = DownloadPool::new(1);
        let p1 = pool.acquire().await;
        assert_eq!(pool.inner.running.load(Ordering::SeqCst), 1);

        let pool2 = pool.clone();
        let waiter = tokio::spawn(async move { pool2.acquire().await });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        drop(p1);
        let p2 = waiter.await.unwrap();
        assert_eq!(pool.inner.running.load(Ordering::SeqCst), 1);
        drop(p2);
        assert_eq!(pool.inner.running.load(Ordering::SeqCst), 0);
    }
}
