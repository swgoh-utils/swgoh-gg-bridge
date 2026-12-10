//! `/api/player/` against a stand-in Comlink: the response, the cache, and every way it fails.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{StatusCode, header};
use bridge_server::App;
use bridge_server::comlink::Comlink;
use common::{Upstream, get_bytes, get_json, small_game, start_comlink};
use serde_json::{Value, json};

/// A bridge with the small game loaded, in front of a fresh stand-in Comlink.
async fn loaded(ttl: Duration) -> (Arc<Upstream>, App) {
    let upstream = Arc::new(Upstream::default());
    *upstream.game_version.lock().unwrap() = "game1".to_owned();
    *upstream.extra_game_data.lock().unwrap() = small_game();
    let comlink = Comlink::new(&start_comlink(Arc::clone(&upstream)).await).unwrap().with_live_concurrency(2);
    let app = common::app(&comlink, ttl);
    app.statics.refresh(&comlink, Arc::default(), "ENG_US").await.unwrap();
    (upstream, app)
}

fn lookups(upstream: &Upstream) -> usize {
    upstream.player_requests.lock().unwrap().len()
}

#[tokio::test]
async fn a_player_is_built_from_comlink_with_computed_stats_and_then_served_from_memory() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;

    let (status, headers, body) = get_json(&app, "/api/player/123456789/", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let max_age: u64 =
        headers[header::CACHE_CONTROL].to_str().unwrap().strip_prefix("public, max-age=").unwrap().parse().unwrap();
    assert!((290..=300).contains(&max_age), "{max_age}");
    assert_eq!(
        upstream.player_requests.lock().unwrap()[0],
        json!({"payload": {"allyCode": "123456789"}, "enums": false})
    );

    assert_eq!(body.as_object().unwrap().keys().collect::<Vec<_>>(), ["data", "datacrons", "mods", "units"]);
    let profile = &body["data"];
    assert_eq!(
        (&profile["ally_code"], &profile["name"], &profile["level"]),
        (&json!(123_456_789), &json!("Tester"), &json!(85))
    );
    assert_eq!(
        (&profile["galactic_power"], &profile["guild_id"], &profile["url"]),
        (&json!(710), &json!("G1"), &json!("/p/123456789/"))
    );
    // When the bridge read Comlink: `2026-12-10T18:36:15.785732+00:00`.
    let last_updated = profile["last_updated"].as_str().unwrap();
    assert_eq!((last_updated.len(), &last_updated[10..11], &last_updated[26..]), (32, "T", "+00:00"), "{last_updated}");

    // Units are listed by base id, whatever order Comlink had them in.
    let units: Vec<&Value> = body["units"].as_array().unwrap().iter().map(|unit| &unit["data"]).collect();
    assert_eq!(units.iter().map(|unit| &unit["base_id"]).collect::<Vec<_>>(), ["HERO", "SHIP"]);
    let hero = units[0];
    assert_eq!((&hero["name"], &hero["combat_type"], &hero["power"]), (&json!("Hero"), &json!(1), &json!(122)));
    assert_eq!(
        (&hero["level"], &hero["rarity"], &hero["gear_level"], &hero["relic_tier"]),
        (&json!(10), &json!(7), &json!(1), &json!(1))
    );
    assert_eq!(hero["gear"][0], json!({"base_id": "001", "is_obtained": true, "slot": 0}));
    assert_eq!(hero["gear"][1], json!({"base_id": "001", "is_obtained": false, "slot": 1}));
    assert_eq!(hero["mod_set_ids"], json!(["S1"]));
    assert_eq!(hero["zeta_abilities"], json!(["heroskill"]));
    assert_eq!(hero["ability_data"][0]["name"], "Strike");
    // The calculator's numbers, with whole values written as integers and keys in stat order.
    assert_eq!(hero["stat_diffs"], json!({"1": 770, "5": 30}));
    let stats = hero["stats"].as_object().unwrap();
    assert_eq!(stats.keys().take(9).collect::<Vec<_>>(), ["1", "2", "3", "4", "5", "6", "7", "8", "9"]);
    assert_eq!(
        (&stats["1"], &stats["4"], &stats["5"], &stats["8"], &stats["16"]),
        (&json!(2310), &json!(0.5), &json!(130), &json!(6.25), &json!(1.5))
    );

    let ship = units[1];
    assert_eq!((&ship["name"], &ship["combat_type"], &ship["power"]), (&json!("Hero's Ship"), &json!(2), &json!(588)));
    assert_eq!((&ship["gear"], &ship["relic_tier"]), (&json!([]), &Value::Null));
    assert_eq!(ship["stat_diffs"], json!({"1": 1240, "5": 31}));

    // Mods are listed by id, each with the unit that wears it.
    let mods = body["mods"].as_array().unwrap();
    assert_eq!(mods.iter().map(|equipped| &equipped["id"]).collect::<Vec<_>>(), ["mod-a", "mod-b"]);
    assert_eq!(
        (&mods[1]["character"], &mods[1]["set"], &mods[1]["slot"], &mods[1]["rarity"]),
        (&json!("HERO"), &json!("S1"), &json!(2), &json!(5))
    );
    assert_eq!(mods[1]["primary_stat"], json!({"display_value": "10", "name": "Speed", "stat_id": 5, "value": 10}));

    // The same player again, in either spelling of the ally code, is not read from Comlink again.
    for path in ["/api/player/123456789/", "/api/player/123-456-789", "/api/player/123456789"] {
        let (status, _, again) = get_json(&app, path, None).await;
        assert_eq!((status, &again), (StatusCode::OK, &body), "{path}");
    }
    assert_eq!(lookups(&upstream), 1);
}

