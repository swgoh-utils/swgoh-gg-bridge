//! Records one *capture*: every swgoh.gg endpoint and the Comlink responses needed to rebuild it, taken
//! in the same run so the pair describes the same moment of game state.
//!
//! A capture is a directory:
//!
//! ```text
//! <out>/<capture_id>/
//!   manifest.json                     what was fetched, with status, size and SHA-256 per response
//!   gg/units.json.gz                  one file per static swgoh.gg endpoint
//!   gg/player/<ally_code>.json.gz
//!   gg/guild-profile/<guild_id>.json.gz
//!   comlink/metadata.json.gz          game + localization versions the capture was taken at
//!   comlink/enums.json.gz
//!   comlink/data.json.gz              full game data, raw enum integers
//!   comlink/localization.json.gz
//!   comlink/player/<ally_code>.json.gz
//!   comlink/guild/<guild_id>.json.gz
//!   comlink/player-arena/<player_id>.json.gz   one per member of each recorded guild
//! ```
//!
//! Bodies are stored byte-for-byte as received (gzip is only the container), so the SHA-256 in the
//! manifest is of the upstream's exact response.
//!
//! An error response with a JSON body is kept too, as `<name>.error.json.gz`: how swgoh.gg answers
//! for a guild that does not exist is part of what a replacement has to reproduce.

pub mod capture;

use std::fs::{self, File};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, bail};
use bridge_core::{AllyCode, GuildId, StaticEndpoint, guild_profile_path, player_path};
use flate2::Compression;
use flate2::write::GzEncoder;
use reqwest::header::{CONTENT_TYPE, HeaderMap, RETRY_AFTER};
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use tracing::{info, warn};

const USER_AGENT: &str = concat!("swgoh-gg-bridge-recorder/", env!("CARGO_PKG_VERSION"));

/// How many times one request is retried after a 429 before it is recorded as failed.
const MAX_RATE_LIMIT_RETRIES: u32 = 3;
/// Wait used when a 429 carries no usable `Retry-After`.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(10);
/// Longest single wait honoured, so a bad header cannot stall a capture indefinitely.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(120);

/// Which players and guilds to capture, on both sides.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Targets {
    #[serde(default)]
    pub ally_codes: Vec<AllyCode>,
    #[serde(default)]
    pub guild_ids: Vec<GuildId>,
}

impl Targets {
    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

#[derive(Debug, Clone)]
pub struct GgConfig {
    /// `https://swgoh.gg`, no trailing slash needed.
    pub base_url: String,
    /// Pause between requests. swgoh.gg is recorded one request at a time.
    pub delay: Duration,
    /// Extra request headers, for an API key if the site asks for one.
    pub headers: HeaderMap,
}

#[derive(Debug, Clone)]
pub struct ComlinkConfig {
    /// `http://localhost:3000`, no trailing slash needed.
    pub base_url: String,
    /// Localization bundle suffix, e.g. `ENG_US`.
    pub locale: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub out_dir: PathBuf,
    pub targets: Targets,
    /// `None` skips the swgoh.gg side.
    pub gg: Option<GgConfig>,
    /// `None` skips the Comlink side.
    pub comlink: Option<ComlinkConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Gg,
    Comlink,
}

impl Side {
    const fn dir(self) -> &'static str {
        match self {
            Self::Gg => "gg",
            Self::Comlink => "comlink",
        }
    }
}

/// One attempted request. `file`, `bytes` and `sha256` are set only when the body was saved.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub side: Side,
    /// Stable name within the side: `units`, `player/123456789`.
    pub name: String,
    pub method: String,
    pub path: String,
    pub request_body: Option<Value>,
    pub fetched_at: String,
    pub status: Option<u16>,
    pub content_type: Option<String>,
    /// Path of the saved body, relative to the capture directory.
    pub file: Option<String>,
    /// Size of the body as received, before gzip.
    pub bytes: Option<u64>,
    /// SHA-256 of the body as received, before gzip.
    pub sha256: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub capture_id: String,
    pub recorder_version: String,
    pub started_at: String,
    pub finished_at: String,
    pub gg_base_url: Option<String>,
    /// `latestGamedataVersion` from Comlink `/metadata`.
    pub game_version: Option<String>,
    /// `latestLocalizationBundleVersion` from Comlink `/metadata`.
    pub localization_version: Option<String>,
    pub locale: Option<String>,
    pub targets: Targets,
    pub entries: Vec<Entry>,
}

