//! Responses built from a live Comlink read, kept for a short time.
//!
//! swgoh.gg itself serves snapshots that are minutes to hours old, so the bridge keeps each response
//! it builds for a few minutes: a bot that asks for the same guild or player on every command costs
//! Comlink one read, not one per command.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use tokio::sync::OnceCell;

/// What Comlink said about an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The response body, in swgoh.gg's shape.
    Found(Bytes),
    /// The game has nothing with this id.
    NotFound,
}

#[derive(Debug, Clone)]
struct Built {
    outcome: Outcome,
    at: Instant,
}

/// One id's place in the cache. The cell is empty while the first request for the id is still reading
/// Comlink; every other request for it waits on the same cell instead of reading again.
#[derive(Debug, Default)]
struct Slot {
    built: OnceCell<Built>,
}

#[derive(Debug)]
pub struct Cache {
    ttl: Duration,
    capacity: usize,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
}

impl Cache {
    /// `ttl` is how long a response is served before it is built again; `capacity` is how many are
    /// remembered at once.
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self { ttl, capacity: capacity.max(1), slots: Mutex::default() }
    }

    /// The response for `key` and how long the client may keep it, built with `build` unless a current
    /// one is remembered. Requests that arrive while it is being built share the one build. A failure
    /// is not remembered: the next request builds again.
    pub async fn get<F, Fut>(&self, key: &str, build: F) -> anyhow::Result<(Outcome, Duration)>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = anyhow::Result<Outcome>>,
    {
        let slot = self.slot(key);
        let built = slot
            .built
            .get_or_try_init(|| async {
                let outcome = build().await?;
                anyhow::Ok(Built { outcome, at: Instant::now() })
            })
            .await?;
        Ok((built.outcome.clone(), self.ttl.saturating_sub(built.at.elapsed())))
    }

    /// The live slot for a key, replacing one whose response has aged out.
    fn slot(&self, key: &str) -> Arc<Slot> {
        let fresh = |slot: &Arc<Slot>| slot.built.get().is_none_or(|built| built.at.elapsed() < self.ttl);
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = slots.get(key).filter(|slot| fresh(slot)) {
            return Arc::clone(slot);
        }
        if slots.len() >= self.capacity {
            slots.retain(|_, slot| slot.built.get().is_some_and(|built| built.at.elapsed() < self.ttl));
        }
        if slots.len() >= self.capacity {
            // Every entry is still current. Dropping them costs a re-read each; growing without bound
            // costs the process.
            slots.clear();
        }
        let slot = Arc::new(Slot::default());
        slots.insert(key.to_owned(), Arc::clone(&slot));
        slot
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn found(text: &'static str) -> Outcome {
        Outcome::Found(Bytes::from_static(text.as_bytes()))
    }

    #[tokio::test]
    async fn remembers_a_response_and_forgets_a_failure() {
        let cache = Cache::new(Duration::from_secs(60), 8);
        let builds = AtomicUsize::new(0);
        let build = || async {
            builds.fetch_add(1, Ordering::SeqCst);
            Ok(found("a"))
        };
        assert_eq!(cache.get("k", build).await.unwrap().0, found("a"));
        assert_eq!(cache.get("k", build).await.unwrap().0, found("a"));
        assert_eq!(builds.load(Ordering::SeqCst), 1);

        assert!(cache.get("bad", || async { anyhow::bail!("down") }).await.is_err());
        assert_eq!(cache.get("bad", || async { Ok(Outcome::NotFound) }).await.unwrap().0, Outcome::NotFound);
    }

    #[tokio::test]
    async fn stays_within_its_capacity() {
        let cache = Cache::new(Duration::from_secs(60), 2);
        for key in ["a", "b", "c"] {
            cache.get(key, || async { Ok(found("x")) }).await.unwrap();
        }
        assert!(cache.slots.lock().unwrap().len() <= 2);
    }

    #[tokio::test]
    async fn a_zero_ttl_builds_every_time() {
        let cache = Cache::new(Duration::ZERO, 8);
        let builds = AtomicUsize::new(0);
        for _ in 0..3 {
            let build = || async {
                builds.fetch_add(1, Ordering::SeqCst);
                Ok(found("a"))
            };
            cache.get("k", build).await.unwrap();
        }
        assert_eq!(builds.load(Ordering::SeqCst), 3);
    }
}
