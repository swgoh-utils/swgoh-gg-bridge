//! Scores a transform's output against a recorded swgoh.gg response, field by field.
//!
//! Records are matched by their key field, then each top-level field of each record is compared
//! exactly: `6` and `6.0` are different, because a typed client that expects one rejects the other.
//!
//! One thing is deliberately not compared: the order of items in the lists named by
//! [`unordered_fields`]. swgoh.gg returns those in its database's order, which follows no rule the
//! game data explains, and no client can depend on it.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use bridge_core::StaticEndpoint;
use serde_json::Value;

const MAX_EXAMPLES: usize = 3;

/// The field that identifies a record within an endpoint's list.
pub fn key_field(endpoint: StaticEndpoint) -> &'static str {
    match endpoint {
        StaticEndpoint::StatDefinitions => "stat_id",
        StaticEndpoint::DatacronSets => "id",
        _ => "base_id",
    }
}

/// Fields whose lists are compared as sets. See the module documentation.
pub fn unordered_fields(endpoint: StaticEndpoint) -> &'static [&'static str] {
    match endpoint {
        StaticEndpoint::Gear => &["recipes", "ingredients"],
        // swgoh.gg itself returns these in a different order from one unit endpoint to the next.
        StaticEndpoint::Units | StaticEndpoint::Characters | StaticEndpoint::Ships => &["ability_classes"],
        _ => &[],
    }
}

/// The record list inside a response: `/api/units/` wraps it in an envelope, the rest are bare arrays.
pub fn records(response: &Value) -> &[Value] {
    let list = if response.is_object() { &response["data"] } else { response };
    list.as_array().map_or(&[], Vec::as_slice)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FieldScore {
    /// Records where both sides were compared for this field.
    pub compared: usize,
    pub mismatched: usize,
    /// The first few differences, as `key: path: expected != actual`.
    pub examples: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub expected_records: usize,
    pub actual_records: usize,
    /// Keys swgoh.gg has and the transform does not.
    pub missing: Vec<String>,
    /// Keys the transform has and swgoh.gg does not.
    pub extra: Vec<String>,
    /// Records swgoh.gg returns more than once. Each is compared once and the repeats are ignored.
    pub duplicates: usize,
    /// Whether the records both sides share come in the same order.
    pub same_order: bool,
    /// Whether everything outside the record list (the envelope) is identical.
    pub same_envelope: bool,
    pub fields: BTreeMap<String, FieldScore>,
}

impl Report {
    /// Field names with at least one mismatch.
    pub fn failing_fields(&self) -> Vec<&str> {
        self.fields.iter().filter(|(_, score)| score.mismatched > 0).map(|(name, _)| name.as_str()).collect()
    }
}

/// Guild fields that change between swgoh.gg's last sync and the moment Comlink is read. swgoh.gg
/// serves a snapshot it took minutes to hours earlier, so these are expected to differ in a capture
/// and are judged on their type alone.
pub const GUILD_LIVE_FIELDS: &[&str] =
    &["galactic_power", "avg_galactic_power", "avg_fleet_arena_rank", "avg_skill_rating", "last_sync"];
/// The same, for one guild member.
pub const MEMBER_LIVE_FIELDS: &[&str] = &["galactic_power", "last_activity_time", "lifetime_season_score"];

/// How a guild-profile response compares with the recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuildReport {
    /// The guild's own fields, as one record.
    pub guild: Report,
    /// The member list, one record per member.
    pub members: Report,
    /// Live fields whose values have a different JSON type on the two sides, as `field: a != b`.
    /// A difference in value is expected there; a difference in type is a bug.
    pub type_mismatches: Vec<String>,
}

impl GuildReport {
    /// Fields that differ and are not expected to.
    pub fn failing_fields(&self) -> Vec<String> {
        let stable = |report: &Report, live: &[&str], prefix: &str| {
            report
                .failing_fields()
                .into_iter()
                .filter(|name| !live.contains(name))
                .map(|name| format!("{prefix}{name}"))
                .collect::<Vec<String>>()
        };
        [stable(&self.guild, GUILD_LIVE_FIELDS, ""), stable(&self.members, MEMBER_LIVE_FIELDS, "members.")].concat()
    }
}

