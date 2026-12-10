//! `/api/guild-profile/<guild_id>/`, built from Comlink's `/guild` and one `/playerArena` per member.
//!
//! Comlink's guild response has no ally codes, arena ranks or skill ratings, and swgoh.gg's has all
//! three. They come from `/playerArena`, asked with `playerDetailsOnly`, which answers in about 350
//! bytes per player. Titles, portraits and league names are ids in Comlink and display values in
//! swgoh.gg; [`Vanity`] holds the lookups, taken from game data once per game version.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::game::{GameData, null_as_default};
use crate::text::{Localization, strip_markup};
use crate::{asset_url, to_value};

/// The title the game shows for a player who has not chosen one.
const DEFAULT_TITLE: &str = "PLAYERTITLE_DEFAULT";
/// The portrait the game shows for a player who has not chosen one.
const DEFAULT_PORTRAIT: &str = "PLAYERPORTRAIT_DEFAULT";
/// League names are localization keys of the form `SEASONS_LEAGUE_<ID>_NAME`.
const LEAGUE_KEY_PREFIX: &str = "SEASONS_LEAGUE_";
const LEAGUE_KEY_SUFFIX: &str = "_NAME";
/// `pvpProfile[].tab` values.
const SQUAD_ARENA: i64 = 1;
const FLEET_ARENA: i64 = 2;

/// Comlink's `/guild` response.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct GuildResponse {
    pub guild: Guild,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Guild {
    #[serde(deserialize_with = "null_as_default")]
    pub profile: Profile,
    #[serde(deserialize_with = "null_as_default")]
    pub member: Vec<Member>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Despite the name, the message itself.
    pub external_message_key: String,
    pub banner_color_id: String,
    pub banner_logo_id: String,
    pub enrollment_status: i64,
    /// A whole number as a string, like every 64-bit value Comlink sends.
    pub guild_galactic_power: String,
    pub guild_type: String,
    pub level_requirement: i64,
    pub member_count: i64,
}

/// One guild member. Comlink fills these in only when `/guild` is asked with
/// `includeRecentGuildActivityInfo`; without it every field but the ids is empty.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Member {
    pub player_id: String,
    pub player_name: String,
    pub player_level: i64,
    pub member_level: i64,
    /// Milliseconds since the Unix epoch, as a string.
    pub last_activity_time: String,
    /// Seconds since the Unix epoch, as a string.
    pub guild_join_time: String,
    pub galactic_power: String,
    pub player_title: String,
    pub player_portrait: String,
    pub lifetime_season_score: String,
    pub league_id: String,
}

