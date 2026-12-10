//! `/api/player/<ally_code>/`, built from Comlink's `/player`.
//!
//! Comlink's player response is the game's own record: ids, tiers and fixed-point numbers. swgoh.gg's
//! is that record resolved against game data (names, gear per tier, mod set and slot, datacron targets)
//! plus numbers it computes for every unit: `power`, `stats` and `stat_diffs`. Everything but those
//! three is derived here; they are passed in as [`Computed`], from whatever calculates them.
//!
//! swgoh.gg writes this endpoint differently from the static ones: object keys are sorted, non-ASCII
//! text is not escaped, and a number with no fractional part is written without one (`270000`, never
//! `270000.0`). [`response`] reproduces all three.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value, json};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::abilities::skill_flags;
use crate::game::null_as_default;
use crate::gear::{Stats, fixed_point};
use crate::guild::Vanity;
use crate::text::markup_to_html;
use crate::{Index, asset_url, stats, to_value};

const SHIP: i64 = 2;
const MAX_RARITY: i64 = 7;
const ULTIMATE_PREFIX: &str = "ultimateability_";
/// `pvpProfile[].tab` values.
const SQUAD_ARENA: i64 = 1;
const FLEET_ARENA: i64 = 2;
/// `squadUnitType` values: who a unit is within an arena squad.
const SQUAD_MEMBER: i64 = 1;
const SQUAD_LEADER: i64 = 2;
const FLEET_COMMANDER: i64 = 3;
const FLEET_REINFORCEMENT: i64 = 5;
/// The category prefix that marks "this one unit" in a targeting rule.
const SELF_TAG_PREFIX: &str = "selftag_";
/// What a datacron tier is about, as swgoh.gg numbers it.
const STAT_SCOPE: i64 = 1;
const ALIGNMENT_SCOPE: i64 = 2;
const FACTION_SCOPE: i64 = 3;
const UNIT_SCOPE: i64 = 4;

