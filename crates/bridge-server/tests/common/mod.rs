//! A stand-in Comlink for the server tests, and helpers to call the bridge's router.

#![allow(dead_code, reason = "each test file uses its own part of these helpers")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bridge_server::comlink::Comlink;
use bridge_server::signing::{DATE_HEADER, Signer};
use bridge_server::{App, Guilds, Players, router};
use serde_json::{Value, json};
use tower::ServiceExt as _;

/// What the stand-in Comlink serves and what it was asked.
#[derive(Default)]
pub struct Upstream {
    pub game_version: Mutex<String>,
    pub gear_name: Mutex<String>,
    pub data_requests: Mutex<Vec<Value>>,
    pub metadata_calls: AtomicUsize,
    pub guild_requests: Mutex<Vec<Value>>,
    pub arena_requests: Mutex<Vec<Value>>,
    /// Players whose lookup always fails.
    pub broken_players: Mutex<Vec<String>>,
    /// How many of the next player lookups fail before they start working again.
    pub failing_arena_calls: Mutex<usize>,
    /// Collections added to (or replacing those of) the game data served.
    pub extra_game_data: Mutex<Value>,
    pub player_requests: Mutex<Vec<Value>>,
    /// How many of the next `/player` calls fail before they start working again.
    pub failing_player_calls: Mutex<usize>,
    /// The access and secret key every `POST` must be signed with, as on a Comlink that has
    /// `ACCESS_KEY` and `SECRET_KEY` set. `None` accepts unsigned requests.
    pub keys: Mutex<Option<(String, String)>>,
    /// How many requests were refused for a missing or wrong signature.
    pub refused: AtomicUsize,
}

/// Refuses a `POST` that is not signed the way Comlink expects, when the stand-in has keys.
///
/// Like Comlink, it signs the JSON it parsed, written out again, not the bytes it received: a body
/// the bridge wrote any other way than `JSON.stringify` would is refused.
async fn require_signature(State(up): State<Arc<Upstream>>, request: Request<Body>, next: Next) -> Response {
    let Some((access_key, secret_key)) = up.keys.lock().unwrap().clone() else { return next.run(request).await };
    if request.method() != axum::http::Method::POST {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, usize::MAX).await.unwrap();
    let header = |name: &str| parts.headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let rewritten = serde_json::from_slice::<Value>(&bytes).map(|parsed| serde_json::to_vec(&parsed).unwrap());
    let expected = rewritten.map(|body| {
        Signer::new(access_key, secret_key).authorization(header(DATE_HEADER), "POST", parts.uri.path(), &body)
    });
    if header(DATE_HEADER).is_empty() || expected.map_or(true, |expected| expected != header("authorization")) {
        up.refused.fetch_add(1, Ordering::SeqCst);
        return (StatusCode::UNAUTHORIZED, Json(json!({ "code": 401, "message": "HMAC validation failed" })))
            .into_response();
    }
    next.run(Request::from_parts(parts, Body::from(bytes))).await
}

pub async fn start_comlink(upstream: Arc<Upstream>) -> String {
    let app = Router::new()
        .route(
            "/metadata",
            post(|State(up): State<Arc<Upstream>>| async move {
                up.metadata_calls.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "latestGamedataVersion": *up.game_version.lock().unwrap(),
                    "latestLocalizationBundleVersion": "loc1",
                }))
            }),
        )
        .route(
            "/data",
            post(|State(up): State<Arc<Upstream>>, Json(request): Json<Value>| async move {
                up.data_requests.lock().unwrap().push(request);
                let mut data = json!({
                    "equipment": [{
                        "id": "001", "nameKey": "EQUIPMENT_001_NAME", "iconKey": "tex.equip_weaponmod",
                        "requiredLevel": 1, "tier": 1, "mark": "Mk I", "recipeId": "",
                        "equipmentStat": {"stat": [{"unitStatId": 6, "statValueDecimal": "60000"}]},
                    }],
                    "playerTitle": [
                        {"id": "PLAYERTITLE_DEFAULT", "nameKey": "PLAYERTITLE_DEFAULT_NAME"},
                        {"id": "PLAYERTITLE_GENERAL", "nameKey": "PLAYERTITLE_GENERAL_NAME"},
                    ],
                    "playerPortrait": [
                        {"id": "PLAYERPORTRAIT_DEFAULT", "icon": "tex.vanity_clonesergeant"},
                        {"id": "PLAYERPORTRAIT_BOSSK", "icon": "tex.vanity_bossk"},
                    ],
                });
                if let (Some(data), Some(extra)) =
                    (data.as_object_mut(), up.extra_game_data.lock().unwrap().as_object())
                {
                    data.extend(extra.clone());
                }
                Json(data)
            }),
        )
        .route(
            "/localization",
            post(|State(up): State<Arc<Upstream>>| async move {
                let text = format!(
                    "# comment\nEQUIPMENT_001_NAME|{}\nUnitStat_Speed|Speed\nPLAYERTITLE_DEFAULT_NAME|Patron\n\
                     PLAYERTITLE_GENERAL_NAME|General\nSEASONS_LEAGUE_KYBER_NAME|Kyber\n\
                     UNIT_HERO_NAME|Hero\nUNIT_SHIP_NAME|Hero's Ship\nABILITY_HERO_NAME|Strike\n",
                    up.gear_name.lock().unwrap()
                );
                Json(json!({ "Loc_ENG_US.txt": text }))
            }),
        )
        .route("/enums", get(|| async { Json(json!({ "UnitStat": { "UNIT_STAT_SPEED": 5, "UnitStat_DEFAULT": 0 } })) }))
        .route("/guild", post(guild))
        .route("/playerArena", post(player_arena))
        .route("/player", post(player))
        .layer(middleware::from_fn_with_state(Arc::clone(&upstream), require_signature))
        .with_state(upstream);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