pub fn compare_guild(expected: &Value, actual: &Value) -> GuildReport {
    let own_fields = |response: &Value| {
        let mut data = response["data"].clone();
        if let Some(fields) = data.as_object_mut() {
            fields.remove("members");
        }
        vec![data]
    };
    let members = |response: &Value| response["data"]["members"].as_array().cloned().unwrap_or_default();
    let text = |record: &Value, field: &str| record[field].as_str().unwrap_or("?").to_owned();

    let (expected_guild, actual_guild) = (own_fields(expected), own_fields(actual));
    let (expected_members, actual_members) = (members(expected), members(actual));
    let mut type_mismatches = Vec::new();
    let mut check_types = |a: &Value, b: &Value, live: &[&str], prefix: &str| {
        for field in live {
            if json_type(&a[*field]) != json_type(&b[*field]) && type_mismatches.len() < MAX_EXAMPLES {
                type_mismatches.push(format!("{prefix}{field}: {} != {}", short(&a[*field]), short(&b[*field])));
            }
        }
    };
    check_types(&expected_guild[0], &actual_guild[0], GUILD_LIVE_FIELDS, "");
    let actual_by_id: BTreeMap<String, &Value> = actual_members.iter().map(|m| (text(m, "player_id"), m)).collect();
    for member in &expected_members {
        if let Some(other) = actual_by_id.get(&text(member, "player_id")) {
            check_types(member, other, MEMBER_LIVE_FIELDS, "members.");
        }
    }

    GuildReport {
        guild: compare_records(
            &expected_guild,
            &actual_guild,
            &|record| text(record, "guild_id"),
            &[],
            envelope(expected) == envelope(actual),
        ),
        members: compare_records(&expected_members, &actual_members, &|record| text(record, "player_id"), &[], true),
        type_mismatches,
    }
}

/// Player profile fields that move between swgoh.gg's last sync and the moment Comlink is read.
pub const PLAYER_LIVE_FIELDS: &[&str] = &[
    "last_updated",
    // The same for every player, and it rises over time.
    "loaned_unit_era_level",
    "galactic_power",
    "character_galactic_power",
    "ship_galactic_power",
    "skill_rating",
    "fleet_arena",
    "galactic_war_won",
    "guild_contribution",
    "guild_exchange_donations",
    "guild_raid_won",
    "pve_battles_won",
    "pve_hard_won",
    "ship_battles_won",
    "season_banners_earned",
    "season_full_clears",
    "season_league_score",
    "season_offensive_battles_won",
    "season_promotions_earned",
    "season_successful_defends",
    "season_territories_defeated",
    "season_undersized_squad_wins",
];

/// Where a swgoh.gg player response records swgoh.gg's own history instead of the player's state.
///
/// Two units with the same level, gear and mods can differ in these on swgoh.gg, so nothing computed
/// from Comlink can reproduce them. They are counted and then set aside before the fields are scored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// Stats swgoh.gg sent as `null` for a unit nothing gives that stat to. On most units it sends `0`
    /// for the same case, and the bridge always does.
    pub null_stats: usize,
    /// Units whose `mod_set_ids` hold the same sets in another order.
    pub set_orders: usize,
    /// Whether swgoh.gg listed the mods in an order other than by id. It lists them in the order its
    /// database first saw them: by id for most, with newly acquired mods at the end.
    pub mods_out_of_order: bool,
}

impl History {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// How a player response compares with the recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerReport {
    /// What was set aside before scoring.
    pub history: History,
    /// The profile (`data`), as one record.
    pub profile: Report,
    /// One record per unit, by base id.
    pub units: Report,
    /// One record per mod, by id.
    pub mods: Report,
    /// One record per datacron, by id.
    pub datacrons: Report,
    /// Live profile fields whose JSON type differs, as `field: a != b`.
    pub type_mismatches: Vec<String>,
}

