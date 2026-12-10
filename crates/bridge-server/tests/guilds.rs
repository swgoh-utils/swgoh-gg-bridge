//! `/api/guild-profile/` against a stand-in Comlink: the response, the cache, and every way it fails.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{StatusCode, header};
use bridge_server::App;
use bridge_server::comlink::Comlink;
use common::{Upstream, get_json, start_comlink};
use serde_json::{Value, json};

/// A bridge with game data loaded, in front of a fresh stand-in Comlink.
async fn loaded(guild_ttl: Duration) -> (Arc<Upstream>, App) {
    let upstream = Arc::new(Upstream::default());
    *upstream.game_version.lock().unwrap() = "game1".to_owned();
    let comlink = Comlink::new(&start_comlink(Arc::clone(&upstream)).await).unwrap().with_live_concurrency(2);
    let app = common::app(&comlink, guild_ttl);
    app.statics.refresh(&comlink, Arc::default(), "ENG_US").await.unwrap();
    (upstream, app)
}

fn lookups(upstream: &Upstream) -> (usize, usize) {
    (upstream.guild_requests.lock().unwrap().len(), upstream.arena_requests.lock().unwrap().len())
}

#[tokio::test]
async fn a_guild_is_built_from_comlink_in_swgoh_ggs_shape_and_then_served_from_memory() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;

    let (status, headers, mut body) = get_json(&app, "/api/guild-profile/G1/", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let max_age: u64 =
        headers[header::CACHE_CONTROL].to_str().unwrap().strip_prefix("public, max-age=").unwrap().parse().unwrap();
    assert!((290..=300).contains(&max_age), "{max_age}");

    // `last_sync` is when the bridge read Comlink: `2026-12-10 17:00:26.436078`.
    let last_sync = body["data"]["last_sync"].take();
    let last_sync = last_sync.as_str().unwrap();
    assert_eq!((last_sync.len(), &last_sync[10..11], &last_sync[19..20]), (26, " ", "."), "{last_sync}");
    assert_eq!(
        body,
        json!({
            "data": {
                "guild_id": "G1", "name": "Guild One", "external_message": "hi", "banner_color_id": "blue",
                "banner_logo_id": "logo", "enrollment_status": 2, "galactic_power": 1000, "guild_type": null,
                "level_requirement": 85, "member_count": 2,
                "members": [
                    {"player_id": "p1", "galactic_power": 600, "guild_join_time": "2020-01-23T18:35:04Z",
                     "last_activity_time": "2026-12-10T17:02:37Z", "lifetime_season_score": 10, "member_level": 4,
                     "ally_code": 111111111, "player_level": 85, "player_name": "One", "league_id": "KYBER",
                     "league_name": "Kyber",
                     "league_frame_image": "https://game-assets.swgoh.gg/textures/tex.vanity_portrait_league_kyber.png",
                     "portrait_image": "https://game-assets.swgoh.gg/textures/tex.vanity_bossk.png",
                     "title": "General", "squad_power": 0},
                    {"player_id": "p2", "galactic_power": 400, "guild_join_time": "2020-01-23T18:35:04Z",
                     "last_activity_time": "2026-12-10T17:02:37Z", "lifetime_season_score": 20, "member_level": 2,
                     "ally_code": 222222222, "player_level": 84, "player_name": "Two", "league_id": "",
                     "league_name": null, "league_frame_image": null,
                     "portrait_image": "https://game-assets.swgoh.gg/textures/tex.vanity_clonesergeant.png",
                     "title": "Patron", "squad_power": 0},
                ],
                "avg_galactic_power": 500, "avg_arena_rank": 0.0, "avg_fleet_arena_rank": 5.5,
                "avg_skill_rating": 3322, "last_sync": null,
            },
            "message": null, "total_count": null, "error_key": null,
        })
    );

    // What the bridge asked Comlink for: the guild with its member details, and the small player lookup.
    let guild_request = upstream.guild_requests.lock().unwrap()[0].clone();
    assert_eq!(
        guild_request,
        json!({"payload": {"guildId": "G1", "includeRecentGuildActivityInfo": true}, "enums": false})
    );
    let mut asked: Vec<Value> = upstream.arena_requests.lock().unwrap().clone();
    asked.sort_by_key(|request| request["payload"]["playerId"].as_str().map(str::to_owned));
    assert_eq!(asked[0], json!({"payload": {"playerId": "p1", "playerDetailsOnly": true}, "enums": false}));
    assert_eq!(asked.len(), 2);

    // Asked again, with or without the trailing slash: no further Comlink calls, same `last_sync`.
    let (status, _, again) = get_json(&app, "/api/guild-profile/G1", None).await;
    assert_eq!((status, again["data"]["last_sync"].as_str()), (StatusCode::OK, Some(last_sync)));
    assert_eq!(lookups(&upstream), (1, 2));
}

#[tokio::test]
async fn requests_arriving_together_share_one_read_of_comlink() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    let path = "/api/guild-profile/G2/";
    let responses = tokio::join!(
        get_json(&app, path, None),
        get_json(&app, path, None),
        get_json(&app, path, None),
        get_json(&app, path, None)
    );
    for (status, _, body) in [responses.0, responses.1, responses.2, responses.3] {
        assert_eq!((status, body["data"]["guild_id"].as_str()), (StatusCode::OK, Some("G2")));
    }
    assert_eq!(lookups(&upstream), (1, 2));
}

#[tokio::test]
async fn an_unknown_guild_is_swgoh_ggs_404_and_is_remembered() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    for _ in 0..2 {
        let (status, headers, body) = get_json(&app, "/api/guild-profile/NOSUCHGUILD/", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        assert_eq!(body, json!({"data": null, "message": "", "total_count": null, "error_key": null}));
    }
    assert_eq!(lookups(&upstream), (1, 0));
}

#[tokio::test]
async fn a_comlink_failure_is_a_502_that_is_not_remembered() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;

    // The guild call itself fails.
    let (status, headers, body) = get_json(&app, "/api/guild-profile/BROKEN/", None).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(body["status"], 502);
    assert!(!body["detail"].as_str().unwrap().contains("127.0.0.1"), "internal addresses stay in the log");

    // One member cannot be looked up: no ally code for them, so no response at all.
    upstream.broken_players.lock().unwrap().push("p2".to_owned());
    assert_eq!(get_json(&app, "/api/guild-profile/G1/", None).await.0, StatusCode::BAD_GATEWAY);

    // Once Comlink recovers, the same guild is served: the failure was not cached.
    upstream.broken_players.lock().unwrap().clear();
    let (status, _, body) = get_json(&app, "/api/guild-profile/G1/", None).await;
    assert_eq!((status, body["data"]["member_count"].as_i64()), (StatusCode::OK, Some(2)));
}

#[tokio::test]
async fn one_failed_member_lookup_is_retried() {
    let (upstream, app) = loaded(Duration::from_secs(300)).await;
    *upstream.failing_arena_calls.lock().unwrap() = 1;
    let (status, _, body) = get_json(&app, "/api/guild-profile/G1/", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["members"][1]["ally_code"], 222_222_222);
    assert_eq!(lookups(&upstream), (1, 3));
}

#[tokio::test]
async fn a_zero_ttl_reads_comlink_every_time() {
    let (upstream, app) = loaded(Duration::ZERO).await;
    for _ in 0..2 {
        let (status, headers, _) = get_json(&app, "/api/guild-profile/G1/", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=0");
    }
    assert_eq!(lookups(&upstream), (2, 4));
}
