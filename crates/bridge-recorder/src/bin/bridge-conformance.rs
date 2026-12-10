//! `bridge-conformance`: scores the transforms against a recorded capture.

use std::path::PathBuf;

use bridge_recorder::capture::{self, Capture};
use bridge_transform::Archive;
use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Build every endpoint the bridge serves from a capture's Comlink side and compare it with the swgoh.gg side."
)]
struct Args {
    /// A capture directory. Defaults to the newest one under `vectors/`.
    capture: Option<PathBuf>,
    /// Score what Comlink alone yields, without the archive of swgoh.gg-only data.
    #[arg(long)]
    no_archive: bool,
}

#[allow(clippy::print_stdout, reason = "the report is this command's output")]
fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let capture = match args.capture {
        Some(dir) => Capture::open(dir)?,
        None => Capture::latest("vectors".as_ref())?.ok_or_else(|| anyhow::anyhow!("no capture under vectors/"))?,
    };
    let archive = if args.no_archive { Archive::default() } else { capture.archive()? };
    println!(
        "capture {} at game version {} ({})",
        capture.manifest.capture_id,
        capture.manifest.game_version.as_deref().unwrap_or("unknown"),
        if args.no_archive { "Comlink only" } else { "with archive" },
    );
    let mut failing = 0;
    let mut identical = 0;
    let scores = capture::score(&capture, &archive)?;
    for score in scores.statics {
        let bytes = if score.byte_identical { "byte-identical to swgoh.gg" } else { "bytes differ" };
        println!("\n{}  [{bytes}]", score.endpoint.path());
        print!("{}", score.report);
        failing += score.report.failing_fields().len();
        identical += usize::from(score.byte_identical);
    }
    for guild in scores.guilds {
        println!("\n{}", bridge_core::guild_profile_path(&guild.guild_id));
        match guild.outcome {
            Ok(report) => {
                print!("{report}");
                failing += report.failing_fields().len() + report.type_mismatches.len();
            }
            Err(reason) => println!("  not scored: {reason}"),
        }
    }
    for player in scores.players {
        let only_history = player.outcome.as_ref().is_ok_and(|report| !report.history.is_empty());
        let bytes = match (player.byte_identical, only_history) {
            _ if player.outcome.is_err() => "not scored",
            (true, _) => "byte-identical to swgoh.gg apart from the profile values that moved",
            (false, true) => "bytes differ where swgoh.gg's response records its own history",
            (false, false) => "bytes differ beyond the profile values that moved",
        };
        println!("\n/api/player/{}/  [{bytes}]", player.ally_code);
        match player.outcome {
            Ok(report) => {
                print!("{report}");
                failing += report.failing_fields().len() + report.type_mismatches.len();
            }
            Err(reason) => println!("  not scored: {reason}"),
        }
    }
    println!("\n{failing} field(s) with mismatches; {identical} of 9 static responses byte-identical");
    Ok(())
}