impl PlayerReport {
    /// Fields that differ and are not expected to.
    pub fn failing_fields(&self) -> Vec<String> {
        let named = |report: &Report, prefix: &str| -> Vec<String> {
            report.failing_fields().into_iter().map(|name| format!("{prefix}{name}")).collect()
        };
        let profile = named(&self.profile, "").into_iter().filter(|name| !PLAYER_LIVE_FIELDS.contains(&name.as_str()));
        profile
            .chain(named(&self.units, "units."))
            .chain(named(&self.mods, "mods."))
            .chain(named(&self.datacrons, "datacrons."))
            .collect()
    }

    /// Whether both sides list the same units, mods and datacrons, in the same order.
    pub fn same_records(&self) -> bool {
        [&self.units, &self.mods, &self.datacrons]
            .iter()
            .all(|report| report.missing.is_empty() && report.extra.is_empty() && report.same_order)
    }
}

/// The recorded response with its history set aside: brought in line with `actual` wherever the two
/// differ only in one of the ways [`History`] names.
fn without_history(expected: &Value, actual: &Value) -> (Value, History) {
    let mut settled = expected.clone();
    let mut history = History::default();
    let ours: HashMap<&str, &Value> = (actual["units"].as_array().into_iter().flatten())
        .filter_map(|unit| Some((unit["data"]["base_id"].as_str()?, &unit["data"])))
        .collect();
    let as_a_set = |sets: &Value| {
        let mut ids: Vec<String> = sets.as_array().into_iter().flatten().map(Value::to_string).collect();
        ids.sort();
        ids
    };
    for unit in settled["units"].as_array_mut().into_iter().flatten() {
        let unit = &mut unit["data"];
        let Some(ours) = unit["base_id"].as_str().and_then(|base_id| ours.get(base_id)) else { continue };
        for (stat, value) in unit["stats"].as_object_mut().into_iter().flatten() {
            if value.is_null() && ours["stats"][stat].as_f64() == Some(0.0) {
                *value = ours["stats"][stat].clone();
                history.null_stats += 1;
            }
        }
        if unit["mod_set_ids"] != ours["mod_set_ids"]
            && as_a_set(&unit["mod_set_ids"]) == as_a_set(&ours["mod_set_ids"])
        {
            unit["mod_set_ids"] = ours["mod_set_ids"].clone();
            history.set_orders += 1;
        }
    }
    if let Some(mods) = settled["mods"].as_array_mut() {
        let id = |equipped: &Value| equipped["id"].as_str().unwrap_or_default().to_owned();
        if !mods.is_sorted_by_key(id) {
            mods.sort_by_key(id);
            history.mods_out_of_order = true;
        }
    }
    (settled, history)
}

pub fn compare_player(recorded: &Value, actual: &Value) -> PlayerReport {
    let (settled, history) = without_history(recorded, actual);
    let expected = &settled;
    let list = |response: &Value, name: &str| response[name].as_array().cloned().unwrap_or_default();
    // A unit is wrapped as `{"data": {...}}`.
    let units = |response: &Value| list(response, "units").into_iter().map(|unit| unit["data"].clone()).collect();
    let text = |record: &Value, field: &str| record[field].as_str().unwrap_or("?").to_owned();
    let by = |field: &'static str| move |record: &Value| text(record, field);
    let top_level = |response: &Value| response.as_object().map(|fields| fields.keys().cloned().collect::<Vec<_>>());

    let (expected_profile, actual_profile) = (&expected["data"], &actual["data"]);
    let type_mismatches = PLAYER_LIVE_FIELDS
        .iter()
        .filter(|field| json_type(&expected_profile[**field]) != json_type(&actual_profile[**field]))
        .map(|field| format!("{field}: {} != {}", short(&expected_profile[*field]), short(&actual_profile[*field])))
        .take(MAX_EXAMPLES)
        .collect();
    let (expected_units, actual_units): (Vec<Value>, Vec<Value>) = (units(expected), units(actual));
    PlayerReport {
        history,
        profile: compare_records(
            std::slice::from_ref(expected_profile),
            std::slice::from_ref(actual_profile),
            &|record| record["ally_code"].to_string(),
            &[],
            top_level(expected) == top_level(actual),
        ),
        units: compare_records(&expected_units, &actual_units, &by("base_id"), &[], true),
        mods: compare_records(&list(expected, "mods"), &list(actual, "mods"), &by("id"), &[], true),
        datacrons: compare_records(&list(expected, "datacrons"), &list(actual, "datacrons"), &by("id"), &[], true),
        type_mismatches,
    }
}

