//! The Comlink calls the bridge makes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};
use axum::body::Bytes;
use bridge_core::{AllyCode, GuildId};
use bridge_transform::Enums;
use bridge_transform::game::{DATA_ITEMS, GameData};
use bridge_transform::guild::{Guild, GuildResponse, PlayerArena};
use bridge_transform::text::{Localization, LocalizationBundle};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::signing::{DATE_HEADER, Signer};

const USER_AGENT: &str = concat!("swgoh-gg-bridge/", env!("CARGO_PKG_VERSION"));
/// How many player and guild lookups may be in flight at once, unless configured otherwise.
pub const DEFAULT_LIVE_CONCURRENCY: usize = 8;
/// Longest one player or guild lookup may take. They are small; a slow one is a stuck one.
const LIVE_TIMEOUT: Duration = Duration::from_secs(20);
/// The `message` Comlink sends, with a `400`, for a guild id the game does not know.
const GUILD_NOT_FOUND: &str = "GUILD_ERROR_GUILD_NOT_FOUND";

/// How the `message` Comlink sends, with a `400`, for an ally code no player has starts.
const PLAYER_NOT_FOUND: &str = "Failed to find ally code";
/// Part of the `message` Comlink sends, with a `400`, for an ally code it will not look up at all.
/// The game issues no ally code with a zero in it.
const PLAYER_CODE_REFUSED: &str = "allyCode must be";

/// The game-data and localization versions Comlink currently reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub game: String,
    pub localization: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    latest_gamedata_version: String,
    latest_localization_bundle_version: String,
}

/// Comlink's error body.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ComlinkError {
    message: String,
}

#[derive(Debug, Clone)]
pub struct Comlink {
    http: Client,
    base_url: String,
    /// Bounds the lookups made on behalf of requests. Every one of them reaches the game's servers
    /// through Comlink, so a burst of guild requests must not become a burst of hundreds of calls.
    live: Arc<Semaphore>,
    /// Set when Comlink requires signed requests.
    signer: Option<Arc<Signer>>,
}

