//! The compatibility service: swgoh.gg's `GET /api/...` paths, answered from Comlink.
//!
//! Every route is registered from the [`bridge_core`] catalog. The nine static endpoints are served
//! from [`Statics`], guild profiles from [`Guilds`] and players from [`Players`]. Errors the bridge
//! adds are RFC 9457 problem documents, so a client can tell them from swgoh.gg's own bodies.

pub mod cache;
pub mod comlink;
pub mod guilds;
pub mod health;
pub mod players;
pub mod signing;
pub mod statics;

use std::fs::File;
use std::io::BufReader;
use std::path::Path as FsPath;
use std::sync::Arc;

use anyhow::Context as _;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use bridge_core::{AllyCode, GUILD_PROFILE_SLUG, GuildId, PLAYER_SLUG, StaticEndpoint};
use bridge_transform::Archive;
use flate2::read::GzDecoder;
use serde_json::json;
use tracing::warn;

pub use crate::cache::Outcome;
pub use crate::guilds::Guilds;
pub use crate::players::Players;
pub use crate::statics::Statics;

/// How long a client may reuse a static response before asking again. The bridge itself checks
/// Comlink for a new game version on its own schedule; this only spares it identical requests.
const STATIC_MAX_AGE: &str = "public, max-age=300";
/// Seconds a client should wait when the first build has not finished.
const WARMING_UP_RETRY_AFTER: &str = "15";
/// Response header naming the game version a static response was built from.
const GAME_VERSION_HEADER: &str = "x-game-version";
/// swgoh.gg's body for a guild that does not exist, sent with a `404`.
const GG_NOT_FOUND: &str = r#"{"data":null,"message":"","total_count":null,"error_key":null}"#;

/// What the request handlers share.
#[derive(Debug, Clone)]
pub struct App {
    pub statics: Arc<Statics>,
    pub guilds: Arc<Guilds>,
    pub players: Arc<Players>,
}

pub fn router(app: App) -> Router {
    let mut router = Router::new().route("/healthz", get(|| async { "ok" })).route("/readyz", get(ready));
    for endpoint in StaticEndpoint::ALL {
        let handler = move |State(app): State<App>, headers: HeaderMap| async move {
            static_endpoint(endpoint, &app.statics, &headers)
        };
        router = with_optional_slash(router, &format!("/api/{}", endpoint.slug()), handler);
    }
    router = with_optional_slash(router, &format!("/api/{PLAYER_SLUG}/{{ally_code}}"), player);
    with_optional_slash(router, &format!("/api/{GUILD_PROFILE_SLUG}/{{guild_id}}"), guild_profile).with_state(app)
}

/// swgoh.gg's canonical paths end in `/`, but clients written against it use both forms.
fn with_optional_slash<H, T>(router: Router<App>, path: &str, handler: H) -> Router<App>
where
    H: axum::handler::Handler<T, App> + Clone,
    T: 'static,
{
    router.route(path, get(handler.clone())).route(&format!("{path}/"), get(handler))
}

/// Reads an archive file written by `bridge-archive`: gzip-compressed JSON.
pub fn load_archive(path: &FsPath) -> anyhow::Result<Archive> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    serde_json::from_reader(BufReader::new(GzDecoder::new(BufReader::new(file))))
        .with_context(|| format!("parsing {}", path.display()))
}

/// `200` once the bridge can serve, `503` before that. For container readiness probes.
async fn ready(State(app): State<App>) -> Response {
    match app.statics.current() {
        Some(snapshot) => (StatusCode::OK, snapshot.versions.game.clone()).into_response(),
        None => warming_up(),
    }
}

