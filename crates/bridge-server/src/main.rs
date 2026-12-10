use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, bail};
use bridge_server::comlink::{Comlink, DEFAULT_LIVE_CONCURRENCY};
use bridge_server::players::DEFAULT_MAX_CACHED;
use bridge_server::signing::Signer;
use bridge_server::statics::{Refresh, first_load_wait};
use bridge_server::{App, Guilds, Players, Statics, health, load_archive};
use bridge_transform::Archive;
use clap::Parser;
use tracing::{info, warn};

/// Serve the swgoh.gg API paths, backed by Comlink.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    #[arg(long, env = "BRIDGE_LISTEN", default_value = "0.0.0.0:3200")]
    listen: SocketAddr,

    #[arg(long, env = "COMLINK_URL", default_value = "http://localhost:3000")]
    comlink_url: String,

    /// The archive of swgoh.gg-only data, written by `bridge-archive`. Without the file the bridge
    /// still runs; the fields it would fill come out empty and retired datacron sets are absent.
    #[arg(long, env = "BRIDGE_ARCHIVE", default_value = "data/archive.json.gz")]
    archive: PathBuf,

    /// Language of names and descriptions.
    #[arg(long, env = "BRIDGE_LOCALE", default_value = "ENG_US")]
    locale: String,

    /// Seconds between checks for a new game version.
    #[arg(long, env = "BRIDGE_REFRESH_SECS", default_value_t = 300)]
    refresh_secs: u64,

    /// Seconds a guild profile is served before Comlink is read again. 0 reads Comlink on every request.
    #[arg(long, env = "BRIDGE_GUILD_TTL_SECS", default_value_t = 300)]
    guild_ttl_secs: u64,

    /// Seconds a player is served before Comlink is read again. 0 reads Comlink on every request.
    #[arg(long, env = "BRIDGE_PLAYER_TTL_SECS", default_value_t = 300)]
    player_ttl_secs: u64,

    /// Most players remembered at once. A full roster's response is about 3 MB.
    #[arg(long, env = "BRIDGE_PLAYER_CACHE_ENTRIES", default_value_t = DEFAULT_MAX_CACHED)]
    player_cache_entries: usize,

    /// Most player and guild lookups in flight to Comlink at once.
    #[arg(long, env = "BRIDGE_COMLINK_CONCURRENCY", default_value_t = DEFAULT_LIVE_CONCURRENCY)]
    comlink_concurrency: usize,

    /// The access key of a Comlink that requires signed requests: the `ACCESS_KEY` Comlink was given.
    /// Set it together with the secret key, or leave both empty to send unsigned requests.
    #[arg(long = "comlink-access-key", env = "ACCESS_KEY", default_value = "", hide_env_values = true)]
    access_key: String,

    /// The secret key that goes with the access key: Comlink's `SECRET_KEY`.
    #[arg(long = "comlink-secret-key", env = "SECRET_KEY", default_value = "", hide_env_values = true)]
    secret_key: String,

    /// Do not serve. Ask the bridge already running on `--listen` whether it is ready, and exit 0 if
    /// it is and 1 if not. This is the container's health check.
    #[arg(long)]
    check: bool,
}

/// How long `--check` waits for the running bridge to answer.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if cli.check {
        return health::check(cli.listen, CHECK_TIMEOUT);
    }
    serve(cli)
}

#[tokio::main]
async fn serve(cli: Cli) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let archive = if cli.archive.is_file() {
        let archive = load_archive(&cli.archive)?;
        info!(path = %cli.archive.display(), capture = %archive.capture_id, units = archive.units.len(), "loaded the archive");
        archive
    } else {
        warn!(path = %cli.archive.display(), "no archive file; swgoh.gg-only fields will be empty");
        Archive::default()
    };

    let statics = Arc::new(Statics::default());
    let mut comlink = Comlink::new(&cli.comlink_url)?.with_live_concurrency(cli.comlink_concurrency);
    match (cli.access_key.trim(), cli.secret_key.trim()) {
        ("", "") => {}
        ("", _) | (_, "") => bail!("ACCESS_KEY and SECRET_KEY must be set together, or neither"),
        (access_key, secret_key) => comlink = comlink.with_signing(Signer::new(access_key, secret_key)),
    }
    let signs = comlink.signs();
    let guilds = Arc::new(Guilds::new(comlink.clone(), Duration::from_secs(cli.guild_ttl_secs)));
    let players =
        Arc::new(Players::new(comlink.clone(), Duration::from_secs(cli.player_ttl_secs), cli.player_cache_entries));
    tokio::spawn(keep_fresh(
        Arc::clone(&statics),
        comlink,
        Arc::new(archive),
        cli.locale,
        Duration::from_secs(cli.refresh_secs.max(1)),
    ));

    let listener =
        tokio::net::TcpListener::bind(cli.listen).await.with_context(|| format!("binding {}", cli.listen))?;
    info!(listen = %cli.listen, comlink = %cli.comlink_url, signed = signs, "bridge listening");
    axum::serve(listener, bridge_server::router(App { statics, guilds, players }))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

/// Builds the static endpoints, then rebuilds them whenever Comlink reports a new game version.
async fn keep_fresh(statics: Arc<Statics>, comlink: Comlink, archive: Arc<Archive>, locale: String, every: Duration) {
    let mut failed_first_loads = 0;
    loop {
        let wait = match statics.refresh(&comlink, Arc::clone(&archive), &locale).await {
            Ok(Refresh::Rebuilt | Refresh::Unchanged) => every,
            Err(error) => {
                warn!(error = format!("{error:#}"), "could not refresh from Comlink");
                if statics.current().is_some() {
                    every
                } else {
                    failed_first_loads += 1;
                    first_load_wait(failed_first_loads).min(every)
                }
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// Resolves on Ctrl-C or, in a container, SIGTERM.
async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
