//! `/api/datacron-sets/`, `/api/datacron-templates/` and `/api/datacron-affix-template-sets/`.
//!
//! Comlink only has the datacron sets that are live in the game. swgoh.gg also serves the retired
//! ones, so each endpoint here derives the live records and fills in the rest from the [`Archive`].
//!
//! [`Archive`]: crate::Archive

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use serde_json::Value;
use time::OffsetDateTime;
use time::macros::format_description;

use crate::archive::with_archived;
use crate::game::{DatacronAffix, DatacronSet, DatacronSetTier};
use crate::gear::fixed_point;
use crate::text::markup_to_html;
use crate::{Index, asset_url, stats, to_value};

#[derive(Debug, Serialize)]
struct Set<'a> {
    id: i64,
    display_name: Cow<'a, str>,
    expiration_time: String,
    icon: String,
    icon_empty: String,
    icon_maxed: String,
    url: String,
    max_tier_id: i64,
    tiers: Vec<SetTier>,
    focused_tiers: Vec<SetTier>,
}

#[derive(Debug, Serialize)]
struct SetTier {
    tier_id: i64,
    scope_identifier: i64,
}

#[derive(Debug, Serialize)]
struct Template<'a> {
    base_id: &'a str,
    set_id: i64,
    max_rerolls: i64,
    allow_reroll: bool,
    initial_tiers: i64,
    reference_template_base_id: &'a str,
    url: String,
    tiers: Vec<TemplateTier<'a>>,
    focused: bool,
    icon_url: Option<String>,
    icon_max_url: Option<String>,
    icon_empty_url: Option<String>,
    max_tier: i64,
    bg_tier_count: usize,
}

#[derive(Debug, Serialize)]
struct TemplateTier<'a> {
    tier_id: i64,
    affix_template_set_ids: &'a [String],
    initial_affix_template_set_ids: &'a [String],
    required_unit_tier: i64,
    required_relic_tier: i64,
    focused: bool,
}

#[derive(Debug, Serialize)]
struct AffixTemplateSet<'a> {
    base_id: &'a str,
    affix_templates: Vec<AffixTemplate<'a>>,
}

#[derive(Debug, Serialize)]
struct AffixTemplate<'a> {
    ability_id: Option<&'a str>,
    target_rule_id: Option<&'a str>,
    stat_type: i64,
    stat_value_min: f64,
    stat_value_max: f64,
    min_tier: i64,
    max_tier: i64,
    scope_icon: String,
    scope_target_name: Option<String>,
    ability_description: Option<String>,
    short_description: Option<&'a str>,
}

fn set_url(set_id: i64) -> String {
    format!("/datacrons/{set_id}/")
}

fn set_tiers(tiers: &[DatacronSetTier]) -> Vec<SetTier> {
    tiers.iter().map(|tier| SetTier { tier_id: tier.id, scope_identifier: tier.scope_identifier }).collect()
}

/// `2027-03-18 07:00:00+00:00`, from the game's milliseconds since the epoch.
fn expiration_time(milliseconds: &str) -> String {
    let format = format_description!("[year]-[month]-[day] [hour]:[minute]:[second]+00:00");
    milliseconds
        .parse::<i64>()
        .ok()
        .and_then(|ms| OffsetDateTime::from_unix_timestamp(ms / 1000).ok())
        .and_then(|at| at.format(format).ok())
        .unwrap_or_default()
}

pub(crate) fn sets(index: &Index<'_>) -> Value {
    let derived: BTreeMap<String, Value> = index
        .game
        .datacron_set
        .iter()
        .map(|set| {
            let record = Set {
                id: set.id,
                display_name: index.text(&set.display_name),
                expiration_time: expiration_time(&set.expiration_time_ms),
                icon: asset_url(&set.icon),
                icon_empty: asset_url(&format!("{}_empty", set.icon)),
                icon_maxed: asset_url(&format!("{}_max", set.icon)),
                url: set_url(set.id),
                max_tier_id: set.tier.iter().map(|tier| tier.id).max().unwrap_or(0),
                tiers: set_tiers(&set.tier),
                focused_tiers: set_tiers(&set.focused_tier),
            };
            (set.id.to_string(), to_value(&record))
        })
        .collect();
    Value::Array(with_archived(derived, &index.archive.datacron_sets))
}

