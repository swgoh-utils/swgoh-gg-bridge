//! The server against a stand-in Comlink: load, serve, revalidate, and rebuild on a new game version.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::{StatusCode, header};
use bridge_server::comlink::Comlink;
use bridge_server::statics::Refresh;
use bridge_transform::Archive;
use common::{Upstream, get_json, start_comlink};
use serde_json::{Value, json};

const GUILD_TTL: Duration = Duration::from_secs(300);

#[tokio::test]
async fn serves_static_endpoints_from_comlink_and_rebuilds_on_a_new_version() {
    let upstream = Arc::new(Upstream::default());
    *upstream.game_version.lock().unwrap() = "game1".to_owned();
    *upstream.gear_name.lock().unwrap() = "Mk 1 BlasTech Weapon Mod".to_owned();
    let comlink = Comlink::new(&start_comlink(Arc::clone(&upstream)).await).unwrap();
    let archive = Arc::new(Archive::default());
    let app = common::app(&comlink, GUILD_TTL);

    // Nothing loaded yet.
    assert_eq!(get_json(&app, "/api/gear/", None).await.0, StatusCode::SERVICE_UNAVAILABLE);

    assert_eq!(app.statics.refresh(&comlink, Arc::clone(&archive), "ENG_US").await.unwrap(), Refresh::Rebuilt);

    let (status, headers, gear) = get_json(&app, "/api/gear/", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(headers["x-game-version"], "game1");
    assert_eq!(
        gear,
        json!([{
            "base_id": "001", "recipes": [], "tier": 1, "required_level": 1, "stats": {"6": 6.0}, "mark": "Mk I",
            "cost": 0, "image": "https://game-assets.swgoh.gg/textures/tex.equip_weaponmod.png",
            "url": "//swgoh.gg/equipment/001/", "ingredients": [], "name": "Mk 1 BlasTech Weapon Mod",
        }])
    );
    let (_, _, stats) = get_json(&app, "/api/stat-definitions", None).await;
    assert_eq!(
        stats,
        json!([{"stat_id": 5, "stat_name": "SPEED", "name": "Speed", "detailed_name": "Speed", "is_decimal": false}])
    );
    let (_, _, units) = get_json(&app, "/api/units/", None).await;
    assert_eq!(units, json!({"data": [], "message": null, "total_count": null, "error_key": null}));
    assert_eq!(get_json(&app, "/readyz", None).await.0, StatusCode::OK);

    // The bridge asks Comlink for its collections only, at the version metadata named.
    let request = upstream.data_requests.lock().unwrap()[0].clone();
    assert_eq!(request["payload"]["version"], "game1");
    assert_eq!(request["payload"]["items"], "70575009665069");
    assert_eq!(request["enums"], false);

    // A client holding the current response is told it is still good.
    let etag = headers[header::ETAG].to_str().unwrap().to_owned();
    let (status, _, body) = get_json(&app, "/api/gear/", Some(&etag)).await;
    assert_eq!((status, body), (StatusCode::NOT_MODIFIED, Value::Null));

    // Same version: one cheap metadata call, no game-data download.
    assert_eq!(app.statics.refresh(&comlink, Arc::clone(&archive), "ENG_US").await.unwrap(), Refresh::Unchanged);
    assert_eq!(upstream.data_requests.lock().unwrap().len(), 1);
    assert_eq!(upstream.metadata_calls.load(Ordering::SeqCst), 2);

    // New version: rebuilt, and the old validator no longer matches.
    *upstream.game_version.lock().unwrap() = "game2".to_owned();
    *upstream.gear_name.lock().unwrap() = "Renamed".to_owned();
    assert_eq!(app.statics.refresh(&comlink, archive, "ENG_US").await.unwrap(), Refresh::Rebuilt);
    let (status, headers, gear) = get_json(&app, "/api/gear/", Some(&etag)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-game-version"], "game2");
    assert_eq!(gear[0]["name"], "Renamed");
}

#[tokio::test]
async fn a_failed_refresh_keeps_serving_the_previous_version() {
    let upstream = Arc::new(Upstream::default());
    *upstream.game_version.lock().unwrap() = "game1".to_owned();
    let comlink = Comlink::new(&start_comlink(Arc::clone(&upstream)).await).unwrap();
    let app = common::app(&comlink, GUILD_TTL);
    app.statics.refresh(&comlink, Arc::default(), "ENG_US").await.unwrap();

    // A locale Comlink has no file for fails the rebuild after the version changed.
    *upstream.game_version.lock().unwrap() = "game2".to_owned();
    let error = app.statics.refresh(&comlink, Arc::default(), "KLINGON").await.unwrap_err();
    assert!(error.to_string().contains("KLINGON"), "{error:#}");
    let (status, headers, _) = get_json(&app, "/api/gear/", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-game-version"], "game1");

    // Comlink being unreachable is an error too, not a panic.
    let unreachable = Comlink::new("http://127.0.0.1:1").unwrap();
    assert!(app.statics.refresh(&unreachable, Arc::default(), "ENG_US").await.is_err());
    assert_eq!(get_json(&app, "/api/gear/", None).await.0, StatusCode::OK);
}