impl Comlink {
    pub fn new(base_url: &str) -> anyhow::Result<Self> {
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            // Game data is large and Comlink assembles it on request.
            .read_timeout(Duration::from_secs(180))
            .build()
            .context("building the HTTP client")?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            live: Arc::new(Semaphore::new(DEFAULT_LIVE_CONCURRENCY)),
            signer: None,
        })
    }

    /// Sets how many player and guild lookups may be in flight at once.
    #[must_use]
    pub fn with_live_concurrency(mut self, limit: usize) -> Self {
        self.live = Arc::new(Semaphore::new(limit.max(1)));
        self
    }

    /// Signs every `POST` with these keys, for a Comlink that has `ACCESS_KEY` and `SECRET_KEY` set.
    #[must_use]
    pub fn with_signing(mut self, signer: Signer) -> Self {
        self.signer = Some(Arc::new(signer));
        self
    }

    /// Whether requests are signed.
    pub fn signs(&self) -> bool {
        self.signer.is_some()
    }

    /// A request to `path`, with its JSON body written once so that the bytes sent are the bytes
    /// signed.
    fn request(&self, method: Method, path: &str, body: Option<&Value>) -> anyhow::Result<RequestBuilder> {
        let mut request = self.http.request(method.clone(), format!("{}{path}", self.base_url));
        let Some(body) = body else { return Ok(request) };
        let bytes = serde_json::to_vec(body).context("writing the request body")?;
        if let Some(signer) = self.signer.as_deref().filter(|_| method == Method::POST) {
            let (request_time, authorization) = signer.sign_now(method.as_str(), path, &bytes);
            request = request.header(DATE_HEADER, request_time).header(AUTHORIZATION, authorization);
        }
        Ok(request.header(CONTENT_TYPE, "application/json").body(bytes))
    }

    pub async fn versions(&self) -> anyhow::Result<Versions> {
        let metadata: Metadata = self.call(Method::POST, "/metadata", Some(json!({}))).await?;
        Ok(Versions {
            game: metadata.latest_gamedata_version,
            localization: metadata.latest_localization_bundle_version,
        })
    }

    /// The collections the bridge reads, at one game version.
    pub async fn game_data(&self, version: &str) -> anyhow::Result<GameData> {
        let body = json!({
            "payload": { "version": version, "includePveUnits": false, "items": DATA_ITEMS.to_string() },
            "enums": false,
        });
        self.call(Method::POST, "/data", Some(body)).await
    }

    pub async fn localization(&self, version: &str, locale: &str) -> anyhow::Result<Localization> {
        let body = json!({ "payload": { "id": format!("{version}:{locale}") }, "unzip": true });
        let bundle: LocalizationBundle = self.call(Method::POST, "/localization", Some(body)).await?;
        bundle.locale(locale).ok_or_else(|| anyhow!("Comlink returned no {locale} localization"))
    }

    pub async fn enums(&self) -> anyhow::Result<Enums> {
        self.call(Method::GET, "/enums", None).await
    }

    /// A guild with its members, or `None` if the game has no guild with this id.
    pub async fn guild(&self, id: &GuildId) -> anyhow::Result<Option<Guild>> {
        // Without `includeRecentGuildActivityInfo` Comlink returns the members with every field empty.
        let body = json!({
            "payload": { "guildId": id.as_str(), "includeRecentGuildActivityInfo": true },
            "enums": false,
        });
        let (status, bytes) = self.live_call("/guild", body).await?;
        if status == StatusCode::BAD_REQUEST
            && serde_json::from_slice::<ComlinkError>(&bytes).is_ok_and(|error| error.message == GUILD_NOT_FOUND)
        {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("Comlink /guild answered {status}");
        }
        let response: GuildResponse = serde_json::from_slice(&bytes).context("parsing Comlink /guild")?;
        Ok(Some(response.guild))
    }

    /// A player's whole profile and roster as Comlink sent it, or `None` if no player has this ally
    /// code. Left unparsed: it is megabytes, and parsing belongs off the async threads.
    pub async fn player_json(&self, code: &AllyCode) -> anyhow::Result<Option<Bytes>> {
        let body = json!({ "payload": { "allyCode": code.as_str() }, "enums": false });
        let (status, bytes) = self.live_call("/player", body).await?;
        if status == StatusCode::BAD_REQUEST
            && serde_json::from_slice::<ComlinkError>(&bytes).is_ok_and(|error| {
                error.message.starts_with(PLAYER_NOT_FOUND) || error.message.contains(PLAYER_CODE_REFUSED)
            })
        {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("Comlink /player answered {status}");
        }
        Ok(Some(bytes))
    }

    /// One player's ally code, arena ranks and skill rating. The smallest player lookup Comlink has.
    pub async fn player_arena(&self, player_id: &str) -> anyhow::Result<PlayerArena> {
        let body = json!({ "payload": { "playerId": player_id, "playerDetailsOnly": true }, "enums": false });
        let (status, bytes) = self.live_call("/playerArena", body).await?;
        if !status.is_success() {
            bail!("Comlink /playerArena answered {status}");
        }
        serde_json::from_slice(&bytes).context("parsing Comlink /playerArena")
    }

    /// A lookup made on behalf of a request: bounded in number and in time.
    async fn live_call(&self, path: &str, body: Value) -> anyhow::Result<(StatusCode, Bytes)> {
        let _permit = self.live.acquire().await.context("the Comlink client is shut down")?;
        let request = self.request(Method::POST, path, Some(&body))?.timeout(LIVE_TIMEOUT);
        let response = request.send().await.with_context(|| format!("calling Comlink {path}"))?;
        let status = response.status();
        let bytes = response.bytes().await.with_context(|| format!("reading Comlink {path}"))?;
        Ok((status, bytes))
    }

    async fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<T> {
        let request = self.request(method, path, body.as_ref())?;
        let response = request.send().await.with_context(|| format!("calling Comlink {path}"))?;
        let status = response.status();
        if !status.is_success() {
            bail!("Comlink {path} answered {status}");
        }
        let bytes = response.bytes().await.with_context(|| format!("reading Comlink {path}"))?;
        // Parsing a hundred megabytes of JSON takes seconds; keep it off the async threads.
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            serde_json::from_slice(&bytes).with_context(|| format!("parsing Comlink {path}"))
        })
        .await?
    }
}