pub(crate) fn templates(index: &Index<'_>) -> Value {
    let sets: HashMap<i64, &DatacronSet> = index.game.datacron_set.iter().map(|set| (set.id, set)).collect();
    let derived: BTreeMap<String, Value> = index
        .game
        .datacron_template
        .iter()
        .map(|template| {
            let set = sets.get(&template.set_id);
            // A focused datacron has its own artwork and its own tier list within the set.
            let texture = match set {
                _ if !template.focused_icon.is_empty() => Some(template.focused_icon.as_str()),
                Some(set) => Some(set.icon.as_str()),
                None => None,
            };
            let icon = |suffix: &str| texture.map(|texture| asset_url(&format!("{texture}{suffix}")));
            let max_tier = template.tier.iter().map(|tier| tier.id).max().unwrap_or(0);
            let set_tiers: &[DatacronSetTier] = match set {
                Some(set) if template.focused => &set.focused_tier,
                Some(set) => &set.tier,
                None => &[],
            };
            let record = Template {
                base_id: &template.id,
                set_id: template.set_id,
                max_rerolls: template.max_rerolls,
                allow_reroll: template.allow_reroll,
                initial_tiers: template.initial_tiers,
                reference_template_base_id: &template.reference_template_id,
                url: set_url(template.set_id),
                tiers: template
                    .tier
                    .iter()
                    .map(|tier| TemplateTier {
                        tier_id: tier.id,
                        affix_template_set_ids: &tier.affix_template_set_id,
                        initial_affix_template_set_ids: &tier.initial_affix_template_set_ids,
                        required_unit_tier: tier.required_unit_tier,
                        required_relic_tier: tier.required_relic_tier,
                        focused: template.focused,
                    })
                    .collect(),
                focused: template.focused,
                icon_url: icon(""),
                icon_max_url: icon("_max"),
                icon_empty_url: icon("_empty"),
                max_tier,
                // The tiers this template reaches that add an ability rather than a stat.
                bg_tier_count: set_tiers.iter().filter(|tier| tier.id <= max_tier && tier.scope_identifier > 1).count(),
            };
            (template.id.clone(), to_value(&record))
        })
        .collect();
    Value::Array(with_archived(derived, &index.archive.datacron_templates))
}

pub(crate) fn affix_template_sets(index: &Index<'_>) -> Value {
    let derived: BTreeMap<String, Value> = index
        .game
        .datacron_affix_template_set
        .iter()
        .map(|set| {
            let record = AffixTemplateSet {
                base_id: &set.id,
                affix_templates: set
                    .affix
                    .iter()
                    .enumerate()
                    .map(|(position, affix)| affix_template(index, &set.id, position, affix))
                    .collect(),
            };
            (set.id.clone(), to_value(&record))
        })
        .collect();
    Value::Array(with_archived(derived, &index.archive.datacron_affix_template_sets))
}

fn affix_template<'a>(
    index: &Index<'a>,
    set_id: &'a str,
    position: usize,
    affix: &'a DatacronAffix,
) -> AffixTemplate<'a> {
    let non_empty = |text: &'a str| (!text.is_empty()).then_some(text);
    let ability = index.abilities.get(affix.ability_id.as_str());
    // A stat affix is labelled with its stat; an ability affix with whoever the ability applies to.
    let scope_target_name = match ability {
        Some(_) => target_name(index, &affix.target_rule),
        None => stats::display_name_for_id(index, affix.stat_type),
    };
    // Ability descriptions are templates: `{0}` stands for the target's name.
    let ability_description = ability.map(|ability| {
        markup_to_html(index.loc.get_or_key(&ability.desc_key))
            .replace("{0}", scope_target_name.as_deref().unwrap_or_default())
    });
    AffixTemplate {
        ability_id: non_empty(&affix.ability_id),
        target_rule_id: non_empty(&affix.target_rule),
        stat_type: affix.stat_type,
        stat_value_min: fixed_point(&affix.stat_value_min, 8),
        stat_value_max: fixed_point(&affix.stat_value_max, 8),
        min_tier: affix.min_tier,
        max_tier: affix.max_tier,
        scope_icon: asset_url(&affix.scope_icon),
        scope_target_name,
        ability_description,
        short_description: index.archive.affix_short_description(set_id, position),
    }
}

/// The name of whoever a targeting rule selects: the first category the rule includes.
fn target_name(index: &Index<'_>, target_rule: &str) -> Option<String> {
    let rule = index.game.battle_targeting_rule.iter().find(|rule| rule.id == target_rule)?;
    let included = rule.category.category.iter().find(|category| !category.exclude)?;
    let category = index.categories.get(included.category_id.as_str())?;
    Some(index.text(&category.desc_key).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_expiration_like_swgoh_gg() {
        assert_eq!(expiration_time("1805353200000"), "2027-03-18 07:00:00+00:00");
        assert_eq!(expiration_time("not a number"), "");
    }
}
