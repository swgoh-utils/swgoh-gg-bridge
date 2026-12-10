//! The nine static endpoints, built once per game version and served from memory.
//!
//! Their content only changes when the game publishes new data, so the bridge builds all nine
//! response bodies when it first sees a version and answers every request from those bytes. A request
//! never waits on Comlink.
//!
//! The same build keeps the few lookups the live endpoints need from game data, so the game data
//! itself, over a hundred megabytes parsed, can be dropped as soon as the build ends.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::body::Bytes;
use bridge_core::StaticEndpoint;
use bridge_transform::calc::Calculator;
use bridge_transform::guild::Vanity;
use bridge_transform::player::PlayerContext;
use bridge_transform::{Archive, Index};
use tracing::info;

use crate::comlink::{Comlink, Versions};

/// Longest wait between attempts while nothing is being served yet.
const FIRST_LOAD_MAX_WAIT: Duration = Duration::from_secs(15);

/// How long to wait before trying Comlink again when nothing has been loaded yet, after
/// `failed_attempts` in a row: 1, 2, 4 and 8 seconds, then 15.
///
/// A bridge that starts a moment before Comlink (or before its own network is up) should be serving
/// within a second or two, not after a fixed quarter of a minute; one that faces a Comlink that is
/// down should not hammer it.
pub fn first_load_wait(failed_attempts: u32) -> Duration {
    let doubling = Duration::from_secs(1) * 2_u32.saturating_pow(failed_attempts.saturating_sub(1));
    doubling.min(FIRST_LOAD_MAX_WAIT)
}

/// Every static response body for one game version.
#[derive(Debug)]
pub struct Snapshot {
    pub versions: Versions,
    /// A validator for conditional requests: it changes exactly when the versions do.
    pub etag: String,
    /// Display values for player titles, portraits and leagues, for the guild endpoint.
    pub vanity: Vanity,
    /// What a player response needs from game data: names, gear, mods and datacron targets.
    pub players: PlayerContext,
    /// The stat and galactic power calculator for this game version.
    pub calculator: Calculator,
    /// One body per endpoint, in [`StaticEndpoint::ALL`] order.
    bodies: Vec<Bytes>,
}

impl Snapshot {
    pub fn body(&self, endpoint: StaticEndpoint) -> Option<Bytes> {
        let position = StaticEndpoint::ALL.iter().position(|candidate| *candidate == endpoint)?;
        self.bodies.get(position).cloned()
    }
}

/// What a refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// Comlink still reports the versions already being served.
    Unchanged,
    Rebuilt,
}

#[derive(Debug, Default)]
pub struct Statics {
    current: RwLock<Option<Arc<Snapshot>>>,
}

impl Statics {
    /// The snapshot being served, or `None` until the first build finishes.
    pub fn current(&self) -> Option<Arc<Snapshot>> {
        self.current.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// Asks Comlink for its versions and rebuilds the snapshot if they differ from the one being served.
    /// On any failure the previous snapshot stays in place.
    pub async fn refresh(&self, comlink: &Comlink, archive: Arc<Archive>, locale: &str) -> anyhow::Result<Refresh> {
        let versions = comlink.versions().await?;
        if self.current().is_some_and(|snapshot| snapshot.versions == versions) {
            return Ok(Refresh::Unchanged);
        }
        let (game, loc, enums) = tokio::try_join!(
            comlink.game_data(&versions.game),
            comlink.localization(&versions.localization, locale),
            comlink.enums(),
        )?;
        let (bodies, players, calculator) = tokio::task::spawn_blocking(move || {
            let index = Index::new(&game, &loc, &enums, &archive);
            let bodies = StaticEndpoint::ALL
                .into_iter()
                .map(|endpoint| {
                    Bytes::from(bridge_transform::to_json_bytes(&bridge_transform::build(endpoint, &index)))
                })
                .collect::<Vec<Bytes>>();
            (bodies, PlayerContext::new(&index), Calculator::new(&game))
        })
        .await?;
        info!(
            game_version = %versions.game,
            localization_version = %versions.localization,
            bytes = bodies.iter().map(Bytes::len).sum::<usize>(),
            "built the static endpoints"
        );
        let etag = format!("\"{}+{}\"", versions.game, versions.localization);
        let vanity = players.vanity().clone();
        let snapshot = Arc::new(Snapshot { versions, etag, vanity, players, calculator, bodies });
        *self.current.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(snapshot);
        Ok(Refresh::Rebuilt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_load_is_retried_quickly_and_then_less_often() {
        let waits: Vec<u64> = (1..=6).map(|failures| first_load_wait(failures).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 15, 15]);
        assert_eq!(first_load_wait(0).as_secs(), 1);
        assert_eq!(first_load_wait(u32::MAX), FIRST_LOAD_MAX_WAIT);
    }
}
