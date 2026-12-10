//! Guild profiles, read from Comlink on request and kept for a few minutes.
//!
//! One guild profile costs one `/guild` call plus one `/playerArena` call per member, fifty-one in all
//! for a full guild, which is why the response is cached (see [`Cache`]).

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use axum::body::Bytes;
use bridge_core::GuildId;
use bridge_transform::guild::{self, PlayerArena, Vanity};
use time::OffsetDateTime;
use tokio::task::JoinSet;

use crate::cache::{Cache, Outcome};
use crate::comlink::Comlink;

/// Most guilds remembered at once. A response is about 25 kB, so this bounds the cache near 50 MB.
const MAX_CACHED: usize = 2_000;
/// How many times one member lookup is tried before the guild is given up on.
const MEMBER_ATTEMPTS: u32 = 2;

#[derive(Debug)]
pub struct Guilds {
    comlink: Comlink,
    cache: Cache,
}

impl Guilds {
    /// `ttl` is how long a guild's response is served before Comlink is read again.
    pub fn new(comlink: Comlink, ttl: Duration) -> Self {
        Self { comlink, cache: Cache::new(ttl, MAX_CACHED) }
    }

    /// The guild's profile and how long the client may keep it. A failure is not remembered: the next
    /// request tries Comlink again.
    pub async fn profile(&self, id: &GuildId, vanity: &Vanity) -> anyhow::Result<(Outcome, Duration)> {
        self.cache.get(id.as_str(), || self.build(id, vanity)).await
    }

    async fn build(&self, id: &GuildId, vanity: &Vanity) -> anyhow::Result<Outcome> {
        let Some(guild) = self.comlink.guild(id).await? else { return Ok(Outcome::NotFound) };
        let synced_at = OffsetDateTime::now_utc();

        // The lookups run as their own tasks; the Comlink client bounds how many are in flight. If the
        // caller goes away the set is dropped and the lookups still waiting are cancelled with it.
        let mut lookups = JoinSet::new();
        for member in &guild.member {
            let (comlink, player_id) = (self.comlink.clone(), member.player_id.clone());
            lookups.spawn(async move {
                let player = member_details(&comlink, &player_id).await;
                (player_id, player)
            });
        }
        let mut players: HashMap<String, PlayerArena> = HashMap::with_capacity(guild.member.len());
        while let Some(joined) = lookups.join_next().await {
            let (player_id, player) = joined.context("a member lookup did not finish")?;
            players.insert(player_id, player?);
        }

        let body = guild::profile(&guild, &players, vanity, synced_at)?;
        Ok(Outcome::Found(Bytes::from(bridge_transform::to_json_bytes(&body))))
    }
}

/// One member's details, tried again once: with fifty lookups per guild, a single dropped connection
/// should not fail the whole response.
async fn member_details(comlink: &Comlink, player_id: &str) -> anyhow::Result<PlayerArena> {
    let mut last_error = anyhow!("no attempt was made");
    for _ in 0..MEMBER_ATTEMPTS {
        match comlink.player_arena(player_id).await {
            Ok(player) => return Ok(player),
            Err(error) => last_error = error,
        }
    }
    Err(last_error.context(format!("looking up guild member {player_id}")))
}
