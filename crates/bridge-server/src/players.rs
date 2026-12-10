//! Player profiles, read from Comlink on request and kept for a few minutes.
//!
//! One player costs one `/player` call, about 4 MB for a full roster. The bridge turns it into
//! swgoh.gg's response, computing every unit's stats and galactic power on the way; that is a few
//! milliseconds of arithmetic, done off the async threads along with the parsing.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::body::Bytes;
use bridge_core::AllyCode;
use bridge_transform::player::{self, Player};
use time::OffsetDateTime;

use crate::cache::{Cache, Outcome};
use crate::comlink::Comlink;
use crate::statics::Snapshot;

/// Players remembered at once, unless configured otherwise. A full roster's response is about 3 MB.
pub const DEFAULT_MAX_CACHED: usize = 64;

#[derive(Debug)]
pub struct Players {
    comlink: Comlink,
    cache: Cache,
}

impl Players {
    /// `ttl` is how long a player's response is served before Comlink is read again; `max_cached` is
    /// how many players are remembered at once.
    pub fn new(comlink: Comlink, ttl: Duration, max_cached: usize) -> Self {
        Self { comlink, cache: Cache::new(ttl, max_cached) }
    }

    /// The player's response and how long the client may keep it, built with the lookups in `snapshot`.
    pub async fn response(&self, code: &AllyCode, snapshot: Arc<Snapshot>) -> anyhow::Result<(Outcome, Duration)> {
        self.cache.get(code.as_str(), || self.build(code, snapshot)).await
    }

    async fn build(&self, code: &AllyCode, snapshot: Arc<Snapshot>) -> anyhow::Result<Outcome> {
        let Some(json) = self.comlink.player_json(code).await? else { return Ok(Outcome::NotFound) };
        let synced_at = OffsetDateTime::now_utc();
        tokio::task::spawn_blocking(move || {
            let player: Player = serde_json::from_slice(&json).context("parsing Comlink /player")?;
            let computed = snapshot.calculator.roster(&player.roster_unit);
            let body = player::response(&player, &snapshot.players, &computed, synced_at);
            Ok(Outcome::Found(Bytes::from(player::to_json_bytes(&body))))
        })
        .await?
    }
}
