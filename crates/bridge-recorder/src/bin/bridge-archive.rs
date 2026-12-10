//! `bridge-archive`: writes the archive of swgoh.gg-only data from a recorded capture.

use std::fs::{self, File};
use std::io::{BufWriter, Write as _};
use std::path::PathBuf;

use anyhow::Context as _;
use bridge_recorder::capture::Capture;
use clap::Parser;
use flate2::Compression;
use flate2::write::GzEncoder;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Extract what only swgoh.gg serves (retired datacrons, ability classes, release dates, power) from a capture."
)]
struct Args {
    /// A capture directory. Defaults to the newest one under `vectors/`.
    capture: Option<PathBuf>,
    #[arg(long, default_value = "data/archive.json.gz")]
    out: PathBuf,
}

#[allow(clippy::print_stdout, reason = "the summary is this command's output")]
fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let capture = match args.capture {
        Some(dir) => Capture::open(dir)?,
        None => Capture::latest("vectors".as_ref())?.ok_or_else(|| anyhow::anyhow!("no capture under vectors/"))?,
    };
    let archive = capture.archive()?;

    if let Some(parent) = args.out.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let file = File::create(&args.out).with_context(|| format!("creating {}", args.out.display()))?;
    let mut encoder = GzEncoder::new(BufWriter::new(file), Compression::best());
    serde_json::to_writer(&mut encoder, &archive)?;
    encoder.finish()?.flush()?;

    println!(
        "{}: capture {}, {} units, {} datacron sets, {} templates, {} affix template sets",
        args.out.display(),
        archive.capture_id,
        archive.units.len(),
        archive.datacron_sets.len(),
        archive.datacron_templates.len(),
        archive.datacron_affix_template_sets.len(),
    );
    Ok(())
}
