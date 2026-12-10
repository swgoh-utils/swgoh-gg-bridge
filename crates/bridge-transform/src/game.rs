//! The parts of Comlink's `/data` response the bridge reads.
//!
//! Comlink's game data is about 350 MB of JSON. These types name only the fields the transforms use, so
//! serde skips the rest while parsing and the parsed form stays small. Every struct takes defaults for
//! missing fields: a collection that Comlink omits parses as empty instead of failing the whole load.

use serde::{Deserialize, Deserializer};

/// Accepts `null` where a value is expected and reads it as the type's default.
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// The `items` bitmask for Comlink's `/data` that selects exactly the collections [`GameData`] reads.
///
/// Each bit is one collection (or a group Comlink returns together). Asking for these instead of
/// everything cuts the response from about 350 MB to about 115 MB.
pub const DATA_ITEMS: u64 = {
    const CATEGORY: u64 = 1;
    const SKILL: u64 = 1 << 2;
    const EQUIPMENT: u64 = 1 << 3;
    /// The lookup tables for crew rating and galactic power; `table` and `xpTable` come together.
    const TABLE: u64 = 1 << 5;
    const BATTLE_TARGETING_RULE: u64 = 1 << 12;
    const PLAYER_TITLE: u64 = 1 << 15;
    const PLAYER_PORTRAIT: u64 = 1 << 16;
    const ABILITY: u64 = 1 << 21;
    const STAT_PROGRESSION: u64 = 1 << 22;
    /// Mod definitions and mod sets come under one bit.
    const STAT_MOD: u64 = 1 << 25;
    const RECIPE: u64 = 1 << 26;
    const RELIC_TIER_DEFINITION: u64 = 1 << 36;
    const UNITS: u64 = 1 << 37;
    /// Sets, templates and affix template sets come under one bit.
    const DATACRON: u64 = 1 << 46;
    CATEGORY
        | SKILL
        | EQUIPMENT
        | TABLE
        | BATTLE_TARGETING_RULE
        | PLAYER_TITLE
        | PLAYER_PORTRAIT
        | ABILITY
        | STAT_PROGRESSION
        | STAT_MOD
        | RECIPE
        | RELIC_TIER_DEFINITION
        | UNITS
        | DATACRON
};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameData {
    pub units: Vec<Unit>,
    pub skill: Vec<Skill>,
    pub ability: Vec<Ability>,
    pub equipment: Vec<Equipment>,
    pub category: Vec<Category>,
    pub recipe: Vec<Recipe>,
    pub datacron_set: Vec<DatacronSet>,
    pub datacron_template: Vec<DatacronTemplate>,
    pub datacron_affix_template_set: Vec<DatacronAffixTemplateSet>,
    pub battle_targeting_rule: Vec<BattleTargetingRule>,
    pub player_title: Vec<PlayerTitle>,
    pub player_portrait: Vec<PlayerPortrait>,
    pub stat_mod: Vec<StatMod>,
    pub stat_mod_set: Vec<StatModSet>,
    pub stat_progression: Vec<StatProgression>,
    pub relic_tier_definition: Vec<RelicTierDefinition>,
    pub table: Vec<Table>,
    pub xp_table: Vec<XpTable>,
}

/// A named list of stat values: growth per level, a ship's crew contribution, a relic's growth.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatProgression {
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub stat: StatList,
}

/// What one relic level gives one kind of unit.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RelicTierDefinition {
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub stat: StatList,
    /// The [`StatProgression`] with the growth this relic level adds.
    pub relic_stat_table: String,
}

/// A key-value lookup table.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Table {
    pub id: String,
    pub row: Vec<TableRow>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TableRow {
    pub key: String,
    /// Usually a number, as a string.
    pub value: String,
}

/// A lookup table by level.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct XpTable {
    pub id: String,
    pub row: Vec<XpRow>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct XpRow {
    /// The level, counted from zero.
    pub index: i64,
    pub xp: f64,
}

/// One kind of mod: a slot, a set and a number of dots.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatMod {
    pub id: String,
    pub slot: i64,
    pub set_id: String,
    pub rarity: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatModSet {
    pub id: String,
    /// How many mods of the set complete it.
    pub set_count: i64,
    pub complete_bonus: Option<SetBonus>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SetBonus {
    #[serde(deserialize_with = "null_as_default")]
    pub stat: Stat,
}

/// A title a player can show next to their name.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerTitle {
    pub id: String,
    pub name_key: String,
}

