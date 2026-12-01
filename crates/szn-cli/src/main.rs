//! The `szn` command (Phase B).

use clap::Parser;

/// Share your music library peer to peer.
#[derive(Parser)]
#[command(name = "szn", version)]
struct Cli {}

fn main() {
    let _cli = Cli::parse();
    eprintln!("szn: no commands yet");
    std::process::exit(2);
}