impl Manifest {
    pub fn failures(&self) -> usize {
        self.entries.iter().filter(|e| e.error.is_some()).count()
    }
}

/// Record one capture under `config.out_dir` and return its manifest.
///
/// A failed request does not abort the run: it becomes an [`Entry`] with `error` set, so one blocked
/// endpoint still leaves a usable capture of the rest. `Err` means the capture itself could not be
/// written.
pub async fn run(config: Config) -> anyhow::Result<(PathBuf, Manifest)> {
    let started = OffsetDateTime::now_utc();
    let capture_id = started.format(format_description!("[year][month][day]T[hour][minute][second]Z"))?;
    let capture_dir = config.out_dir.join(&capture_id);
    fs::create_dir_all(&capture_dir).with_context(|| format!("creating {}", capture_dir.display()))?;
    info!(capture = %capture_dir.display(), "recording");

    // Each side runs as its own task: writing a body does blocking gzip and file work between network
    // reads, and a separate task keeps one side's large response from stalling the other.
    let gg_task = config.gg.as_ref().map(|gg| {
        let recorder = Recorder::new(Side::Gg, &gg.base_url, &capture_dir, gg.headers.clone());
        let (targets, delay) = (config.targets.clone(), gg.delay);
        tokio::spawn(async move { record_gg(&recorder?, &targets, delay).await })
    });
    let comlink_task = config.comlink.as_ref().map(|comlink| {
        let recorder = Recorder::new(Side::Comlink, &comlink.base_url, &capture_dir, HeaderMap::new());
        let (targets, locale) = (config.targets.clone(), comlink.locale.clone());
        tokio::spawn(async move { record_comlink(&recorder?, &targets, &locale).await })
    });

    let mut entries = Vec::new();
    if let Some(task) = gg_task {
        entries.extend(task.await??);
    }
    let mut versions = None;
    if let Some(task) = comlink_task {
        let (comlink_entries, comlink_versions) = task.await??;
        entries.extend(comlink_entries);
        versions = comlink_versions;
    }

    let (game_version, localization_version) = versions.map_or((None, None), |v| (Some(v.game), Some(v.localization)));
    let manifest = Manifest {
        capture_id,
        recorder_version: env!("CARGO_PKG_VERSION").to_owned(),
        started_at: started.format(&Rfc3339)?,
        finished_at: now_rfc3339(),
        gg_base_url: config.gg.map(|gg| normalize_base_url(&gg.base_url)),
        game_version,
        localization_version,
        locale: config.comlink.map(|c| c.locale),
        targets: config.targets,
        entries,
    };
    let manifest_path = capture_dir.join("manifest.json");
    let mut writer = BufWriter::new(File::create(&manifest_path)?);
    serde_json::to_writer_pretty(&mut writer, &manifest)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok((capture_dir, manifest))
}

async fn record_gg(recorder: &Recorder, targets: &Targets, delay: Duration) -> anyhow::Result<Vec<Entry>> {
    let calls = StaticEndpoint::ALL
        .iter()
        .map(|endpoint| Call::get(endpoint.slug().to_owned(), endpoint.path()))
        .chain(targets.guild_ids.iter().map(|id| Call::get(format!("guild-profile/{id}"), guild_profile_path(id))))
        .chain(targets.ally_codes.iter().map(|code| Call::get(format!("player/{code}"), player_path(code))));

    let mut entries = Vec::new();
    for (index, call) in calls.enumerate() {
        if index > 0 {
            tokio::time::sleep(delay).await;
        }
        entries.push(recorder.record(call, None).await);
    }
    Ok(entries)
}

