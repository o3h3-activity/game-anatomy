use std::path::PathBuf;
use std::process::ExitCode;

use game_anatomy::{Platform, generate_hash, generate_hash_with_platform};

const USAGE: &str = "Usage: game-anatomy [--platform ps1|ps2|psp|snes|nes|nds] [--] <path>\n\nAuto-selects supported media from contents or Nintendo DS .nds, NES .nes/.fds, and SNES .bs/.fig/.sfc/.smc/.swc hints unless a platform is selected.\nUnselected .img files hash their unmodified prefix, up to 64 MiB, without console detection.\nExplicit selection chooses a hasher; it does not enable unsupported formats or ZIPs.\nPrints only the RetroAchievements-compatible MD5.";

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let mut path = None;
    let mut platform = None;
    let mut options = true;

    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "--help" || arg == "-h") {
            println!("{USAGE}");

            return Ok(());
        } else if options && arg == "--platform" {
            if platform.is_some() {
                return Err("--platform may only be supplied once".into());
            }

            let value = args
                .next()
                .ok_or("--platform requires ps1, ps2, psp, snes, nes, or nds")?;

            platform = Some(
                value
                    .to_str()
                    .ok_or("platform must be valid UTF-8")?
                    .parse::<Platform>()
                    .map_err(|error| error.to_string())?,
            );
        } else if options && arg.to_str().is_some_and(|arg| arg.starts_with('-')) {
            return Err(format!(
                "unknown option {:?}; use -- before a path starting with '-'",
                arg
            ));
        } else if path.replace(PathBuf::from(arg)).is_some() {
            return Err("expected exactly one input path".into());
        }
    }

    let path = path.ok_or(USAGE)?;

    let md5 = match platform {
        Some(platform) => generate_hash_with_platform(&path, platform),
        None => generate_hash(&path),
    }
    .map_err(|error| error.to_string())?;

    println!("{md5}");

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            eprintln!("game-anatomy: {error}");

            ExitCode::FAILURE
        }
    }
}
