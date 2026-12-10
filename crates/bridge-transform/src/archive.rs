//! What swgoh.gg serves that Comlink cannot supply.
//!
//! Three kinds of data exist only on swgoh.gg's side:
//!
//! - values it wrote or computed itself: each unit's `ability_classes`, `made_available_on` and
//!   maximum `power`, and each datacron affix's `short_description`;
//! - datacron sets the game has retired, which Comlink's current game data no longer contains.
//!
//! An [`Archive`] is that data, taken from recorded swgoh.gg responses while they can still be
//! recorded. The transforms derive everything they can from Comlink and read only the rest from here.
//! With an empty archive the bridge still works; those fields come out empty and the retired
//! datacron records are absent.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::conformance::records;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Archive {
    /// The capture the archive was built from, for example `20261210T173353Z`.
    pub capture_id: String,
    /// The game version current when it was captured.
    pub game_version: String,
    pub units: BTreeMap<String, UnitExtras>,
    /// Recorded `/api/datacron-sets/` records, keyed by the set id as text. swgoh.gg orders its sets
    /// that way (`1, 10, 11, … 2, 20`), so the key order is the response order.
    pub datacron_sets: BTreeMap<String, Value>,
    /// Recorded `/api/datacron-templates/` records, keyed by `base_id`.
    pub datacron_templates: BTreeMap<String, Value>,
    /// Recorded `/api/datacron-affix-template-sets/` records, keyed by `base_id`.
    pub datacron_affix_template_sets: BTreeMap<String, Value>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnitExtras {
    pub power: i64,
    pub ability_classes: Vec<String>,
    pub made_available_on: Option<String>,
}

impl Archive {
    /// Builds an archive from recorded swgoh.gg responses: `/api/units/` and the three datacron endpoints.
    pub fn from_recorded(
        capture_id: &str,
        game_version: &str,
        units: &Value,
        datacron_sets: &Value,
        datacron_templates: &Value,
        datacron_affix_template_sets: &Value,
    ) -> Self {
        let by_base_id = |response: &Value| -> BTreeMap<String, Value> {
            records(response)
                .iter()
                .filter_map(|record| Some((record["base_id"].as_str()?.to_owned(), record.clone())))
                .collect()
        };
        Self {
            capture_id: capture_id.to_owned(),
            game_version: game_version.to_owned(),
            units: records(units)
                .iter()
                .filter_map(|unit| {
                    let extras = UnitExtras {
                        power: unit["power"].as_i64().unwrap_or(0),
                        ability_classes: unit["ability_classes"]
                            .as_array()
                            .map(|classes| classes.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                            .unwrap_or_default(),
                        made_available_on: unit["made_available_on"].as_str().map(str::to_owned),
                    };
                    Some((unit["base_id"].as_str()?.to_owned(), extras))
                })
                .collect(),
            datacron_sets: records(datacron_sets)
                .iter()
                .filter_map(|set| Some((set["id"].as_i64()?.to_string(), set.clone())))
                .collect(),
            datacron_templates: by_base_id(datacron_templates),
            datacron_affix_template_sets: by_base_id(datacron_affix_template_sets),
        }
    }

    pub(crate) fn unit_power(&self, base_id: &str) -> i64 {
        self.units.get(base_id).map_or(0, |unit| unit.power)
    }

    pub(crate) fn ability_classes(&self, base_id: &str) -> &[String] {
        self.units.get(base_id).map_or(&[], |unit| unit.ability_classes.as_slice())
    }

    pub(crate) fn made_available_on(&self, base_id: &str) -> Option<&str> {
        self.units.get(base_id).and_then(|unit| unit.made_available_on.as_deref())
    }

    /// swgoh.gg's own short label for one affix of a set, if it wrote one.
    pub(crate) fn affix_short_description(&self, set_base_id: &str, affix: usize) -> Option<&str> {
        self.datacron_affix_template_sets.get(set_base_id)?["affix_templates"][affix]["short_description"].as_str()
    }
}

/// `derived` plus every archived record whose key `derived` lacks, in key order.
pub(crate) fn with_archived<K: Ord + Clone>(derived: BTreeMap<K, Value>, archived: &BTreeMap<K, Value>) -> Vec<Value> {
    let mut merged = derived;
    for (key, record) in archived {
        merged.entry(key.clone()).or_insert_with(|| record.clone());
    }
    merged.into_values().collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn collects_unit_extras_and_datacron_records() {
        let units = json!({"data": [
            {"base_id": "4LOM", "power": 38982, "ability_classes": ["Stealth"], "made_available_on": "2018-01-01"},
            {"base_id": "NEW", "power": 1, "ability_classes": [], "made_available_on": null},
        ]});
        let sets = json!([{"id": 1, "display_name": "DATACRON_SET_1_NAME"}]);
        let affixes = json!([{"base_id": "a", "affix_templates": [{"short_description": "25% H/P"}, {}]}]);
        let archive = Archive::from_recorded("capture", "0.41.1", &units, &sets, &json!([]), &affixes);

        assert_eq!(archive.unit_power("4LOM"), 38982);
        assert_eq!(archive.ability_classes("4LOM"), ["Stealth"]);
        assert_eq!(archive.made_available_on("4LOM"), Some("2018-01-01"));
        assert_eq!(archive.made_available_on("NEW"), None);
        assert_eq!(archive.unit_power("UNKNOWN"), 0);
        assert!(archive.ability_classes("UNKNOWN").is_empty());
        assert_eq!(archive.affix_short_description("a", 0), Some("25% H/P"));
        assert_eq!(archive.affix_short_description("a", 1), None);
        assert_eq!(archive.affix_short_description("missing", 0), None);
        assert!(archive.datacron_sets.contains_key("1"));
    }

    #[test]
    fn derived_records_win_over_archived_ones() {
        let derived = BTreeMap::from([(2, json!("derived 2"))]);
        let archived = BTreeMap::from([(1, json!("archived 1")), (2, json!("archived 2"))]);
        assert_eq!(with_archived(derived, &archived), [json!("archived 1"), json!("derived 2")]);
    }
}