#[derive(Debug)]
struct Versions {
    game: String,
    localization: String,
}

async fn record_comlink(
    recorder: &Recorder,
    targets: &Targets,
    locale: &str,
) -> anyhow::Result<(Vec<Entry>, Option<Versions>)> {
    let mut entries = Vec::new();

    // `/metadata` is small and names the versions `/data` and `/localization` must be asked for, so its
    // body is kept in memory as well as saved.
    let mut metadata_body = Vec::new();
    let metadata = recorder.record(Call::post("metadata", "/metadata", json!({})), Some(&mut metadata_body)).await;
    let versions = if metadata.error.is_none() { parse_versions(&metadata_body) } else { None };
    entries.push(metadata);
    entries.push(recorder.record(Call::get("enums".to_owned(), "/enums".to_owned()), None).await);

    // `items: "-1"` asks for every collection. Without `items` or `requestSegment`, Comlink answers 200
    // with every collection empty, which looks like a successful capture and is useless as one.
    let data_call = |version: &str| {
        Call::post(
            "data",
            "/data",
            json!({ "payload": { "version": version, "includePveUnits": false, "items": "-1" }, "enums": false }),
        )
    };
    let localization_call = |version: &str| {
        let body = json!({ "payload": { "id": format!("{version}:{locale}") }, "unzip": true });
        Call::post("localization", "/localization", body)
    };
    match &versions {
        Some(versions) => {
            entries.push(recorder.record(data_call(&versions.game), None).await);
            entries.push(recorder.record(localization_call(&versions.localization), None).await);
        }
        None => {
            let reason = "skipped: /metadata did not return the game and localization versions";
            entries.push(recorder.skipped(data_call("unknown"), reason));
            entries.push(recorder.skipped(localization_call("unknown"), reason));
        }
    }

    for id in &targets.guild_ids {
        // Without `includeRecentGuildActivityInfo` Comlink returns the members with every field empty.
        let body = json!({ "payload": { "guildId": id, "includeRecentGuildActivityInfo": true }, "enums": false });
        let mut guild_body = Vec::new();
        let guild = recorder.record(Call::post(&format!("guild/{id}"), "/guild", body), Some(&mut guild_body)).await;
        let member_ids = if guild.error.is_none() { guild_member_ids(&guild_body) } else { Vec::new() };
        entries.push(guild);
        // swgoh.gg's guild response carries each member's ally code, arena ranks and skill rating; in
        // Comlink those come from one small lookup per member.
        for player_id in member_ids {
            let body = json!({ "payload": { "playerId": player_id, "playerDetailsOnly": true }, "enums": false });
            let call = Call::post(&format!("player-arena/{player_id}"), "/playerArena", body);
            entries.push(recorder.record(call, None).await);
        }
    }
    for code in &targets.ally_codes {
        let body = json!({ "payload": { "allyCode": code }, "enums": false });
        entries.push(recorder.record(Call::post(&format!("player/{code}"), "/player", body), None).await);
    }
    Ok((entries, versions))
}

/// The player ids in a Comlink `/guild` response. Ids become file names, so anything that is not a
/// plain id is left out.
fn guild_member_ids(guild_body: &[u8]) -> Vec<String> {
    let Ok(guild) = serde_json::from_slice::<Value>(guild_body) else { return Vec::new() };
    let is_plain_id = |id: &&str| {
        !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    guild["guild"]["member"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|member| member["playerId"].as_str())
        .filter(is_plain_id)
        .map(str::to_owned)
        .collect()
}

fn parse_versions(metadata_body: &[u8]) -> Option<Versions> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Metadata {
        latest_gamedata_version: String,
        latest_localization_bundle_version: String,
    }
    let metadata: Metadata = serde_json::from_slice(metadata_body).ok()?;
    Some(Versions { game: metadata.latest_gamedata_version, localization: metadata.latest_localization_bundle_version })
}

struct Call {
    name: String,
    method: Method,
    path: String,
    body: Option<Value>,
}