/// A value's JSON type, telling whole numbers from decimals.
fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "decimal",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub fn compare(endpoint: StaticEndpoint, expected: &Value, actual: &Value) -> Report {
    let key = key_field(endpoint);
    let key_of = |record: &Value| {
        let id = match &record[key] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        // A skill shared by several units appears once per unit, so the owner is part of the key.
        match endpoint {
            StaticEndpoint::Abilities => {
                let owner = record["character_base_id"].as_str().or(record["ship_base_id"].as_str());
                format!("{id}@{}", owner.unwrap_or("?"))
            }
            _ => id,
        }
    };
    compare_records(
        records(expected),
        records(actual),
        &key_of,
        unordered_fields(endpoint),
        envelope(expected) == envelope(actual),
    )
}

/// Matches two record lists by key and scores every field of every shared record.
fn compare_records(
    expected_records: &[Value],
    actual_records: &[Value],
    key_of: &dyn Fn(&Value) -> String,
    unordered: &[&str],
    same_envelope: bool,
) -> Report {
    let actual_by_key: BTreeMap<String, &Value> = actual_records.iter().map(|r| (key_of(r), r)).collect();
    let expected_keys: Vec<String> = expected_records.iter().map(key_of).collect();
    let expected_set: std::collections::BTreeSet<&String> = expected_keys.iter().collect();

    let mut report = Report {
        expected_records: expected_records.len(),
        actual_records: actual_records.len(),
        same_envelope,
        ..Report::default()
    };

    let mut seen = std::collections::BTreeSet::new();
    for (record_key, expected_record) in expected_keys.iter().zip(expected_records) {
        if !seen.insert(record_key) {
            report.duplicates += 1;
            continue;
        }
        let Some(actual_record) = actual_by_key.get(record_key) else {
            report.missing.push(record_key.clone());
            continue;
        };
        let (Some(expected_fields), Some(actual_fields)) = (expected_record.as_object(), actual_record.as_object())
        else {
            continue;
        };
        let names: std::collections::BTreeSet<&String> = expected_fields.keys().chain(actual_fields.keys()).collect();
        for name in names {
            let score = report.fields.entry(name.clone()).or_default();
            score.compared += 1;
            let difference = match (expected_fields.get(name), actual_fields.get(name)) {
                (Some(a), Some(b)) if unordered.contains(&name.as_str()) => {
                    first_difference(&sorted_lists(a), &sorted_lists(b), String::new())
                }
                (Some(a), Some(b)) => first_difference(a, b, String::new()),
                (Some(_), None) => Some("field absent from the bridge".to_owned()),
                (None, Some(_)) => Some("field absent from swgoh.gg".to_owned()),
                (None, None) => None,
            };
            if let Some(difference) = difference {
                score.mismatched += 1;
                if score.examples.len() < MAX_EXAMPLES {
                    score.examples.push(format!("{record_key}{difference}"));
                }
            }
        }
    }

    report.extra = actual_records.iter().map(key_of).filter(|k| !expected_set.contains(k)).collect();
    let mut first = std::collections::BTreeSet::new();
    let shared_expected: Vec<&String> =
        expected_keys.iter().filter(|k| actual_by_key.contains_key(*k) && first.insert(*k)).collect();
    let actual_keys: Vec<String> = actual_records.iter().map(key_of).collect();
    let shared_actual: Vec<&String> = actual_keys.iter().filter(|k| expected_set.contains(k)).collect();
    report.same_order = shared_expected == shared_actual;
    report
}

