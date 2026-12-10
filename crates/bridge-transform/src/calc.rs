//! The numbers swgoh.gg computes for each unit a player owns: `stats`, `stat_diffs` and `power`.
//!
//! Comlink reports what a unit *is* (level, gear, relic, mods). What it can *do* has to be worked out
//! from the game's stat tables, the way the game client does. This module does that, and does it the
//! way swgoh.gg does, down to the last bit of each floating-point number: the formulas, and the order
//! of the additions inside them, were fitted to a recorded player until all 416 of their units matched
//! exactly.
//!
//! Three things decide the low bits and are easy to break:
//!
//! - Every game value is divided by 10^8 **before** it is added to anything. Adding the game's
//!   integers and dividing once gives the same number on paper and a different `f64`; a Strength of
//!   `2022.9999999999998` then floors to one less than the game shows.
//! - Stats that the game shows as whole numbers are floored once, when they are presented, not while
//!   they are built up. A relic's mastery bonus is added after the stats derived from Strength,
//!   Agility and Intelligence, not before.
//! - Nothing here may be reordered, factored or fused. `a + b + c` means `(a + b) + c`.
//!
//! swgoh.gg's presentation has quirks that are reproduced as they are: Dodge, Deflection, Accuracy and
//! Critical Avoidance (stats 12, 13 and 37 to 40) are always zero, and a capital ship has zero Health,
//! Protection, Armor and Resistance.

use std::collections::HashMap;

use crate::game::{GameData, Stat, StatList, Table, Unit};
use crate::player::{Computed, Mod, RosterUnit};

/// Stat ids run from 1 to 61. A sheet holds one value per id, indexed by the id.
const SLOTS: usize = 64;
type Sheet = [f64; SLOTS];

/// The game stores stat values multiplied by this.
const SCALE: f64 = 1e8;
const SHIP: i64 = 2;
/// A mod at this level counts twice towards its set's bonus.
const MAX_MOD_LEVEL: i64 = 15;
/// Relic tiers 1 and 2 are "locked" and "unlocked": no stats yet.
const FIRST_RELIC_TIER_WITH_STATS: i64 = 3;

const HEALTH: usize = 1;
const STRENGTH: usize = 2;
const AGILITY: usize = 3;
const INTELLIGENCE: usize = 4;
const SPEED: usize = 5;
const PHYSICAL_DAMAGE: usize = 6;
const SPECIAL_DAMAGE: usize = 7;
const ARMOR: usize = 8;
const RESISTANCE: usize = 9;
const PHYSICAL_CRIT_RATING: usize = 14;
const SPECIAL_CRIT_RATING: usize = 15;
const CRIT_DAMAGE: usize = 16;
const TENACITY: usize = 18;
const PHYSICAL_CRIT_CHANCE: usize = 21;
const SPECIAL_CRIT_CHANCE: usize = 22;
const PROTECTION: usize = 28;
const MASTERY: usize = 61;

/// The stats swgoh.gg lists for a unit, in its order.
const LISTED: [usize; 25] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 27, 28, 37, 38, 39, 40, 61];
/// Shown as whole numbers, or computed from one.
const WHOLE: [usize; 7] = [HEALTH, SPEED, PHYSICAL_DAMAGE, SPECIAL_DAMAGE, ARMOR, RESISTANCE, PROTECTION];
/// swgoh.gg always reports these as zero.
const ALWAYS_ZERO: [usize; 6] = [12, 13, 37, 38, 39, 40];
/// Zero for a capital ship, which cannot be attacked.
const ZERO_FOR_CAPITAL: [usize; 4] = [HEALTH, ARMOR, RESISTANCE, PROTECTION];
/// What every unit has before anything else: 150% Critical Damage and 15% Tenacity.
const INNATE: [(usize, f64); 2] = [(CRIT_DAMAGE, 1.5), (TENACITY, 0.15)];

/// A stat list as `(stat id, value)`, already divided by [`SCALE`], in the game's order.
type Values = Vec<(usize, f64)>;

fn scaled(stat: &Stat) -> Option<(usize, f64)> {
    let id = usize::try_from(stat.unit_stat_id).ok().filter(|id| (1..SLOTS).contains(id))?;
    Some((id, stat.unscaled_decimal_value.parse::<f64>().ok()? / SCALE))
}

fn values(list: &StatList) -> Values {
    list.stat.iter().filter_map(scaled).collect()
}

fn add_all(sheet: &mut Sheet, values: &[(usize, f64)]) {
    for (id, value) in values {
        sheet[*id] += value;
    }
}

/// Strength, Agility and Intelligence gained per level.
type Growth = [f64; 3];

fn growth(values: &[(usize, f64)]) -> Growth {
    let of = |id: usize| values.iter().find(|(stat, _)| *stat == id).map_or(0.0, |(_, value)| *value);
    [of(STRENGTH), of(AGILITY), of(INTELLIGENCE)]
}

#[derive(Debug, Default, Clone)]
struct UnitCalc {
    is_ship: bool,
    is_capital: bool,
    /// 2, 3 or 4: the stat that drives Physical Damage.
    primary: usize,
    /// Growth by rarity (stars).
    growth: HashMap<i64, Growth>,
    /// A character's base stats by gear level.
    tiers: HashMap<i64, Values>,
    /// A character's relic definition by relic tier.
    relics: HashMap<i64, String>,
    /// What one point of Mastery adds to each stat.
    mastery: Values,
    /// A ship's base stats.
    base: Values,
    /// A ship's crew, by base id.
    crew: Vec<String>,
    /// What one point of crew rating adds to each of a ship's stats.
    crew_contribution: Values,
}

