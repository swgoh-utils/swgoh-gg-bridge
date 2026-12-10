//! `/api/stat-definitions/`.
//!
//! The stat ids and their machine names come from Comlink's `UnitStat` enum. Display names come from
//! localization, under a key derived from the machine name. Whether a stat is a decimal (a percentage)
//! is a property of the game client that no Comlink endpoint exposes, so it is a table here.

use serde::Serialize;
use serde_json::Value;

use crate::text::strip_markup;
use crate::{Index, to_value};

const ENUM_NAME: &str = "UnitStat";
const MEMBER_PREFIX: &str = "UNIT_STAT_";
const LOC_PREFIX: &str = "UnitStat_";

#[derive(Debug, Serialize)]
struct StatDefinition {
    stat_id: i64,
    stat_name: String,
    name: String,
    detailed_name: String,
    is_decimal: bool,
}

/// Stats the game stores and shows as a fraction of one, such as Critical Damage or Potency.
pub(crate) fn is_decimal(stat_id: i64) -> bool {
    matches!(stat_id, 16..=27 | 29..=36 | 48..=60 | 62)
}

pub(crate) fn stat_definitions(index: &Index<'_>) -> Value {
    let mut members: Vec<(i64, &str)> = index
        .enums
        .get(ENUM_NAME)
        .into_iter()
        .flatten()
        .filter_map(|(member, id)| Some((*id, member.strip_prefix(MEMBER_PREFIX)?)))
        .collect();
    members.sort_unstable();
    let records: Vec<StatDefinition> = members
        .into_iter()
        .map(|(stat_id, stat_name)| {
            let name = display_name(index, stat_name);
            StatDefinition {
                stat_id,
                stat_name: stat_name.to_owned(),
                detailed_name: name.clone(),
                name,
                is_decimal: is_decimal(stat_id),
            }
        })
        .collect();
    to_value(&records)
}

/// A stat's display name: the first localization key that has text, or the machine name if none does.
pub(crate) fn display_name(index: &Index<'_>, stat_name: &str) -> String {
    loc_keys(stat_name)
        .iter()
        .find_map(|key| index.loc.get(key))
        .map_or_else(|| stat_name.to_owned(), |text| strip_markup(text).into_owned())
}

/// The display name of the stat with this id, for endpoints that label a stat.
pub(crate) fn display_name_for_id(index: &Index<'_>, stat_id: i64) -> Option<String> {
    let member = index.enums.get(ENUM_NAME)?.iter().find(|(_, id)| **id == stat_id)?.0;
    Some(display_name(index, member.strip_prefix(MEMBER_PREFIX)?))
}

/// Localization keys to try, in order. The game names Health and Protection without the enum's `MAX_`,
/// and a few stats only under the `UNIT_STAT_` prefix.
fn loc_keys(stat_name: &str) -> Vec<String> {
    let pascal = |name: &str| -> String {
        name.split('_')
            .map(|word| {
                let mut chars = word.chars();
                chars.next().map_or_else(String::new, |first| first.to_string() + &chars.as_str().to_ascii_lowercase())
            })
            .collect()
    };
    let mut keys = vec![format!("{LOC_PREFIX}{}", pascal(stat_name))];
    if let Some(rest) = stat_name.strip_prefix("MAX_") {
        keys.push(format!("{LOC_PREFIX}{}", pascal(rest)));
    }
    keys.extend([
        format!("UNIT_STAT_{stat_name}_TU17"),
        format!("UNIT_STAT_{stat_name}"),
        format!("UNIT_STAT_STAT_VIEW_{stat_name}"),
    ]);
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_localization_keys_from_enum_names() {
        assert_eq!(loc_keys("SPEED")[0], "UnitStat_Speed");
        assert_eq!(loc_keys("ATTACK_CRITICAL_PERCENT_ADDITIVE")[0], "UnitStat_AttackCriticalPercentAdditive");
        assert_eq!(loc_keys("MAX_HEALTH")[..2], ["UnitStat_MaxHealth", "UnitStat_Health"]);
        assert!(loc_keys("INTELLIGENCE").contains(&"UNIT_STAT_INTELLIGENCE_TU17".to_owned()));
        assert_eq!(loc_keys("MASTERY").last().unwrap(), "UNIT_STAT_STAT_VIEW_MASTERY");
    }

    #[test]
    fn decimal_stats_are_the_percentage_ones() {
        assert!(!is_decimal(1) && !is_decimal(5) && !is_decimal(28) && !is_decimal(61));
        assert!(is_decimal(16) && is_decimal(27) && is_decimal(48) && is_decimal(62));
    }
}
