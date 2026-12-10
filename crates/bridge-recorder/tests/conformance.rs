//! A ratchet: the transforms must keep reproducing the recorded swgoh.gg responses.
//!
//! Runs against the newest capture under `vectors/`. Captures are large and not always present (a
//! fresh checkout, CI without the data), so with no capture the test passes after saying so.

use std::collections::BTreeMap;
use std::path::Path;

use bridge_core::StaticEndpoint;
use bridge_recorder::Side;
use bridge_recorder::capture::{self, Capture};
use bridge_transform::Archive;

/// Fields Comlink cannot supply. Without the archive these, and only these, differ from swgoh.gg.
fn swgoh_gg_only_fields(endpoint: StaticEndpoint) -> &'static [&'static str] {
    match endpoint {
        StaticEndpoint::Units => &["ability_classes", "made_available_on", "power"],
        StaticEndpoint::Characters | StaticEndpoint::Ships => &["ability_classes", "power"],
        // `short_description`, inside each affix template.
        StaticEndpoint::DatacronAffixTemplateSets => &["affix_templates"],
        _ => &[],
    }
}

/// Endpoints where swgoh.gg serves records the game has retired.
fn has_retired_records(endpoint: StaticEndpoint) -> bool {
    matches!(
        endpoint,
        StaticEndpoint::DatacronSets | StaticEndpoint::DatacronTemplates | StaticEndpoint::DatacronAffixTemplateSets
    )
}

/// Endpoints whose response is the very bytes swgoh.gg sent. The other four differ only in ways the
/// field comparison sets aside: `characters` and `ships` list `ability_classes` in another order,
/// `gear` lists ingredients in another order, and `abilities` does not repeat the ultimates.
fn same_bytes_expected(endpoint: StaticEndpoint) -> bool {
    !matches!(
        endpoint,
        StaticEndpoint::Characters | StaticEndpoint::Ships | StaticEndpoint::Gear | StaticEndpoint::Abilities
    )
}

fn newest_capture() -> Option<Capture> {
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vectors");
    let capture = Capture::latest(&vectors).expect("reading vectors/");
    if capture.is_none() {
        #[allow(clippy::print_stderr, reason = "tells whoever runs the tests why nothing was checked")]
        {
            eprintln!("no capture under {}; conformance not checked", vectors.display());
        }
    }
    capture
}

#[test]
fn with_the_archive_every_field_of_every_static_endpoint_matches() {
    let Some(capture) = newest_capture() else { return };
    let archive = capture.archive().unwrap();
    for capture::Score { endpoint, report, byte_identical } in capture::score(&capture, &archive).unwrap().statics {
        let path = endpoint.path();
        assert_eq!(byte_identical, same_bytes_expected(endpoint), "{path}");
        assert!(report.missing.is_empty() && report.extra.is_empty(), "{path}\n{report}");
        assert!(report.failing_fields().is_empty(), "{path}\n{report}");
        assert!(report.same_order && report.same_envelope, "{path}\n{report}");
        // swgoh.gg repeats each Galactic Legend's ultimate; the bridge lists it once.
        let repeats = if endpoint == StaticEndpoint::Abilities { 11 } else { 0 };
        assert_eq!(report.duplicates, repeats, "{path}");
        assert_eq!(report.actual_records, report.expected_records - repeats, "{path}");
    }
}

#[test]
fn without_the_archive_only_swgoh_gg_only_data_is_missing() {
    let Some(capture) = newest_capture() else { return };
    let reports: BTreeMap<String, _> = capture::score(&capture, &Archive::default())
        .unwrap()
        .statics
        .into_iter()
        .map(|score| (score.endpoint.path(), (score.endpoint, score.report)))
        .collect();
    for (path, (endpoint, report)) in reports {
        assert_eq!(report.failing_fields(), swgoh_gg_only_fields(endpoint), "{path}\n{report}");
        assert!(report.extra.is_empty() && report.same_order && report.same_envelope, "{path}\n{report}");
        assert_eq!(!report.missing.is_empty(), has_retired_records(endpoint), "{path}\n{report}");
    }
}

/// A guild that both sides returned must match on every field that does not move between swgoh.gg's
/// last sync and the capture, and have the right type on the ones that do. A capture taken before the
/// recorder saved member lookups cannot be scored, and says so.
#[test]
fn recorded_guilds_match_except_for_values_that_moved() {
    let Some(capture) = newest_capture() else { return };
    for guild in capture::score(&capture, &Archive::default()).unwrap().guilds {
        let id = &guild.guild_id;
        let recorded_on_both_sides =
            [(Side::Gg, format!("guild-profile/{id}")), (Side::Comlink, format!("guild/{id}"))]
                .iter()
                .all(|(side, name)| capture.entry(*side, name).is_some_and(|entry| entry.error.is_none()));
        let has_member_lookups = capture.manifest.entries.iter().any(|entry| entry.name.starts_with("player-arena/"));
        if !(recorded_on_both_sides && has_member_lookups) {
            continue;
        }
        let report = guild.outcome.unwrap_or_else(|reason| panic!("guild {id}: {reason}"));
        assert!(report.failing_fields().is_empty(), "guild {id}\n{report}");
        assert!(report.type_mismatches.is_empty(), "guild {id}\n{report}");
        assert!(report.guild.same_envelope && report.members.same_order, "guild {id}\n{report}");
        assert!(report.members.missing.is_empty() && report.members.extra.is_empty(), "guild {id}\n{report}");
    }
}

/// A player both sides returned must come out as the bytes swgoh.gg sent, once the handful of profile
/// values that move between the two reads are set aside. That covers every unit's computed stats and
/// galactic power, every mod and every datacron, and how the response is written. Where swgoh.gg's
/// response records its own history (see `History`) the bytes cannot match, and every field still must.
#[test]
fn recorded_players_match_to_the_byte_except_for_values_that_moved() {
    let Some(capture) = newest_capture() else { return };
    for player in capture::score(&capture, &Archive::default()).unwrap().players {
        let code = &player.ally_code;
        let recorded_on_both_sides = [Side::Gg, Side::Comlink]
            .iter()
            .all(|side| capture.entry(*side, &format!("player/{code}")).is_some_and(|entry| entry.error.is_none()));
        if !recorded_on_both_sides {
            continue;
        }
        let report = player.outcome.unwrap_or_else(|reason| panic!("player {code}: {reason}"));
        assert!(report.failing_fields().is_empty(), "player {code}\n{report}");
        assert!(report.type_mismatches.is_empty(), "player {code}\n{report}");
        assert!(report.same_records() && report.profile.same_envelope, "player {code}\n{report}");
        assert!(
            player.byte_identical || !report.history.is_empty(),
            "player {code}: every field matches but the bytes differ"
        );
    }
}