#[derive(Debug, Default, Clone)]
struct RelicCalc {
    stats: Values,
    growth: Growth,
}

#[derive(Debug, Default, Clone)]
struct ModSet {
    stat: usize,
    /// How many mods complete the set.
    size: i64,
    bonus: f64,
}

#[derive(Debug, Default, Clone)]
struct ModKind {
    set: String,
    /// Dots.
    rarity: i64,
}

/// The game's lookup tables for crew rating and galactic power.
#[derive(Debug, Default, Clone)]
struct Tables {
    per_level: HashMap<i64, f64>,
    per_ability_level: HashMap<i64, f64>,
    per_rarity: HashMap<i64, f64>,
    ship_rarity_factor: HashMap<i64, f64>,
    /// By gear level: the power of the gear levels already completed.
    per_gear_level: HashMap<i64, f64>,
    crew_rating_per_gear_piece: HashMap<i64, f64>,
    /// By gear level and slot (from zero).
    power_per_gear_piece: HashMap<(i64, i64), f64>,
    /// By mod dots, level and tier.
    per_mod: HashMap<(i64, i64, i64), f64>,
    crew_rating_per_relic: HashMap<i64, f64>,
    crew_rating_per_relic_level: HashMap<i64, f64>,
    power_per_relic: HashMap<i64, f64>,
    power_per_relic_level: HashMap<i64, f64>,
    /// By a skill tier's tag: `zeta`, `omicron`, `ultimate`, `reinforcement_…`.
    power_per_tag: HashMap<String, f64>,
    crew_size_factor: HashMap<i64, f64>,
}

/// Everything needed to compute a roster's numbers, kept after the game data is dropped.
#[derive(Debug, Default, Clone)]
pub struct Calculator {
    units: HashMap<String, UnitCalc>,
    gear: HashMap<String, Values>,
    relics: HashMap<String, RelicCalc>,
    mod_sets: HashMap<String, ModSet>,
    mods: HashMap<String, ModKind>,
    /// Skill id to the tag of each of its upgrades, in order.
    skill_tags: HashMap<String, Vec<String>>,
    tables: Tables,
}

impl Calculator {
    pub fn new(game: &GameData) -> Self {
        let stat_tables: HashMap<&str, Values> =
            game.stat_progression.iter().map(|table| (table.id.as_str(), values(&table.stat))).collect();
        let data_tables: HashMap<&str, &Table> = game.table.iter().map(|table| (table.id.as_str(), table)).collect();

        // The game has one record per unit per rarity. They differ in growth; the rest is read from the top one.
        let mut by_base_id: HashMap<&str, Vec<&Unit>> = HashMap::new();
        for unit in &game.units {
            by_base_id.entry(unit.base_id.as_str()).or_default().push(unit);
        }
        let units = by_base_id
            .into_iter()
            .filter_map(|(base_id, records)| {
                let top = records.iter().copied().max_by_key(|unit| unit.rarity)?;
                let stat_table = |id: &str| stat_tables.get(id).cloned().unwrap_or_default();
                let calc = UnitCalc {
                    is_ship: top.combat_type == SHIP,
                    is_capital: top.category_id.iter().any(|category| category == "role_capital"),
                    primary: usize::try_from(top.primary_unit_stat)
                        .ok()
                        .filter(|stat| (STRENGTH..=INTELLIGENCE).contains(stat))
                        .unwrap_or(STRENGTH),
                    growth: records
                        .iter()
                        .map(|unit| (unit.rarity, growth(&stat_table(&unit.stat_progression_id))))
                        .collect(),
                    tiers: top.unit_tier.iter().map(|tier| (tier.tier, values(&tier.base_stat))).collect(),
                    relics: top
                        .relic_definition
                        .iter()
                        .flat_map(|relic| &relic.relic_tier_definition_id)
                        .filter_map(|id| Some((trailing_number(id)? + 2, id.clone())))
                        .collect(),
                    mastery: data_tables
                        .get(mastery_table_name(top).as_str())
                        .into_iter()
                        .flat_map(|table| &table.row)
                        .filter_map(|row| Some((mastery_stat(&row.key)?, row.value.parse().ok()?)))
                        .collect(),
                    base: values(&top.base_stat),
                    crew: top.crew.iter().map(|member| member.unit_id.clone()).collect(),
                    crew_contribution: stat_table(&top.crew_contribution_table_id),
                };
                Some((base_id.to_owned(), calc))
            })
            .collect();

        Self {
            units,
            gear: game.equipment.iter().map(|piece| (piece.id.clone(), values(&piece.equipment_stat))).collect(),
            relics: game
                .relic_tier_definition
                .iter()
                .map(|relic| {
                    let table = stat_tables.get(relic.relic_stat_table.as_str()).map_or(&[][..], Vec::as_slice);
                    (relic.id.clone(), RelicCalc { stats: values(&relic.stat), growth: growth(table) })
                })
                .collect(),
            mod_sets: game
                .stat_mod_set
                .iter()
                .filter_map(|set| {
                    let (stat, bonus) = scaled(&set.complete_bonus.as_ref()?.stat)?;
                    Some((set.id.clone(), ModSet { stat, size: set.set_count.max(1), bonus }))
                })
                .collect(),
            mods: game
                .stat_mod
                .iter()
                .map(|kind| (kind.id.clone(), ModKind { set: kind.set_id.clone(), rarity: kind.rarity }))
                .collect(),
            skill_tags: game
                .skill
                .iter()
                .map(|skill| {
                    (skill.id.clone(), skill.tier.iter().map(|tier| tier.power_override_tag.clone()).collect())
                })
                .collect(),
            tables: Tables::new(game, &data_tables),
        }
    }

