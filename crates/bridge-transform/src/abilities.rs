//! `/api/abilities/`.
//!
//! swgoh.gg lists one record per skill a playable unit has, plus each Galactic Legend's ultimate. A
//! skill is the upgradable thing a player levels; it points at the ability that holds the name, icon
//! and per-tier descriptions. An ultimate is an ability with no skill of its own.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

use crate::game::{Ability, Skill, Unit};
use crate::units::unit_path;
use crate::{Index, asset_url, to_value};

const SHIP: i64 = 2;
/// The omega materials for character and ship skills.
const OMEGA_MATERIALS: [&str; 2] = ["ability_mat_D", "shipability_mat_D"];
const ULTIMATE_PREFIX: &str = "ultimateability_";
/// swgoh.gg's `type` for an ultimate.
const ULTIMATE_KIND: i64 = 6;
/// `omicron_mode` for a skill with no omicron.
const NO_OMICRON: i64 = 1;

#[derive(Debug, Serialize)]
struct AbilityRecord<'a> {
    base_id: &'a str,
    ability_id: &'a str,
    name: Cow<'a, str>,
    image: String,
    url: String,
    tier_max: usize,
    is_zeta: bool,
    is_omega: bool,
    is_omicron: bool,
    is_ultimate: bool,
    description: Cow<'a, str>,
    combat_type: i64,
    omicron_mode: i64,
    #[serde(rename = "type")]
    kind: i64,
    character_base_id: Option<&'a str>,
    ship_base_id: Option<&'a str>,
    omicron_battle_types: &'static [&'static str],
}

pub(crate) fn abilities(index: &Index<'_>) -> Value {
    let mut owners: Vec<&Unit> = index.playable.clone();
    owners.sort_by_key(|unit| unit.base_id.as_str());

    let mut records = Vec::new();
    for unit in owners {
        // The unit's skills by the ability each one upgrades. A ship's crew lend it some of its skills.
        let skills: HashMap<&str, &Skill> = unit
            .skill_reference
            .iter()
            .chain(unit.crew.iter().flat_map(|member| member.skill_reference.iter()))
            .filter_map(|reference| index.skills.get(reference.skill_id.as_str()))
            .map(|skill| (skill.ability_reference.as_str(), *skill))
            .collect();
        // swgoh.gg lists them in the game's order: basic, specials, uniques, leader.
        let ability_ids = (unit.basic_attack_ref.iter())
            .chain(&unit.limit_break_ref)
            .chain(&unit.unique_ability_ref)
            .chain(&unit.leader_ability_ref)
            .map(|reference| reference.ability_id.as_str());
        for ability in ability_ids.filter_map(|id| index.abilities.get(id)) {
            if ability.id.starts_with(ULTIMATE_PREFIX) {
                records.push(AbilityRecord { is_ultimate: true, kind: ULTIMATE_KIND, ..shared(index, unit, ability) });
                continue;
            }
            // An ability with no skill is internal to the game (a hidden passive) and is not listed.
            let Some(skill) = skills.get(ability.id.as_str()) else { continue };
            let (is_zeta, is_omega, is_omicron) = skill_flags(index, skill);
            records.push(AbilityRecord {
                base_id: &skill.id,
                // A skill starts at tier 1 and each entry in `tier` is one upgrade.
                tier_max: skill.tier.len() + 1,
                is_zeta,
                is_omega,
                is_omicron,
                omicron_mode: skill.omicron_mode,
                kind: skill_kind(skill),
                omicron_battle_types: omicron_battle_types(skill.omicron_mode),
                ..shared(index, unit, ability)
            });
        }
    }
    to_value(&records)
}

/// Whether a skill has a zeta, is an omega skill, and has an omicron, as swgoh.gg reports them.
pub(crate) fn skill_flags(index: &Index<'_>, skill: &Skill) -> (bool, bool, bool) {
    let is_zeta = skill.tier.iter().any(|tier| tier.is_zeta_tier);
    let is_omicron = skill.tier.iter().any(|tier| tier.is_omicron_tier);
    let uses_omega = skill
        .tier
        .iter()
        .filter_map(|tier| index.recipes.get(tier.recipe_id.as_str()))
        .any(|recipe| recipe.ingredients.iter().any(|i| OMEGA_MATERIALS.contains(&i.id.as_str())));
    // swgoh.gg reports the highest material only: a zeta or omicron skill is not also an omega one.
    (is_zeta, uses_omega && !is_zeta && !is_omicron, is_omicron)
}

