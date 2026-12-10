//! Reading a capture back: the other half of what [`run`](crate::run) writes.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, anyhow};
use bridge_core::{GuildId, StaticEndpoint};
use bridge_transform::calc::Calculator;
use bridge_transform::conformance::{self, GuildReport, PlayerReport, Report};
use bridge_transform::game::GameData;
use bridge_transform::guild::{GuildResponse, PlayerArena, Vanity};
use bridge_transform::player::{Player, PlayerContext};
use bridge_transform::text::{Localization, LocalizationBundle};
use bridge_transform::{Archive, Enums, Index};
use flate2::read::GzDecoder;
use serde::de::DeserializeOwned;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::{Entry, Manifest, Side};

const DEFAULT_LOCALE: &str = "ENG_US";

/// One recorded capture directory.
#[derive(Debug)]
pub struct Capture {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Capture {
    pub fn open(dir: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let dir = dir.into();
        let path = dir.join("manifest.json");
        let file = File::open(&path).with_context(|| format!("opening {}", path.display()))?;
        let manifest =
            serde_json::from_reader(BufReader::new(file)).with_context(|| format!("reading {}", path.display()))?;
        Ok(Self { dir, manifest })
    }

    /// The newest capture under `vectors_dir`, or `None` if there is none. Capture directories are
    /// named by UTC timestamp, so the newest is the last by name.
    pub fn latest(vectors_dir: &Path) -> anyhow::Result<Option<Self>> {
        let Ok(entries) = fs::read_dir(vectors_dir) else { return Ok(None) };
        let newest = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.join("manifest.json").is_file())
            .max();
        newest.map(Self::open).transpose()
    }

    /// Parses one recorded response. Reads through the gzip stream, so a 350 MB body is never held as text.
    pub fn read<T: DeserializeOwned>(&self, side: Side, name: &str) -> anyhow::Result<T> {
        let path = self.file(side, name)?;
        serde_json::from_reader(BufReader::new(self.open_gz(&path)?))
            .with_context(|| format!("parsing {}", path.display()))
    }

    /// One recorded response body, exactly as the upstream sent it.
    pub fn read_bytes(&self, side: Side, name: &str) -> anyhow::Result<Vec<u8>> {
        let path = self.file(side, name)?;
        let mut bytes = Vec::new();
        self.open_gz(&path)?.read_to_end(&mut bytes).with_context(|| format!("reading {}", path.display()))?;
        Ok(bytes)
    }

    fn open_gz(&self, path: &Path) -> anyhow::Result<GzDecoder<BufReader<File>>> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        Ok(GzDecoder::new(BufReader::new(file)))
    }

    /// The manifest entry for one request, whether or not it succeeded.
    pub fn entry(&self, side: Side, name: &str) -> Option<&Entry> {
        self.manifest.entries.iter().find(|entry| entry.side == side && entry.name == name)
    }

    /// Where a successful response was saved. A request that failed is an error here, even when the
    /// upstream's error body was kept.
    fn file(&self, side: Side, name: &str) -> anyhow::Result<PathBuf> {
        let entry = self
            .entry(side, name)
            .ok_or_else(|| anyhow!("capture {} has no {side:?} entry named {name}", self.manifest.capture_id))?;
        if let Some(error) = &entry.error {
            return Err(anyhow!("{side:?} {name} failed when it was recorded: {error}"));
        }
        let relative = entry.file.as_ref().ok_or_else(|| anyhow!("{side:?} {name} was not saved"))?;
        Ok(self.dir.join(relative))
    }

    /// The recorded swgoh.gg response for a static endpoint.
    pub fn gg(&self, endpoint: StaticEndpoint) -> anyhow::Result<Value> {
        self.read(Side::Gg, endpoint.slug())
    }

    /// Everything the transforms need from the Comlink side of the capture.
    pub fn comlink(&self) -> anyhow::Result<ComlinkSide> {
        let locale = self.manifest.locale.as_deref().unwrap_or(DEFAULT_LOCALE);
        let bundle: LocalizationBundle = self.read(Side::Comlink, "localization")?;
        Ok(ComlinkSide {
            game: self.read(Side::Comlink, "data")?,
            loc: bundle.locale(locale).ok_or_else(|| anyhow!("the capture has no {locale} localization"))?,
            enums: self.read(Side::Comlink, "enums")?,
        })
    }

    /// The archive this capture's swgoh.gg side yields.
    pub fn archive(&self) -> anyhow::Result<Archive> {
        Ok(Archive::from_recorded(
            &self.manifest.capture_id,
            self.manifest.game_version.as_deref().unwrap_or_default(),
            &self.gg(StaticEndpoint::Units)?,
            &self.gg(StaticEndpoint::DatacronSets)?,
            &self.gg(StaticEndpoint::DatacronTemplates)?,
            &self.gg(StaticEndpoint::DatacronAffixTemplateSets)?,
        ))
    }
}

/// The parsed Comlink responses of a capture.
#[derive(Debug)]
pub struct ComlinkSide {
    pub game: GameData,
    pub loc: Localization,
    pub enums: Enums,
}

/// How one endpoint's output compares with the recording.
#[derive(Debug)]
pub struct Score {
    pub endpoint: StaticEndpoint,
    pub report: Report,
    /// Whether the response body is the same bytes swgoh.gg sent. Stricter than the report: it also
    /// covers list order, repeated records and how the JSON is written.
    pub byte_identical: bool,
}