#[tokio::test]
async fn the_body_is_written_the_way_swgoh_gg_writes_this_endpoint() {
    let (_, app) = loaded(Duration::from_secs(300)).await;
    let (_, _, bytes) = get_bytes(&app, "/api/player/123456789/").await;
    let text = String::from_utf8(bytes).unwrap();
    // Keys sorted, no spaces, and a number with no fractional part written without one.
    assert!(
        text.starts_with(r#"{"data":{"ally_code":123456789,"arena":{"leader":"","members":[],"rank":0},"#),
        "{}",
        &text[..120]
    );
    assert!(text.contains(r#""stat_diffs":{"1":770,"5":30}"#));
    assert!(text.contains(r#""stats":{"1":2310,"2":2,"3":1,"4":0.5,"5":130,"6":98,"7":36,"8":6.25,"9":25,"10":0,"#));
    // Text is not escaped.
    assert!(text.contains(r#""name":"Hero's Ship""#));
}

#[tokio::test]
async fn requests_that_arrive_together_share_one_comlink_read() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    let path = "/api/player/123456789/";
    let responses = tokio::join!(
        get_json(&app, path, None),
        get_json(&app, path, None),
        get_json(&app, path, None),
        get_json(&app, path, None)
    );
    for (status, _, body) in [responses.0, responses.1, responses.2, responses.3] {
        assert_eq!((status, body["data"]["name"].as_str()), (StatusCode::OK, Some("Tester")));
    }
    assert_eq!(lookups(&upstream), 1);
}

#[tokio::test]
async fn a_zero_ttl_reads_comlink_every_time() {
    let (upstream, app) = loaded(Duration::ZERO).await;
    for _ in 0..2 {
        let (status, headers, _) = get_json(&app, "/api/player/123456789/", None).await;
        assert_eq!((status, &headers[header::CACHE_CONTROL]), (StatusCode::OK, &"public, max-age=0".parse().unwrap()));
    }
    assert_eq!(lookups(&upstream), 2);
}

#[tokio::test]
async fn an_ally_code_no_player_has_gets_swgoh_ggs_404() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    // The second has a zero in it: the game issues no such code and Comlink refuses to look it up.
    for code in ["111111112", "100000005"] {
        let (status, headers, bytes) = get_bytes(&app, &format!("/api/player/{code}/")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{code}");
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        assert_eq!(String::from_utf8(bytes).unwrap(), format!(r#"{{"error":"Player {code} not found"}}"#));
    }
    // "Not found" is remembered like any other answer.
    assert_eq!(get_json(&app, "/api/player/111111112/", None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(lookups(&upstream), 2);
}

#[tokio::test]
async fn a_comlink_failure_is_a_502_that_is_not_remembered() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    let (status, headers, body) = get_json(&app, "/api/player/987654321/", None).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(body["status"], 502);
    // The detail does not say where Comlink is.
    assert!(!body["detail"].as_str().unwrap().contains("127.0.0.1"), "{body}");

    *upstream.failing_player_calls.lock().unwrap() = 1;
    assert_eq!(get_json(&app, "/api/player/123456789/", None).await.0, StatusCode::BAD_GATEWAY);
    assert_eq!(get_json(&app, "/api/player/123456789/", None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_bad_ally_code_is_a_400_and_comlink_is_not_asked() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    for path in ["/api/player/12345/", "/api/player/abcdefghi/", "/api/player/1234567890/"] {
        let (status, headers, _) = get_json(&app, path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
    }
    assert_eq!(lookups(&upstream), 0);
}