    /// The numbers for every unit of a roster, by base id. A unit the game data does not describe is left out.
    pub fn roster(&self, roster: &[RosterUnit]) -> HashMap<String, Computed> {
        let owned: HashMap<&str, &RosterUnit> = roster.iter().map(|unit| (unit.base_id(), unit)).collect();
        roster
            .iter()
            .filter_map(|unit| {
                let meta = self.units.get(unit.base_id())?;
                let computed = if meta.is_ship {
                    let crew: Vec<&RosterUnit> =
                        meta.crew.iter().filter_map(|id| owned.get(id.as_str()).copied()).collect();
                    self.ship(unit, meta, &crew)
                } else {
                    self.character(unit, meta)
                };
                Some((unit.base_id().to_owned(), computed))
            })
            .collect()
    }

    fn character(&self, unit: &RosterUnit, meta: &UnitCalc) -> Computed {
        let level = unit.current_level as f64;
        let mut base: Sheet = [0.0; SLOTS];
        add_all(&mut base, meta.tiers.get(&unit.current_tier).map_or(&[][..], Vec::as_slice));
        for piece in &unit.equipment {
            add_all(&mut base, self.gear.get(&piece.equipment_id).map_or(&[][..], Vec::as_slice));
        }
        let mut growth = meta.growth.get(&unit.current_rarity).copied().unwrap_or_default();
        let relic = (meta.relics.get(&relic_tier(unit)))
            .filter(|_| relic_tier(unit) >= FIRST_RELIC_TIER_WITH_STATS)
            .and_then(|id| self.relics.get(id));
        let relic_growth = relic.map_or([0.0; 3], |relic| relic.growth);
        if let Some(relic) = relic {
            add_all(&mut base, &relic.stats);
        }
        for (own, extra) in growth.iter_mut().zip(relic_growth) {
            *own += extra;
        }
        derive(&mut base, meta, growth, level, true);

        let from_mods = self.mod_totals(&unit.equipped_stat_mod, &base);
        let mut full = base;
        for (total, extra) in full.iter_mut().zip(from_mods) {
            *total += extra;
        }
        let shown = present(&full, growth, level, false, false);
        let shown_base = present(&base, growth, level, false, false);
        Computed {
            power: whole(self.character_power(unit) * 1.5),
            stat_diffs: differences(&shown, &shown_base, &base, &from_mods),
            stats: listed(&shown),
        }
    }

    fn ship(&self, unit: &RosterUnit, meta: &UnitCalc, crew: &[&RosterUnit]) -> Computed {
        let level = unit.current_level as f64;
        let has_crew = !meta.crew.is_empty();
        let mut base: Sheet = [0.0; SLOTS];
        add_all(&mut base, &meta.base);
        let growth = meta.growth.get(&unit.current_rarity).copied().unwrap_or_default();

        // A ship's stats grow with its crew's rating; a ship with no crew is rated on its own skills.
        let rating = if has_crew { self.crew_rating(crew) } else { self.crewless_rating(unit) };
        let multiplier = self.tables.ship_rarity_factor.get(&unit.current_rarity).copied().unwrap_or(0.0) * rating;
        let mut from_crew: Sheet = [0.0; SLOTS];
        for (id, per_point) in &meta.crew_contribution {
            let value = per_point * multiplier;
            // Ratings and whole-number stats are floored; fractions such as Potency are not.
            from_crew[*id] = if *id < CRIT_DAMAGE || *id == PROTECTION { value.floor() } else { value };
        }
        derive(&mut base, meta, growth, level, false);
        let mut full = base;
        for (total, extra) in full.iter_mut().zip(from_crew) {
            *total += extra;
        }
        let shown = present(&full, growth, level, true, meta.is_capital);
        let shown_base = present(&base, growth, level, true, meta.is_capital);
        Computed {
            power: whole(self.ship_power(unit, meta, crew) * 1.5),
            // swgoh.gg lists no crew contribution for a ship that has no crew.
            stat_diffs: if has_crew { differences(&shown, &shown_base, &base, &from_crew) } else { Vec::new() },
            stats: listed(&shown),
        }
    }