impl Call {
    fn get(name: String, path: String) -> Self {
        Self { name, method: Method::GET, path, body: None }
    }

    fn post(name: &str, path: &str, body: Value) -> Self {
        Self { name: name.to_owned(), method: Method::POST, path: path.to_owned(), body: Some(body) }
    }
}

struct Recorder {
    side: Side,
    client: Client,
    base_url: String,
    capture_dir: PathBuf,
}

impl Recorder {
    fn new(side: Side, base_url: &str, capture_dir: &Path, headers: HeaderMap) -> anyhow::Result<Self> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(10))
            // Per read, not per request: `/data` is large and slow to start, but should never go quiet.
            .read_timeout(Duration::from_secs(180))
            .build()
            .context("building the HTTP client")?;
        Ok(Self { side, client, base_url: normalize_base_url(base_url), capture_dir: capture_dir.to_owned() })
    }

    fn entry(&self, call: &Call) -> Entry {
        Entry {
            side: self.side,
            name: call.name.clone(),
            method: call.method.to_string(),
            path: call.path.clone(),
            request_body: call.body.clone(),
            fetched_at: now_rfc3339(),
            status: None,
            content_type: None,
            file: None,
            bytes: None,
            sha256: None,
            error: None,
        }
    }

    fn skipped(&self, call: Call, reason: &str) -> Entry {
        Entry { error: Some(reason.to_owned()), ..self.entry(&call) }
    }

    /// Make one request and save its body. Never fails: errors are reported in the returned entry.
    async fn record(&self, call: Call, tee: Option<&mut Vec<u8>>) -> Entry {
        let mut entry = self.entry(&call);
        match self.try_record(&call, &mut entry, tee).await {
            Ok(()) => info!(side = self.side.dir(), name = %call.name, bytes = entry.bytes, "saved"),
            Err(error) => {
                warn!(side = self.side.dir(), name = %call.name, status = entry.status, "failed: {error:#}");
                entry.error = Some(format!("{error:#}"));
            }
        }
        entry
    }

    async fn try_record(&self, call: &Call, entry: &mut Entry, tee: Option<&mut Vec<u8>>) -> anyhow::Result<()> {
        // swgoh.gg rate-limits hard. A 429 is waited out for as long as it asks, a few times, because a
        // capture with holes in it has to be taken again from the start.
        let mut rate_limited = 0;
        let response = loop {
            let mut request = self.client.request(call.method.clone(), format!("{}{}", self.base_url, call.path));
            if let Some(body) = &call.body {
                request = request.json(body);
            }
            let response = request.send().await.context("request failed")?;
            if response.status() != StatusCode::TOO_MANY_REQUESTS || rate_limited == MAX_RATE_LIMIT_RETRIES {
                break response;
            }
            rate_limited += 1;
            let wait = retry_after(response.headers());
            warn!(side = self.side.dir(), name = %call.name, wait_secs = wait.as_secs(), "rate-limited; waiting");
            tokio::time::sleep(wait).await;
        };

        let status = response.status();
        entry.status = Some(status.as_u16());
        entry.content_type = response.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let is_json = entry.content_type.as_deref().is_some_and(|ct| ct.contains("json"));
        if !status.is_success() && !is_json {
            bail!("HTTP {status}");
        }
        // A 200 that is not JSON is a challenge or error page, not a vector.
        if !is_json {
            bail!("expected a JSON response, got content-type {:?}", entry.content_type);
        }

        // An error with a JSON body is the upstream's own answer, so it is kept, under a name that
        // cannot be mistaken for a successful response.
        let suffix = if status.is_success() { "" } else { ".error" };
        let relative = format!("{}/{}{suffix}.json.gz", self.side.dir(), call.name);
        let destination = self.capture_dir.join(&relative);
        let partial = self.capture_dir.join(format!("{relative}.part"));
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        match save_body(response, &partial, tee).await {
            Ok((bytes, sha256)) => {
                fs::rename(&partial, &destination)?;
                entry.file = Some(relative);
                entry.bytes = Some(bytes);
                entry.sha256 = Some(sha256);
                if !status.is_success() {
                    bail!("HTTP {status}");
                }
                Ok(())
            }
            Err(error) => {
                // Best effort: a truncated body must not be left where it could be mistaken for a vector.
                let _ = fs::remove_file(&partial);
                Err(error)
            }
        }
    }
}