/// The same value with every list inside it put in a canonical order.
fn sorted_lists(value: &Value) -> Value {
    match value {
        Value::Array(items) => {
            let mut items: Vec<Value> = items.iter().map(sorted_lists).collect();
            items.sort_by_cached_key(Value::to_string);
            Value::Array(items)
        }
        Value::Object(fields) => {
            Value::Object(fields.iter().map(|(name, value)| (name.clone(), sorted_lists(value))).collect())
        }
        other => other.clone(),
    }
}

/// A response with its record list removed, so envelopes can be compared on their own.
fn envelope(response: &Value) -> Value {
    match response {
        Value::Object(fields) => {
            let mut rest = fields.clone();
            rest.remove("data");
            Value::Object(rest)
        }
        _ => Value::Null,
    }
}

/// Where two values first differ, as `path: expected != actual`, or `None` if they are equal.
fn first_difference(expected: &Value, actual: &Value, path: String) -> Option<String> {
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for (name, value) in a {
                match b.get(name) {
                    Some(other) => {
                        if let Some(found) = first_difference(value, other, format!("{path}.{name}")) {
                            return Some(found);
                        }
                    }
                    None => return Some(format!("{path}.{name}: absent from the bridge")),
                }
            }
            b.keys().find(|name| !a.contains_key(*name)).map(|name| format!("{path}.{name}: absent from swgoh.gg"))
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(format!(
                    "{path}: {} items != {} items ({} != {})",
                    a.len(),
                    b.len(),
                    short(expected),
                    short(actual)
                ));
            }
            a.iter().zip(b).enumerate().find_map(|(i, (x, y))| first_difference(x, y, format!("{path}[{i}]")))
        }
        _ if exactly_equal(expected, actual) => None,
        _ => Some(format!("{path}: {} != {}", short(expected), short(actual))),
    }
}

/// Equality that tells `6` from `6.0`.
fn exactly_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.is_f64() == y.is_f64() && x == y,
        _ => a == b,
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() > 160 { format!("{}…", text.chars().take(160).collect::<String>()) } else { text }
}

impl fmt::Display for PlayerReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let History { null_stats, set_orders, mods_out_of_order } = &self.history;
        if !self.history.is_empty() {
            writeln!(f, "  set aside as swgoh.gg's own history, not the player's state:")?;
            writeln!(f, "    {null_stats} stat(s) sent as null where the bridge sends 0")?;
            writeln!(f, "    {set_orders} unit(s) with the same mod sets listed in another order")?;
            writeln!(f, "    mods listed {}", if *mods_out_of_order { "out of id order" } else { "in id order" })?;
        }
        writeln!(f, "  profile (values that move between the two reads are not failures)")?;
        write!(f, "{}", self.profile)?;
        for (label, report) in [("units", &self.units), ("mods", &self.mods), ("datacrons", &self.datacrons)] {
            writeln!(f, "  {label}")?;
            write!(f, "{report}")?;
        }
        for mismatch in &self.type_mismatches {
            writeln!(f, "  TYPE {mismatch}")?;
        }
        Ok(())
    }
}