    /// What a unit's mods add to each stat, given its stats without them.
    fn mod_totals(&self, mods: &[Mod], base: &Sheet) -> Sheet {
        // First everything the mods say, by the stat id they say it about.
        let mut stated: Sheet = [0.0; SLOTS];
        let mut sets: Vec<(&str, i64, i64)> = Vec::new();
        for equipped in mods {
            if let Some(kind) = self.mods.get(&equipped.definition_id) {
                let maxed = i64::from(equipped.level == MAX_MOD_LEVEL);
                match sets.iter_mut().find(|(set, _, _)| *set == kind.set) {
                    Some((_, count, at_max)) => {
                        *count += 1;
                        *at_max += maxed;
                    }
                    None => sets.push((kind.set.as_str(), 1, maxed)),
                }
            }
            for stat in std::iter::once(&equipped.primary_stat).chain(&equipped.secondary_stat) {
                let id = usize::try_from(stat.stat.unit_stat_id).ok().filter(|id| (1..SLOTS).contains(id));
                if let (Some(id), Ok(value)) = (id, stat.stat.unscaled_decimal_value.parse::<f64>()) {
                    stated[id] += value / SCALE;
                }
            }
        }
        for (set_id, count, at_max) in sets {
            let Some(set) = self.mod_sets.get(set_id) else { continue };
            // A complete set gives its bonus once, and once more if every mod in it is at the top level.
            let times = count / set.size + at_max / set.size;
            if times > 0 {
                stated[set.stat] += set.bonus * times as f64;
            }
        }

        // Then what each of those means: a flat amount, or a share of the stat without mods.
        let mut totals: Sheet = [0.0; SLOTS];
        for (id, value) in stated.into_iter().enumerate().filter(|(_, value)| *value != 0.0) {
            let (targets, is_share): (&[usize], bool) = match id {
                41 => (&[PHYSICAL_DAMAGE, SPECIAL_DAMAGE], false),
                42 => (&[ARMOR, RESISTANCE], false),
                48 => (&[PHYSICAL_DAMAGE, SPECIAL_DAMAGE], true),
                49 => (&[ARMOR, RESISTANCE], true),
                53 => (&[PHYSICAL_CRIT_CHANCE, SPECIAL_CRIT_CHANCE], false),
                54 => (&[35, 36], false),
                55 => (&[HEALTH], true),
                56 => (&[PROTECTION], true),
                57 => (&[SPEED], true),
                _ => (std::slice::from_ref(&id), false),
            };
            for target in targets.iter().copied() {
                totals[target] += if is_share { base[target] * value } else { value };
            }
        }
        totals
    }

    fn crew_rating(&self, crew: &[&RosterUnit]) -> f64 {
        let tables = &self.tables;
        let mut total = 0.0;
        for member in crew {
            total += at(&tables.per_level, member.current_level)
                + at(&tables.per_rarity, member.current_rarity)
                + at(&tables.per_gear_level, member.current_tier);
            total += at(&tables.crew_rating_per_gear_piece, member.current_tier) * member.equipment.len() as f64;
            for skill in &member.skill {
                total += at(&tables.per_ability_level, skill.tier + 2);
            }
            for equipped in &member.equipped_stat_mod {
                let dots = self.mods.get(&equipped.definition_id).map_or(0, |kind| kind.rarity);
                total += tables.per_mod.get(&(dots, equipped.level, 1)).copied().unwrap_or(0.0);
            }
            let relic = relic_tier(member);
            if relic >= FIRST_RELIC_TIER_WITH_STATS {
                total += at(&tables.crew_rating_per_relic, relic)
                    + member.current_level as f64 * at(&tables.crew_rating_per_relic_level, relic);
            }
        }
        total
    }

    fn crewless_rating(&self, ship: &RosterUnit) -> f64 {
        let tables = &self.tables;
        let mut from_skills = 0.0;
        for skill in &ship.skill {
            let weight = if skill.id.starts_with("hardware") { 0.696 } else { 2.46 };
            from_skills += weight * at(&tables.per_ability_level, skill.tier + 2);
        }
        (at(&tables.per_rarity, ship.current_rarity) + 3.5 * at(&tables.per_level, ship.current_level) + from_skills)
            .floor()
    }

    /// A skill's galactic power at its current level, and the tag of that level if it has one.
    fn skill_power(&self, skill: &crate::player::RosterSkill) -> (f64, &str) {
        // `tier` counts upgrades from zero, so it is also the index of the last upgrade applied.
        let tag = usize::try_from(skill.tier)
            .ok()
            .and_then(|upgrade| self.skill_tags.get(&skill.id)?.get(upgrade))
            .map_or("", String::as_str);
        if tag.is_empty() {
            (at(&self.tables.per_ability_level, skill.tier + 2), tag)
        } else {
            (self.tables.power_per_tag.get(tag).copied().unwrap_or(0.0), tag)
        }
    }

    /// A character's galactic power before the final multiplier.
    fn character_power(&self, unit: &RosterUnit) -> f64 {
        let tables = &self.tables;
        let mut power = at(&tables.per_level, unit.current_level)
            + at(&tables.per_rarity, unit.current_rarity)
            + at(&tables.per_gear_level, unit.current_tier);
        let mut gear = 0.0;
        for piece in &unit.equipment {
            gear += tables.power_per_gear_piece.get(&(unit.current_tier, piece.slot)).copied().unwrap_or(0.0);
        }
        power += gear;
        for skill in &unit.skill {
            power += self.skill_power(skill).0;
        }
        power += unit.purchased_ability_id.len() as f64 * tables.power_per_tag.get("ultimate").copied().unwrap_or(0.0);
        for equipped in &unit.equipped_stat_mod {
            let dots = self.mods.get(&equipped.definition_id).map_or(0, |kind| kind.rarity);
            power += tables.per_mod.get(&(dots, equipped.level, equipped.tier)).copied().unwrap_or(0.0);
        }
        let relic = relic_tier(unit);
        if relic >= FIRST_RELIC_TIER_WITH_STATS {
            power += at(&tables.power_per_relic, relic)
                + unit.current_level as f64 * at(&tables.power_per_relic_level, relic);
        }
        power
    }