/// The fields that come from the ability and its owner. The skill-specific ones are set to what an
/// ability without a skill has: a single tier and no upgrade materials.
fn shared<'a>(index: &Index<'a>, unit: &'a Unit, ability: &'a Ability) -> AbilityRecord<'a> {
    // The description at the highest tier is the complete one.
    let desc_key = ability.tier.last().map_or(&ability.desc_key, |tier| &tier.desc_key);
    let is_ship = unit.combat_type == SHIP;
    AbilityRecord {
        base_id: &ability.id,
        ability_id: &ability.id,
        name: index.text(&ability.name_key),
        image: asset_url(&ability.icon),
        url: unit_path(index, unit),
        tier_max: 1,
        is_zeta: false,
        is_omega: false,
        is_omicron: false,
        is_ultimate: false,
        description: index.text(desc_key),
        combat_type: unit.combat_type,
        omicron_mode: NO_OMICRON,
        kind: 0,
        character_base_id: (!is_ship).then_some(unit.base_id.as_str()),
        ship_base_id: is_ship.then_some(unit.base_id.as_str()),
        omicron_battle_types: &[],
    }
}

/// swgoh.gg's `type`: 1 basic, 2 special, 3 leader, 4 unique (hardware and contract included),
/// 5 a skill a crew member lends to a ship. The game marks the last with `skillType` 2; the rest are
/// told apart by the skill id's prefix.
fn skill_kind(skill: &Skill) -> i64 {
    const CREW_SKILL_TYPE: i64 = 2;
    if skill.skill_type == CREW_SKILL_TYPE {
        return 5;
    }
    let prefix = skill.id.split('_').next().unwrap_or_default().to_ascii_lowercase();
    match prefix.as_str() {
        "basicskill" => 1,
        "specialskill" => 2,
        "leaderskill" => 3,
        _ => 4,
    }
}

/// The battle types an omicron mode is active in. swgoh.gg names them only for Territory Battles,
/// Territory Wars and Grand Arena; raids, conquest and the rest get an empty list.
fn omicron_battle_types(omicron_mode: i64) -> &'static [&'static str] {
    match omicron_mode {
        7 => &["TERRITORY_COVERT_BATTLE", "TERRITORY_STRIKE_BATTLE"],
        8 => &["TERRITORY_WAR_BATTLE"],
        9 | 14 | 15 => &["TERRITORY_TOURNAMENT_BATTLE"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(id: &str, skill_type: i64) -> Skill {
        Skill { id: id.to_owned(), skill_type, ..Skill::default() }
    }

    #[test]
    fn kinds_follow_the_id_prefix_except_for_crew_skills() {
        assert_eq!(skill_kind(&skill("basicskill_4LOM", 1)), 1);
        assert_eq!(skill_kind(&skill("specialskill_4LOM01", 1)), 2);
        assert_eq!(skill_kind(&skill("leaderskill_4LOM", 1)), 3);
        assert_eq!(skill_kind(&skill("uniqueskill_4LOM01", 1)), 4);
        assert_eq!(skill_kind(&skill("hardwareskill_TIEFIGHTER", 1)), 4);
        assert_eq!(skill_kind(&skill("Contractskill_BOSSK", 1)), 4);
        assert_eq!(skill_kind(&skill("specialskill_ARC170CLONESERGEANT01", 2)), 5);
    }

    #[test]
    fn only_three_game_modes_name_battle_types() {
        assert_eq!(omicron_battle_types(8), ["TERRITORY_WAR_BATTLE"]);
        assert_eq!(omicron_battle_types(14), ["TERRITORY_TOURNAMENT_BATTLE"]);
        assert!(omicron_battle_types(1).is_empty() && omicron_battle_types(4).is_empty());
    }
}
