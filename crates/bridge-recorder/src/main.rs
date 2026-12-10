use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use bridge_recorder::{ComlinkConfig, Config, GgConfig, Targets};
use clap::Parser;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tracing::{error, info, warn};

/// Record paired swgoh.gg and Comlink responses as conformance vectors.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    /// TOML file listing the ally codes and guild ids to record. Without it, only the static endpoints
    /// and game data are recorded.
    #[arg(long)]
    targets: Option<PathBuf>,

    /// Directory that receives one sub-directory per capture.
    #[arg(long, default_value = "vectors")]
    out: PathBuf,

    #[arg(long, env = "GG_BASE_URL", default_value = "https://swgoh.gg")]
    gg_url: String,

    #[arg(long, env = "COMLINK_URL", default_value = "http://localhost:3000")]
    comlink_url: String,

    /// Record only the Comlink side.
    #[arg(long)]
    skip_gg: bool,

    /// Record only the swgoh.gg side.
    #[arg(long)]
    skip_comlink: bool,

    /// Pause between swgoh.gg requests.
    #[arg(long, default_value_t = 1000)]
    gg_delay_ms: u64,

    /// Extra header for swgoh.gg requests as `Name: value`, e.g. an API key. Repeatable.
    #[arg(long = "gg-header", env = "GG_HEADER", hide_env_values = true, value_name = "NAME: VALUE")]
    gg_headers: Vec<String>,

    /// Localization bundle to record.
    #[arg(long, default_value = "ENG_US")]
    locale: String,
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    match record(Cli::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            error!("{err:#}");
            ExitCode::FAILURE
        }
    }
}

/// Returns whether every request succeeded.
async fn record(cli: Cli) -> anyhow::Result<bool> {
    let targets = match &cli.targets {
        Some(path) => {
            let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            Targets::from_toml(&text).with_context(|| format!("parsing {}", path.display()))?
        }
        None => {
            info!("no --targets file: recording static endpoints and game data only");
            Targets::default()
        }
    };

    let gg = if cli.skip_gg {
        None
    } else {
        Some(GgConfig {
            base_url: cli.gg_url,
            delay: Duration::from_millis(cli.gg_delay_ms),
            headers: parse_headers(&cli.gg_headers)?,
        })
    };
    let comlink =
        if cli.skip_comlink { None } else { Some(ComlinkConfig { base_url: cli.comlink_url, locale: cli.locale }) };

    let (capture_dir, manifest) = bridge_recorder::run(Config { out_dir: cli.out, targets, gg, comlink }).await?;
    let failures = manifest.failures();
    let saved = manifest.entries.len() - failures;
    if failures == 0 {
        info!(capture = %capture_dir.display(), saved, "capture complete");
    } else {
        warn!(capture = %capture_dir.display(), saved, failures, "capture incomplete; see manifest.json");
    }
    Ok(failures == 0)
}

fn parse_headers(raw: &[String]) -> anyhow::Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for line in raw {
        // The value is never echoed: it may be a credential.
        let (name, value) = line.split_once(':').context("--gg-header must look like `Name: value`")?;
        let name = HeaderName::from_bytes(name.trim().as_bytes()).context("invalid --gg-header name")?;
        let mut value = HeaderValue::from_str(value.trim()).context("invalid --gg-header value")?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    Ok(headers)
}