    /// A ship's galactic power before the final multiplier.
    fn ship_power(&self, ship: &RosterUnit, meta: &UnitCalc, crew: &[&RosterUnit]) -> f64 {
        let tables = &self.tables;
        let rarity_factor = at(&tables.ship_rarity_factor, ship.current_rarity);
        let from_level = at(&tables.per_level, ship.current_level);
        if meta.crew.is_empty() {
            let (mut abilities, mut reinforcements) = (0.0, 0.0);
            for skill in &ship.skill {
                let (power, tag) = self.skill_power(skill);
                if tag.starts_with("reinforcement") {
                    reinforcements += power;
                } else {
                    abilities += power;
                }
            }
            return (from_level * 3.5 + abilities * 5.74 + reinforcements * 1.61) * rarity_factor
                + from_level
                + abilities
                + reinforcements;
        }
        // A crew member counts with the power the game shows for them, already rounded down.
        let mut from_crew = 0.0;
        for member in crew {
            from_crew += (self.character_power(member) * 1.5).floor();
        }
        let mut power = from_crew * rarity_factor * at(&tables.crew_size_factor, meta.crew.len() as i64);
        power += from_level;
        for skill in &ship.skill {
            power += self.skill_power(skill).0;
        }
        power
    }
}

impl Tables {
    fn new(game: &GameData, data_tables: &HashMap<&str, &Table>) -> Self {
        let rows = |id: &str| -> Vec<(&str, f64)> {
            data_tables
                .get(id)
                .into_iter()
                .flat_map(|table| &table.row)
                .filter_map(|row| Some((row.key.as_str(), row.value.parse().ok()?)))
                .collect()
        };
        let keyed = |id: &str, key: &dyn Fn(&str) -> Option<i64>| -> HashMap<i64, f64> {
            rows(id).into_iter().filter_map(|(text, value)| Some((key(text)?, value))).collect()
        };
        let experience = |id: &str| -> HashMap<i64, f64> {
            game.xp_table
                .iter()
                .filter(|table| table.id == id)
                .flat_map(|table| &table.row)
                .map(|row| (row.index + 1, row.xp))
                .collect()
        };
        let number = |text: &str| text.parse::<i64>().ok();
        // Relic rows count from the first relic level; the roster counts two tiers before it.
        let relic = |text: &str| Some(text.parse::<i64>().ok()? + 2);

        // The table lists what each completed gear level is worth, so a unit at gear level N has N - 1 of them.
        let mut per_gear_level = HashMap::from([(1, 0.0)]);
        per_gear_level.extend(
            rows("galactic_power_per_complete_gear_tier_table")
                .into_iter()
                .filter_map(|(key, value)| Some((gear_tier(key)? + 1, value))),
        );

        Self {
            per_level: experience("crew_rating_per_unit_level"),
            per_ability_level: experience("crew_rating_per_ability_level"),
            per_rarity: keyed("crew_rating_per_unit_rarity", &stars),
            ship_rarity_factor: keyed("crew_contribution_multiplier_per_rarity", &stars),
            per_gear_level,
            crew_rating_per_gear_piece: keyed("crew_rating_per_gear_piece_at_tier", &gear_tier),
            power_per_gear_piece: rows("galactic_power_per_tier_slot_table")
                .into_iter()
                .filter_map(|(key, value)| {
                    let (tier, slot) = key.split_once(':')?;
                    Some(((gear_tier(tier).or_else(|| number(tier))?, number(slot)? - 1), value))
                })
                .collect(),
            // `dots:level:tier:set`; only the rows for "no particular set" are used.
            per_mod: rows("crew_rating_per_mod_rarity_level_tier")
                .into_iter()
                .filter_map(|(key, value)| {
                    let mut parts = key.split(':').map(number);
                    let (dots, level, tier, set) = (parts.next()??, parts.next()??, parts.next()??, parts.next()??);
                    (set == 0).then_some(((dots, level, tier), value))
                })
                .collect(),
            crew_rating_per_relic: keyed("crew_rating_per_relic_tier", &relic),
            crew_rating_per_relic_level: keyed("crew_rating_modifier_per_relic_tier", &relic),
            power_per_relic: keyed("galactic_power_per_relic_tier", &relic),
            power_per_relic_level: keyed("galactic_power_modifier_per_relic_tier", &relic),
            power_per_tag: rows("galactic_power_per_tagged_ability_level_table")
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
            crew_size_factor: keyed("galactic_power_modifier_per_ship_crew_size_table", &number),
        }
    }
}

fn at(table: &HashMap<i64, f64>, key: i64) -> f64 {
    table.get(&key).copied().unwrap_or(0.0)
}

fn relic_tier(unit: &RosterUnit) -> i64 {
    unit.relic.as_ref().map_or(0, |relic| relic.current_tier)
}

/// Galactic power is shown rounded down.
fn whole(power: f64) -> i64 {
    power.floor() as i64
}