fn static_endpoint(endpoint: StaticEndpoint, statics: &Statics, request: &HeaderMap) -> Response {
    let Some(snapshot) = statics.current() else { return warming_up() };
    let Some(body) = snapshot.body(endpoint) else { return not_implemented(&endpoint.path()) };
    let validators = [
        (header::ETAG, snapshot.etag.clone()),
        (header::CACHE_CONTROL, STATIC_MAX_AGE.to_owned()),
        (header::HeaderName::from_static(GAME_VERSION_HEADER), snapshot.versions.game.clone()),
    ];
    // A client that already holds this version's response gets told so instead of the body again.
    let unchanged = request
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|candidates| candidates.split(',').any(|candidate| candidate.trim() == snapshot.etag));
    if unchanged {
        return (StatusCode::NOT_MODIFIED, validators).into_response();
    }
    (StatusCode::OK, validators, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn player(State(app): State<App>, Path(ally_code): Path<String>) -> Response {
    let code = match AllyCode::parse(&ally_code) {
        Ok(code) => code,
        Err(error) => return problem(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    // Unit names, gear, mods and every stat come from game data, so a player cannot be built before it.
    let Some(snapshot) = app.statics.current() else { return warming_up() };
    let built = app.players.response(&code, snapshot).await;
    live_response(built, "player", code.as_str(), player_not_found(&code))
}

async fn guild_profile(State(app): State<App>, Path(guild_id): Path<String>) -> Response {
    let id = match GuildId::parse(&guild_id) {
        Ok(id) => id,
        Err(error) => return problem(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    // Titles, portraits and league names come from game data, so a guild cannot be built before it.
    let Some(snapshot) = app.statics.current() else { return warming_up() };
    live_response(app.guilds.profile(&id, &snapshot.vanity).await, "guild", id.as_str(), GG_NOT_FOUND.to_owned())
}

/// swgoh.gg's body for an ally code no player has, sent with a `404`. Not the envelope a missing guild gets.
fn player_not_found(code: &AllyCode) -> String {
    json!({ "error": format!("Player {code} not found") }).to_string()
}

/// The response for something read from Comlink on request: the body, swgoh.gg's `404` body for it, or
/// a `502`.
fn live_response(
    built: anyhow::Result<(Outcome, std::time::Duration)>,
    kind: &str,
    id: &str,
    not_found: String,
) -> Response {
    match built {
        Ok((Outcome::Found(body), keep_for)) => {
            let headers = [
                (header::CONTENT_TYPE, "application/json".to_owned()),
                (header::CACHE_CONTROL, format!("public, max-age={}", keep_for.as_secs())),
            ];
            (StatusCode::OK, headers, body).into_response()
        }
        Ok((Outcome::NotFound, _)) => {
            (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "application/json")], not_found).into_response()
        }
        Err(error) => {
            // The cause can name internal hosts, so it goes to the log and not to the client.
            warn!(kind, id, error = format!("{error:#}"), "could not build a response from Comlink");
            problem(
                StatusCode::BAD_GATEWAY,
                &format!("the bridge could not read this {kind} from Comlink; try again shortly"),
            )
        }
    }
}

fn not_implemented(path: &str) -> Response {
    problem(StatusCode::NOT_IMPLEMENTED, &format!("{path} is not implemented by the bridge yet"))
}

fn warming_up() -> Response {
    let mut response = problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "the bridge has not finished loading game data from Comlink yet; retry shortly",
    );
    response.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static(WARMING_UP_RETRY_AFTER));
    response
}

fn problem(status: StatusCode, detail: &str) -> Response {
    let body = json!({
        "type": "about:blank",
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "detail": detail,
    });
    (status, [(header::CONTENT_TYPE, "application/problem+json")], body.to_string()).into_response()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt as _;

    use super::*;
    use crate::comlink::Comlink;

    /// An app with nothing loaded and a Comlink that cannot be reached.
    fn app() -> App {
        let comlink = Comlink::new("http://127.0.0.1:1").unwrap();
        App {
            statics: Arc::default(),
            guilds: Arc::new(Guilds::new(comlink.clone(), Duration::from_secs(300))),
            players: Arc::new(Players::new(comlink, Duration::from_secs(300), 4)),
        }
    }

    async fn get_path(path: &str) -> Response {
        router(app()).oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap()
    }

    #[tokio::test]
    async fn data_paths_answer_503_until_game_data_is_loaded() {
        let static_paths = StaticEndpoint::ALL.into_iter().map(|endpoint| endpoint.path());
        let live_paths = ["/api/guild-profile/abc_DEF-1/".to_owned(), "/api/player/123456789/".to_owned()];
        for path in static_paths.chain(live_paths) {
            for path in [path.clone(), path.trim_end_matches('/').to_owned()] {
                let response = get_path(&path).await;
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE, "{path}");
                assert_eq!(response.headers()[header::RETRY_AFTER], WARMING_UP_RETRY_AFTER);
                assert_eq!(response.headers()[header::CONTENT_TYPE], "application/problem+json");
            }
        }
        assert_eq!(get_path("/readyz").await.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(get_path("/healthz").await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn bad_ids_and_unknown_paths_are_distinguished() {
        assert_eq!(get_path("/api/player/not-a-code/").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(get_path("/api/guild-profile/a%20b/").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(get_path("/api/nope/").await.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn the_not_found_bodies_are_swgoh_ggs() {
        let body: serde_json::Value = serde_json::from_str(GG_NOT_FOUND).unwrap();
        assert_eq!(body, json!({"data": null, "message": "", "total_count": null, "error_key": null}));
        // The bytes swgoh.gg sent for this ally code.
        let code = AllyCode::parse("123-456-789").unwrap();
        assert_eq!(player_not_found(&code), r#"{"error":"Player 123456789 not found"}"#);
    }

    #[test]
    fn a_missing_archive_is_an_error_that_names_the_file() {
        let error = load_archive(FsPath::new("/no/such/archive.json.gz")).unwrap_err();
        assert!(error.to_string().contains("/no/such/archive.json.gz"));
    }
}
