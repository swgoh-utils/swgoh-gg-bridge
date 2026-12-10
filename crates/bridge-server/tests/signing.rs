//! The bridge against a stand-in Comlink that requires signed requests, as a Comlink with
//! `ACCESS_KEY` and `SECRET_KEY` set does.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use bridge_server::comlink::Comlink;
use bridge_server::signing::Signer;
use common::{Upstream, get_json, small_game, start_comlink};

const TTL: Duration = Duration::from_secs(300);

/// A stand-in Comlink that accepts only requests signed with `access` and `secret`.
async fn locked_comlink() -> (Arc<Upstream>, String) {
    let upstream = Arc::new(Upstream::default());
    *upstream.game_version.lock().unwrap() = "game1".to_owned();
    *upstream.extra_game_data.lock().unwrap() = small_game();
    *upstream.keys.lock().unwrap() = Some(("access".to_owned(), "secret".to_owned()));
    let url = start_comlink(Arc::clone(&upstream)).await;
    (upstream, url)
}

#[tokio::test]
async fn a_signing_bridge_loads_and_serves_from_a_comlink_that_requires_signatures() {
    let (upstream, url) = locked_comlink().await;
    let comlink = Comlink::new(&url).unwrap().with_signing(Signer::new("access", "secret"));
    let app = common::app(&comlink, TTL);

    // Every kind of call the bridge makes: /metadata, /data, /localization and /enums to load, then
    // /player, and /guild with /playerArena.
    app.statics.refresh(&comlink, Arc::default(), "ENG_US").await.unwrap();
    assert_eq!(get_json(&app, "/api/units/", None).await.0, StatusCode::OK);
    assert_eq!(get_json(&app, "/api/player/123456789/", None).await.0, StatusCode::OK);
    assert_eq!(get_json(&app, "/api/guild-profile/G1/", None).await.0, StatusCode::OK);
    assert_eq!(upstream.refused.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_unsigned_bridge_is_refused_and_stays_not_ready() {
    let (upstream, url) = locked_comlink().await;
    let comlink = Comlink::new(&url).unwrap();
    let app = common::app(&comlink, TTL);

    let error = app.statics.refresh(&comlink, Arc::default(), "ENG_US").await.unwrap_err();
    assert!(format!("{error:#}").contains("401"), "{error:#}");
    assert_eq!(get_json(&app, "/readyz", None).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(upstream.refused.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_wrong_secret_is_refused() {
    let (upstream, url) = locked_comlink().await;
    let comlink = Comlink::new(&url).unwrap().with_signing(Signer::new("access", "not-the-secret"));
    let app = common::app(&comlink, TTL);

    assert!(app.statics.refresh(&comlink, Arc::default(), "ENG_US").await.is_err());
    assert_eq!(upstream.refused.load(Ordering::SeqCst), 1);
}