/// `TIER_07` to 7.
fn gear_tier(key: &str) -> Option<i64> {
    let digits: String = key.strip_prefix("TIER_")?.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `SEVEN_STAR` to 7.
fn stars(key: &str) -> Option<i64> {
    const NAMES: [&str; 7] = ["ONE_STAR", "TWO_STAR", "THREE_STAR", "FOUR_STAR", "FIVE_STAR", "SIX_STAR", "SEVEN_STAR"];
    NAMES.iter().position(|name| *name == key).map(|position| position as i64 + 1)
}

/// The number a relic definition id ends in: `TAC_SUP_RELIC_TIER_05` to 5.
fn trailing_number(id: &str) -> Option<i64> {
    let digits = id.len() - id.bytes().rev().take_while(u8::is_ascii_digit).count();
    id[digits..].parse().ok()
}

/// A unit's mastery table is named for its primary stat and its role.
fn mastery_table_name(unit: &Unit) -> String {
    let stat = match unit.primary_unit_stat {
        3 => "agility",
        4 => "intelligence",
        _ => "strength",
    };
    let role = unit
        .category_id
        .iter()
        .filter_map(|category| category.strip_prefix("role_"))
        .find(|role| !role.contains('_') && !role.starts_with("leader"))
        .unwrap_or("attacker");
    format!("{stat}_role_{role}_mastery")
}

/// The stat a mastery table row is about. The tables name stats the way the game's enum does.
fn mastery_stat(name: &str) -> Option<usize> {
    Some(match name {
        "MAX_HEALTH" => HEALTH,
        "ATTACK_DAMAGE" => PHYSICAL_DAMAGE,
        "ABILITY_POWER" => SPECIAL_DAMAGE,
        "ARMOR" => ARMOR,
        "SUPPRESSION" => RESISTANCE,
        "ARMOR_PENETRATION" => 10,
        "SUPPRESSION_PENETRATION" => 11,
        "DODGE_RATING" => 12,
        "DEFLECTION_RATING" => 13,
        "ATTACK_CRITICAL_RATING" => PHYSICAL_CRIT_RATING,
        "ABILITY_CRITICAL_RATING" => SPECIAL_CRIT_RATING,
        "CRITICAL_DAMAGE" => CRIT_DAMAGE,
        "ACCURACY" => 17,
        "RESISTANCE" => TENACITY,
        "HEALTH_STEAL" => 27,
        "MAX_SHIELD" => PROTECTION,
        "DODGE_NEGATE_RATING" => 37,
        "DEFLECTION_NEGATE_RATING" => 38,
        "ATTACK_CRITICAL_NEGATE_RATING" => 39,
        "ABILITY_CRITICAL_NEGATE_RATING" => 40,
        _ => return None,
    })
}

/// Turns a unit's base stats into its stats at `level`: Strength, Agility and Intelligence grow with
/// level, and Health, damage, defenses and critical rating follow from them.
fn derive(sheet: &mut Sheet, meta: &UnitCalc, growth: Growth, level: f64, with_mastery: bool) {
    for (stat, per_level) in (STRENGTH..=INTELLIGENCE).zip(growth) {
        sheet[stat] = (sheet[stat] + per_level * level).floor();
    }
    sheet[HEALTH] += sheet[STRENGTH] * 18.0;
    sheet[PHYSICAL_DAMAGE] = (sheet[PHYSICAL_DAMAGE] + sheet[meta.primary] * 1.4).floor();
    sheet[SPECIAL_DAMAGE] = (sheet[SPECIAL_DAMAGE] + sheet[INTELLIGENCE] * 2.4).floor();
    sheet[ARMOR] = (sheet[ARMOR] + sheet[STRENGTH] * 0.14 + sheet[AGILITY] * 0.07).floor();
    sheet[RESISTANCE] = (sheet[RESISTANCE] + sheet[INTELLIGENCE] * 0.1).floor();
    sheet[PHYSICAL_CRIT_RATING] = (sheet[PHYSICAL_CRIT_RATING] + sheet[AGILITY] * 0.4).floor();
    // Mastery comes from relics and is added after the derived stats, unfloored.
    if with_mastery && sheet[MASTERY] != 0.0 {
        for (stat, per_point) in &meta.mastery {
            sheet[*stat] += sheet[MASTERY] * per_point;
        }
    }
}

/// A sheet as swgoh.gg shows it: whole numbers floored, ratings turned into percentages.
fn present(sheet: &Sheet, growth: Growth, level: f64, is_ship: bool, is_capital: bool) -> Sheet {
    let mut shown = *sheet;
    for stat in WHOLE {
        shown[stat] = shown[stat].floor();
    }
    // swgoh.gg puts growth per level where Strength, Agility and Intelligence would be.
    shown[STRENGTH..=INTELLIGENCE].copy_from_slice(&growth);
    // Armor and Resistance as the percentage of damage they block at this level.
    let level_effect = if is_ship { 300.0 + level * 5.0 } else { level * 7.5 };
    for stat in [ARMOR, RESISTANCE] {
        shown[stat] = shown[stat] / (level_effect + shown[stat]) * 100.0;
    }
    // Critical chance: 2400 rating is 100%, on top of a base 10% and whatever mods add directly.
    shown[PHYSICAL_CRIT_RATING] = (sheet[PHYSICAL_CRIT_RATING] / 2400.0 + sheet[PHYSICAL_CRIT_CHANCE] + 0.1) * 100.0;
    shown[SPECIAL_CRIT_RATING] = (sheet[SPECIAL_CRIT_RATING] / 2400.0 + sheet[SPECIAL_CRIT_CHANCE] + 0.1) * 100.0;
    for (stat, innate) in INNATE {
        shown[stat] = sheet[stat] + innate;
    }
    for stat in ALWAYS_ZERO {
        shown[stat] = 0.0;
    }
    if is_capital {
        for stat in ZERO_FOR_CAPITAL {
            shown[stat] = 0.0;
        }
    }
    shown
}

fn listed(shown: &Sheet) -> Vec<(i64, f64)> {
    LISTED.iter().map(|stat| (*stat as i64, shown[*stat])).collect()
}

/// `stat_diffs`: what mods (or a ship's crew) add to each listed stat, leaving out the ones they do not change.
///
/// It is the shown value with them minus the shown value without, except for the two stats with an
/// innate amount, where swgoh.gg takes the innate amount off the first and subtracts the unshown base.
/// The two ways differ in the last bit.
fn differences(shown: &Sheet, shown_base: &Sheet, base: &Sheet, added: &Sheet) -> Vec<(i64, f64)> {
    LISTED
        .iter()
        .filter_map(|stat| {
            let stat = *stat;
            let difference = match INNATE.iter().find(|(innate_stat, _)| *innate_stat == stat) {
                Some(_) if added[stat] == 0.0 => return None,
                Some((_, innate)) => (shown[stat] - innate) - base[stat],
                None => shown[stat] - shown_base[stat],
            };
            (difference != 0.0).then_some((stat as i64, difference))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Player, Relic};

    /// A game with one character and the ship it crews, small enough to work out by hand.
    fn small_game() -> Calculator {
        Calculator::new(&serde_json::from_str(include_str!("../fixtures/small-game.json")).unwrap())
    }

    fn small_player() -> Player {
        serde_json::from_str(include_str!("../fixtures/small-player.json")).unwrap()
    }

    fn stat(computed: &Computed, id: i64) -> f64 {
        computed.stats.iter().find(|(stat, _)| *stat == id).unwrap().1
    }

    #[test]
    fn a_character_is_built_from_gear_level_growth_gear_and_mods() {
        let computed = &small_game().roster(&small_player().roster_unit)["HERO"];
        // Level 10 at seven stars: Strength 10 + 2.0 x 10 = 30, Agility 10 + 10 = 20, Intelligence 10 + 5 = 15.
        // Health 1000 + 30 x 18 = 1540, and a mod adds half of that: 770.
        // Speed 100, plus 10 from each of two mods, plus 10% for one complete set (only one mod is at level 15).
        // Physical Damage: 50 + 6.5 from the gear piece + 30 x 1.4 = 98.5, floored.
        // Armor 30 x 0.14 + 20 x 0.07 = 5.6, floored to 5, blocks 5 / (10 x 7.5 + 5). Resistance 24 + 1.5 = 25.
        // Critical rating 0.5 + 20 x 0.4 = 8.5, floored.
        let expected = [
            (1, 2310.0),
            (2, 2.0),
            (3, 1.0),
            (4, 0.5),
            (5, 130.0),
            (6, 98.0),
            (7, 36.0),
            (8, 6.25),
            (9, 25.0),
            (10, 0.0),
            (11, 0.0),
            (12, 0.0),
            (13, 0.0),
            (14, (8.0 / 2400.0 + 0.1) * 100.0),
            (15, 10.0),
            (16, 1.5),
            (17, 0.0),
            (18, 0.15),
            (27, 0.0),
            (28, 0.0),
            (37, 0.0),
            (38, 0.0),
            (39, 0.0),
            (40, 0.0),
            (61, 0.0),
        ];
        assert_eq!(computed.stats, expected);
        assert_eq!(computed.stat_diffs, [(1, 770.0), (5, 30.0)]);
        // Level 20 + stars 30 + gear piece 5 + zeta 9 + mods 11 and 6.5 = 81.5, times 1.5, rounded down.
        assert_eq!(computed.power, 122);
    }

    #[test]
    fn a_ship_is_built_from_its_crew() {
        let computed = &small_game().roster(&small_player().roster_unit)["SHIP"];
        // Crew rating: level 20 + stars 30 + one gear piece 2 + ability level 3 worth 6 + mods 3 and 1 = 62.
        // Times the ship's star factor 2.0 = 124 points: 10 Health and 0.25 Speed each.
        assert_eq!(computed.stat_diffs, [(1, 1240.0), (5, 31.0)]);
        assert_eq!(stat(computed, 1), 5000.0 + 10.0 * 18.0 + 1240.0);
        assert_eq!(stat(computed, 5), 81.0);
        assert_eq!((stat(computed, 6), stat(computed, 7)), (14.0, 24.0));
        // 48.5 + 1.4 + 0.7 = 50.6, floored: 50 of 300 + 10 x 5 + 50.
        assert_eq!((stat(computed, 8), stat(computed, 9)), (12.5, 12.5));
        // The crew's power 122 x star factor 2.0 x crew-size factor 1.5 = 366, + level 20 + skill 6, times 1.5.
        assert_eq!(computed.power, 588);
    }

    #[test]
    fn a_ship_whose_crew_is_not_owned_has_only_its_own_stats() {
        let mut player = small_player();
        player.roster_unit.retain(|unit| unit.base_id() == "SHIP");
        let computed = &small_game().roster(&player.roster_unit)["SHIP"];
        assert_eq!(computed.stat_diffs, []);
        assert_eq!(stat(computed, 1), 5180.0);
        // Level 20 + skill 6, times 1.5.
        assert_eq!(computed.power, 39);
    }

    #[test]
    fn a_relic_adds_stats_growth_and_mastery_from_its_third_tier() {
        let game = small_game();
        let hero = |relic_tier: i64, rarity: i64| {
            let mut player = small_player();
            player.roster_unit.retain(|unit| unit.base_id() == "HERO");
            let unit = &mut player.roster_unit[0];
            unit.equipped_stat_mod.clear();
            unit.relic = Some(Relic { current_tier: relic_tier });
            unit.current_rarity = rarity;
            game.roster(&player.roster_unit).remove("HERO").unwrap()
        };

        // Tier 2 is "unlocked": nothing yet.
        let unlocked = hero(2, 7);
        assert_eq!((stat(&unlocked, 1), stat(&unlocked, 2), stat(&unlocked, 61)), (1540.0, 2.0, 0.0));
        assert_eq!((unlocked.power, unlocked.stat_diffs.len()), (96, 0));

        // Tier 3 is relic level 1: 100 Health, 10 Mastery and 0.5 Strength per level.
        // Strength 10 + 2.5 x 10 = 35. Health 1100 + 35 x 18, then 2 per point of Mastery.
        // Physical Damage 56.5 + 35 x 1.4 = 105.5 floored, then 0.5 per point of Mastery.
        let relic = hero(3, 7);
        assert_eq!((stat(&relic, 1), stat(&relic, 2), stat(&relic, 61)), (1750.0, 2.5, 10.0));
        assert_eq!(stat(&relic, 6), 110.0);
        // 64 as before, + 40 for the relic + 0.5 per level.
        assert_eq!(relic.power, 163);

        // Growth is read from the record for the stars the unit has.
        let six_star = hero(1, 6);
        assert_eq!((stat(&six_star, 2), stat(&six_star, 4)), (1.0, 1.0));
    }

    #[test]
    fn reads_the_keys_the_game_tables_use() {
        assert_eq!(gear_tier("TIER_07"), Some(7));
        assert_eq!(gear_tier("TIER_13"), Some(13));
        assert_eq!(gear_tier("7"), None);
        assert_eq!(stars("SEVEN_STAR"), Some(7));
        assert_eq!(stars("EIGHT_STAR"), None);
        assert_eq!(trailing_number("TAC_SUP_RELIC_TIER_05"), Some(5));
        assert_eq!(trailing_number("STR_SUP_RELIC_TIER_10"), Some(10));
        assert_eq!(trailing_number("NO_NUMBER"), None);
    }

    #[test]
    fn a_mastery_table_is_named_for_primary_stat_and_role() {
        let unit = |stat: i64, categories: &[&str]| Unit {
            primary_unit_stat: stat,
            category_id: categories.iter().map(|category| (*category).to_owned()).collect(),
            ..Unit::default()
        };
        assert_eq!(
            mastery_table_name(&unit(4, &["alignment_light", "role_support"])),
            "intelligence_role_support_mastery"
        );
        // `role_leader` is not a combat role, and a unit with none counts as an attacker.
        assert_eq!(mastery_table_name(&unit(3, &["role_leader", "role_tank"])), "agility_role_tank_mastery");
        assert_eq!(mastery_table_name(&unit(2, &[])), "strength_role_attacker_mastery");
    }

    #[test]
    fn values_are_scaled_before_they_are_added() {
        // The two growth figures of a relic 9 character. Scaled first, their sum is a hair under 23.8,
        // and 85 levels of it floor to 2022, which is what swgoh.gg shows. Added as integers it is 2023.
        let (rarity, relic) = (820_000_000.0 / SCALE, 1_560_000_000.0 / SCALE);
        assert_eq!(rarity + relic, 23.799_999_999_999_997);
        assert_eq!(((rarity + relic) * 85.0).floor(), 2022.0);
        assert_eq!(((820_000_000.0_f64 + 1_560_000_000.0) / SCALE * 85.0).floor(), 2023.0);
    }

    #[test]
    fn presents_ratings_as_percentages_and_zeroes_what_swgoh_gg_zeroes() {
        let mut sheet: Sheet = [0.0; SLOTS];
        sheet[HEALTH] = 71_982.9;
        // Floored to 600 first, which at level 80 blocks exactly half: 600 / (80 x 7.5 + 600).
        sheet[ARMOR] = 600.9;
        sheet[PHYSICAL_CRIT_RATING] = 1200.0;
        sheet[PHYSICAL_CRIT_CHANCE] = 0.05;
        sheet[12] = 24.0;
        let shown = present(&sheet, [20.4, 20.5, 23.8], 80.0, false, false);
        assert_eq!(shown[HEALTH], 71_982.0);
        assert_eq!(shown[ARMOR], 50.0);
        assert_eq!(shown[PHYSICAL_CRIT_RATING], (1200.0 / 2400.0 + 0.05 + 0.1) * 100.0);
        assert_eq!(shown[CRIT_DAMAGE], 1.5);
        assert_eq!(shown[TENACITY], 0.15);
        assert_eq!(shown[12], 0.0);
        assert_eq!(&shown[STRENGTH..=INTELLIGENCE], &[20.4, 20.5, 23.8]);

        let capital = present(&sheet, [0.0; 3], 85.0, true, true);
        assert_eq!((capital[HEALTH], capital[ARMOR]), (0.0, 0.0));
    }

    #[test]
    fn differences_leave_out_unchanged_stats() {
        let mut base: Sheet = [0.0; SLOTS];
        base[SPEED] = 178.0;
        base[CRIT_DAMAGE] = 0.225;
        let mut added: Sheet = [0.0; SLOTS];
        added[SPEED] = 165.0;
        let mut full = base;
        full[SPEED] += added[SPEED];
        let diffs = differences(
            &present(&full, [0.0; 3], 85.0, false, false),
            &present(&base, [0.0; 3], 85.0, false, false),
            &base,
            &added,
        );
        assert_eq!(diffs, [(SPEED as i64, 165.0)]);
    }
}
