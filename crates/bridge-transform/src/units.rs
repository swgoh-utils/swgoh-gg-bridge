//! `/api/units/`, `/api/characters/` and `/api/ships/`.
//!
//! The three endpoints describe the same units with different field sets, and disagree on details:
//! `characters` and `ships` spell alignment out, `units` gives the game's number.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::game::{Skill, Unit};
use crate::text::slugify;
use crate::{GG_SITE, Index, asset_url, to_value};

const CHARACTER: i64 = 1;
const SHIP: i64 = 2;
/// Gear tiers swgoh.gg lists. Tier 13 has no pieces of its own; relics take over there.
const LISTED_GEAR_TIERS: i64 = 12;
const COMBAT_ROLES: [&str; 4] = ["role_attacker", "role_tank", "role_support", "role_healer"];

#[derive(Debug, Serialize)]
struct GearLevel<'a> {
    tier: i64,
    gear: &'a [String],
}

#[derive(Debug, Serialize)]
struct Character<'a> {
    name: Cow<'a, str>,
    base_id: &'a str,
    url: String,
    image: String,
    power: i64,
    description: Cow<'a, str>,
    combat_type: i64,
    gear_levels: Vec<GearLevel<'a>>,
    alignment: &'static str,
    categories: Vec<Cow<'a, str>>,
    ability_classes: &'a [String],
    role: Cow<'a, str>,
    ship: &'a str,
    ship_slot: Option<i64>,
    activate_shard_count: i64,
}

#[derive(Debug, Serialize)]
struct Ship<'a> {
    name: Cow<'a, str>,
    base_id: &'a str,
    url: String,
    image: String,
    power: i64,
    description: Cow<'a, str>,
    combat_type: i64,
    alignment: &'static str,
    categories: Vec<Cow<'a, str>>,
    ability_classes: &'a [String],
    role: Cow<'a, str>,
    capital_ship: bool,
    activate_shard_count: i64,
}

#[derive(Debug, Serialize)]
struct AnyUnit<'a> {
    name: Cow<'a, str>,
    base_id: &'a str,
    url: String,
    image: String,
    power: i64,
    description: Cow<'a, str>,
    combat_type: i64,
    gear_levels: Vec<GearLevel<'a>>,
    alignment: i64,
    categories: Vec<Cow<'a, str>>,
    ability_classes: &'a [String],
    role: Cow<'a, str>,
    ship_base_id: Option<&'a str>,
    ship_slot: Option<i64>,
    activate_shard_count: i64,
    is_capital_ship: bool,
    is_galactic_legend: bool,
    made_available_on: Option<&'a str>,
    crew_base_ids: Vec<&'a str>,
    omicron_ability_ids: Vec<&'a str>,
    zeta_ability_ids: Vec<&'a str>,
}

/// The seat a character takes in a ship: the ship's base id and the crew slot.
type Seats<'a> = HashMap<&'a str, (&'a str, i64)>;

fn seats<'a>(index: &Index<'a>) -> Seats<'a> {
    index
        .playable
        .iter()
        .flat_map(|ship| ship.crew.iter().map(|member| (member.unit_id.as_str(), (ship.base_id.as_str(), member.slot))))
        .collect()
}