/// Comlink's `/player` response.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    pub name: String,
    pub level: i64,
    pub ally_code: String,
    pub player_id: String,
    pub guild_id: String,
    pub guild_name: String,
    pub loaned_unit_era_level: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub roster_unit: Vec<RosterUnit>,
    #[serde(deserialize_with = "null_as_default")]
    pub profile_stat: Vec<ProfileStat>,
    #[serde(deserialize_with = "null_as_default")]
    pub pvp_profile: Vec<PvpProfile>,
    #[serde(deserialize_with = "null_as_default")]
    pub datacron: Vec<Datacron>,
    #[serde(deserialize_with = "null_as_default")]
    pub era_unit_status: Vec<EraUnitStatus>,
    pub selected_player_title: Option<Selected>,
    pub selected_player_portrait: Option<Selected>,
    pub player_rating: Option<PlayerRating>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Selected {
    pub id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProfileStat {
    pub name_key: String,
    pub value: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PvpProfile {
    pub tab: i64,
    pub rank: i64,
    pub squad: Option<Squad>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Squad {
    #[serde(deserialize_with = "null_as_default")]
    pub cell: Vec<SquadCell>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SquadCell {
    /// `BASEID:SEVEN_STAR`, or empty for an unfilled slot.
    pub unit_def_id: String,
    pub squad_unit_type: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerRating {
    pub player_skill_rating: Option<SkillRating>,
    pub player_rank_status: Option<RankStatus>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillRating {
    pub skill_rating: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RankStatus {
    pub league_id: String,
    /// 25 for division 1 down to 5 for division 5.
    pub division_id: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EraUnitStatus {
    pub unit_base_id: String,
    pub era_level: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RosterUnit {
    /// `BASEID:SEVEN_STAR`.
    pub definition_id: String,
    pub current_rarity: i64,
    pub current_level: i64,
    /// Gear level.
    pub current_tier: i64,
    pub relic: Option<Relic>,
    #[serde(deserialize_with = "null_as_default")]
    pub skill: Vec<RosterSkill>,
    /// The gear pieces already fitted at the current gear level.
    #[serde(deserialize_with = "null_as_default")]
    pub equipment: Vec<Equipped>,
    #[serde(deserialize_with = "null_as_default")]
    pub equipped_stat_mod: Vec<Mod>,
    #[serde(deserialize_with = "null_as_default")]
    pub purchased_ability_id: Vec<String>,
}

impl RosterUnit {
    pub fn base_id(&self) -> &str {
        self.definition_id.split(':').next().unwrap_or_default()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Relic {
    /// Two more than the relic level the game shows: 1 is locked, 2 is unlocked at level 0.
    pub current_tier: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RosterSkill {
    pub id: String,
    /// The index of the last upgrade applied: 0 is one upgrade, the game's ability level 2.
    pub tier: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Equipped {
    pub equipment_id: String,
    /// Which of the gear level's six slots, from zero.
    pub slot: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Mod {
    pub id: String,
    pub definition_id: String,
    pub level: i64,
    pub tier: i64,
    pub rerolled_count: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub primary_stat: ModStat,
    #[serde(deserialize_with = "null_as_default")]
    pub secondary_stat: Vec<ModStat>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModStat {
    #[serde(deserialize_with = "null_as_default")]
    pub stat: StatValue,
    pub stat_rolls: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub roll: Vec<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub unscaled_roll_value: Vec<String>,
    pub stat_roller_bounds_min: String,
    pub stat_roller_bounds_max: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatValue {
    pub unit_stat_id: i64,
    /// The value times 10^4, as a string.
    pub stat_value_decimal: String,
    /// The value times 10^8, as a string.
    pub unscaled_decimal_value: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Datacron {
    pub id: String,
    pub set_id: i64,
    pub template_id: String,
    pub locked: bool,
    pub reroll_index: i64,
    pub reroll_count: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub affix: Vec<DatacronTier>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronTier {
    pub target_rule: String,
    pub ability_id: String,
    pub stat_type: i64,
    /// The value times 10^8, as a string.
    pub stat_value: String,
    pub required_unit_tier: i64,
    pub required_relic_tier: i64,
    pub scope_icon: String,
}

/// The numbers swgoh.gg computes for one unit.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Computed {
    /// Galactic power.
    pub power: i64,
    /// Final stats by stat id.
    pub stats: Vec<(i64, f64)>,
    /// The part of each stat that comes from mods, by stat id.
    pub stat_diffs: Vec<(i64, f64)>,
}

#[derive(Debug, Default, Clone)]
struct UnitInfo {
    name: String,
    combat_type: i64,
    is_galactic_legend: bool,
    /// Gear level to the six pieces that level takes.
    gear: HashMap<i64, Vec<String>>,
}

#[derive(Debug, Default, Clone)]
struct SkillInfo {
    name: String,
    tier_max: usize,
    is_zeta: bool,
    is_omega: bool,
    is_omicron: bool,
    /// The index of the upgrade that is the zeta, and of the one that is the omicron.
    zeta_at: Option<i64>,
    omicron_at: Option<i64>,
}

#[derive(Debug, Default, Clone)]
struct ModInfo {
    slot: i64,
    set: String,
    rarity: i64,
}

/// Whoever a datacron ability applies to.
#[derive(Debug, Default, Clone)]
struct Target {
    scope: i64,
    /// An alignment number, a category id or a unit's base id.
    id: String,
    name: String,
}

/// What a player response needs from game data, kept after the game data itself is dropped.
#[derive(Debug, Default, Clone)]
pub struct PlayerContext {
    vanity: Vanity,
    units: HashMap<String, UnitInfo>,
    skills: HashMap<String, SkillInfo>,
    mods: HashMap<String, ModInfo>,
    /// Mod set id to how many mods complete it.
    mod_set_sizes: HashMap<String, usize>,
    stat_names: HashMap<i64, String>,
    /// Datacron ability id to its description, as HTML with `{0}` for the target's name.
    datacron_abilities: HashMap<String, String>,
    /// Targeting rule id to its target.
    targets: HashMap<String, Target>,
}

impl PlayerContext {
    pub fn new(index: &Index<'_>) -> Self {
        let game = index.game;
        let top_rarity = || game.units.iter().filter(|unit| unit.rarity == MAX_RARITY);
        // `selftag_x` is the category unit X has; a targeting rule names a unit through it. Event-only
        // copies of a unit carry the same tag, so only the units a player can own are considered.
        let self_tags: HashMap<&str, &str> = (index.playable.iter().copied())
            .flat_map(|unit| unit.category_id.iter().map(move |category| (category.as_str(), unit.base_id.as_str())))
            .filter(|(category, _)| category.starts_with(SELF_TAG_PREFIX))
            .collect();

        Self {
            vanity: Vanity::new(game, index.loc),
            units: top_rarity()
                .map(|unit| {
                    let info = UnitInfo {
                        name: index.text(&unit.name_key).into_owned(),
                        combat_type: unit.combat_type,
                        is_galactic_legend: unit.legend,
                        gear: unit.unit_tier.iter().map(|tier| (tier.tier, tier.equipment_set.clone())).collect(),
                    };
                    (unit.base_id.clone(), info)
                })
                .collect(),
            skills: game
                .skill
                .iter()
                .map(|skill| {
                    let (is_zeta, is_omega, is_omicron) = skill_flags(index, skill);
                    let at = |wanted: fn(&crate::game::SkillTier) -> bool| {
                        skill.tier.iter().position(wanted).map(|position| position as i64)
                    };
                    let info = SkillInfo {
                        name: index
                            .abilities
                            .get(skill.ability_reference.as_str())
                            .map(|ability| index.text(&ability.name_key).into_owned())
                            .unwrap_or_default(),
                        tier_max: skill.tier.len() + 1,
                        is_zeta,
                        is_omega,
                        is_omicron,
                        zeta_at: at(|tier| tier.is_zeta_tier),
                        omicron_at: at(|tier| tier.is_omicron_tier),
                    };
                    (skill.id.clone(), info)
                })
                .collect(),
            mods: game
                .stat_mod
                .iter()
                .map(|definition| {
                    let info =
                        ModInfo { slot: definition.slot, set: definition.set_id.clone(), rarity: definition.rarity };
                    (definition.id.clone(), info)
                })
                .collect(),
            mod_set_sizes: game
                .stat_mod_set
                .iter()
                .map(|set| (set.id.clone(), set.set_count.max(1) as usize))
                .collect(),
            stat_names: index
                .enums
                .get("UnitStat")
                .into_iter()
                .flat_map(|members| members.values())
                .filter_map(|id| Some((*id, stats::display_name_for_id(index, *id)?)))
                .collect(),
            datacron_abilities: game
                .ability
                .iter()
                .filter(|ability| ability.id.starts_with("datacron_"))
                .map(|ability| (ability.id.clone(), markup_to_html(index.loc.get_or_key(&ability.desc_key))))
                .collect(),
            targets: game
                .battle_targeting_rule
                .iter()
                .filter_map(|rule| {
                    let category = &rule.category.category.iter().find(|category| !category.exclude)?.category_id;
                    let name = index.text(&index.categories.get(category.as_str())?.desc_key).into_owned();
                    // The scope is read off the category: an alignment, one unit, or else a faction.
                    let (scope, id) = match category.as_str() {
                        "alignment_neutral" => (ALIGNMENT_SCOPE, "1"),
                        "alignment_light" => (ALIGNMENT_SCOPE, "2"),
                        "alignment_dark" => (ALIGNMENT_SCOPE, "3"),
                        tag if tag.starts_with(SELF_TAG_PREFIX) => {
                            (UNIT_SCOPE, self_tags.get(tag).copied().unwrap_or(tag))
                        }
                        faction => (FACTION_SCOPE, faction),
                    };
                    Some((rule.id.clone(), Target { scope, id: id.to_owned(), name }))
                })
                .collect(),
        }
    }

    /// The title, portrait and league lookups, which the guild endpoint shares.
    pub fn vanity(&self) -> &Vanity {
        &self.vanity
    }
}

#[derive(Debug, Serialize)]
struct ProfileOut<'a> {
    ally_code: u64,
    arena: SquadOut<'a>,
    arena_leader_base_id: &'a str,
    arena_rank: i64,
    character_galactic_power: i64,
    division_image: Option<String>,
    division_number: Option<i64>,
    fleet_arena: FleetOut<'a>,
    galactic_power: i64,
    galactic_war_won: i64,
    guild_contribution: i64,
    guild_exchange_donations: i64,
    guild_id: &'a str,
    guild_name: &'a str,
    guild_raid_won: i64,
    guild_url: String,
    last_updated: String,
    league_blank_image: Option<String>,
    league_frame_image: Option<String>,
    league_image: Option<String>,
    league_name: Option<&'a str>,
    level: i64,
    loaned_unit_era_level: i64,
    mods: [(); 0],
    name: &'a str,
    portrait_image: Option<String>,
    pve_battles_won: i64,
    pve_hard_won: i64,
    pvp_battles_won: i64,
    season_banners_earned: i64,
    season_full_clears: i64,
    season_league_score: i64,
    season_offensive_battles_won: i64,
    season_promotions_earned: i64,
    season_successful_defends: i64,
    season_territories_defeated: i64,
    season_undersized_squad_wins: i64,
    ship_battles_won: i64,
    ship_galactic_power: i64,
    skill_rating: i64,
    title: &'a str,
    url: String,
}

#[derive(Debug, Default, Serialize)]
struct SquadOut<'a> {
    leader: &'a str,
    members: Vec<&'a str>,
    rank: i64,
}

#[derive(Debug, Default, Serialize)]
struct FleetOut<'a> {
    leader: &'a str,
    members: Vec<&'a str>,
    rank: i64,
    reinforcements: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
struct UnitWrapper<'a> {
    data: UnitOut<'a>,
}

#[derive(Debug, Serialize)]
struct UnitOut<'a> {
    ability_data: Vec<AbilityOut<'a>>,
    base_id: &'a str,
    combat_type: i64,
    era_level: Option<i64>,
    gear: Vec<GearOut<'a>>,
    gear_level: i64,
    has_ultimate: bool,
    is_galactic_legend: bool,
    level: i64,
    mod_set_ids: Vec<&'a str>,
    name: &'a str,
    omicron_abilities: Vec<&'a str>,
    power: i64,
    rarity: i64,
    relic_tier: Option<i64>,
    stat_diffs: Stats,
    stats: Stats,
    url: String,
    zeta_abilities: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
struct AbilityOut<'a> {
    ability_tier: i64,
    has_omicron_learned: bool,
    has_zeta_learned: bool,
    id: &'a str,
    is_omega: bool,
    is_omicron: bool,
    is_zeta: bool,
    name: &'a str,
    tier_max: usize,
}

#[derive(Debug, Serialize)]
struct GearOut<'a> {
    base_id: &'a str,
    is_obtained: bool,
    slot: usize,
}

#[derive(Debug, Serialize)]
struct ModOut<'a> {
    character: &'a str,
    id: &'a str,
    level: i64,
    primary_stat: PrimaryOut<'a>,
    rarity: i64,
    reroll_count: i64,
    secondary_stats: Vec<SecondaryOut<'a>>,
    set: &'a str,
    slot: i64,
    tier: i64,
}

#[derive(Debug, Serialize)]
struct PrimaryOut<'a> {
    display_value: String,
    name: &'a str,
    stat_id: i64,
    value: f64,
}

#[derive(Debug, Serialize)]
struct SecondaryOut<'a> {
    display_value: String,
    name: &'a str,
    roll: i64,
    stat_id: i64,
    stat_max: i64,
    stat_min: i64,
    stat_rolls: Vec<f64>,
    unscaled_roll_values: Vec<i64>,
    value: f64,
}

#[derive(Debug, Serialize)]
struct DatacronOut<'a> {
    id: &'a str,
    locked: bool,
    reroll_count: i64,
    reroll_index: i64,
    set_id: i64,
    template_base_id: &'a str,
    tier: usize,
    tiers: Vec<DatacronTierOut<'a>>,
    url: String,
}

#[derive(Debug, Serialize)]
struct DatacronTierOut<'a> {
    ability_description: Option<String>,
    ability_id: Option<&'a str>,
    required_relic_tier: i64,
    required_unit_tier: i64,
    scope_icon: String,
    scope_identifier: i64,
    scope_target_id: Option<&'a str>,
    scope_target_name: Option<&'a str>,
    scope_target_type: i64,
    stat_type: i64,
    stat_value: f64,
    target_rule_id: Option<&'a str>,
}

/// The swgoh.gg player response.
///
/// `computed` holds each unit's calculated numbers by base id; a unit without an entry gets zero power
/// and empty stats. `synced_at` is when Comlink was read and becomes `last_updated`.
pub fn response(
    player: &Player,
    context: &PlayerContext,
    computed: &HashMap<String, Computed>,
    synced_at: OffsetDateTime,
) -> Value {
    let ally_code: u64 = player.ally_code.parse().unwrap_or(0);

    let mut roster: Vec<&RosterUnit> = player.roster_unit.iter().collect();
    roster.sort_by_key(|unit| unit.base_id());
    let units: Vec<UnitWrapper<'_>> =
        roster.iter().map(|unit| UnitWrapper { data: unit_out(player, unit, context, computed, ally_code) }).collect();

    let mut mods: Vec<ModOut<'_>> = roster
        .iter()
        .flat_map(|unit| unit.equipped_stat_mod.iter().map(|equipped| mod_out(unit.base_id(), equipped, context)))
        .collect();
    mods.sort_by_key(|equipped| equipped.id);

    let mut datacrons: Vec<DatacronOut<'_>> =
        player.datacron.iter().map(|datacron| datacron_out(datacron, context, ally_code)).collect();
    datacrons.sort_by_key(|datacron| datacron.id);

    let mut body = json!({
        "data": to_value(&profile_out(player, context, ally_code, synced_at)),
        "datacrons": to_value(&datacrons),
        "mods": to_value(&mods),
        "units": to_value(&units),
    });
    whole_numbers_as_integers(&mut body);
    body
}

fn profile_out<'a>(
    player: &'a Player,
    context: &'a PlayerContext,
    ally_code: u64,
    synced_at: OffsetDateTime,
) -> ProfileOut<'a> {
    let stats: HashMap<&str, i64> =
        player.profile_stat.iter().map(|stat| (stat.name_key.as_str(), stat.value.parse().unwrap_or(0))).collect();
    let stat = |key: &str| stats.get(key).copied().unwrap_or(0);

    let squad = |tab: i64| player.pvp_profile.iter().find(|profile| profile.tab == tab);
    let cells = |profile: Option<&'a PvpProfile>, kinds: &'static [i64]| -> Vec<&'a str> {
        profile
            .and_then(|profile| profile.squad.as_ref())
            .into_iter()
            .flat_map(|squad| squad.cell.iter())
            .filter(move |cell| kinds.contains(&cell.squad_unit_type))
            .filter_map(|cell| cell.unit_def_id.split(':').next())
            .filter(|base_id| !base_id.is_empty())
            .collect()
    };
    let leader = |profile| cells(profile, &[SQUAD_LEADER, FLEET_COMMANDER]).first().copied().unwrap_or_default();
    let arena = SquadOut {
        leader: leader(squad(SQUAD_ARENA)),
        members: cells(squad(SQUAD_ARENA), &[SQUAD_MEMBER]),
        rank: squad(SQUAD_ARENA).map_or(0, |profile| profile.rank),
    };
    let fleet_arena = FleetOut {
        leader: leader(squad(FLEET_ARENA)),
        members: cells(squad(FLEET_ARENA), &[SQUAD_MEMBER]),
        rank: squad(FLEET_ARENA).map_or(0, |profile| profile.rank),
        reinforcements: cells(squad(FLEET_ARENA), &[FLEET_REINFORCEMENT]),
    };

    let rating = player.player_rating.as_ref();
    let rank = rating.and_then(|rating| rating.player_rank_status.as_ref());
    // The league's artwork is named after it; a player who has never been placed has none.
    let league = rank.map(|rank| rank.league_id.as_str()).filter(|id| context.vanity.league_name(id).is_some());
    let league_texture = |name: &dyn Fn(&str) -> String| league.map(|id| asset_url(&name(&id.to_lowercase())));
    let division_number = rank.filter(|_| league.is_some()).map(|rank| 6 - rank.division_id / 5);
    let selected = |choice: &'a Option<Selected>| choice.as_ref().map_or("", |choice| choice.id.as_str());

    ProfileOut {
        ally_code,
        arena_leader_base_id: arena.leader,
        arena_rank: arena.rank,
        arena,
        character_galactic_power: stat("STAT_CHARACTER_GALACTIC_POWER_ACQUIRED_NAME"),
        division_image: division_number
            .and_then(|division| league_texture(&|league| format!("tex.league_icon_{league}_{division}"))),
        division_number,
        fleet_arena,
        galactic_power: stat("STAT_GALACTIC_POWER_ACQUIRED_NAME"),
        galactic_war_won: stat("STAT_TOTAL_GALACTIC_WON_NAME_TU07_2"),
        guild_contribution: stat("STAT_TOTAL_GUILD_CONTRIBUTION_NAME_TU07_2"),
        guild_exchange_donations: stat("STAT_TOTAL_GUILD_EXCHANGE_DONATIONS_TU07_2"),
        guild_id: &player.guild_id,
        guild_name: &player.guild_name,
        guild_raid_won: stat("STAT_GUILD_RAID_WON_NAME_TU07_2"),
        guild_url: format!("/g/{}/", player.guild_id),
        last_updated: synced_at
            .to_offset(time::UtcOffset::UTC)
            .format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]+00:00"))
            .unwrap_or_default(),
        league_blank_image: league_texture(&|league| format!("tex.league_icon_{league}_blank")),
        league_frame_image: league_texture(&|league| format!("tex.vanity_portrait_league_{league}")),
        league_image: league_texture(&|league| format!("tex.league_icon_{league}")),
        league_name: league.and_then(|id| context.vanity.league_name(id)),
        level: player.level,
        loaned_unit_era_level: player.loaned_unit_era_level,
        mods: [],
        name: &player.name,
        portrait_image: context.vanity.portrait_image(selected(&player.selected_player_portrait)),
        pve_battles_won: stat("STAT_PVE_BATTLES_WIN_NAME_TU15"),
        pve_hard_won: stat("STAT_PVE_HARD_BATTLES_WIN_NAME_TU07_2"),
        // Squad arena no longer exists and the game renamed its counter; swgoh.gg still sends the field, as zero.
        pvp_battles_won: 0,
        season_banners_earned: stat("STAT_SEASON_BANNERS_EARNED_NAME"),
        season_full_clears: stat("STAT_SEASON_FULL_CLEAR_ROUND_WINS_NAME"),
        season_league_score: stat("CHAMPIONSHIP_LEGACY_POINTS"),
        season_offensive_battles_won: stat("STAT_SEASON_OFFENSIVE_BATTLES_WON_NAME"),
        season_promotions_earned: stat("STAT_SEASON_PROMOTIONS_EARNED_NAME"),
        season_successful_defends: stat("STAT_SEASON_SUCCESSFUL_DEFENDS_NAME"),
        season_territories_defeated: stat("STAT_SEASON_TERRITORIES_DEFEATED_NAME"),
        season_undersized_squad_wins: stat("STAT_SEASON_UNDERSIZED_SQUAD_WINS_NAME"),
        ship_battles_won: stat("STAT_PVP_SHIP_BATTLES_WIN_NAME"),
        ship_galactic_power: stat("STAT_SHIP_GALACTIC_POWER_ACQUIRED_NAME"),
        skill_rating: rating
            .and_then(|rating| rating.player_skill_rating.as_ref())
            .map_or(0, |rating| rating.skill_rating),
        title: context.vanity.title(selected(&player.selected_player_title)),
        url: format!("/p/{ally_code}/"),
    }
}

fn unit_out<'a>(
    player: &'a Player,
    unit: &'a RosterUnit,
    context: &'a PlayerContext,
    computed: &HashMap<String, Computed>,
    ally_code: u64,
) -> UnitOut<'a> {
    let base_id = unit.base_id();
    let info = context.units.get(base_id);
    let is_ship = info.is_some_and(|info| info.combat_type == SHIP);

    let ability_data: Vec<AbilityOut<'a>> = unit
        .skill
        .iter()
        .map(|skill| {
            let info = context.skills.get(&skill.id);
            let learned = |at: Option<i64>| at.is_some_and(|at| skill.tier >= at);
            AbilityOut {
                // Comlink counts upgrades from zero; the game's ability level starts at one.
                ability_tier: skill.tier + 2,
                has_omicron_learned: learned(info.and_then(|info| info.omicron_at)),
                has_zeta_learned: learned(info.and_then(|info| info.zeta_at)),
                id: &skill.id,
                is_omega: info.is_some_and(|info| info.is_omega),
                is_omicron: info.is_some_and(|info| info.is_omicron),
                is_zeta: info.is_some_and(|info| info.is_zeta),
                name: info.map_or("", |info| info.name.as_str()),
                tier_max: info.map_or(1, |info| info.tier_max),
            }
        })
        .collect();
    let learned = |has: fn(&AbilityOut<'a>) -> bool| ability_data.iter().filter(|a| has(a)).map(|a| a.id).collect();
    let omicron_abilities: Vec<&str> = learned(|ability| ability.has_omicron_learned);
    let zeta_abilities: Vec<&str> = learned(|ability| ability.has_zeta_learned);

    // A character lists the six pieces its gear level takes and which are fitted. A ship has no gear.
    let gear = info
        .filter(|_| !is_ship)
        .and_then(|info| info.gear.get(&unit.current_tier))
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(slot, piece)| GearOut {
            base_id: piece,
            is_obtained: unit.equipment.iter().any(|equipped| equipped.slot == slot as i64),
            slot,
        })
        .collect();

    // One entry per completed set: four Speed mods are one set, four Health mods are two. swgoh.gg
    // lists the sets in the order it meets them when it goes through the unit's mods by mod id.
    let mut by_id: Vec<&Mod> = unit.equipped_stat_mod.iter().collect();
    by_id.sort_by_key(|equipped| equipped.id.as_str());
    let mut fitted: Vec<(&str, usize)> = Vec::new();
    for definition in by_id.iter().filter_map(|equipped| context.mods.get(&equipped.definition_id)) {
        match fitted.iter_mut().find(|(set, _)| *set == definition.set) {
            Some((_, count)) => *count += 1,
            None => fitted.push((definition.set.as_str(), 1)),
        }
    }
    let mod_set_ids = fitted
        .into_iter()
        .flat_map(|(set, count)| {
            let size = context.mod_set_sizes.get(set).copied().unwrap_or(usize::MAX);
            std::iter::repeat_n(set, count / size)
        })
        .collect();

    let numbers = computed.get(base_id).cloned().unwrap_or_default();
    UnitOut {
        ability_data,
        base_id,
        combat_type: info.map_or(1, |info| info.combat_type),
        era_level: player.era_unit_status.iter().find(|era| era.unit_base_id == base_id).map(|era| era.era_level),
        gear,
        gear_level: unit.current_tier,
        has_ultimate: unit.purchased_ability_id.iter().any(|id| id.starts_with(ULTIMATE_PREFIX)),
        is_galactic_legend: info.is_some_and(|info| info.is_galactic_legend),
        level: unit.current_level,
        mod_set_ids,
        name: info.map_or(base_id, |info| info.name.as_str()),
        omicron_abilities,
        power: numbers.power,
        rarity: unit.current_rarity,
        relic_tier: unit.relic.as_ref().filter(|_| !is_ship).map(|relic| relic.current_tier),
        stat_diffs: Stats(numbers.stat_diffs),
        stats: Stats(numbers.stats),
        url: format!("/p/{ally_code}/unit/{base_id}/"),
        zeta_abilities,
    }
}

fn mod_out<'a>(character: &'a str, equipped: &'a Mod, context: &'a PlayerContext) -> ModOut<'a> {
    let definition = context.mods.get(&equipped.definition_id);
    let name = |stat_id: i64| context.stat_names.get(&stat_id).map_or("", String::as_str);
    let primary = &equipped.primary_stat.stat;
    let primary_value = fixed_point(&primary.stat_value_decimal, 4);
    ModOut {
        character,
        id: &equipped.id,
        level: equipped.level,
        primary_stat: PrimaryOut {
            display_value: if stats::is_decimal(primary.unit_stat_id) {
                percent(primary_value * 100.0)
            } else {
                grouped(primary_value)
            },
            name: name(primary.unit_stat_id),
            stat_id: primary.unit_stat_id,
            value: primary_value,
        },
        rarity: definition.map_or(0, |definition| definition.rarity),
        reroll_count: equipped.rerolled_count,
        secondary_stats: equipped
            .secondary_stat
            .iter()
            .map(|secondary| {
                let stat = &secondary.stat;
                // swgoh.gg's own scale for secondaries: ten thousand times the game's value. The two
                // steps are kept apart because that is where its floating-point error comes from.
                let value = fixed_point(&stat.unscaled_decimal_value, 8) * 10_000.0;
                SecondaryOut {
                    display_value: if stats::is_decimal(stat.unit_stat_id) {
                        // From the game's value again, not from `value`: the two round differently.
                        percent(fixed_point(&stat.unscaled_decimal_value, 8) * 100.0)
                    } else {
                        grouped(value / 10_000.0)
                    },
                    name: name(stat.unit_stat_id),
                    roll: secondary.stat_rolls,
                    stat_id: stat.unit_stat_id,
                    stat_max: secondary.stat_roller_bounds_max.parse().unwrap_or(0),
                    stat_min: secondary.stat_roller_bounds_min.parse().unwrap_or(0),
                    stat_rolls: secondary.roll.iter().map(|roll| roll.parse().unwrap_or(0.0)).collect(),
                    unscaled_roll_values: secondary
                        .unscaled_roll_value
                        .iter()
                        .map(|roll| roll.parse().unwrap_or(0))
                        .collect(),
                    value,
                }
            })
            .collect(),
        set: definition.map_or("", |definition| definition.set.as_str()),
        slot: definition.map_or(0, |definition| definition.slot),
        tier: equipped.tier,
    }
}