/// Stream a response body to a gzip file, hashing it on the way, without holding it in memory.
async fn save_body(
    mut response: reqwest::Response,
    path: &Path,
    mut tee: Option<&mut Vec<u8>>,
) -> anyhow::Result<(u64, String)> {
    let mut encoder = GzEncoder::new(BufWriter::new(File::create(path)?), Compression::default());
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    while let Some(chunk) = response.chunk().await.context("reading the response body")? {
        hasher.update(&chunk);
        encoder.write_all(&chunk)?;
        bytes += chunk.len() as u64;
        if let Some(buffer) = tee.as_deref_mut() {
            buffer.extend_from_slice(&chunk);
        }
    }
    encoder.finish()?.flush()?;
    Ok((bytes, hex(&hasher.finalize())))
}

/// How long a 429 asked us to wait: its `Retry-After` in seconds, clamped, or a default when absent.
fn retry_after(headers: &HeaderMap) -> Duration {
    headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(DEFAULT_RETRY_AFTER, |seconds| Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn normalize_base_url(url: &str) -> String {
    url.trim_end_matches('/').to_owned()
}

fn now_rfc3339() -> String {
    // Rfc3339 formatting of a UTC timestamp cannot fail; the fallback only keeps this infallible.
    OffsetDateTime::now_utc().format(&Rfc3339).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_parse_and_validate() {
        let targets = Targets::from_toml("ally_codes = [\"123-456-789\"]\nguild_ids = [\"abc_DEF-1\"]\n").unwrap();
        assert_eq!(targets.ally_codes[0].as_str(), "123456789");
        assert_eq!(targets.guild_ids[0].as_str(), "abc_DEF-1");

        assert!(Targets::from_toml("").unwrap().ally_codes.is_empty());
        assert!(Targets::from_toml("ally_codes = [\"../x\"]").is_err());
        assert!(Targets::from_toml("allycodes = []").is_err(), "unknown keys are typos, not silence");
    }

    #[test]
    fn member_ids_come_from_the_guild_and_unsafe_ones_are_dropped() {
        let body =
            br#"{"guild":{"member":[{"playerId":"PXON5sB4Skmqt4_jCKlszQ"},{"playerId":"../x"},{"playerId":""},{}]}}"#;
        assert_eq!(guild_member_ids(body), ["PXON5sB4Skmqt4_jCKlszQ"]);
        assert!(guild_member_ids(b"not json").is_empty());
        assert!(guild_member_ids(br#"{"guild":{"member":null}}"#).is_empty());
    }

    #[test]
    fn versions_come_from_metadata() {
        let body = br#"{"latestGamedataVersion":"0.38.1:abc","latestLocalizationBundleVersion":"loc1","other":1}"#;
        let versions = parse_versions(body).unwrap();
        assert_eq!((versions.game.as_str(), versions.localization.as_str()), ("0.38.1:abc", "loc1"));
        assert!(parse_versions(b"{}").is_none());
    }

    #[test]
    fn retry_after_is_clamped_and_defaulted() {
        let with = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(RETRY_AFTER, value.parse().unwrap());
            retry_after(&headers)
        };
        assert_eq!(with("7"), Duration::from_secs(7));
        assert_eq!(with("86400"), MAX_RETRY_AFTER);
        assert_eq!(with("Wed, 21 Oct 2026 07:28:00 GMT"), DEFAULT_RETRY_AFTER);
        assert_eq!(retry_after(&HeaderMap::new()), DEFAULT_RETRY_AFTER);
    }

    #[test]
    fn hex_is_lowercase_and_padded() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
    }
}
