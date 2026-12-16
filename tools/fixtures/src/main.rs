//! `szn-fixtures <out dir> [preset…]`: writes the preset rips (all of them when none is named) into
//! `<out dir>/<preset>/`, each with a ZIP of it next to the folder (`<preset>.zip`, top folder `<preset>`), and prints
//! their tracks' values.
//!
//! `szn-fixtures <out dir> --album <name> <seed> <tracks> <seconds>`: writes a larger rip of noise tracks into
//! `<out dir>/<name>/` (no ZIP), for transfer tests; each seed gives other audio.

#![allow(clippy::disallowed_methods, reason = "never runs on a phone: plain files on the host")]

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(out) = args.first().map(PathBuf::from) else {
        let names: Vec<&str> = szn_fixtures::presets().iter().map(|p| p.0).collect();
        eprintln!("usage: szn-fixtures <out dir> [preset…]\npresets: {}", names.join(", "));
        return ExitCode::from(2);
    };
    if args.get(1).map(String::as_str) == Some("--album") {
        return album(&out, &args[2..]);
    }
    let wanted = &args[1..];
    for (name, spec) in szn_fixtures::presets() {
        if !wanted.is_empty() && !wanted.iter().any(|w| w == name) {
            continue;
        }
        let dir = out.join(name);
        let rip = match szn_fixtures::write_rip(&dir, &spec) {
            Ok(rip) => rip,
            Err(e) => {
                eprintln!("{name}: {e}");
                return ExitCode::FAILURE;
            }
        };
        if let Err(e) = szn_fixtures::zip_dir(&dir, &out.join(format!("{name}.zip")), Some(name)) {
            eprintln!("{name}: zip: {e}");
            return ExitCode::FAILURE;
        }
        println!("{name}: {}", rip.files.join(", "));
        for t in &rip.tracks {
            let id = t.pcm_id.map(|p| p.0.iter().map(|b| format!("{b:02x}")).collect::<String>());
            let cd = t.cd.map(|v| {
                let ar = v.ar.map(|a| format!(" ar1 {:08X} ar2 {:08X}", a.ar1, a.ar2)).unwrap_or_default();
                format!(" crc32 {:08X} skip-zero {:08X}{ar}", v.crc32, v.crc32_skip_zero)
            });
            println!(
                "  track {:2}: {} frames at {} of {}; pcm_id {}{}",
                t.n,
                t.frames,
                t.start,
                t.file,
                id.as_deref().unwrap_or("none (refused format)"),
                cd.unwrap_or_default()
            );
        }
        if let Some(d) = rip.disc {
            println!("  disc: crc32 {:08X} skip-zero {:08X}", d.crc32, d.crc32_skip_zero);
        }
    }
    ExitCode::SUCCESS
}

fn album(out: &std::path::Path, args: &[String]) -> ExitCode {
    let parsed = match args {
        [name, seed, tracks, seconds] => seed
            .parse::<u32>()
            .ok()
            .zip(tracks.parse::<usize>().ok())
            .zip(seconds.parse::<u64>().ok())
            .map(|((seed, tracks), seconds)| (name.as_str(), seed, tracks, seconds)),
        _ => None,
    };
    let Some((name, seed, tracks, seconds)) = parsed.filter(|p| p.2 > 0 && p.3 > 0) else {
        eprintln!("usage: szn-fixtures <out dir> --album <name> <seed> <tracks> <seconds>");
        return ExitCode::from(2);
    };
    match szn_fixtures::write_rip(&out.join(name), &szn_fixtures::album(seed, tracks, seconds)) {
        Ok(rip) => {
            println!("{name}: {} files, {} tracks", rip.files.len(), rip.tracks.len());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{name}: {e}");
            ExitCode::FAILURE
        }
    }
}
