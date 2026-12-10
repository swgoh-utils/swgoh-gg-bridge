//! End-to-end capture against an in-process stand-in for both upstreams.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::Path as UrlPath;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use bridge_core::{AllyCode, GuildId};
use bridge_recorder::{ComlinkConfig, Config, GgConfig, Manifest, Side, Targets};
use flate2::read::GzDecoder;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// Counts requests for `/api/units/`, which is rate-limited on the first one.
static UNITS_REQUESTS: AtomicUsize = AtomicUsize::new(0);

async fn gg_static(UrlPath(slug): UrlPath<String>) -> impl IntoResponse {
    match slug.as_str() {
        "units" if UNITS_REQUESTS.fetch_add(1, Ordering::SeqCst) == 0 => {
            (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "0")]).into_response()
        }
        // What a bot challenge looks like: a 200 that is not JSON.
        "gear" => ([(header::CONTENT_TYPE, "text/html")], "<html>checking your browser</html>").into_response(),
        "ships" => StatusCode::FORBIDDEN.into_response(),
        _ => Json(json!({ "endpoint": slug })).into_response(),
    }
}

async fn echo(Json(body): Json<Value>) -> Json<Value> {
    Json(json!({ "request": body }))
}

async fn spawn_upstream() -> String {
    let app = Router::new()
        .route("/api/{slug}/", get(gg_static))
        .route(
            "/api/player/{code}/",
            get(|UrlPath(code): UrlPath<String>| async move { Json(json!({ "ally": code })) }),
        )
        .route(
            "/api/guild-profile/{id}/",
            get(|UrlPath(id): UrlPath<String>| async move { Json(json!({ "guild": id })) }),
        )
        .route(
            "/metadata",
            post(|| async {
                Json(json!({ "latestGamedataVersion": "0.99:abc", "latestLocalizationBundleVersion": "loc123" }))
            }),
        )
        .route("/enums", get(|| async { Json(json!({ "CombatType": { "CHARACTER": 1 } })) }))
        .route("/data", post(echo))
        .route("/localization", post(echo))
        .route("/player", post(echo))
        .route("/guild", post(echo));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}/")
}

fn read_gz(path: &Path) -> Vec<u8> {
    let mut body = Vec::new();
    GzDecoder::new(File::open(path).unwrap()).read_to_end(&mut body).unwrap();
    body
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn records_both_sides_and_reports_failures() {
    let upstream = spawn_upstream().await;
    let out = tempfile::tempdir().unwrap();
    let targets = Targets {
        ally_codes: vec![AllyCode::parse("123456789").unwrap()],
        guild_ids: vec![GuildId::parse("guild_ONE").unwrap()],
    };
    let config = Config {
        out_dir: out.path().to_owned(),
        targets,
        gg: Some(GgConfig { base_url: upstream.clone(), delay: Duration::ZERO, headers: HeaderMap::new() }),
        comlink: Some(ComlinkConfig { base_url: upstream, locale: "ENG_US".to_owned() }),
    };

    let (capture_dir, manifest) = bridge_recorder::run(config).await.unwrap();

    // 9 static + 1 guild + 1 player on the swgoh.gg side; metadata, enums, data, localization, guild,
    // player on the Comlink side.
    assert_eq!(manifest.entries.iter().filter(|e| e.side == Side::Gg).count(), 11);
    assert_eq!(manifest.entries.iter().filter(|e| e.side == Side::Comlink).count(), 6);
    assert_eq!(
        (manifest.game_version.as_deref(), manifest.localization_version.as_deref()),
        (Some("0.99:abc"), Some("loc123"))
    );

    // The rate-limited endpoint was asked again and saved.
    assert_eq!(UNITS_REQUESTS.load(Ordering::SeqCst), 2);
    assert!(capture_dir.join("gg/units.json.gz").exists());

    // The two unusable responses are reported, not saved.
    let failed: Vec<&str> = manifest.entries.iter().filter(|e| e.error.is_some()).map(|e| e.name.as_str()).collect();
    assert_eq!(failed, ["ships", "gear"]);
    assert_eq!(manifest.failures(), 2);
    assert!(!capture_dir.join("gg/gear.json.gz").exists());
    assert!(!capture_dir.join("gg/gear.json.gz.part").exists());

    // Every saved body is on disk and matches the size and hash the manifest claims.
    for entry in manifest.entries.iter().filter(|e| e.error.is_none()) {
        let body = read_gz(&capture_dir.join(entry.file.as_deref().unwrap()));
        assert_eq!(Some(body.len() as u64), entry.bytes, "{}", entry.name);
        assert_eq!(Some(sha256_hex(&body)), entry.sha256, "{}", entry.name);
    }

    // The versions from /metadata drive the /data and /localization requests.
    let data: Value = serde_json::from_slice(&read_gz(&capture_dir.join("comlink/data.json.gz"))).unwrap();
    assert_eq!(data["request"]["payload"]["version"], "0.99:abc");
    assert_eq!(data["request"]["payload"]["items"], "-1", "every collection must be asked for");
    assert_eq!(data["request"]["enums"], false);
    let localization: Value =
        serde_json::from_slice(&read_gz(&capture_dir.join("comlink/localization.json.gz"))).unwrap();
    assert_eq!(localization["request"]["payload"]["id"], "loc123:ENG_US");
    let player: Value =
        serde_json::from_slice(&read_gz(&capture_dir.join("comlink/player/123456789.json.gz"))).unwrap();
    assert_eq!(player["request"]["payload"]["allyCode"], "123456789");
    let gg_guild: Value =
        serde_json::from_slice(&read_gz(&capture_dir.join("gg/guild-profile/guild_ONE.json.gz"))).unwrap();
    assert_eq!(gg_guild["guild"], "guild_ONE");

    // The manifest on disk is the one returned.
    let on_disk: Manifest = serde_json::from_reader(File::open(capture_dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(on_disk.capture_id, manifest.capture_id);
    assert_eq!(on_disk.entries.len(), manifest.entries.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_comlink_still_leaves_a_manifest() {
    let out = tempfile::tempdir().unwrap();
    let config = Config {
        out_dir: out.path().to_owned(),
        targets: Targets::default(),
        gg: None,
        // Port 1 is never listening.
        comlink: Some(ComlinkConfig { base_url: "http://127.0.0.1:1".to_owned(), locale: "ENG_US".to_owned() }),
    };

    let (capture_dir, manifest) = bridge_recorder::run(config).await.unwrap();

    assert_eq!(manifest.entries.len(), 4, "metadata, enums, and the two skipped downloads");
    assert_eq!(manifest.failures(), 4);
    assert!(manifest.game_version.is_none());
    assert!(capture_dir.join("manifest.json").exists());
}