fn datacron_out<'a>(datacron: &'a Datacron, context: &'a PlayerContext, ally_code: u64) -> DatacronOut<'a> {
    let non_empty = |text: &'a str| (!text.is_empty()).then_some(text);
    let tiers: Vec<DatacronTierOut<'a>> = datacron
        .affix
        .iter()
        .map(|affix| {
            let grants_ability = !affix.ability_id.is_empty();
            let target = context.targets.get(&affix.target_rule).filter(|_| grants_ability);
            // A tier that grants no ability grants a stat. An ability's scope is its target's.
            let scope = if grants_ability { target.map_or(0, |target| target.scope) } else { STAT_SCOPE };
            let scope_target_name = match target {
                Some(target) => Some(target.name.as_str()),
                None if grants_ability => None,
                None => context.stat_names.get(&affix.stat_type).map(String::as_str),
            };
            DatacronTierOut {
                ability_description: context
                    .datacron_abilities
                    .get(&affix.ability_id)
                    .map(|description| description.replace("{0}", scope_target_name.unwrap_or_default())),
                ability_id: non_empty(&affix.ability_id),
                required_relic_tier: affix.required_relic_tier,
                required_unit_tier: affix.required_unit_tier,
                scope_icon: asset_url(&affix.scope_icon),
                scope_identifier: scope,
                scope_target_id: target.map(|target| target.id.as_str()),
                scope_target_name,
                scope_target_type: scope,
                stat_type: affix.stat_type,
                stat_value: fixed_point(&affix.stat_value, 8),
                target_rule_id: non_empty(&affix.target_rule),
            }
        })
        .collect();
    DatacronOut {
        id: &datacron.id,
        locked: datacron.locked,
        reroll_count: datacron.reroll_count,
        reroll_index: datacron.reroll_index,
        set_id: datacron.set_id,
        template_base_id: &datacron.template_id,
        tier: tiers.len(),
        tiers,
        url: format!("/p/{ally_code}/datacrons/{}/", datacron.id),
    }
}