/// Comlink's `/playerArena` response, asked with `playerDetailsOnly: true`.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerArena {
    pub player_id: String,
    pub ally_code: String,
    #[serde(deserialize_with = "null_as_default")]
    pub pvp_profile: Vec<PvpProfile>,
    pub player_rating: Option<PlayerRating>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct PvpProfile {
    pub tab: i64,
    pub rank: i64,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerRating {
    pub player_skill_rating: Option<SkillRating>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillRating {
    pub skill_rating: i64,
}

impl PlayerArena {
    fn rank(&self, tab: i64) -> Option<i64> {
        self.pvp_profile.iter().find(|profile| profile.tab == tab).map(|profile| profile.rank)
    }

    fn skill_rating(&self) -> Option<i64> {
        Some(self.player_rating.as_ref()?.player_skill_rating.as_ref()?.skill_rating)
    }
}

/// Display values for the ids Comlink uses for a player's title, portrait and league.
///
/// Owned, and a few tens of kilobytes, so it can outlive the game data it was read from.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Vanity {
    /// Title id to its name.
    titles: HashMap<String, String>,
    /// Portrait id to its texture.
    portraits: HashMap<String, String>,
    /// League id to its name.
    leagues: HashMap<String, String>,
}

impl Vanity {
    pub fn new(game: &GameData, loc: &Localization) -> Self {
        Self {
            titles: game
                .player_title
                .iter()
                .map(|title| (title.id.clone(), strip_markup(loc.get_or_key(&title.name_key)).into_owned()))
                .collect(),
            portraits: game
                .player_portrait
                .iter()
                .map(|portrait| (portrait.id.clone(), portrait.icon.clone()))
                .collect(),
            leagues: loc
                .iter()
                .filter_map(|(key, name)| {
                    let id = key.strip_prefix(LEAGUE_KEY_PREFIX)?.strip_suffix(LEAGUE_KEY_SUFFIX)?;
                    Some((id.to_owned(), name.to_owned()))
                })
                .collect(),
        }
    }

    /// A player with no title chosen shows the default one, as swgoh.gg does. An id the game data does
    /// not know is shown as no title.
    pub(crate) fn title(&self, id: &str) -> &str {
        let id = if id.is_empty() { DEFAULT_TITLE } else { id };
        self.titles.get(id).map_or("", String::as_str)
    }

    pub(crate) fn portrait_image(&self, id: &str) -> Option<String> {
        let id = if id.is_empty() { DEFAULT_PORTRAIT } else { id };
        self.portraits.get(id).map(|texture| asset_url(texture))
    }

    pub(crate) fn league_name(&self, id: &str) -> Option<&str> {
        self.leagues.get(id).map(String::as_str)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum GuildError {
    /// swgoh.gg gives every member an ally code, so a guild with one missing is not served at all.
    #[error("no ally code for {} guild member(s), starting with player {}", .0.len(), .0.first().map_or("?", String::as_str))]
    MissingMembers(Vec<String>),
}

#[derive(Debug, Serialize)]
struct ProfileOut<'a> {
    guild_id: &'a str,
    name: &'a str,
    external_message: &'a str,
    banner_color_id: &'a str,
    banner_logo_id: &'a str,
    enrollment_status: i64,
    galactic_power: i64,
    guild_type: Option<&'a str>,
    level_requirement: i64,
    member_count: i64,
    members: Vec<MemberOut<'a>>,
    avg_galactic_power: i64,
    avg_arena_rank: f64,
    avg_fleet_arena_rank: f64,
    avg_skill_rating: i64,
    last_sync: String,
}

#[derive(Debug, Serialize)]
struct MemberOut<'a> {
    player_id: &'a str,
    galactic_power: i64,
    guild_join_time: String,
    last_activity_time: String,
    lifetime_season_score: i64,
    member_level: i64,
    ally_code: u64,
    player_level: i64,
    player_name: &'a str,
    league_id: &'a str,
    league_name: Option<&'a str>,
    league_frame_image: Option<String>,
    portrait_image: Option<String>,
    title: &'a str,
    squad_power: i64,
}

/// The swgoh.gg guild-profile response.
///
/// `players` holds each member's `/playerArena` response by player id. `synced_at` is when Comlink was
/// read; it becomes `last_sync`, which on swgoh.gg is when the site last read the game.
pub fn profile(
    guild: &Guild,
    players: &HashMap<String, PlayerArena>,
    vanity: &Vanity,
    synced_at: OffsetDateTime,
) -> Result<Value, GuildError> {
    let details: Vec<Option<(&PlayerArena, u64)>> = guild
        .member
        .iter()
        .map(|member| {
            let player = players.get(&member.player_id)?;
            Some((player, player.ally_code.parse().ok()?))
        })
        .collect();
    let missing: Vec<String> = guild
        .member
        .iter()
        .zip(&details)
        .filter(|(_, detail)| detail.is_none())
        .map(|(member, _)| member.player_id.clone())
        .collect();
    if !missing.is_empty() {
        return Err(GuildError::MissingMembers(missing));
    }
    let details: Vec<(&PlayerArena, u64)> = details.into_iter().flatten().collect();

    let members: Vec<MemberOut<'_>> = guild
        .member
        .iter()
        .zip(&details)
        .map(|(member, (_, ally_code))| MemberOut {
            player_id: &member.player_id,
            galactic_power: whole(&member.galactic_power),
            guild_join_time: timestamp(whole(&member.guild_join_time)),
            last_activity_time: timestamp(whole(&member.last_activity_time) / 1000),
            lifetime_season_score: whole(&member.lifetime_season_score),
            member_level: member.member_level,
            ally_code: *ally_code,
            player_level: member.player_level,
            player_name: &member.player_name,
            league_id: &member.league_id,
            league_name: vanity.league_name(&member.league_id),
            league_frame_image: vanity
                .league_name(&member.league_id)
                .map(|_| asset_url(&format!("tex.vanity_portrait_league_{}", member.league_id.to_lowercase()))),
            portrait_image: vanity.portrait_image(&member.player_portrait),
            title: vanity.title(&member.player_title),
            // Squad arena no longer exists in the game; swgoh.gg still sends the field, as zero.
            squad_power: 0,
        })
        .collect();

    let profile = &guild.profile;
    let galactic_power = whole(&profile.guild_galactic_power);
    let member_count = if profile.member_count > 0 { profile.member_count } else { guild.member.len() as i64 };
    let ranks = |tab: i64| details.iter().filter_map(|(player, _)| player.rank(tab)).collect::<Vec<i64>>();
    let ratings: Vec<i64> = details.iter().filter_map(|(player, _)| player.skill_rating()).collect();

    let body = ProfileOut {
        guild_id: &profile.id,
        name: &profile.name,
        external_message: &profile.external_message_key,
        banner_color_id: &profile.banner_color_id,
        banner_logo_id: &profile.banner_logo_id,
        enrollment_status: profile.enrollment_status,
        galactic_power,
        guild_type: Some(profile.guild_type.as_str()).filter(|kind| !kind.is_empty()),
        level_requirement: profile.level_requirement,
        member_count,
        members,
        avg_galactic_power: galactic_power.checked_div(member_count).unwrap_or(0),
        avg_arena_rank: mean_to_hundredths(&ranks(SQUAD_ARENA)),
        avg_fleet_arena_rank: mean_to_hundredths(&ranks(FLEET_ARENA)),
        avg_skill_rating: ratings.iter().sum::<i64>().checked_div(ratings.len() as i64).unwrap_or(0),
        last_sync: synced_at
            .to_offset(time::UtcOffset::UTC)
            .format(format_description!("[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:6]"))
            .unwrap_or_default(),
    };
    Ok(json!({ "data": to_value(&body), "message": null, "total_count": null, "error_key": null }))
}

/// Comlink sends 64-bit numbers as strings. An empty or malformed one reads as zero.
fn whole(text: &str) -> i64 {
    text.parse().unwrap_or(0)
}

/// Seconds since the Unix epoch as swgoh.gg writes a time: `2020-01-23T18:35:04Z`.
fn timestamp(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .and_then(|time| time.format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z")).ok())
        .unwrap_or_default()
}

/// The mean, rounded to two decimal places; `0.0` for no values.
fn mean_to_hundredths(values: &[i64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mean = values.iter().sum::<i64>() as f64 / values.len() as f64;
    (mean * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vanity() -> Vanity {
        let game: GameData = serde_json::from_value(json!({
            "playerTitle": [
                {"id": "PLAYERTITLE_DEFAULT", "nameKey": "PLAYERTITLE_DEFAULT_NAME"},
                {"id": "PLAYERTITLE_GENERAL", "nameKey": "PLAYERTITLE_GENERAL_NAME"},
            ],
            "playerPortrait": [
                {"id": "PLAYERPORTRAIT_DEFAULT", "icon": "tex.vanity_clonesergeant"},
                {"id": "PLAYERPORTRAIT_BOSSK", "icon": "tex.vanity_bossk"},
            ],
        }))
        .unwrap();
        let loc = Localization::parse(
            "PLAYERTITLE_DEFAULT_NAME|Patron\nPLAYERTITLE_GENERAL_NAME|[c][ffff33]General[-][/c]\n\
             SEASONS_LEAGUE_KYBER_NAME|Kyber\nSEASONS_LEAGUE_KYBER_DESC|ignored\n",
        );
        Vanity::new(&game, &loc)
    }

    fn guild() -> Guild {
        serde_json::from_value::<GuildResponse>(json!({"guild": {
            "profile": {
                "id": "G1", "name": "Guild", "externalMessageKey": "hello", "bannerColorId": "blue",
                "bannerLogoId": "logo", "enrollmentStatus": 2, "guildGalacticPower": "1001", "guildType": "",
                "levelRequirement": 85, "memberCount": 2,
            },
            "member": [
                {"playerId": "p1", "playerName": "One", "playerLevel": 85, "memberLevel": 4,
                 "lastActivityTime": "1796922157999", "guildJoinTime": "1579804504", "galacticPower": "600",
                 "playerTitle": "PLAYERTITLE_GENERAL", "playerPortrait": "PLAYERPORTRAIT_BOSSK",
                 "lifetimeSeasonScore": "968093", "leagueId": "KYBER"},
                {"playerId": "p2", "playerName": "Two", "playerLevel": 84, "memberLevel": 2,
                 "lastActivityTime": "0", "guildJoinTime": "0", "galacticPower": "401",
                 "playerTitle": "", "playerPortrait": "", "lifetimeSeasonScore": "", "leagueId": ""},
            ],
        }}))
        .unwrap()
        .guild
    }

    fn players() -> HashMap<String, PlayerArena> {
        let parse = |value: Value| serde_json::from_value::<PlayerArena>(value).unwrap();
        HashMap::from([
            (
                "p1".to_owned(),
                parse(json!({"playerId": "p1", "allyCode": "781273553", "pvpProfile": [{"tab": 2, "rank": 4}],
                    "playerRating": {"playerSkillRating": {"skillRating": 3644}}})),
            ),
            (
                "p2".to_owned(),
                parse(json!({"playerId": "p2", "allyCode": "123456789", "pvpProfile": [{"tab": 2, "rank": 7}],
                    "playerRating": {"playerSkillRating": {"skillRating": 3001}}})),
            ),
        ])
    }

    #[test]
    fn builds_the_swgoh_gg_shape() {
        let synced = OffsetDateTime::from_unix_timestamp_nanos(1_796_922_026_436_078_000).unwrap();
        let body = profile(&guild(), &players(), &vanity(), synced).unwrap();
        assert_eq!(
            body,
            json!({
                "data": {
                    "guild_id": "G1", "name": "Guild", "external_message": "hello", "banner_color_id": "blue",
                    "banner_logo_id": "logo", "enrollment_status": 2, "galactic_power": 1001, "guild_type": null,
                    "level_requirement": 85, "member_count": 2,
                    "members": [
                        {"player_id": "p1", "galactic_power": 600, "guild_join_time": "2020-01-23T18:35:04Z",
                         "last_activity_time": "2026-12-10T17:02:37Z", "lifetime_season_score": 968093,
                         "member_level": 4, "ally_code": 781273553, "player_level": 85, "player_name": "One",
                         "league_id": "KYBER", "league_name": "Kyber",
                         "league_frame_image": "https://game-assets.swgoh.gg/textures/tex.vanity_portrait_league_kyber.png",
                         "portrait_image": "https://game-assets.swgoh.gg/textures/tex.vanity_bossk.png",
                         "title": "General", "squad_power": 0},
                        {"player_id": "p2", "galactic_power": 401, "guild_join_time": "1970-01-01T00:00:00Z",
                         "last_activity_time": "1970-01-01T00:00:00Z", "lifetime_season_score": 0,
                         "member_level": 2, "ally_code": 123456789, "player_level": 84, "player_name": "Two",
                         "league_id": "", "league_name": null, "league_frame_image": null,
                         "portrait_image": "https://game-assets.swgoh.gg/textures/tex.vanity_clonesergeant.png",
                         "title": "Patron", "squad_power": 0},
                    ],
                    "avg_galactic_power": 500, "avg_arena_rank": 0.0, "avg_fleet_arena_rank": 5.5,
                    "avg_skill_rating": 3322, "last_sync": "2026-12-10 17:00:26.436078",
                },
                "message": null, "total_count": null, "error_key": null,
            })
        );
        // Field order is part of the shape: a client reading the raw text sees swgoh.gg's layout.
        let text = body.to_string();
        assert!(text.starts_with(r#"{"data":{"guild_id":"G1","name":"Guild","external_message""#), "{text}");
        assert!(text.contains(r#""avg_arena_rank":0.0,"#), "a whole average is still written as a decimal");
    }

    #[test]
    fn a_member_without_an_ally_code_fails_the_whole_guild() {
        let mut players = players();
        players.remove("p2");
        let error = profile(&guild(), &players, &vanity(), OffsetDateTime::UNIX_EPOCH).unwrap_err();
        assert_eq!(error, GuildError::MissingMembers(vec!["p2".to_owned()]));
        assert!(error.to_string().contains("1 guild member(s), starting with player p2"), "{error}");

        players.insert("p2".to_owned(), PlayerArena { ally_code: "not a number".to_owned(), ..PlayerArena::default() });
        assert!(profile(&guild(), &players, &vanity(), OffsetDateTime::UNIX_EPOCH).is_err());
    }

    #[test]
    fn averages_skip_members_without_a_value_and_survive_an_empty_guild() {
        assert_eq!(mean_to_hundredths(&[]), 0.0);
        assert_eq!(mean_to_hundredths(&[1, 2, 2]), 1.67);
        let empty = Guild::default();
        let body = profile(&empty, &HashMap::new(), &Vanity::default(), OffsetDateTime::UNIX_EPOCH).unwrap();
        assert_eq!(body["data"]["avg_galactic_power"], 0);
        assert_eq!(body["data"]["avg_skill_rating"], 0);
        assert_eq!(body["data"]["members"], json!([]));
    }

    #[test]
    fn comlink_nulls_parse_as_empty() {
        let player: PlayerArena =
            serde_json::from_value(json!({"allyCode": "1", "pvpProfile": null, "playerRating": null})).unwrap();
        assert_eq!((player.rank(FLEET_ARENA), player.skill_rating()), (None, None));
        let response: GuildResponse =
            serde_json::from_value(json!({"guild": {"profile": null, "member": null}})).unwrap();
        assert!(response.guild.member.is_empty());
    }
}