/// The playable units of one combat type (or all of them), ordered by `key`.
fn sorted_by<'a, K: Ord>(index: &Index<'a>, combat_type: Option<i64>, key: impl Fn(&&'a Unit) -> K) -> Vec<&'a Unit> {
    let mut units: Vec<&Unit> =
        index.playable.iter().copied().filter(|u| combat_type.is_none_or(|wanted| u.combat_type == wanted)).collect();
    units.sort_by_key(key);
    units
}

pub(crate) fn characters(index: &Index<'_>) -> Value {
    let seats = seats(index);
    let records: Vec<Character<'_>> = sorted_by(index, Some(CHARACTER), |u| u.base_id.as_str())
        .into_iter()
        .map(|unit| {
            let seat = seats.get(unit.base_id.as_str());
            Character {
                name: index.text(&unit.name_key),
                base_id: &unit.base_id,
                url: unit_url(index, unit),
                image: asset_url(&unit.thumbnail_name),
                power: index.archive.unit_power(&unit.base_id),
                description: index.text(&unit.desc_key),
                combat_type: unit.combat_type,
                gear_levels: gear_levels(unit),
                alignment: alignment_name(unit.force_alignment),
                categories: categories(index, unit),
                ability_classes: index.archive.ability_classes(&unit.base_id),
                role: role(index, unit),
                ship: seat.map_or("", |(ship, _)| ship),
                ship_slot: seat.map(|(_, slot)| *slot),
                activate_shard_count: activate_shard_count(index, unit),
            }
        })
        .collect();
    to_value(&records)
}

pub(crate) fn ships(index: &Index<'_>) -> Value {
    let records: Vec<Ship<'_>> = sorted_by(index, Some(SHIP), |u| u.base_id.as_str())
        .into_iter()
        .map(|unit| Ship {
            name: index.text(&unit.name_key),
            base_id: &unit.base_id,
            url: unit_url(index, unit),
            image: asset_url(&unit.thumbnail_name),
            power: index.archive.unit_power(&unit.base_id),
            description: index.text(&unit.desc_key),
            combat_type: unit.combat_type,
            alignment: alignment_name(unit.force_alignment),
            categories: categories(index, unit),
            ability_classes: index.archive.ability_classes(&unit.base_id),
            role: role(index, unit),
            capital_ship: is_capital_ship(unit),
            activate_shard_count: activate_shard_count(index, unit),
        })
        .collect();
    to_value(&records)
}

pub(crate) fn units(index: &Index<'_>) -> Value {
    let seats = seats(index);
    // Characters first, then ships, each by name.
    let records: Vec<AnyUnit<'_>> = sorted_by(index, None, |u| (u.combat_type, index.text(&u.name_key)))
        .into_iter()
        .map(|unit| {
            let seat = seats.get(unit.base_id.as_str());
            let skills = || unit.skill_reference.iter().filter_map(|r| index.skills.get(r.skill_id.as_str()).copied());
            AnyUnit {
                name: index.text(&unit.name_key),
                base_id: &unit.base_id,
                url: unit_url(index, unit),
                image: asset_url(&unit.thumbnail_name),
                power: index.archive.unit_power(&unit.base_id),
                description: index.text(&unit.desc_key),
                combat_type: unit.combat_type,
                gear_levels: gear_levels(unit),
                alignment: unit.force_alignment,
                categories: categories(index, unit),
                ability_classes: index.archive.ability_classes(&unit.base_id),
                role: role(index, unit),
                ship_base_id: seat.map(|(ship, _)| *ship),
                ship_slot: seat.map(|(_, slot)| *slot),
                activate_shard_count: activate_shard_count(index, unit),
                is_capital_ship: is_capital_ship(unit),
                is_galactic_legend: unit.legend,
                made_available_on: index.archive.made_available_on(&unit.base_id),
                crew_base_ids: unit.crew.iter().map(|member| member.unit_id.as_str()).collect(),
                omicron_ability_ids: by_kind(skills().filter(|s| s.tier.iter().any(|t| t.is_omicron_tier))),
                zeta_ability_ids: by_kind(skills().filter(|s| s.tier.iter().any(|t| t.is_zeta_tier))),
            }
        })
        .collect();
    // swgoh.gg leaves `total_count` null on this endpoint; the count is the length of `data`.
    json!({ "data": to_value(&records), "message": null, "total_count": null, "error_key": null })
}

/// `//swgoh.gg/units/<slug>/`, as the unit endpoints give it.
pub(crate) fn unit_url(index: &Index<'_>, unit: &Unit) -> String {
    format!("{GG_SITE}{}", unit_path(index, unit))
}

/// `/units/<slug>/`, as the abilities endpoint gives it.
pub(crate) fn unit_path(index: &Index<'_>, unit: &Unit) -> String {
    format!("/units/{}/", slugify(&index.text(&unit.name_key)))
}

fn gear_levels(unit: &Unit) -> Vec<GearLevel<'_>> {
    if unit.combat_type != CHARACTER {
        return Vec::new();
    }
    unit.unit_tier
        .iter()
        .filter(|tier| tier.tier <= LISTED_GEAR_TIERS)
        .map(|tier| GearLevel { tier: tier.tier, gear: &tier.equipment_set })
        .collect()
}

fn alignment_name(force_alignment: i64) -> &'static str {
    match force_alignment {
        2 => "Light Side",
        3 => "Dark Side",
        _ => "Neutral",
    }
}

/// The names of the unit's visible categories. The four combat roles are left out: they are `role`.
fn categories<'a>(index: &Index<'a>, unit: &'a Unit) -> Vec<Cow<'a, str>> {
    unit.category_id
        .iter()
        .filter(|id| !COMBAT_ROLES.contains(&id.as_str()))
        .filter_map(|id| index.categories.get(id.as_str()))
        .filter(|category| category.visible)
        .map(|category| index.text(&category.desc_key))
        .collect()
}

fn role<'a>(index: &Index<'a>, unit: &'a Unit) -> Cow<'a, str> {
    unit.category_id
        .iter()
        .find(|id| COMBAT_ROLES.contains(&id.as_str()))
        .and_then(|id| index.categories.get(id.as_str()))
        .map_or(Cow::Borrowed("Unknown"), |category| index.text(&category.desc_key))
}

fn is_capital_ship(unit: &Unit) -> bool {
    unit.category_id.iter().any(|id| id == "role_capital")
}

/// Shards needed to unlock the unit: the shard ingredient of its creation recipe.
fn activate_shard_count(index: &Index<'_>, unit: &Unit) -> i64 {
    index
        .recipes
        .get(unit.creation_recipe_reference.as_str())
        .and_then(|recipe| recipe.ingredients.iter().find(|i| i.id.starts_with("unitshard_")))
        .map_or(0, |shards| shards.min_quantity)
}

/// Skill ids as swgoh.gg lists a unit's zeta and omicron abilities: grouped by the id's prefix in
/// alphabetical order (basic, leader, special, unique), and in the game's order within a group.
fn by_kind<'a>(skills: impl Iterator<Item = &'a Skill>) -> Vec<&'a str> {
    let mut ids: Vec<&str> = skills.map(|skill| skill.id.as_str()).collect();
    ids.sort_by_key(|id| id.split('_').next().unwrap_or_default().to_ascii_lowercase());
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeta_lists_group_by_prefix_and_keep_game_order_within_a_group() {
        let skills: Vec<Skill> = [
            "specialskill_X02",
            "uniqueskill_GLX01",
            "uniqueskill_GALACTICLEGEND01",
            "leaderskill_X",
            "specialskill_X01",
        ]
        .into_iter()
        .map(|id| Skill { id: id.to_owned(), ..Skill::default() })
        .collect();
        assert_eq!(
            by_kind(skills.iter()),
            [
                "leaderskill_X",
                "specialskill_X02",
                "specialskill_X01",
                "uniqueskill_GLX01",
                "uniqueskill_GALACTICLEGEND01"
            ]
        );
    }

    #[test]
    fn alignment_names() {
        assert_eq!([1, 2, 3].map(alignment_name), ["Neutral", "Light Side", "Dark Side"]);
    }
}