/// A portrait a player can show.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerPortrait {
    pub id: String,
    /// The texture name.
    pub icon: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Unit {
    pub id: String,
    pub base_id: String,
    pub name_key: String,
    pub desc_key: String,
    pub thumbnail_name: String,
    pub rarity: i64,
    pub combat_type: i64,
    pub force_alignment: i64,
    pub obtainable: bool,
    pub obtainable_time: String,
    pub legend: bool,
    pub category_id: Vec<String>,
    pub skill_reference: Vec<SkillReference>,
    pub unit_tier: Vec<UnitTier>,
    pub crew: Vec<CrewMember>,
    pub creation_recipe_reference: String,
    /// The [`StatProgression`] with this rarity's growth per level.
    pub stat_progression_id: String,
    /// 2 Strength, 3 Agility or 4 Intelligence.
    pub primary_unit_stat: i64,
    pub relic_definition: Option<RelicDefinition>,
    /// A ship's base stats. A character's are per gear level, in `unit_tier`.
    #[serde(deserialize_with = "null_as_default")]
    pub base_stat: StatList,
    /// The [`StatProgression`] with what a ship gains per point of crew rating.
    pub crew_contribution_table_id: String,
    /// The unit's abilities, as the game lists them: basic, then specials (and a Galactic Legend's
    /// ultimate), then uniques, then leader. Hidden abilities appear here too.
    #[serde(deserialize_with = "null_as_default")]
    pub basic_attack_ref: Option<AbilityRef>,
    #[serde(deserialize_with = "null_as_default")]
    pub limit_break_ref: Vec<AbilityRef>,
    #[serde(deserialize_with = "null_as_default")]
    pub unique_ability_ref: Vec<AbilityRef>,
    #[serde(deserialize_with = "null_as_default")]
    pub leader_ability_ref: Option<AbilityRef>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RelicDefinition {
    /// One [`RelicTierDefinition`] id per relic level, in no particular order.
    pub relic_tier_definition_id: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillReference {
    pub skill_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AbilityRef {
    pub ability_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UnitTier {
    pub tier: i64,
    pub equipment_set: Vec<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub base_stat: StatList,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CrewMember {
    pub unit_id: String,
    pub slot: i64,
    pub skill_reference: Vec<SkillReference>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Skill {
    pub id: String,
    pub ability_reference: String,
    pub skill_type: i64,
    pub is_zeta: bool,
    pub omicron_mode: i64,
    pub tier: Vec<SkillTier>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillTier {
    pub recipe_id: String,
    pub is_zeta_tier: bool,
    pub is_omicron_tier: bool,
    pub power_override_tag: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ability {
    pub id: String,
    pub name_key: String,
    pub desc_key: String,
    pub icon: String,
    pub tier: Vec<AbilityTier>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AbilityTier {
    pub desc_key: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Equipment {
    pub id: String,
    pub name_key: String,
    pub icon_key: String,
    pub required_level: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub equipment_stat: StatList,
    pub recipe_id: String,
    pub tier: i64,
    pub mark: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatList {
    pub stat: Vec<Stat>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stat {
    pub unit_stat_id: i64,
    /// A fixed-point decimal as a string: the value times 10^4.
    pub stat_value_decimal: String,
    /// The same value at full precision: times 10^8.
    pub unscaled_decimal_value: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Category {
    pub id: String,
    pub desc_key: String,
    pub visible: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Recipe {
    pub id: String,
    pub ingredients: Vec<Ingredient>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ingredient {
    pub id: String,
    pub min_quantity: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronSet {
    pub id: i64,
    pub display_name: String,
    /// Milliseconds since the Unix epoch, as a string.
    pub expiration_time_ms: String,
    pub icon: String,
    pub tier: Vec<DatacronSetTier>,
    pub focused_tier: Vec<DatacronSetTier>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronSetTier {
    pub id: i64,
    pub scope_identifier: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronTemplate {
    pub id: String,
    pub set_id: i64,
    pub initial_tiers: i64,
    pub reference_template_id: String,
    pub max_rerolls: i64,
    pub allow_reroll: bool,
    pub focused: bool,
    /// The texture a focused datacron uses in place of its set's icon.
    pub focused_icon: String,
    pub tier: Vec<DatacronTemplateTier>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronTemplateTier {
    pub id: i64,
    pub affix_template_set_id: Vec<String>,
    pub initial_affix_template_set_ids: Vec<String>,
    pub required_unit_tier: i64,
    pub required_relic_tier: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronAffixTemplateSet {
    pub id: String,
    pub affix: Vec<DatacronAffix>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DatacronAffix {
    pub ability_id: String,
    pub target_rule: String,
    pub stat_type: i64,
    /// A fixed-point decimal as a string: the value times 10^8.
    pub stat_value_min: String,
    pub stat_value_max: String,
    pub min_tier: i64,
    pub max_tier: i64,
    pub scope_icon: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BattleTargetingRule {
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub category: TargetingCategories,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TargetingCategories {
    pub category: Vec<TargetingCategory>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TargetingCategory {
    pub category_id: String,
    pub exclude: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_items_is_the_mask_comlink_was_checked_with() {
        // Verified against a live Comlink: this value returns the collections `GameData` names and
        // nothing else.
        assert_eq!(DATA_ITEMS, 70_575_009_665_069);
    }

    #[test]
    fn missing_and_null_fields_take_defaults() {
        let game: GameData = serde_json::from_str(
            r#"{"units":[{"baseId":"X","limitBreakRef":null,"basicAttackRef":null,"leaderAbilityRef":{"abilityId":"lead"}}],
                "equipment":[{"id":"001","equipmentStat":null}],"somethingNew":[1,2,3]}"#,
        )
        .unwrap();
        assert_eq!(game.units[0].base_id, "X");
        assert!(game.units[0].limit_break_ref.is_empty() && game.units[0].basic_attack_ref.is_none());
        assert_eq!(game.units[0].leader_ability_ref.as_ref().unwrap().ability_id, "lead");
        assert!(game.equipment[0].equipment_stat.stat.is_empty());
        assert!(game.skill.is_empty());
    }
}