impl fmt::Display for GuildReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "  guild fields (live: {})", GUILD_LIVE_FIELDS.join(", "))?;
        write!(f, "{}", self.guild)?;
        writeln!(f, "  members (live: {})", MEMBER_LIVE_FIELDS.join(", "))?;
        write!(f, "{}", self.members)?;
        for mismatch in &self.type_mismatches {
            writeln!(f, "  TYPE {mismatch}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "  records: swgoh.gg {} ({} repeated), bridge {}, missing {}, extra {}, order {}, envelope {}",
            self.expected_records,
            self.duplicates,
            self.actual_records,
            self.missing.len(),
            self.extra.len(),
            if self.same_order { "same" } else { "DIFFERS" },
            if self.same_envelope { "same" } else { "DIFFERS" },
        )?;
        for (label, keys) in [("missing", &self.missing), ("extra", &self.extra)] {
            if !keys.is_empty() {
                let shown: Vec<&str> = keys.iter().take(8).map(String::as_str).collect();
                writeln!(f, "  {label}: {}{}", shown.join(", "), if keys.len() > 8 { ", …" } else { "" })?;
            }
        }
        for (name, score) in &self.fields {
            let matched = score.compared - score.mismatched;
            let mark = if score.mismatched == 0 { "ok  " } else { "FAIL" };
            writeln!(f, "  {mark} {name:<28} {matched}/{}", score.compared)?;
            for example in &score.examples {
                writeln!(f, "         {example}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn scores_fields_and_reports_missing_and_extra_records() {
        let expected = json!([
            {"base_id": "A", "name": "Alpha", "stats": {"1": 6.0}},
            {"base_id": "B", "name": "Beta", "stats": {"1": 2.5}},
            {"base_id": "C", "name": "Gamma", "stats": {}},
        ]);
        let actual = json!([
            {"base_id": "B", "name": "Beta", "stats": {"1": 2.5}},
            {"base_id": "A", "name": "Alpha", "stats": {"1": 6}},
            {"base_id": "D", "name": "Delta", "stats": {}},
        ]);
        let report = compare(StaticEndpoint::Gear, &expected, &actual);
        assert_eq!(report.missing, ["C"]);
        assert_eq!(report.extra, ["D"]);
        assert!(!report.same_order);
        assert_eq!(report.fields["name"].mismatched, 0);
        assert_eq!(report.fields["stats"].mismatched, 1, "6 and 6.0 must not compare equal");
        assert_eq!(report.failing_fields(), ["stats"]);
        assert!(report.fields["stats"].examples[0].starts_with("A.1: 6.0 != 6"));
    }

    #[test]
    fn list_order_is_ignored_only_where_swgoh_gg_has_none() {
        let expected =
            json!([{"base_id": "117", "ingredients": [{"gear": "108"}, {"gear": "034"}], "name": ["a", "b"]}]);
        let actual = json!([{"base_id": "117", "ingredients": [{"gear": "034"}, {"gear": "108"}], "name": ["b", "a"]}]);
        let report = compare(StaticEndpoint::Gear, &expected, &actual);
        assert_eq!(report.failing_fields(), ["name"]);
    }

    #[test]
    fn a_shared_skill_is_matched_per_owner() {
        let record =
            |owner: &str, url: &str| json!({"base_id": "uniqueskill_GL", "character_base_id": owner, "url": url});
        let expected = json!([record("REY", "/units/rey/"), record("KYLO", "/units/kylo/")]);
        let actual = json!([record("KYLO", "/units/kylo/"), record("REY", "/units/rey/")]);
        let report = compare(StaticEndpoint::Abilities, &expected, &actual);
        assert!(report.missing.is_empty() && report.extra.is_empty() && report.failing_fields().is_empty());
        assert!(!report.same_order);
    }

    #[test]
    fn a_guild_is_scored_as_its_own_fields_plus_its_members() {
        let guild = |gp: Value, name: &str, activity: &str, sync: Value| {
            json!({
                "data": {
                    "guild_id": "G1", "name": "Guild", "galactic_power": gp, "last_sync": sync,
                    "members": [
                        {"player_id": "p1", "player_name": name, "last_activity_time": activity},
                        {"player_id": "p2", "player_name": "Two", "last_activity_time": "2026-12-10T16:00:00Z"},
                    ],
                },
                "message": null, "total_count": null, "error_key": null,
            })
        };
        let recorded = guild(json!(1000), "One", "2026-12-10T16:32:40Z", json!("2026-12-10 17:00:26.436078"));

        // Values that move between the two reads are reported, but do not fail.
        let drifted = guild(json!(1001), "One", "2026-12-10T17:02:37Z", json!("2026-12-10 17:31:00.000001"));
        let report = compare_guild(&recorded, &drifted);
        assert_eq!(report.guild.failing_fields(), ["galactic_power", "last_sync"]);
        assert_eq!(report.members.fields["last_activity_time"].mismatched, 1);
        assert!(report.failing_fields().is_empty() && report.type_mismatches.is_empty(), "{report}");
        assert!(report.guild.same_envelope && report.members.same_order);

        // A stable field that differs fails, and so does a live field of the wrong type.
        let wrong = guild(json!(1000.0), "Uno", "2026-12-10T16:32:40Z", Value::Null);
        let report = compare_guild(&recorded, &wrong);
        assert_eq!(report.failing_fields(), ["members.player_name"]);
        assert_eq!(report.type_mismatches.len(), 2, "{report}");
        assert!(report.type_mismatches[0].starts_with("galactic_power: 1000 != 1000.0"));
    }

    #[test]
    fn a_player_is_scored_as_its_profile_units_mods_and_datacrons() {
        let player = |updated: &str, gp: Value, power: i64, speed: f64| {
            json!({
                "data": {"ally_code": 1, "name": "P", "last_updated": updated, "galactic_power": gp},
                "datacrons": [{"id": "d1", "tier": 9}],
                "mods": [{"id": "m1", "level": 15}, {"id": "m2", "level": 12}],
                "units": [
                    {"data": {"base_id": "A", "power": power, "stats": {"5": speed}}},
                    {"data": {"base_id": "B", "power": 7, "stats": {}}},
                ],
            })
        };
        let recorded = player("2026-12-10T14:35:31.039660+00:00", json!(1000), 122, 130.0);

        // Values that move between the two reads are reported, but do not fail.
        let drifted = player("2026-12-10T18:36:15.785732+00:00", json!(1001), 122, 130.0);
        let report = compare_player(&recorded, &drifted);
        assert_eq!(report.profile.failing_fields(), ["galactic_power", "last_updated"]);
        assert!(report.failing_fields().is_empty() && report.type_mismatches.is_empty(), "{report}");
        assert!(report.same_records());
        assert_eq!((report.units.expected_records, report.mods.expected_records), (2, 2));

        // A computed number that is off by the last bit fails, and so does a live field of the wrong type.
        let wrong = player("2026-12-10T14:35:31.039660+00:00", json!("1000"), 123, 130.000_000_000_000_03);
        let report = compare_player(&recorded, &wrong);
        assert_eq!(report.failing_fields(), ["units.power", "units.stats"]);
        assert_eq!(report.type_mismatches.len(), 1, "{report}");

        assert!(report.history.is_empty());

        // swgoh.gg's own history is counted and set aside: a null where nothing gives the stat, the same
        // sets in another order, and mods in the order its database first saw them.
        let mut aged = recorded.clone();
        aged["units"][1]["data"]["stats"] = json!({"27": null, "5": 100});
        aged["units"][1]["data"]["mod_set_ids"] = json!(["4", "1"]);
        aged["mods"].as_array_mut().unwrap().reverse();
        let mut ours = recorded.clone();
        ours["units"][1]["data"]["stats"] = json!({"27": 0, "5": 100});
        ours["units"][1]["data"]["mod_set_ids"] = json!(["1", "4"]);
        let report = compare_player(&aged, &ours);
        assert_eq!(report.history, History { null_stats: 1, set_orders: 1, mods_out_of_order: true });
        assert!(report.failing_fields().is_empty() && report.same_records(), "{report}");
        // A null where the bridge has a value, or different sets, is still a failure.
        ours["units"][1]["data"]["stats"] = json!({"27": 3.5, "5": 100});
        ours["units"][1]["data"]["mod_set_ids"] = json!(["1", "5"]);
        assert_eq!(compare_player(&aged, &ours).failing_fields(), ["units.mod_set_ids", "units.stats"]);

        // A unit one side lacks is a different set of records.
        let mut short = recorded.clone();
        short["units"].as_array_mut().unwrap().pop();
        assert!(!compare_player(&recorded, &short).same_records());
    }

    #[test]
    fn unwraps_the_units_envelope() {
        let expected = json!({"data": [{"base_id": "A"}], "message": null, "total_count": null});
        let actual = json!({"data": [{"base_id": "A"}], "message": null, "total_count": null});
        let report = compare(StaticEndpoint::Units, &expected, &actual);
        assert_eq!((report.expected_records, report.actual_records), (1, 1));
        assert!(report.same_envelope && report.same_order);
        assert!(report.failing_fields().is_empty());

        let counted = json!({"data": [{"base_id": "A"}], "message": null, "total_count": 1});
        assert!(!compare(StaticEndpoint::Units, &expected, &counted).same_envelope);
    }
}