/// Serializes a player response the way swgoh.gg does: compact, with non-ASCII text left as UTF-8.
pub fn to_json_bytes(body: &Value) -> Vec<u8> {
    serde_json::to_vec(body).unwrap_or_default()
}

/// A percentage to at most two decimal places: `8.5%`, `20%`, `2.48%`.
fn percent(value: f64) -> String {
    let text = format!("{value:.2}");
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
}

/// A whole number with thousands separators: `3,010`.
fn grouped(value: f64) -> String {
    let digits = format!("{:.0}", value.abs());
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if value < 0.0 && digits != "0" {
        out.push('-');
    }
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Rewrites every number with no fractional part as an integer, the way swgoh.gg writes this endpoint.
fn whole_numbers_as_integers(value: &mut Value) {
    /// Beyond this a double no longer holds every integer, so the value is left as it is.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match value {
        Value::Number(number) if number.is_f64() => {
            if let Some(float) = number.as_f64().filter(|float| float.fract() == 0.0 && float.abs() < EXACT) {
                *number = Number::from(float as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(whole_numbers_as_integers),
        Value::Object(fields) => fields.values_mut().for_each(whole_numbers_as_integers),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_values_match_swgoh_gg() {
        assert_eq!(percent(0.085 * 100.0), "8.5%");
        assert_eq!(percent(20.0), "20%");
        assert_eq!(percent(247.5 / 100.0), "2.48%");
        // 2.615% is stored as a hair under, and swgoh.gg shows it rounded down.
        assert_eq!(percent(fixed_point("2615000", 8) * 100.0), "2.61%");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(grouped(3010.0), "3,010");
        assert_eq!(grouped(646.0), "646");
        assert_eq!(grouped(1_234_567.0), "1,234,567");
        assert_eq!(grouped(0.0), "0");
    }

    #[test]
    fn secondary_values_carry_swgoh_ggs_floating_point_error() {
        // 3.26% Potency: the game's 3260000 becomes 325.99999999999994, not 326.
        assert_eq!(fixed_point("3260000", 8) * 10_000.0, 325.999_999_999_999_94);
        assert_eq!(fixed_point("2700000000", 8) * 10_000.0, 270_000.0);
    }

    #[test]
    fn whole_numbers_lose_their_fraction_and_others_keep_it() {
        let mut body = json!({"a": 270000.0, "b": 339.5, "c": [0.0, 1.5, -2.0], "d": 7, "e": "1.0"});
        whole_numbers_as_integers(&mut body);
        assert_eq!(body.to_string(), r#"{"a":270000,"b":339.5,"c":[0,1.5,-2],"d":7,"e":"1.0"}"#);
    }

    #[test]
    fn a_base_id_is_the_definition_id_without_its_rarity() {
        let unit = RosterUnit { definition_id: "4LOM:SEVEN_STAR".to_owned(), ..RosterUnit::default() };
        assert_eq!(unit.base_id(), "4LOM");
    }
}