/// How one recorded guild compares, or why it could not be compared.
#[derive(Debug)]
pub struct GuildScore {
    pub guild_id: GuildId,
    pub outcome: Result<GuildReport, String>,
}

/// How one recorded player compares, or why it could not be compared.
#[derive(Debug)]
pub struct PlayerScore {
    pub ally_code: String,
    pub outcome: Result<PlayerReport, String>,
    /// Whether the response body is the same bytes swgoh.gg sent, once the profile values that moved
    /// between the two reads are set to swgoh.gg's. Covers key order, number formatting and text encoding.
    pub byte_identical: bool,
}

/// Everything a capture can be scored on.
#[derive(Debug)]
pub struct Scores {
    pub statics: Vec<Score>,
    /// One per guild in the capture's targets.
    pub guilds: Vec<GuildScore>,
    /// One per ally code in the capture's targets.
    pub players: Vec<PlayerScore>,
}

/// Builds every endpoint the bridge serves from the capture's Comlink side and scores each against
/// its swgoh.gg side.
pub fn score(capture: &Capture, archive: &Archive) -> anyhow::Result<Scores> {
    let comlink = capture.comlink()?;
    let vanity = Vanity::new(&comlink.game, &comlink.loc);
    let guilds = capture
        .manifest
        .targets
        .guild_ids
        .iter()
        .map(|id| GuildScore {
            guild_id: id.clone(),
            outcome: score_guild(capture, &vanity, id).map_err(|e| format!("{e:#}")),
        })
        .collect();
    let index = Index::new(&comlink.game, &comlink.loc, &comlink.enums, archive);
    let context = PlayerContext::new(&index);
    let calculator = Calculator::new(&comlink.game);
    let players = capture
        .manifest
        .targets
        .ally_codes
        .iter()
        .map(|ally_code| {
            let ally_code = ally_code.to_string();
            match score_player(capture, &context, &calculator, &ally_code) {
                Ok((report, byte_identical)) => PlayerScore { ally_code, outcome: Ok(report), byte_identical },
                Err(error) => PlayerScore { ally_code, outcome: Err(format!("{error:#}")), byte_identical: false },
            }
        })
        .collect();
    Ok(Scores { statics: score_statics(capture, &index)?, guilds, players })
}

/// Builds one player response from the recorded Comlink player and compares it with swgoh.gg's.
fn score_player(
    capture: &Capture,
    context: &PlayerContext,
    calculator: &Calculator,
    ally_code: &str,
) -> anyhow::Result<(PlayerReport, bool)> {
    let recorded = capture.read_bytes(Side::Gg, &format!("player/{ally_code}"))?;
    let expected: Value = serde_json::from_slice(&recorded)?;
    let name = format!("player/{ally_code}");
    let player: Player = capture.read(Side::Comlink, &name)?;
    let read_at = capture
        .entry(Side::Comlink, &name)
        .and_then(|entry| OffsetDateTime::parse(&entry.fetched_at, &Rfc3339).ok())
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let computed = calculator.roster(&player.roster_unit);
    let actual = bridge_transform::player::response(&player, context, &computed, read_at);
    let report = conformance::compare_player(&expected, &actual);
    let mut settled = actual;
    for field in conformance::PLAYER_LIVE_FIELDS {
        settled["data"][*field] = expected["data"][*field].clone();
    }
    Ok((report, bridge_transform::player::to_json_bytes(&settled) == recorded))
}

/// Builds one guild profile from the recorded Comlink responses and compares it with swgoh.gg's.
fn score_guild(capture: &Capture, vanity: &Vanity, id: &GuildId) -> anyhow::Result<GuildReport> {
    let expected: Value = capture.read(Side::Gg, &format!("guild-profile/{id}"))?;
    let name = format!("guild/{id}");
    let response: GuildResponse = capture.read(Side::Comlink, &name)?;
    let players = response
        .guild
        .member
        .iter()
        .map(|member| {
            let player: PlayerArena = capture.read(Side::Comlink, &format!("player-arena/{}", member.player_id))?;
            Ok((member.player_id.clone(), player))
        })
        .collect::<anyhow::Result<HashMap<String, PlayerArena>>>()?;
    let read_at = capture
        .entry(Side::Comlink, &name)
        .and_then(|entry| OffsetDateTime::parse(&entry.fetched_at, &Rfc3339).ok())
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let actual = bridge_transform::guild::profile(&response.guild, &players, vanity, read_at)?;
    Ok(conformance::compare_guild(&expected, &actual))
}

fn score_statics(capture: &Capture, index: &Index<'_>) -> anyhow::Result<Vec<Score>> {
    StaticEndpoint::ALL
        .into_iter()
        .map(|endpoint| {
            let recorded = capture.read_bytes(Side::Gg, endpoint.slug())?;
            let expected: Value = serde_json::from_slice(&recorded)?;
            let actual = bridge_transform::build(endpoint, index);
            Ok(Score {
                endpoint,
                report: conformance::compare(endpoint, &expected, &actual),
                byte_identical: bridge_transform::to_json_bytes(&actual) == recorded,
            })
        })
        .collect()
}