/// Guilds `G1` and `G2` exist, each with members `p1` and `p2`. `BROKEN` is a server error. Anything
/// else is unknown, answered the way Comlink does.
async fn guild(State(up): State<Arc<Upstream>>, Json(request): Json<Value>) -> Response {
    up.guild_requests.lock().unwrap().push(request.clone());
    // Long enough that requests arriving together overlap.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let id = request["payload"]["guildId"].as_str().unwrap_or_default().to_owned();
    match id.as_str() {
        "G1" | "G2" => Json(json!({"guild": {
            "profile": {
                "id": id, "name": "Guild One", "externalMessageKey": "hi", "bannerColorId": "blue",
                "bannerLogoId": "logo", "enrollmentStatus": 2, "guildGalacticPower": "1000", "guildType": "",
                "levelRequirement": 85, "memberCount": 2,
            },
            "member": [
                {"playerId": "p1", "playerName": "One", "playerLevel": 85, "memberLevel": 4,
                 "lastActivityTime": "1796922157000", "guildJoinTime": "1579804504", "galacticPower": "600",
                 "playerTitle": "PLAYERTITLE_GENERAL", "playerPortrait": "PLAYERPORTRAIT_BOSSK",
                 "lifetimeSeasonScore": "10", "leagueId": "KYBER"},
                {"playerId": "p2", "playerName": "Two", "playerLevel": 84, "memberLevel": 2,
                 "lastActivityTime": "1796922157000", "guildJoinTime": "1579804504", "galacticPower": "400",
                 "playerTitle": "", "playerPortrait": "", "lifetimeSeasonScore": "20", "leagueId": ""},
            ],
        }}))
        .into_response(),
        "BROKEN" => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        _ => (StatusCode::BAD_REQUEST, Json(json!({"code": 32, "message": "GUILD_ERROR_GUILD_NOT_FOUND"})))
            .into_response(),
    }
}

async fn player_arena(State(up): State<Arc<Upstream>>, Json(request): Json<Value>) -> Response {
    up.arena_requests.lock().unwrap().push(request.clone());
    let id = request["payload"]["playerId"].as_str().unwrap_or_default().to_owned();
    let fail_this_one = {
        let mut left = up.failing_arena_calls.lock().unwrap();
        let fail = *left > 0;
        *left = left.saturating_sub(1);
        fail
    };
    if fail_this_one || up.broken_players.lock().unwrap().contains(&id) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let (ally_code, rank, rating) = if id == "p1" { ("111111111", 4, 3644) } else { ("222222222", 7, 3001) };
    Json(json!({
        "playerId": id, "allyCode": ally_code, "pvpProfile": [{"tab": 2, "rank": rank, "squad": null}],
        "playerRating": {"playerSkillRating": {"skillRating": rating}},
    }))
    .into_response()
}

/// The small game the calculator's own tests use: one character and the ship it crews.
pub fn small_game() -> Value {
    serde_json::from_str(include_str!("../../../bridge-transform/fixtures/small-game.json")).unwrap()
}

/// Ally code `123456789` is the player of the small game. `987654321` is a server error and `111111112`
/// has no player; a code with a zero in it is refused. All answered the way Comlink does.
async fn player(State(up): State<Arc<Upstream>>, Json(request): Json<Value>) -> Response {
    up.player_requests.lock().unwrap().push(request.clone());
    // Long enough that requests arriving together overlap.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let fail_this_one = {
        let mut left = up.failing_player_calls.lock().unwrap();
        let fail = *left > 0;
        *left = left.saturating_sub(1);
        fail
    };
    let code = request["payload"]["allyCode"].as_str().unwrap_or_default().to_owned();
    match code.as_str() {
        _ if fail_this_one => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        "123456789" => (
            [(header::CONTENT_TYPE, "application/json")],
            include_str!("../../../bridge-transform/fixtures/small-player.json"),
        )
            .into_response(),
        "987654321" => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        code if code.contains('0') => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "name": "r",
                "message": "Error while validating request: request/body/payload/allyCode must be 9 digits long \
                            and only contain numbers 1-9",
            })),
        )
            .into_response(),
        code => {
            (StatusCode::BAD_REQUEST, Json(json!({"code": 32, "message": format!("Failed to find ally code {code}")})))
                .into_response()
        }
    }
}

/// The bridge's shared state, backed by `comlink` and with nothing loaded yet.
pub fn app(comlink: &Comlink, ttl: Duration) -> App {
    App {
        statics: Arc::default(),
        guilds: Arc::new(Guilds::new(comlink.clone(), ttl)),
        players: Arc::new(Players::new(comlink.clone(), ttl, 8)),
    }
}

/// A response's status, headers and exact body.
pub async fn get_bytes(app: &App, path: &str) -> (StatusCode, header::HeaderMap, Vec<u8>) {
    let response = router(app.clone()).oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    (parts.status, parts.headers, to_bytes(body, usize::MAX).await.unwrap().to_vec())
}

pub async fn get_json(app: &App, path: &str, if_none_match: Option<&str>) -> (StatusCode, header::HeaderMap, Value) {
    let mut request = Request::get(path);
    if let Some(etag) = if_none_match {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let response = router(app.clone()).oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, usize::MAX).await.unwrap();
    (parts.status, parts.headers, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
